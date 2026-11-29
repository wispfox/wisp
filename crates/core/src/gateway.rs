//! The gateway: Discord's WebSocket for live events.
//!
//! [`spawn`] runs the connection in a background task. It reconnects on its
//! own, resuming the session when Discord allows it so no events are lost,
//! and only gives up on errors that retrying can't fix, like a revoked token.

use std::borrow::Cow;
use std::time::Duration;

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::{interval_at, sleep, Instant, MissedTickBehavior};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::USER_AGENT as USER_AGENT_HEADER;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::http::USER_AGENT;
use crate::inflate::Inflater;
use crate::model::{
    Channel, Guild, GuildDelete, GuildEmojisUpdate, Id, MemberUpdate, Message, MessageDelete,
    MessageUpdate, ReactionChange, Ready, RoleChange, RoleDelete, TypingStart, VoiceState,
};
use crate::{Error, Result, Token};

const GATEWAY_URL: &str = "wss://gateway.discord.gg";
/// zlib-stream compression, like the official client. A large account's READY
/// is around 20 MB of JSON, more than tungstenite accepts in one frame.
const GATEWAY_QUERY: &str = "/?v=9&encoding=json&compress=zlib-stream";
const READY_WARN_AFTER: Duration = Duration::from_secs(20);
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// Closing with 1000 or 1001 makes Discord drop the session, so we use this
/// when we want to resume afterwards.
const RESUMABLE_CLOSE: u16 = 4000;

mod op {
    pub const DISPATCH: u8 = 0;
    pub const HEARTBEAT: u8 = 1;
    pub const IDENTIFY: u8 = 2;
    pub const VOICE_STATE_UPDATE: u8 = 4;
    pub const RESUME: u8 = 6;
    pub const RECONNECT: u8 = 7;
    pub const INVALID_SESSION: u8 = 9;
    pub const HELLO: u8 = 10;
    pub const HEARTBEAT_ACK: u8 = 11;
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Sink = SplitSink<Socket, WsMessage>;
type Stream = SplitStream<Socket>;

#[derive(Debug)]
pub enum Event {
    /// A new session started. Replaces all previously known state.
    Ready(Box<Ready>),
    /// A dropped connection was resumed; missed events were replayed.
    Resumed,
    /// The connection dropped. Another attempt follows after `delay`.
    Reconnecting {
        attempt: u32,
        delay: Duration,
        reason: String,
    },
    MessageCreate(Box<Message>),
    MessageUpdate(Box<MessageUpdate>),
    MessageDelete(MessageDelete),
    ReactionAdd(ReactionChange),
    ReactionRemove(ReactionChange),
    GuildCreate(Box<Guild>),
    GuildDelete(GuildDelete),
    ChannelCreate(Box<Channel>),
    ChannelUpdate(Box<Channel>),
    ChannelDelete(Box<Channel>),
    RoleCreate(RoleChange),
    RoleUpdate(RoleChange),
    RoleDelete(RoleDelete),
    MemberUpdate(Box<MemberUpdate>),
    VoiceStateUpdate(Box<VoiceState>),
    /// A server's custom emoji changed. Carries the full new list.
    GuildEmojisUpdate(Box<GuildEmojisUpdate>),
    /// Someone started typing. Discord sends this about every 10 seconds
    /// while they keep typing.
    TypingStart(Box<TypingStart>),
    /// The connection is gone for good. No more events will follow.
    Closed(Error),
}

#[derive(Debug)]
enum Command {
    VoiceState {
        guild_id: Id,
        channel_id: Option<Id>,
        self_mute: bool,
        self_deaf: bool,
    },
    Reconnect,
}

/// Sends commands to a running gateway connection. Cheap to clone.
#[derive(Debug, Clone)]
pub struct GatewayHandle {
    commands: mpsc::UnboundedSender<Command>,
}

impl GatewayHandle {
    /// Joins or moves to a voice channel, or leaves voice with `channel_id: None`.
    /// Returns `false` if the gateway has stopped.
    pub fn update_voice_state(
        &self,
        guild_id: impl Into<Id>,
        channel_id: Option<Id>,
        self_mute: bool,
        self_deaf: bool,
    ) -> bool {
        self.commands
            .send(Command::VoiceState {
                guild_id: guild_id.into(),
                channel_id,
                self_mute,
                self_deaf,
            })
            .is_ok()
    }

