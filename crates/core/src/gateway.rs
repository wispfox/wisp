//! The gateway: Discord's WebSocket for live events.
//!
//! Current scope: connect, identify, heartbeat and forward the events we
//! understand. There is no resume or reconnect yet; when the connection ends,
//! a final [`Event::Closed`] is sent and the task stops.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio::time::{interval_at, Instant, MissedTickBehavior};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::model::{Message, Ready};
use crate::{Error, Result, Token};

const GATEWAY_URL: &str = "wss://gateway.discord.gg/?v=9&encoding=json";

mod op {
    pub const DISPATCH: u8 = 0;
    pub const HEARTBEAT: u8 = 1;
    pub const IDENTIFY: u8 = 2;
    pub const RECONNECT: u8 = 7;
    pub const INVALID_SESSION: u8 = 9;
    pub const HELLO: u8 = 10;
    pub const HEARTBEAT_ACK: u8 = 11;
}

#[derive(Debug)]
pub enum Event {
    Ready(Box<Ready>),
    MessageCreate(Box<Message>),
    /// The connection is gone. No more events will follow.
    Closed(Error),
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

/// Connects to the gateway in a background task and returns its event stream.
///
/// Dropping the receiver shuts the connection down.
pub fn spawn(token: Token) -> mpsc::Receiver<Event> {
    let (tx, rx) = mpsc::channel(256);
    tokio::spawn(async move {
        let reason = match run(&token, &tx).await {
            Ok(()) => return,
            Err(err) => err,
        };
        let _ = tx.send(Event::Closed(reason)).await;
    });
    rx
}

async fn run(token: &Token, tx: &mpsc::Sender<Event>) -> Result<()> {
    let (socket, _) = tokio_tungstenite::connect_async(GATEWAY_URL).await?;
    let (mut sink, mut stream) = socket.split();

    let hello = loop {
        match stream.next().await {
            Some(Ok(WsMessage::Text(text))) => break serde_json::from_str::<Payload>(&text)?,
            Some(Ok(_)) => continue,
            Some(Err(err)) => return Err(err.into()),
            None => return Err(Error::Gateway("closed before hello".into())),
        }
    };
    if hello.op != op::HELLO {
        return Err(Error::Gateway(format!(
            "expected hello, got op {}",
            hello.op
        )));
    }
    let interval_ms = hello.d["heartbeat_interval"]
        .as_u64()
        .ok_or_else(|| Error::Gateway("hello without heartbeat_interval".into()))?;
    let period = Duration::from_millis(interval_ms);

    // Discord asks for the first heartbeat to be jittered so clients don't
    // all hit it at once after an outage.
    let jitter = period.mul_f64(rand::thread_rng().gen_range(0.0..1.0));
    let mut heartbeat = interval_at(Instant::now() + jitter, period);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);

    sink.send(WsMessage::Text(identify(token).to_string()))
        .await?;

    let mut sequence: Option<u64> = None;
    let mut acked = true;

    loop {
        let frame = tokio::select! {
            frame = stream.next() => frame,
            _ = heartbeat.tick() => {
                if !acked {
                    return Err(Error::Gateway("no heartbeat ack, connection is dead".into()));
                }
                acked = false;
                sink.send(heartbeat_payload(sequence)).await?;
                continue;
            }
            () = tx.closed() => {
                let _ = sink.send(WsMessage::Close(None)).await;
                return Ok(());
            }
        };

        let text = match frame {
            Some(Ok(WsMessage::Text(text))) => text,
            Some(Ok(WsMessage::Close(close))) => return Err(close_error(close)),
            Some(Ok(_)) => continue,
            Some(Err(err)) => return Err(err.into()),
            None => return Err(Error::Gateway("connection closed".into())),
        };

        let payload: Payload = serde_json::from_str(&text)?;
        if payload.s.is_some() {
            sequence = payload.s;
        }

        match payload.op {
            op::DISPATCH => {
                let Some(event) = parse_dispatch(payload.t.as_deref(), payload.d)? else {
                    continue;
                };
                if tx.send(event).await.is_err() {
                    return Ok(());
                }
            }
            op::HEARTBEAT => sink.send(heartbeat_payload(sequence)).await?,
            op::HEARTBEAT_ACK => acked = true,
            op::RECONNECT => {
                return Err(Error::Gateway("discord asked us to reconnect".into()));
            }
            op::INVALID_SESSION => {
                return Err(Error::Gateway("session was invalidated".into()));
            }
            other => tracing::debug!(op = other, "unhandled gateway opcode"),
        }
    }
}

fn identify(token: &Token) -> Value {
    json!({
        "op": op::IDENTIFY,
        "d": {
            "token": token.expose(),
            "capabilities": 0,
            "compress": false,
            "properties": {
                "os": std::env::consts::OS,
                "browser": "Wispcord",
                "device": "",
            },
        }
    })
}

fn heartbeat_payload(sequence: Option<u64>) -> WsMessage {
    WsMessage::Text(json!({ "op": op::HEARTBEAT, "d": sequence }).to_string())
}

fn parse_dispatch(name: Option<&str>, data: Value) -> Result<Option<Event>> {
    Ok(match name {
        Some("READY") => {
            let mut ready: Ready = serde_json::from_value(data)?;
            ready.fill_guild_ids();
            Some(Event::Ready(Box::new(ready)))
        }
        Some("MESSAGE_CREATE") => Some(Event::MessageCreate(serde_json::from_value(data)?)),
        Some(other) => {
            tracing::trace!(event = other, "ignored dispatch");
            None
        }
        None => None,
    })
}

fn close_error(
    close: Option<tokio_tungstenite::tungstenite::protocol::CloseFrame<'static>>,
) -> Error {
    let Some(close) = close else {
        return Error::Gateway("closed without a reason".into());
    };
    match close.code {
        CloseCode::Library(4004) => Error::InvalidToken,
        code => Error::Gateway(format!("closed with {}: {}", u16::from(code), close.reason)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identify_contains_token() {
        let payload = identify(&Token::new("abc"));
        assert_eq!(payload["op"], 2);
        assert_eq!(payload["d"]["token"], "abc");
    }

    #[test]
    fn ignores_unknown_dispatch() {
        assert!(parse_dispatch(Some("TYPING_START"), json!({}))
            .unwrap()
            .is_none());
    }

    #[test]
    fn parses_message_create() {
        let data = json!({
            "id": "1", "channel_id": "2", "content": "hi",
            "timestamp": "2025-01-01T12:00:00+00:00",
            "author": {"id": "3", "username": "ferris"}
        });
        let event = parse_dispatch(Some("MESSAGE_CREATE"), data).unwrap();
        assert!(matches!(event, Some(Event::MessageCreate(m)) if m.content == "hi"));
    }
}
