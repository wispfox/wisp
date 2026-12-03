//! Discord REST API client.

use std::sync::Arc;

use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use reqwest::multipart::{Form, Part};
use reqwest::{Method, RequestBuilder, StatusCode};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::model::{Message, User};
use crate::ratelimit::{seconds, RateLimiter, Route};
use crate::upload::Upload;
use crate::{Error, Result, Token};

pub const API_BASE: &str = "https://discord.com/api/v9";

/// Sent as the HTTP `User-Agent` and as `browser_user_agent` on identify.
pub const USER_AGENT: &str = concat!("Wisp/", env!("CARGO_PKG_VERSION"));

const MAX_RATE_LIMIT_RETRIES: u32 = 3;
/// Longer waits than this are returned as errors instead of silently blocking.
const MAX_RETRY_WAIT_SECS: f64 = 60.0;
/// Error bodies can be whole HTML pages (e.g. from Cloudflare).
const MAX_ERROR_BODY: usize = 300;

/// Cuts `text` to at most `max` characters, marking the cut.
pub(crate) fn truncate(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}...", &text[..cut]),
        None => text.to_owned(),
    }
}

/// Which messages to fetch, relative to a message id.
#[derive(Debug, Clone, Copy)]
pub enum MessagesAnchor<'a> {
    Latest,
    /// Older than this message. Used for scrolling back.
    Before(&'a str),
    /// Newer than this message.
    After(&'a str),
    /// Centered on this message.
    Around(&'a str),
}

/// An authenticated REST client. Cheap to clone; clones share rate limits.
#[derive(Clone)]
pub struct Http {
    client: reqwest::Client,
    limiter: Arc<RateLimiter>,
}

impl Http {
    pub fn new(token: &Token) -> Result<Self> {
        let mut auth = HeaderValue::from_str(token.expose()).map_err(|_| Error::InvalidToken)?;
        auth.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, auth);

        let client = reqwest::Client::builder()
            .default_headers(headers)
            .user_agent(USER_AGENT)
            .build()?;
        Ok(Self {
            client,
            limiter: Arc::default(),
        })
    }

    pub async fn current_user(&self) -> Result<User> {
        self.request(Method::GET, "/users/@me", Body::None).await
    }

    /// Fetches up to `limit` (max 100) messages, newest first.
    pub async fn messages(
        &self,
        channel_id: &str,
        anchor: MessagesAnchor<'_>,
        limit: u8,
    ) -> Result<Vec<Message>> {
        let limit = limit.clamp(1, 100);
        let mut path = format!("/channels/{channel_id}/messages?limit={limit}");
        match anchor {
            MessagesAnchor::Latest => {}
            MessagesAnchor::Before(id) => path.push_str(&format!("&before={id}")),
            MessagesAnchor::After(id) => path.push_str(&format!("&after={id}")),
            MessagesAnchor::Around(id) => path.push_str(&format!("&around={id}")),
        }
        self.request(Method::GET, &path, Body::None).await
    }

    pub async fn send_message(&self, channel_id: &str, content: &str) -> Result<Message> {
        self.send_message_with_files(channel_id, content, &[]).await
    }

    /// Sends a message with files attached (at most
    /// [`upload::MAX_FILES`](crate::upload::MAX_FILES)). The files are
    /// streamed from disk.
    pub async fn send_message_with_files(
        &self,
        channel_id: &str,
        content: &str,
        files: &[Upload],
    ) -> Result<Message> {
        let path = format!("/channels/{channel_id}/messages");
        let mut payload = json!({ "content": content, "tts": false });
        if files.is_empty() {
            return self
                .request(Method::POST, &path, Body::Json(&payload))
                .await;
        }
        payload["attachments"] = files
            .iter()
            .enumerate()
            .map(|(i, file)| json!({ "id": i, "filename": file.filename }))
            .collect();
        self.request(Method::POST, &path, Body::Files(&payload, files))
            .await
    }

    /// Shows "typing..." to others for about 10 seconds. Discord's own client
    /// sends this at most every 8 seconds while the user types.
    pub async fn trigger_typing(&self, channel_id: &str) -> Result<()> {
        let path = format!("/channels/{channel_id}/typing");
        self.send(Method::POST, &path, Body::None).await?;
        Ok(())
    }

    async fn request<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Body<'_>,
    ) -> Result<T> {
        Ok(self.send(method, path, body).await?.json().await?)
    }

    /// Sends a request with rate limiting and returns the successful response.
    async fn send(&self, method: Method, path: &str, body: Body<'_>) -> Result<reqwest::Response> {
        #[derive(Deserialize)]
        struct RateLimited {
            retry_after: f64,
            #[serde(default)]
            global: bool,
        }

        let url = format!("{API_BASE}{path}");
        let route = Route::new(&method, path);
        let mut retries = 0;
        loop {
            self.limiter.acquire(&route).await;
            // Built again on every attempt: a streamed file can't be sent
            // twice, so a rate-limited upload reopens its files.
            let request = body
                .apply(self.client.request(method.clone(), &url))
                .await?;
            let response = request.send().await?;
            self.limiter.update(&route, response.headers());
            let status = response.status();

            if status == StatusCode::TOO_MANY_REQUESTS && retries < MAX_RATE_LIMIT_RETRIES {
                retries += 1;
                let global_header = response
                    .headers()
                    .get("x-ratelimit-global")
                    .is_some_and(|v| v.as_bytes() == b"true");
                let (wait, global_body) = response
                    .json::<RateLimited>()
                    .await
                    .map(|r| (r.retry_after, r.global))
                    .unwrap_or((1.0, false));
                let global = global_header || global_body;
                tracing::warn!(path, wait, global, "rate limited");
                self.limiter.limited(&route, seconds(wait), global);
                if wait > MAX_RETRY_WAIT_SECS {
                    return Err(Error::Api {
                        status: status.as_u16(),
                        message: format!("rate limited for {wait:.0} seconds"),
                    });
                }
                continue;
            }
            if status == StatusCode::UNAUTHORIZED {
                return Err(Error::InvalidToken);
            }
            if !status.is_success() {
                let body = response.text().await.unwrap_or_default();
                return Err(Error::Api {
                    status: status.as_u16(),
                    message: truncate(&body, MAX_ERROR_BODY),
                });
            }
            return Ok(response);
        }
    }
}