    /// Drops the connection and resumes it, mostly for testing reconnects.
    /// Returns `false` if the gateway has stopped.
    pub fn reconnect(&self) -> bool {
        self.commands.send(Command::Reconnect).is_ok()
    }
}

#[derive(Deserialize)]
struct Payload {
    op: u8,
    #[serde(default)]
    d: Value,
    #[serde(default)]
    s: Option<u64>,
    #[serde(default)]
    t: Option<String>,
}

struct Session {
    id: String,
    resume_url: String,
    sequence: Option<u64>,
}

#[derive(Debug)]
enum Outcome {
    Shutdown,
    Fatal(Error),
    Retry { reason: String, resumable: bool },
}

/// Connects to the gateway in a background task.
///
/// Returns a handle for sending commands and the event stream. Dropping the
/// receiver shuts the connection down.
pub fn spawn(token: Token) -> (GatewayHandle, mpsc::Receiver<Event>) {
    let (tx, rx) = mpsc::channel(256);
    let (commands_tx, commands_rx) = mpsc::unbounded_channel();
    let handle = GatewayHandle {
        commands: commands_tx.clone(),
    };
    tokio::spawn(supervise(token, tx, commands_rx, commands_tx));
    (handle, rx)
}

async fn supervise(
    token: Token,
    tx: mpsc::Sender<Event>,
    mut commands: mpsc::UnboundedReceiver<Command>,
    // Held so the command channel never reports closed while we run, even if
    // the frontend drops every handle.
    _keep_commands_open: mpsc::UnboundedSender<Command>,
) {
    let mut session = None;
    let mut attempt = 0;
    loop {
        let mut healthy = false;
        let outcome = match connect(&token, &tx, &mut commands, &mut session, &mut healthy).await {
            Ok(outcome) => outcome,
            Err(err) => Outcome::Retry {
                reason: err.to_string(),
                resumable: true,
            },
        };
        let (reason, resumable) = match outcome {
            Outcome::Shutdown => return,
            Outcome::Fatal(err) => {
                let _ = tx.send(Event::Closed(err)).await;
                return;
            }
            Outcome::Retry { reason, resumable } => (reason, resumable),
        };

        if !resumable {
            session = None;
        }
        attempt = if healthy { 1 } else { attempt + 1 };
        let mut delay = backoff(attempt);
        if !resumable {
            // Discord asks for a 1-5 second wait before identifying again.
            delay = delay.max(Duration::from_secs(1));
        }
        tracing::info!(attempt, ?delay, resumable, %reason, "gateway reconnecting");
        let event = Event::Reconnecting {
            attempt,
            delay,
            reason,
        };
        if tx.send(event).await.is_err() {
            return;
        }
        tokio::select! {
            () = sleep(delay) => {}
            () = tx.closed() => return,
        }
    }
}

/// Exponential backoff with jitter: about 1s, 2s, 4s ... up to a minute.
fn backoff(attempt: u32) -> Duration {
    let exponent = attempt.saturating_sub(1).min(6);
    let delay = Duration::from_secs(1 << exponent).min(MAX_BACKOFF);
    // Random jitter keeps clients from reconnecting in lockstep after an outage.
    delay.mul_f64(rand::thread_rng().gen_range(0.5..=1.0))
}

async fn connect(
    token: &Token,
    tx: &mpsc::Sender<Event>,
    commands: &mut mpsc::UnboundedReceiver<Command>,
    session: &mut Option<Session>,
    healthy: &mut bool,
) -> Result<Outcome> {
    let base = session
        .as_ref()
        .map_or(GATEWAY_URL, |s| s.resume_url.as_str());
    let url = format!("{}{GATEWAY_QUERY}", base.trim_end_matches('/'));
    let mut request = url.into_client_request()?;
    request
        .headers_mut()
        .insert(USER_AGENT_HEADER, HeaderValue::from_static(USER_AGENT));
    let (socket, _) = tokio_tungstenite::connect_async(request).await?;
    let (mut sink, mut stream) = socket.split();
    // One zlib context for the whole connection, as Discord's stream needs.
    let mut inflater = Inflater::new();

    let interval_ms = match read_hello(&mut stream, &mut inflater).await? {
        Ok(interval) => interval,
        Err(outcome) => return Ok(outcome),
    };
    let period = Duration::from_millis(interval_ms);
    tracing::debug!(interval_ms, "gateway hello");

    // Discord asks for the first heartbeat to be jittered so clients don't
    // all hit it at once after an outage.
    let jitter = period.mul_f64(rand::thread_rng().gen_range(0.0..1.0));
    let mut heartbeat = interval_at(Instant::now() + jitter, period);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);

