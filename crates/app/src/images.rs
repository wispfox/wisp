//! Downloaded images, and a small queue so a busy channel doesn't fire off
//! dozens of CDN requests at once.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use iced::widget::image::Handle;
use iced::Task;
use wisp_core::cdn::Cdn;

use crate::app::Message;
use crate::chat::Msg;

/// Downloads running at the same time.
const MAX_IN_FLIGHT: usize = 6;
/// Encoded image bytes kept in memory before the oldest are dropped. Dropped
/// images are fetched again if they're needed later.
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
/// Queued URLs beyond this are dropped; whatever is still on screen gets
/// queued again on the next update.
const MAX_QUEUED: usize = 500;
/// How long a failed download waits before it may be tried again. Long enough
/// not to hammer the CDN with broken URLs, short enough that a network blip
/// doesn't leave avatars blank until restart (#7).
const RETRY_AFTER: Duration = Duration::from_secs(60);

pub struct Images {
    cdn: Cdn,
    cache: HashMap<String, (Handle, usize)>,
    /// Oldest first, for evicting.
    order: VecDeque<String>,
    bytes: usize,
    queue: VecDeque<String>,
    /// What's in `queue`, so checking for a URL doesn't scan it.
    queued: HashSet<String>,
    in_flight: HashSet<String>,
    /// URLs that failed, and when, so they aren't retried in a loop.
    failed: HashMap<String, Instant>,
}

impl Images {
    pub fn new(cdn: Cdn) -> Self {
        Self {
            cdn,
            cache: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            queue: VecDeque::new(),
            queued: HashSet::new(),
            in_flight: HashSet::new(),
            failed: HashMap::new(),
        }
    }

    pub fn get(&self, url: &str) -> Option<&Handle> {
        self.cache.get(url).map(|(handle, _)| handle)
    }

    /// Asks for an image to be loaded, if it isn't already.
    pub fn want(&mut self, url: String) {
        if self.cache.contains_key(&url)
            || self.in_flight.contains(&url)
            || self
                .failed
                .get(&url)
                .is_some_and(|at| at.elapsed() < RETRY_AFTER)
            || self.queue.len() >= MAX_QUEUED
            || self.queued.contains(&url)
        {
            return;
        }
        self.queued.insert(url.clone());
        self.queue.push_back(url);
    }

    /// Starts downloads until the in-flight limit is reached.
    pub fn pump(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();
        while self.in_flight.len() < MAX_IN_FLIGHT {
            let Some(url) = self.queue.pop_front() else {
                break;
            };
            self.queued.remove(&url);
            self.in_flight.insert(url.clone());
            let cdn = self.cdn.clone();
            tasks.push(Task::perform(
                async move {
                    let result = cdn.fetch(&url).await.map_err(|e| e.to_string());
                    (url, result)
                },
                |(url, result)| Message::Chat(Msg::ImageLoaded { url, result }),
            ));
        }
        Task::batch(tasks)
    }

    pub fn loaded(&mut self, url: String, result: Result<Vec<u8>, String>) {
        self.in_flight.remove(&url);
        match result {
            Ok(bytes) => {
                self.failed.remove(&url);
                let size = bytes.len();
                self.bytes += size;
                self.cache
                    .insert(url.clone(), (Handle::from_bytes(bytes), size));
                self.order.push_back(url);
                self.evict();
            }
            Err(err) => {
                tracing::debug!(%url, %err, "image failed to load");
                self.failed.insert(url, Instant::now());
            }
        }
    }

    fn evict(&mut self) {
        while self.bytes > MAX_CACHE_BYTES {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some((_, size)) = self.cache.remove(&oldest) {
                self.bytes -= size;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn images() -> Images {
        Images::new(Cdn::new().unwrap())
    }

    #[test]
    fn queues_each_url_once() {
        let mut images = images();
        images.want("https://cdn.discordapp.com/a.png".into());
        images.want("https://cdn.discordapp.com/a.png".into());
        assert_eq!(images.queue.len(), 1);
    }

    #[test]
    fn failed_urls_wait_before_a_retry() {
        let mut images = images();
        let url = "https://cdn.discordapp.com/a.png".to_owned();
        images.in_flight.insert(url.clone());
        images.loaded(url.clone(), Err("timed out".into()));
        images.want(url.clone());
        assert!(images.queue.is_empty(), "not straight away");

        let long_ago = Instant::now().checked_sub(RETRY_AFTER + Duration::from_secs(1));
        if let Some(long_ago) = long_ago {
            images.failed.insert(url.clone(), long_ago);
            images.want(url);
            assert_eq!(images.queue.len(), 1, "but later");
        }
    }

    #[test]
    fn evicts_oldest_over_the_limit() {
        let mut images = images();
        let big = MAX_CACHE_BYTES / 2 + 1;
        images.loaded("first".into(), Ok(vec![0; big]));
        images.loaded("second".into(), Ok(vec![0; big]));
        assert!(images.get("first").is_none());
        assert!(images.get("second").is_some());
        assert!(images.bytes <= MAX_CACHE_BYTES);
    }
}
