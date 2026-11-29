//! QR code login through Discord's remote auth gateway.
//!
//! This is the flow the official desktop client uses: we show a QR code, the
//! user scans it with the Discord mobile app and confirms, and Discord hands
//! us a token encrypted to a key only we hold. Protocol details are in
//! `docs/protocol-notes.md`.

use std::future::Future;
use std::time::Duration;

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use rsa::pkcs8::EncodePublicKey;
use rsa::{Oaep, RsaPrivateKey};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::time::{interval_at, sleep, Instant};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::ORIGIN;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use super::captcha::{Challenge, Solution};
use super::Token;
use crate::http::{truncate, API_BASE};
use crate::{Error, Result};

const REMOTE_AUTH_URL: &str = "wss://remote-auth-gateway.discord.gg/?v=2";
/// Captchas the user can get wrong before the login gives up.
const MAX_CAPTCHA_ATTEMPTS: usize = 2;

/// Progress updates while waiting for the phone.
#[derive(Debug, Clone)]
pub enum RemoteAuthEvent {
    /// Show this URL as a QR code. Sent again if Discord issues a new one.
    QrCode { url: String },
    /// The QR code was scanned. Waiting for the user to confirm on the phone.
    Scanned(PendingUser),
}

/// The account that scanned the code, shown so the user can check it's theirs.
#[derive(Debug, Clone)]
pub struct PendingUser {
    pub id: String,
    pub username: String,
    pub discriminator: String,
    pub avatar: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum ServerMessage {
    Hello {
        heartbeat_interval: u64,
        timeout_ms: u64,
    },
    NonceProof {
        encrypted_nonce: String,
    },
    PendingRemoteInit {
        fingerprint: String,
    },
    PendingTicket {
        encrypted_user_payload: String,
    },
    PendingLogin {
        ticket: String,
    },
    Cancel,
    HeartbeatAck,
    #[serde(other)]
    Unknown,
}

/// Runs the QR login flow until the user confirms on their phone.
///
/// `on_event` is called whenever there's something to show. If Discord asks
/// for a captcha at the end, `solve_captcha` gets the challenge and should
/// let the user solve it (see [`captcha::Page`]), returning `None` if they
/// don't. Returns the new token, or an error if the user cancels, the code
/// times out or Discord rejects the login.
pub async fn login<F, Fut>(
    mut on_event: impl FnMut(RemoteAuthEvent),
    mut solve_captcha: F,
) -> Result<Token>
where
    F: FnMut(Challenge) -> Fut,
    Fut: Future<Output = Option<Solution>>,
{
    let key = tokio::task::spawn_blocking(|| RsaPrivateKey::new(&mut rand::rngs::OsRng, 2048))
        .await
        .map_err(|e| Error::RemoteAuth(format!("key generation panicked: {e}")))?
        .map_err(|e| Error::RemoteAuth(format!("key generation failed: {e}")))?;
    let public_key = key
        .to_public_key()
        .to_public_key_der()
        .map_err(|e| Error::RemoteAuth(format!("encoding public key: {e}")))?;
    let encoded_public_key = STANDARD.encode(public_key.as_bytes());

    // The remote auth gateway rejects connections that don't come from discord.com.
    let mut request = REMOTE_AUTH_URL.into_client_request()?;
    request
        .headers_mut()
        .insert(ORIGIN, HeaderValue::from_static("https://discord.com"));
    let (socket, _) = tokio_tungstenite::connect_async(request).await?;
    let (mut sink, mut stream) = socket.split();

    let far_future = Instant::now() + Duration::from_secs(60 * 60 * 24);
    let mut heartbeat = interval_at(far_future, Duration::from_secs(60 * 60 * 24));
    let timeout = sleep(Duration::from_secs(60 * 60 * 24));
    tokio::pin!(timeout);

    loop {
        let frame = tokio::select! {
            frame = stream.next() => frame,
            _ = heartbeat.tick() => {
                sink.send(WsMessage::Text(json!({"op": "heartbeat"}).to_string())).await?;
                continue;
            }
            () = &mut timeout => {
                return Err(Error::RemoteAuth("QR code expired, try again".into()));
            }
        };

        let text = match frame {
            Some(Ok(WsMessage::Text(text))) => text,
            Some(Ok(WsMessage::Close(close))) => {
                let reason = close
                    .map(|c| format!("{} {}", u16::from(c.code), c.reason))
                    .unwrap_or_else(|| "no reason given".into());
                return Err(Error::RemoteAuth(format!("connection closed: {reason}")));
            }
            Some(Ok(_)) => continue,
            Some(Err(err)) => return Err(err.into()),
            None => return Err(Error::RemoteAuth("connection closed".into())),
        };

        match serde_json::from_str::<ServerMessage>(&text)? {
            ServerMessage::Hello {
                heartbeat_interval,
                timeout_ms,
            } => {
                let period = Duration::from_millis(heartbeat_interval);
                heartbeat = interval_at(Instant::now() + period, period);
                timeout
                    .as_mut()
                    .reset(Instant::now() + Duration::from_millis(timeout_ms));
                let init = json!({"op": "init", "encoded_public_key": encoded_public_key});
                sink.send(WsMessage::Text(init.to_string())).await?;
            }
            ServerMessage::NonceProof { encrypted_nonce } => {
                let nonce = decrypt(&key, &encrypted_nonce)?;
                let proof = URL_SAFE_NO_PAD.encode(Sha256::digest(&nonce));
                let reply = json!({"op": "nonce_proof", "proof": proof});
                sink.send(WsMessage::Text(reply.to_string())).await?;
            }
            ServerMessage::PendingRemoteInit { fingerprint } => {
                on_event(RemoteAuthEvent::QrCode {
                    url: format!("https://discord.com/ra/{fingerprint}"),
                });
            }
            ServerMessage::PendingTicket {
                encrypted_user_payload,
            } => {
                let payload = String::from_utf8(decrypt(&key, &encrypted_user_payload)?)
                    .map_err(|_| Error::RemoteAuth("user payload is not utf-8".into()))?;
                on_event(RemoteAuthEvent::Scanned(parse_pending_user(&payload)?));
            }
            ServerMessage::PendingLogin { ticket } => {
                let _ = sink.send(WsMessage::Close(None)).await;
                let encrypted_token = exchange_ticket(&ticket, &mut solve_captcha).await?;
                let token = String::from_utf8(decrypt(&key, &encrypted_token)?)
                    .map_err(|_| Error::RemoteAuth("token is not utf-8".into()))?;
                return Ok(Token::new(token));
            }
            ServerMessage::Cancel => {
                return Err(Error::RemoteAuth("login was cancelled on the phone".into()));
            }
            ServerMessage::HeartbeatAck => {}
            ServerMessage::Unknown => {
                tracing::debug!(payload = %text, "unknown remote auth message");
            }
        }
    }
}

fn decrypt(key: &RsaPrivateKey, base64_ciphertext: &str) -> Result<Vec<u8>> {
    let ciphertext = STANDARD
        .decode(base64_ciphertext)
        .map_err(|e| Error::RemoteAuth(format!("bad base64 from discord: {e}")))?;
    key.decrypt(Oaep::new::<Sha256>(), &ciphertext)
        .map_err(|e| Error::RemoteAuth(format!("decryption failed: {e}")))
}

/// The decrypted payload is `id:discriminator:avatar_hash:username`.
fn parse_pending_user(payload: &str) -> Result<PendingUser> {
    let mut parts = payload.splitn(4, ':');
    let (Some(id), Some(discriminator), Some(avatar), Some(username)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Error::RemoteAuth("unexpected user payload format".into()));
    };
    Ok(PendingUser {
        id: id.to_owned(),
        username: username.to_owned(),
        discriminator: discriminator.to_owned(),
        avatar: (!avatar.is_empty() && avatar != "0").then(|| avatar.to_owned()),
    })
}