    let mut sequence = session.as_ref().and_then(|s| s.sequence);
    match session.as_ref() {
        Some(s) => {
            send_json(&mut sink, &resume(token, &s.id, sequence)).await?;
            tracing::debug!("resume sent");
        }
        None => {
            send_json(&mut sink, &identify(token)).await?;
            tracing::debug!("identify sent");
        }
    }

    let mut acked = true;
    let mut started = false;
    let ready_watchdog = sleep(READY_WARN_AFTER);
    tokio::pin!(ready_watchdog);

    loop {
        let frame = tokio::select! {
            frame = stream.next() => frame,
            _ = heartbeat.tick() => {
                if !acked {
                    close(&mut sink, RESUMABLE_CLOSE).await;
                    return Ok(retry("heartbeat was not acknowledged", true));
                }
                acked = false;
                send_json(&mut sink, &heartbeat_payload(sequence)).await?;
                continue;
            }
            () = &mut ready_watchdog, if !started => {
                tracing::warn!(
                    secs = READY_WARN_AFTER.as_secs(),
                    "no READY yet; discord accepted the token but hasn't sent account data"
                );
                started = true;
                continue;
            }
            Some(command) = commands.recv() => {
                match command {
                    Command::VoiceState { guild_id, channel_id, self_mute, self_deaf } => {
                        let payload = voice_state_payload(&guild_id, channel_id.as_deref(), self_mute, self_deaf);
                        send_json(&mut sink, &payload).await?;
                    }
                    Command::Reconnect => {
                        close(&mut sink, RESUMABLE_CLOSE).await;
                        return Ok(retry("reconnect requested", true));
                    }
                }
                continue;
            }
            () = tx.closed() => {
                close(&mut sink, 1000).await;
                return Ok(Outcome::Shutdown);
            }
        };

        let text = match frame {
            Some(Ok(WsMessage::Text(text))) => text,
            Some(Ok(WsMessage::Close(close))) => return Ok(classify_close(close)),
            Some(Ok(WsMessage::Binary(data))) => match inflater.feed(&data)? {
                Some(text) => text,
                None => continue,
            },
            Some(Ok(_)) => continue,
            Some(Err(err)) => return Err(err.into()),
            None => return Ok(retry("connection closed", true)),
        };

        let payload: Payload = serde_json::from_str(&text)?;
        tracing::debug!(
            op = payload.op,
            event = payload.t.as_deref(),
            len = text.len(),
            "gateway payload"
        );
        if let Some(s) = payload.s {
            sequence = Some(s);
            if let Some(session) = session.as_mut() {
                session.sequence = Some(s);
            }
        }

        match payload.op {
            op::DISPATCH => {
                let name = payload.t.as_deref();
                let event = match parse_dispatch(name, payload.d) {
                    Ok(Some(event)) => event,
                    Ok(None) => continue,
                    Err(err) => {
                        // One odd payload shouldn't take the whole connection down.
                        tracing::warn!(event = name, %err, "couldn't parse dispatch");
                        continue;
                    }
                };
                match &event {
                    Event::Ready(ready) => {
                        *session = Some(Session {
                            id: ready.session_id.clone(),
                            resume_url: resume_url(ready.resume_gateway_url.as_deref()),
                            sequence,
                        });
                        *healthy = true;
                        started = true;
                    }
                    Event::Resumed => {
                        *healthy = true;
                        started = true;
                    }
                    _ => {}
                }
                if tx.send(event).await.is_err() {
                    close(&mut sink, 1000).await;
                    return Ok(Outcome::Shutdown);
                }
            }
            op::HEARTBEAT => send_json(&mut sink, &heartbeat_payload(sequence)).await?,
            op::HEARTBEAT_ACK => acked = true,
            op::RECONNECT => {
                close(&mut sink, RESUMABLE_CLOSE).await;
                return Ok(retry("discord asked us to reconnect", true));
            }
            op::INVALID_SESSION => {
                let resumable = payload.d.as_bool().unwrap_or(false);
                close(&mut sink, RESUMABLE_CLOSE).await;
                return Ok(retry("session was invalidated", resumable));
            }
            other => tracing::debug!(op = other, "unhandled gateway opcode"),
        }
    }
}