/// What a request carries.
#[derive(Clone, Copy)]
enum Body<'a> {
    None,
    Json(&'a Value),
    /// `payload_json` plus the files, as multipart form data.
    Files(&'a Value, &'a [Upload]),
}

impl Body<'_> {
    async fn apply(self, request: RequestBuilder) -> Result<RequestBuilder> {
        Ok(match self {
            Self::None => request,
            Self::Json(value) => request.json(value),
            Self::Files(payload, files) => request.multipart(form(payload, files).await?),
        })
    }
}

async fn form(payload: &Value, files: &[Upload]) -> Result<Form> {
    let mut form = Form::new().text("payload_json", payload.to_string());
    for (i, upload) in files.iter().enumerate() {
        let file = tokio::fs::File::open(&upload.path)
            .await
            .map_err(|e| Error::Upload(format!("can't open {}: {e}", upload.filename)))?;
        let part = Part::stream_with_length(reqwest::Body::from(file), upload.size)
            .file_name(upload.filename.clone())
            .mime_str(upload.content_type())?;
        form = form.part(format!("files[{i}]"), part);
    }
    Ok(form)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn uploads_are_described_in_the_payload() {
        let dir = std::env::temp_dir().join(format!("wisp-form-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.txt");
        std::fs::write(&path, b"abc").unwrap();
        let upload = Upload::from_path(&path).unwrap();

        // The same files can be put in a form more than once, as a retry
        // after a rate limit does.
        let payload = json!({"content": ""});
        for _ in 0..2 {
            let form = form(&payload, std::slice::from_ref(&upload)).await.unwrap();
            assert!(form.boundary().len() > 10);
        }
        let missing = Upload {
            path: dir.join("gone.txt"),
            ..upload
        };
        assert!(matches!(
            form(&payload, &[missing]).await,
            Err(Error::Upload(_))
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn truncates_on_char_boundaries() {
        assert_eq!(truncate("short", 10), "short");
        assert_eq!(truncate("abcdef", 3), "abc...");
        // Multi-byte characters must not be split.
        assert_eq!(truncate("ééééé", 2), "éé...");
    }
}