/// Trades the ticket for the encrypted token, letting the user solve a
/// captcha if Discord asks for one.
async fn exchange_ticket<F, Fut>(ticket: &str, solve_captcha: &mut F) -> Result<String>
where
    F: FnMut(Challenge) -> Fut,
    Fut: Future<Output = Option<Solution>>,
{
    #[derive(Deserialize)]
    struct LoginResponse {
        encrypted_token: String,
    }

    let client = reqwest::Client::new();
    let mut solution: Option<Solution> = None;
    let mut solved = 0;
    loop {
        let mut request = client
            .post(format!("{API_BASE}/users/@me/remote-auth/login"))
            .json(&json!({"ticket": ticket}));
        if let Some(solution) = &solution {
            request = solution.apply(request);
        }
        let response = request.send().await?;
        let status = response.status();
        if status.is_success() {
            return Ok(response.json::<LoginResponse>().await?.encrypted_token);
        }
        let body = response.text().await.unwrap_or_default();
        let Some(challenge) = Challenge::from_body(&body) else {
            return Err(Error::Api {
                status: status.as_u16(),
                message: truncate(&body, 300),
            });
        };
        if solved == MAX_CAPTCHA_ATTEMPTS {
            return Err(Error::Captcha(
                "Discord didn't accept the captcha answer".into(),
            ));
        }
        tracing::debug!(?challenge, "discord wants a captcha");
        match solve_captcha(challenge).await {
            Some(answer) => solution = Some(answer),
            None => return Err(Error::Captcha("the captcha wasn't solved".into())),
        }
        solved += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pending_user() {
        let user = parse_pending_user("123:0:abcdef:some:name").unwrap();
        assert_eq!(user.id, "123");
        assert_eq!(user.discriminator, "0");
        assert_eq!(user.avatar.as_deref(), Some("abcdef"));
        assert_eq!(user.username, "some:name");
    }

    #[test]
    fn rejects_short_payload() {
        assert!(parse_pending_user("123:0").is_err());
    }

    #[test]
    fn parses_server_messages() {
        let hello: ServerMessage = serde_json::from_str(
            r#"{"op":"hello","heartbeat_interval":41250,"timeout_ms":120000}"#,
        )
        .unwrap();
        assert!(matches!(
            hello,
            ServerMessage::Hello {
                heartbeat_interval: 41250,
                ..
            }
        ));
        let unknown: ServerMessage = serde_json::from_str(r#"{"op":"something_new"}"#).unwrap();
        assert!(matches!(unknown, ServerMessage::Unknown));
    }
}
