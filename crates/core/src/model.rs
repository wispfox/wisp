//! Discord data types.
//!
//! Only the fields Wispcord uses are modelled, and almost everything has a
//! default, because user-account payloads vary a lot between client
//! capabilities and API changes. Unknown fields are ignored.

use serde::Deserialize;

/// Discord IDs are 64-bit snowflakes sent as strings.
pub type Id = String;

#[derive(Debug, Clone, Deserialize)]
pub struct User {
    pub id: Id,
    pub username: String,
    #[serde(default)]
    pub global_name: Option<String>,
    #[serde(default)]
    pub discriminator: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
}

impl User {
    pub fn display_name(&self) -> &str {
        self.global_name.as_deref().unwrap_or(&self.username)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelKind {
    GuildText,
    Dm,
    GuildVoice,
    GroupDm,
    Category,
    Announcement,
    Thread,
    Stage,
    Forum,
    Other(u8),
}

impl From<u8> for ChannelKind {
    fn from(value: u8) -> Self {
        match value {
            0 => Self::GuildText,
            1 => Self::Dm,
            2 => Self::GuildVoice,
            3 => Self::GroupDm,
            4 => Self::Category,
            5 => Self::Announcement,
            10..=12 => Self::Thread,
            13 => Self::Stage,
            15 => Self::Forum,
            other => Self::Other(other),
        }
    }
}

impl<'de> Deserialize<'de> for ChannelKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        u8::deserialize(deserializer).map(Self::from)
    }
}

impl ChannelKind {
    /// Whether messages can be read and sent in this kind of channel.
    pub fn is_text(self) -> bool {
        matches!(
            self,
            Self::GuildText | Self::Dm | Self::GroupDm | Self::Announcement | Self::Thread
        )
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Channel {
    pub id: Id,
    #[serde(rename = "type")]
    pub kind: ChannelKind,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub guild_id: Option<Id>,
    #[serde(default)]
    pub parent_id: Option<Id>,
    #[serde(default)]
    pub position: i32,
    #[serde(default)]
    pub recipients: Vec<User>,
    #[serde(default)]
    pub recipient_ids: Vec<Id>,
}

impl Channel {
    /// A human-readable name, falling back to the recipients for DMs.
    pub fn label(&self) -> String {
        if let Some(name) = self.name.as_deref().filter(|n| !n.is_empty()) {
            return name.to_owned();
        }
        if !self.recipients.is_empty() {
            return self
                .recipients
                .iter()
                .map(User::display_name)
                .collect::<Vec<_>>()
                .join(", ");
        }
        format!("channel {}", self.id)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Guild {
    pub id: Id,
    #[serde(default)]
    name: Option<String>,
    /// Newer READY payloads nest guild metadata here instead of at the top level.
    #[serde(default)]
    properties: Option<GuildProperties>,
    #[serde(default)]
    pub channels: Vec<Channel>,
    #[serde(default)]
    pub unavailable: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct GuildProperties {
    #[serde(default)]
    name: Option<String>,
}

impl Guild {
    pub fn name(&self) -> &str {
        self.name
            .as_deref()
            .or_else(|| self.properties.as_ref()?.name.as_deref())
            .unwrap_or("(unavailable server)")
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Attachment {
    pub filename: String,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Message {
    pub id: Id,
    pub channel_id: Id,
    #[serde(default)]
    pub guild_id: Option<Id>,
    pub author: User,
    #[serde(default)]
    pub content: String,
    /// ISO 8601, e.g. `2025-01-31T18:04:12.345000+00:00`.
    pub timestamp: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Ready {
    pub user: User,
    pub session_id: String,
    #[serde(default)]
    pub resume_gateway_url: Option<String>,
    #[serde(default)]
    pub guilds: Vec<Guild>,
    #[serde(default)]
    pub private_channels: Vec<Channel>,
}

impl Ready {
    /// Channels inside READY guilds don't carry their `guild_id`; fill it in.
    pub(crate) fn fill_guild_ids(&mut self) {
        for guild in &mut self.guilds {
            for channel in &mut guild.channels {
                channel.guild_id.get_or_insert_with(|| guild.id.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guild_name_from_either_shape() {
        let legacy: Guild = serde_json::from_str(r#"{"id":"1","name":"Old"}"#).unwrap();
        let nested: Guild =
            serde_json::from_str(r#"{"id":"2","properties":{"name":"New"}}"#).unwrap();
        assert_eq!(legacy.name(), "Old");
        assert_eq!(nested.name(), "New");
    }

    #[test]
    fn dm_label_uses_recipients() {
        let dm: Channel = serde_json::from_str(
            r#"{"id":"5","type":1,"recipients":[{"id":"9","username":"ferris","global_name":"Ferris"}]}"#,
        )
        .unwrap();
        assert_eq!(dm.kind, ChannelKind::Dm);
        assert_eq!(dm.label(), "Ferris");
    }

    #[test]
    fn unknown_channel_type_is_kept() {
        let ch: Channel = serde_json::from_str(r#"{"id":"1","type":99}"#).unwrap();
        assert_eq!(ch.kind, ChannelKind::Other(99));
        assert!(!ch.kind.is_text());
    }

    #[test]
    fn ready_fills_guild_ids() {
        let mut ready: Ready = serde_json::from_str(
            r#"{"user":{"id":"1","username":"me"},"session_id":"s",
                "guilds":[{"id":"10","name":"G","channels":[{"id":"11","type":0,"name":"general"}]}]}"#,
        )
        .unwrap();
        ready.fill_guild_ids();
        assert_eq!(ready.guilds[0].channels[0].guild_id.as_deref(), Some("10"));
    }
}
