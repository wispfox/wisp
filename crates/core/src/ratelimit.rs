//! Client-side REST rate limiting using Discord's `X-RateLimit-*` headers.
//!
//! Discord groups routes into buckets and reports on every response how many
//! requests are left in the bucket and when it resets. We wait before sending
//! when a bucket is empty, so 429 responses should be rare.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use reqwest::header::HeaderMap;
use reqwest::Method;
use tokio::time::Instant;

#[derive(Default)]
pub(crate) struct RateLimiter {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Route key to Discord's bucket hash, learned from responses.
    route_buckets: HashMap<String, String>,
    buckets: HashMap<String, Bucket>,
    global_until: Option<Instant>,
}

struct Bucket {
    remaining: u32,
    reset_at: Instant,
}

impl State {
    fn bucket_id(&self, route: &Route) -> Option<String> {
        self.route_buckets
            .get(&route.key)
            .map(|hash| bucket_id(hash, &route.major))
    }
}

fn bucket_id(hash: &str, major: &str) -> String {
    format!("{hash}:{major}")
}

impl RateLimiter {
    /// Waits until a request on `route` is allowed, and reserves it.
    pub async fn acquire(&self, route: &Route) {
        while let Some(until) = self.try_acquire(route, Instant::now()) {
            tracing::debug!(route = %route.key, "waiting for rate limit");
            tokio::time::sleep_until(until).await;
        }
    }

    /// Returns when to try again, or `None` if the request may go now.
    fn try_acquire(&self, route: &Route, now: Instant) -> Option<Instant> {
        let mut state = self.lock();
        if let Some(until) = state.global_until {
            if until > now {
                return Some(until);
            }
            state.global_until = None;
        }
        let id = state.bucket_id(route)?;
        let bucket = state.buckets.get_mut(&id)?;
        if bucket.reset_at <= now {
            // The window has passed; the next response tells us the new state.
            return None;
        }
        if bucket.remaining == 0 {
            return Some(bucket.reset_at);
        }
        bucket.remaining -= 1;
        None
    }

    /// Learns the bucket state from a response's headers.
    pub fn update(&self, route: &Route, headers: &HeaderMap) {
        let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
        let Some(hash) = header("x-ratelimit-bucket") else {
            return;
        };
        let remaining = header("x-ratelimit-remaining").and_then(|v| v.parse().ok());
        let reset_after = header("x-ratelimit-reset-after").and_then(|v| v.parse::<f64>().ok());

        let mut state = self.lock();
        state
            .route_buckets
            .insert(route.key.clone(), hash.to_owned());
        if let (Some(remaining), Some(reset_after)) = (remaining, reset_after) {
            state.buckets.insert(
                bucket_id(hash, &route.major),
                Bucket {
                    remaining,
                    reset_at: Instant::now() + seconds(reset_after),
                },
            );
        }
    }

    /// Records a 429. A global limit blocks every route.
    pub fn limited(&self, route: &Route, retry_after: Duration, global: bool) {
        let until = Instant::now() + retry_after;
        let mut state = self.lock();
        if global {
            state.global_until = Some(until);
        } else if let Some(id) = state.bucket_id(route) {
            state.buckets.insert(
                id,
                Bucket {
                    remaining: 0,
                    reset_at: until,
                },
            );
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // The state is only counters, so it's still usable after a panic.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub(crate) fn seconds(value: f64) -> Duration {
    Duration::from_secs_f64(value.clamp(0.0, 3600.0))
}

/// A request's rate limit identity: the method and path with ids replaced,
/// except the first channel, guild or webhook id (Discord's "major
/// parameter"), which gets its own limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Route {
    pub key: String,
    pub major: String,
}

impl Route {
    pub fn new(method: &Method, path: &str) -> Self {
        let path = path.split('?').next().unwrap_or(path);
        let mut key = method.as_str().to_owned();
        let mut major = String::new();
        let mut previous = "";
        for segment in path.split('/').filter(|s| !s.is_empty()) {
            key.push('/');
            let is_id = segment.bytes().all(|b| b.is_ascii_digit());
            if is_id && major.is_empty() && matches!(previous, "channels" | "guilds" | "webhooks") {
                key.push_str(segment);
                major = segment.to_owned();
            } else if is_id {
                key.push_str(":id");
            } else if previous == "reactions" {
                key.push_str(":emoji");
            } else {
                key.push_str(segment);
            }
            previous = segment;
        }
        Self { key, major }
    }
}

#[cfg(test)]
mod tests {
    use reqwest::header::HeaderValue;

    use super::*;

    #[test]
    fn route_keeps_major_parameter_only() {
        let a = Route::new(&Method::GET, "/channels/111/messages/222?limit=50");
        assert_eq!(a.key, "GET/channels/111/messages/:id");
        assert_eq!(a.major, "111");
        let b = Route::new(&Method::GET, "/channels/333/messages/444");
        assert_ne!(a.key, b.key);
        let reaction = Route::new(
            &Method::PUT,
            "/channels/1/messages/2/reactions/%F0%9F%91%8D/@me",
        );
        assert_eq!(
            reaction.key,
            "PUT/channels/1/messages/:id/reactions/:emoji/@me"
        );
    }

    fn headers(bucket: &str, remaining: u32, reset_after: f64) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-bucket", HeaderValue::from_str(bucket).unwrap());
        headers.insert("x-ratelimit-remaining", HeaderValue::from(remaining));
        headers.insert(
            "x-ratelimit-reset-after",
            HeaderValue::from_str(&reset_after.to_string()).unwrap(),
        );
        headers
    }

    #[test]
    fn waits_when_bucket_is_empty() {
        let limiter = RateLimiter::default();
        let route = Route::new(&Method::POST, "/channels/1/messages");
        let now = Instant::now();
        assert!(
            limiter.try_acquire(&route, now).is_none(),
            "unknown routes go straight away"
        );

        limiter.update(&route, &headers("abc", 1, 10.0));
        assert!(limiter.try_acquire(&route, now).is_none());
        assert!(
            limiter.try_acquire(&route, now).is_some(),
            "second request has to wait"
        );

        let other_channel = Route::new(&Method::POST, "/channels/2/messages");
        limiter.update(&other_channel, &headers("abc", 5, 10.0));
        assert!(
            limiter.try_acquire(&other_channel, now).is_none(),
            "same bucket hash, different channel"
        );
    }

    #[test]
    fn global_limit_blocks_everything() {
        let limiter = RateLimiter::default();
        let route = Route::new(&Method::GET, "/users/@me");
        limiter.limited(&route, Duration::from_secs(5), true);
        let other = Route::new(&Method::GET, "/channels/1/messages");
        assert!(limiter.try_acquire(&other, Instant::now()).is_some());
    }
}