/// Waits for hello and returns the heartbeat interval in milliseconds, or how
/// to proceed if the connection closed first.
async fn read_hello(
    stream: &mut Stream,
    inflater: &mut Inflater,
) -> Result<std::result::Result<u64, Outcome>> {
    loop {
        let payload: Payload = match stream.next().await {
            Some(Ok(WsMessage::Text(text))) => serde_json::from_str(&text)?,
            Some(Ok(WsMessage::Binary(data))) => match inflater.feed(&data)? {
                Some(text) => serde_json::from_str(&text)?,
                None => continue,
            },
            Some(Ok(WsMessage::Close(close))) => return Ok(Err(classify_close(close))),
            Some(Ok(_)) => continue,
            Some(Err(err)) => return Err(err.into()),
            None => return Ok(Err(retry("closed before hello", true))),
        };
        if payload.op != op::HELLO {
            return Err(Error::Gateway(format!(
                "expected hello, got op {}",
                payload.op
            )));
        }
        return payload.d["heartbeat_interval"]
            .as_u64()
            .map(Ok)
            .ok_or_else(|| Error::Gateway("hello without heartbeat_interval".into()));
    }
}

/// The token is sent right after connecting, so only follow resume URLs that
/// use TLS. Anything else falls back to the main gateway.
fn resume_url(url: Option<&str>) -> String {
    match url {
        Some(url) if url.starts_with("wss://") => url.to_owned(),
        Some(url) => {
            tracing::warn!(url, "ignoring insecure resume_gateway_url");
            GATEWAY_URL.to_owned()
        }
        None => GATEWAY_URL.to_owned(),
    }
}

fn retry(reason: &str, resumable: bool) -> Outcome {
    Outcome::Retry {
        reason: reason.to_owned(),
        resumable,
    }
}

fn classify_close(close: Option<CloseFrame<'static>>) -> Outcome {
    let Some(close) = close else {
        return retry("closed without a reason", true);
    };
    let code = u16::from(close.code);
    let reason = format!("closed with {code}: {}", close.reason);
    match code {
        4004 => Outcome::Fatal(Error::InvalidToken),
        // Sharding, API version and intents errors: retrying won't help.
        4010..=4014 => Outcome::Fatal(Error::Gateway(reason)),
        // Invalid sequence or session timed out: start a fresh session.
        4007 | 4009 => Outcome::Retry {
            reason,
            resumable: false,
        },
        _ => Outcome::Retry {
            reason,
            resumable: true,
        },
    }
}

async fn send_json(sink: &mut Sink, payload: &Value) -> Result<()> {
    sink.send(WsMessage::Text(payload.to_string())).await?;
    Ok(())
}

async fn close(sink: &mut Sink, code: u16) {
    let frame = CloseFrame {
        code: CloseCode::from(code),
        reason: Cow::Borrowed(""),
    };
    let _ = sink.send(WsMessage::Close(Some(frame))).await;
}

fn identify(token: &Token) -> Value {
    json!({
        "op": op::IDENTIFY,
        "d": {
            "token": token.expose(),
            "capabilities": 0,
            "compress": false,
            "properties": client_properties(),
        }
    })
}

fn resume(token: &Token, session_id: &str, sequence: Option<u64>) -> Value {
    json!({
        "op": op::RESUME,
        "d": {
            "token": token.expose(),
            "session_id": session_id,
            "seq": sequence,
        }
    })
}

