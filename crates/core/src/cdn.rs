//! Images from Discord's CDN: avatars, server icons, emoji and attachments.
//!
//! Only Discord's own media hosts are fetched. Images from other sites (link
//! previews, bot embeds) reach us through Discord's media proxy
//! (`media.discordapp.net` and `images-ext-N.discordapp.net`), so no
//! third-party server learns the user's IP address. The token is never sent with these
//! requests; the CDN doesn't need it.

use std::time::Duration;

use futures_util::StreamExt;

use crate::http::USER_AGENT;
use crate::model::{Attachment, EmbedMedia, User};
use crate::{Error, Result};

pub const CDN: &str = "https://cdn.discordapp.com";

/// Hosts images may be fetched from.
const ALLOWED_HOSTS: [&str; 2] = ["cdn.discordapp.com", "media.discordapp.net"];

/// Thumbnails and avatars are small; anything bigger than this is refused
/// rather than buffered.
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

/// Largest attachment preview, in pixels.
pub const PREVIEW_WIDTH: u32 = 400;
pub const PREVIEW_HEIGHT: u32 = 300;

/// Discord's CDN only serves power-of-two sizes from 16 to 4096.
fn cdn_size(size: u16) -> u16 {
    size.clamp(16, 4096).next_power_of_two().min(4096)
}

pub fn avatar_url(user: &User, size: u16) -> String {
    let size = cdn_size(size);
    match user.avatar.as_deref().filter(|hash| is_hash(hash)) {
        Some(hash) => format!("{CDN}/avatars/{}/{hash}.png?size={size}", user.id),
        None => format!("{CDN}/embed/avatars/{}.png", default_avatar_index(user)),
    }
}

/// Users without an avatar get one of Discord's six defaults. Accounts on the
/// new username system (discriminator "0") pick by id, older ones by
/// discriminator.
fn default_avatar_index(user: &User) -> u64 {
    match user.discriminator.as_deref() {
        Some(tag) if tag != "0" => tag.parse::<u64>().map_or(0, |n| n % 5),
        _ => user.id.parse::<u64>().map_or(0, |id| (id >> 22) % 6),
    }
}

pub fn guild_icon_url(guild_id: &str, hash: &str, size: u16) -> Option<String> {
    is_hash(hash).then(|| format!("{CDN}/icons/{guild_id}/{hash}.png?size={}", cdn_size(size)))
}

/// Custom emoji as a static PNG, also for animated ones.
pub fn emoji_url(id: &str, size: u16) -> Option<String> {
    let digits = !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| format!("{CDN}/emojis/{id}.png?size={}", cdn_size(size)))
}

/// Whether Discord can show this attachment as an image preview.
pub fn is_image(attachment: &Attachment) -> bool {
    let by_type = attachment
        .content_type
        .as_deref()
        .is_some_and(|t| t.starts_with("image/"));
    let lower = attachment.filename.to_ascii_lowercase();
    let by_name = [".png", ".jpg", ".jpeg", ".gif", ".webp"]
        .iter()
        .any(|ext| lower.ends_with(ext));
    (by_type || by_name) && attachment.width.is_some() && attachment.height.is_some()
}

/// Size to show an image attachment at, keeping its aspect ratio within
/// [`PREVIEW_WIDTH`] x [`PREVIEW_HEIGHT`].
pub fn preview_size(width: u32, height: u32) -> (u32, u32) {
    fit(width, height, PREVIEW_WIDTH, PREVIEW_HEIGHT)
}

/// Size to show an image at, keeping its aspect ratio within `max_width` x
/// `max_height`. Small images aren't enlarged.
pub fn fit(width: u32, height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (max_width.min(width.max(1)), max_height.min(height.max(1)));
    }
    let scale = (f64::from(max_width) / f64::from(width))
        .min(f64::from(max_height) / f64::from(height))
        .min(1.0);
    // Both factors are at most 1, so the results fit in u32.
    let scaled = |n: u32| ((f64::from(n) * scale).round() as u32).max(1);
    (scaled(width), scaled(height))
}

