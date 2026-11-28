//! Discord REST API client.

use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::model::{Message, User};
use crate::{Error, Result, Token};

pub const API_BASE: &str = "https://discord.com/api/v9";

/// Sent as the HTTP `User-Agent` and as `browser_user_agent` on identify.
pub const USER_AGENT: &str = concat!("Wispcord/", env!("CARGO_PKG_VERSION"));

const MAX_RATE_LIMIT_RETRIES: u32 = 3;
const MAX_RATE_LIMIT_WAIT: f64 = 60.0;

/// An authenticated REST client. Cheap to clone.
#[derive(Clone)]
pub struct Http {
    client: reqwest::Client,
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
        Ok(Self { client })
    }

    pub async fn current_user(&self) -> Result<User> {
        self.request(Method::GET, "/users/@me", None).await
    }

    /// Fetches up to `limit` (max 100) of the most recent messages, newest first.
    pub async fn messages(&self, channel_id: &str, limit: u8) -> Result<Vec<Message>> {
        let limit = limit.clamp(1, 100);
        let path = format!("/channels/{channel_id}/messages?limit={limit}");
        self.request(Method::GET, &path, None).await
    }

    pub async fn send_message(&self, channel_id: &str, content: &str) -> Result<Message> {
        let path = format!("/channels/{channel_id}/messages");
        let body = json!({ "content": content, "tts": false });
        self.request(Method::POST, &path, Some(&body)).await
    }

    async fn request<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<T> {
        #[derive(Deserialize)]
        struct RateLimited {
            retry_after: f64,
        }

        let url = format!("{API_BASE}{path}");
        let mut retries = 0;
        loop {
            let mut request = self.client.request(method.clone(), &url);
            if let Some(body) = body {
                request = request.json(body);
            }
            let response = request.send().await?;
            let status = response.status();

            if status == StatusCode::TOO_MANY_REQUESTS && retries < MAX_RATE_LIMIT_RETRIES {
                retries += 1;
                let wait = response
                    .json::<RateLimited>()
                    .await
                    .map(|r| r.retry_after)
                    .unwrap_or(1.0)
                    .clamp(0.0, MAX_RATE_LIMIT_WAIT);
                tracing::warn!(path, wait, "rate limited");
                tokio::time::sleep(Duration::from_secs_f64(wait)).await;
                continue;
            }
            if status == StatusCode::UNAUTHORIZED {
                return Err(Error::InvalidToken);
            }
            if !status.is_success() {
                return Err(Error::Api {
                    status: status.as_u16(),
                    message: response.text().await.unwrap_or_default(),
                });
            }
            return Ok(response.json().await?);
        }
    }
}