fn voice_state_payload(
    guild_id: &str,
    channel_id: Option<&str>,
    self_mute: bool,
    self_deaf: bool,
) -> Value {
    json!({
        "op": op::VOICE_STATE_UPDATE,
        "d": {
            "guild_id": guild_id,
            "channel_id": channel_id,
            "self_mute": self_mute,
            "self_deaf": self_deaf,
        }
    })
}

/// Client properties sent on identify. Official clients always send all of
/// these except `client_build_number`, which we leave out because the only
/// valid values belong to Discord's own builds. See `docs/protocol-notes.md`.
fn client_properties() -> Value {
    let os = match std::env::consts::OS {
        "windows" => "Windows",
        "linux" => "Linux",
        "macos" => "Mac OS X",
        other => other,
    };
    json!({
        "os": os,
        "browser": "Wisp",
        "device": "",
        "system_locale": "en-US",
        "browser_user_agent": USER_AGENT,
        "browser_version": env!("CARGO_PKG_VERSION"),
        "os_version": "",
        "release_channel": "stable",
        "client_app_state": "focused",
    })
}

fn heartbeat_payload(sequence: Option<u64>) -> Value {
    json!({ "op": op::HEARTBEAT, "d": sequence })
}

fn parse<T: DeserializeOwned>(data: Value) -> Result<T> {
    Ok(serde_json::from_value(data)?)
}