/// An embed's image or thumbnail through Discord's media proxy, resized to
/// fit `max_width` x `max_height`, with the size to show it at. `None` when
/// Discord didn't proxy it: the original URL is never fetched.
pub fn embed_media_url(
    media: &EmbedMedia,
    max_width: u32,
    max_height: u32,
) -> Option<(String, (u32, u32))> {
    let base = media.proxy_url.as_deref()?;
    if !is_allowed(base) {
        return None;
    }
    let (width, height) = fit(media.width?, media.height?, max_width, max_height);
    let separator = if base.contains('?') { '&' } else { '?' };
    Some((
        format!("{base}{separator}width={width}&height={height}"),
        (width, height),
    ))
}

/// A square icon (embed author or footer) through Discord's media proxy at
/// `size` pixels. `None` for anything Discord didn't proxy.
pub fn proxied_icon_url(proxy_url: &str, size: u32) -> Option<String> {
    if !is_allowed(proxy_url) {
        return None;
    }
    let separator = if proxy_url.contains('?') { '&' } else { '?' };
    Some(format!("{proxy_url}{separator}width={size}&height={size}"))
}

/// A resized preview of an image attachment through Discord's media proxy.
pub fn preview_url(attachment: &Attachment) -> Option<String> {
    let base = attachment.proxy_url.as_deref()?;
    if !is_allowed(base) {
        return None;
    }
    let (width, height) = preview_size(attachment.width?, attachment.height?);
    let separator = if base.contains('?') { '&' } else { '?' };
    Some(format!("{base}{separator}width={width}&height={height}"))
}

fn is_hash(hash: &str) -> bool {
    let hash = hash.strip_prefix("a_").unwrap_or(hash);
    !hash.is_empty() && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether `url` points at one of Discord's media hosts over HTTPS.
pub fn is_allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    ALLOWED_HOSTS.contains(&host) || is_external_proxy(host)
}

