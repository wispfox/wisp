//! Discord REST API client.

use std::sync::Arc;

use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::model::{Message, User};
use crate::ratelimit::{seconds, RateLimiter, Route};
use crate::{Error, Result, Token};

pub const API_BASE: &str = "https://discord.com/api/v9";

/// Sent as the HTTP `User-Agent` and as `browser_user_agent` on identify.
pub const USER_AGENT: &str = concat!("Wispcord/", env!("CARGO_PKG_VERSION"));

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
        self.request(Method::GET, "/users/@me", None).await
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
        self.request(Method::GET, &path, None).await
    }

    pub async fn send_message(&self, channel_id: &str, content: &str) -> Result<Message> {
        let path = format!("/channels/{channel_id}/messages");
        let body = json!({ "content": content, "tts": false });
        self.request(Method::POST, &path, Some(&body)).await
    }

    /// Shows "typing..." to others for about 10 seconds. Discord's own client
    /// sends this at most every 8 seconds while the user types.
    pub async fn trigger_typing(&self, channel_id: &str) -> Result<()> {
        let path = format!("/channels/{channel_id}/typing");
        self.send(Method::POST, &path, None).await?;
        Ok(())
    }

    async fn request<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<T> {
        Ok(self.send(method, path, body).await?.json().await?)
    }

    /// Sends a request with rate limiting and returns the successful response.
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<reqwest::Response> {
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
            let mut request = self.client.request(method.clone(), &url);
            if let Some(body) = body {
                request = request.json(body);
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_on_char_boundaries() {
        assert_eq!(truncate("short", 10), "short");
        assert_eq!(truncate("abcdef", 3), "abc...");
        // Multi-byte characters must not be split.
        assert_eq!(truncate("ééééé", 2), "éé...");
    }
}