fn parse_dispatch(name: Option<&str>, data: Value) -> Result<Option<Event>> {
    let Some(name) = name else {
        return Ok(None);
    };
    Ok(Some(match name {
        "READY" => {
            let mut ready: Ready = parse(data)?;
            ready.fill_guild_ids();
            Event::Ready(Box::new(ready))
        }
        "RESUMED" => Event::Resumed,
        "MESSAGE_CREATE" => Event::MessageCreate(parse(data)?),
        "MESSAGE_UPDATE" => Event::MessageUpdate(parse(data)?),
        "MESSAGE_DELETE" => Event::MessageDelete(parse(data)?),
        "MESSAGE_REACTION_ADD" => Event::ReactionAdd(parse(data)?),
        "MESSAGE_REACTION_REMOVE" => Event::ReactionRemove(parse(data)?),
        "GUILD_CREATE" => {
            let mut guild: Box<Guild> = parse(data)?;
            guild.fill_guild_ids();
            Event::GuildCreate(guild)
        }
        "GUILD_DELETE" => Event::GuildDelete(parse(data)?),
        "CHANNEL_CREATE" => Event::ChannelCreate(parse(data)?),
        "CHANNEL_UPDATE" => Event::ChannelUpdate(parse(data)?),
        "CHANNEL_DELETE" => Event::ChannelDelete(parse(data)?),
        "GUILD_ROLE_CREATE" => Event::RoleCreate(parse(data)?),
        "GUILD_ROLE_UPDATE" => Event::RoleUpdate(parse(data)?),
        "GUILD_ROLE_DELETE" => Event::RoleDelete(parse(data)?),
        "GUILD_MEMBER_UPDATE" => Event::MemberUpdate(parse(data)?),
        "VOICE_STATE_UPDATE" => Event::VoiceStateUpdate(parse(data)?),
        "GUILD_EMOJIS_UPDATE" => Event::GuildEmojisUpdate(parse(data)?),
        "TYPING_START" => Event::TypingStart(parse(data)?),
        other => {
            tracing::trace!(event = other, "ignored dispatch");
            return Ok(None);
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Talks to the real gateway: `cargo test -p wisp-core -- --ignored`.
    #[tokio::test]
    #[ignore = "needs network access to discord"]
    async fn bad_token_is_rejected_by_discord() {
        let (_handle, mut events) = spawn(Token::new("not-a-real-token"));
        let event = tokio::time::timeout(Duration::from_secs(30), events.recv())
            .await
            .expect("gateway did not respond within 30s");
        assert!(
            matches!(event, Some(Event::Closed(Error::InvalidToken))),
            "got {event:?}"
        );
    }

    fn close_frame(code: u16) -> Option<CloseFrame<'static>> {
        Some(CloseFrame {
            code: CloseCode::from(code),
            reason: Cow::Borrowed("test"),
        })
    }

    #[test]
    fn close_codes_are_classified() {
        assert!(matches!(
            classify_close(close_frame(4004)),
            Outcome::Fatal(Error::InvalidToken)
        ));
        assert!(matches!(
            classify_close(close_frame(4012)),
            Outcome::Fatal(_)
        ));
        assert!(matches!(
            classify_close(close_frame(4009)),
            Outcome::Retry {
                resumable: false,
                ..
            }
        ));
        assert!(matches!(
            classify_close(close_frame(4000)),
            Outcome::Retry {
                resumable: true,
                ..
            }
        ));
        assert!(matches!(
            classify_close(None),
            Outcome::Retry {
                resumable: true,
                ..
            }
        ));
    }

    #[test]
    fn backoff_grows_and_caps() {
        for _ in 0..50 {
            let first = backoff(1);
            assert!(first >= Duration::from_millis(500) && first <= Duration::from_secs(1));
            let late = backoff(30);
            assert!(late >= Duration::from_secs(30) && late <= MAX_BACKOFF);
        }
    }

    #[test]
    fn resume_url_must_use_tls() {
        assert_eq!(
            resume_url(Some("wss://gateway-us-east1-b.discord.gg")),
            "wss://gateway-us-east1-b.discord.gg"
        );
        assert_eq!(resume_url(Some("ws://evil.example")), GATEWAY_URL);
        assert_eq!(resume_url(Some("https://discord.com")), GATEWAY_URL);
        assert_eq!(resume_url(None), GATEWAY_URL);
    }

    #[test]
    fn resume_payload() {
        let payload = resume(&Token::new("abc"), "sess", Some(42));
        assert_eq!(payload["op"], 6);
        assert_eq!(payload["d"]["session_id"], "sess");
        assert_eq!(payload["d"]["seq"], 42);
    }

    #[test]
    fn identify_contains_token() {
        let payload = identify(&Token::new("abc"));
        assert_eq!(payload["op"], 2);
        assert_eq!(payload["d"]["token"], "abc");
    }

    #[test]
    fn voice_state_leave_sends_null_channel() {
        let payload = voice_state_payload("1", None, false, false);
        assert_eq!(payload["op"], 4);
        assert!(payload["d"]["channel_id"].is_null());
    }

    #[test]
    fn ignores_unknown_dispatch() {
        assert!(parse_dispatch(Some("PRESENCE_UPDATE"), json!({}))
            .unwrap()
            .is_none());
    }

    #[test]
    fn parses_message_events() {
        let create = json!({
            "id": "1", "channel_id": "2", "content": "hi",
            "timestamp": "2025-01-01T12:00:00+00:00",
            "author": {"id": "3", "username": "ferris"}
        });
        let event = parse_dispatch(Some("MESSAGE_CREATE"), create).unwrap();
        assert!(matches!(event, Some(Event::MessageCreate(m)) if m.content == "hi"));

        let update = json!({"id": "1", "channel_id": "2", "content": "edited"});
        let event = parse_dispatch(Some("MESSAGE_UPDATE"), update).unwrap();
        assert!(
            matches!(event, Some(Event::MessageUpdate(u)) if u.content.as_deref() == Some("edited"))
        );

        let reaction = json!({
            "user_id": "3", "channel_id": "2", "message_id": "1",
            "emoji": {"id": null, "name": "x"}
        });
        let event = parse_dispatch(Some("MESSAGE_REACTION_ADD"), reaction).unwrap();
        assert!(matches!(event, Some(Event::ReactionAdd(_))));
    }

    #[test]
    fn guild_create_fills_ids() {
        let data = json!({
            "id": "10", "name": "G",
            "channels": [{"id": "11", "type": 2, "name": "voice"}],
            "voice_states": [{"user_id": "3", "channel_id": "11"}]
        });
        let Some(Event::GuildCreate(guild)) = parse_dispatch(Some("GUILD_CREATE"), data).unwrap()
        else {
            panic!("expected GuildCreate");
        };
        assert_eq!(guild.channels[0].guild_id.as_deref(), Some("10"));
        assert_eq!(guild.voice_states[0].guild_id.as_deref(), Some("10"));
    }
}