/// `images-ext-1.discordapp.net`, `images-ext-2.discordapp.net` and so on:
/// Discord's proxy for images from other sites.
fn is_external_proxy(host: &str) -> bool {
    host.strip_prefix("images-ext-")
        .and_then(|rest| rest.strip_suffix(".discordapp.net"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Downloads images from Discord's CDN. Cheap to clone.
#[derive(Clone)]
pub struct Cdn {
    client: reqwest::Client,
}

impl Cdn {
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(30))
            // A redirect could lead off Discord's hosts.
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self { client })
    }

    /// Fetches an image. Refuses other hosts and anything over 8 MB.
    pub async fn fetch(&self, url: &str) -> Result<Vec<u8>> {
        if !is_allowed(url) {
            return Err(Error::Media(format!("not a Discord media URL: {url}")));
        }
        let response = self.client.get(url).send().await?;
        let status = response.status();
        if !status.is_success() {
            return Err(Error::Media(format!("CDN returned {status}")));
        }
        if response
            .content_length()
            .is_some_and(|len| len > MAX_IMAGE_BYTES as u64)
        {
            return Err(Error::Media("image is too big".into()));
        }
        let mut bytes = Vec::new();
        let mut body = response.bytes_stream();
        while let Some(chunk) = body.next().await {
            bytes.extend_from_slice(&chunk?);
            if bytes.len() > MAX_IMAGE_BYTES {
                return Err(Error::Media("image is too big".into()));
            }
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: &str, avatar: Option<&str>, discriminator: Option<&str>) -> User {
        User {
            id: id.into(),
            username: "u".into(),
            global_name: None,
            discriminator: discriminator.map(Into::into),
            avatar: avatar.map(Into::into),
            premium_type: None,
        }
    }

    #[test]
    fn avatar_urls() {
        let with = user(
            "80351110224678912",
            Some("a_1269e74af4df7417b13759eae50c83dc"),
            Some("0"),
        );
        assert_eq!(
            avatar_url(&with, 40),
            "https://cdn.discordapp.com/avatars/80351110224678912/a_1269e74af4df7417b13759eae50c83dc.png?size=64"
        );
        let new_name = user("80351110224678912", None, Some("0"));
        assert_eq!(
            avatar_url(&new_name, 64),
            format!(
                "{CDN}/embed/avatars/{}.png",
                (80351110224678912u64 >> 22) % 6
            )
        );
        let legacy = user("1", None, Some("1337"));
        assert_eq!(
            avatar_url(&legacy, 64),
            format!("{CDN}/embed/avatars/2.png")
        );
        // A hash with path characters can't escape the URL.
        let evil = user("1", Some("../../x"), Some("0"));
        assert!(avatar_url(&evil, 64).contains("/embed/avatars/"));
    }

    #[test]
    fn only_discord_hosts_are_allowed() {
        assert!(is_allowed("https://cdn.discordapp.com/avatars/1/a.png"));
        assert!(is_allowed(
            "https://media.discordapp.net/attachments/1/2/x.png?ex=1"
        ));
        assert!(!is_allowed("http://cdn.discordapp.com/a.png"));
        assert!(!is_allowed("https://cdn.discordapp.com.evil.example/a.png"));
        assert!(!is_allowed("https://evil.example/cdn.discordapp.com/a.png"));
        assert!(!is_allowed("https://evil.example?cdn.discordapp.com"));
        assert!(is_allowed(
            "https://images-ext-1.discordapp.net/external/abc/https/example.com/a.png"
        ));
        assert!(is_allowed("https://images-ext-12.discordapp.net/x"));
        assert!(!is_allowed("https://images-ext-.discordapp.net/x"));
        assert!(!is_allowed("https://images-ext-1.evil.discordapp.net/x"));
        assert!(!is_allowed("https://images-ext-a.discordapp.net/x"));
        assert!(!is_allowed(
            "https://images-ext-1.discordapp.net.evil.example/x"
        ));
    }

    #[test]
    fn embed_media_only_through_the_proxy() {
        let media = EmbedMedia {
            url: Some("https://example.com/big.png".into()),
            proxy_url: Some("https://images-ext-1.discordapp.net/external/x/big.png".into()),
            width: Some(1280),
            height: Some(720),
        };
        let (url, size) = embed_media_url(&media, 400, 300).unwrap();
        assert_eq!(size, (400, 225));
        assert!(url.starts_with("https://images-ext-1.discordapp.net/"));
        assert!(url.ends_with("?width=400&height=225"));

        let unproxied = EmbedMedia {
            proxy_url: None,
            ..media.clone()
        };
        assert!(embed_media_url(&unproxied, 400, 300).is_none());
        let foreign = EmbedMedia {
            proxy_url: Some("https://example.com/big.png".into()),
            ..media
        };
        assert!(embed_media_url(&foreign, 400, 300).is_none());
    }

    #[test]
    fn previews_keep_aspect_ratio() {
        assert_eq!(preview_size(1600, 1200), (400, 300));
        assert_eq!(
            preview_size(100, 50),
            (100, 50),
            "small images aren't enlarged"
        );
        assert_eq!(preview_size(4000, 100), (400, 10));
        assert_eq!(preview_size(10, 3000), (1, 300));
        assert_eq!(preview_size(0, 0), (1, 1));
    }

    #[test]
    fn preview_url_uses_the_proxy() {
        let attachment = Attachment {
            filename: "cat.png".into(),
            url: "https://cdn.discordapp.com/attachments/1/2/cat.png".into(),
            proxy_url: Some(
                "https://media.discordapp.net/attachments/1/2/cat.png?ex=a&is=b".into(),
            ),
            width: Some(800),
            height: Some(600),
            content_type: Some("image/png".into()),
            size: 1000,
        };
        assert!(is_image(&attachment));
        assert_eq!(
            preview_url(&attachment).unwrap(),
            "https://media.discordapp.net/attachments/1/2/cat.png?ex=a&is=b&width=400&height=300"
        );
        let foreign = Attachment {
            proxy_url: Some("https://evil.example/cat.png".into()),
            ..attachment
        };
        assert!(preview_url(&foreign).is_none());
    }

    #[test]
    fn sizes_are_powers_of_two() {
        assert_eq!(cdn_size(40), 64);
        assert_eq!(cdn_size(1), 16);
        assert_eq!(cdn_size(5000), 4096);
    }

    #[test]
    fn emoji_ids_must_be_numeric() {
        assert_eq!(
            emoji_url("123", 48).unwrap(),
            format!("{CDN}/emojis/123.png?size=64")
        );
        assert!(emoji_url("../x", 48).is_none());
    }
}
