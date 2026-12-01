//! Discord data types.
//!
//! Only the fields Wisp uses are modelled, and almost everything has a
//! default, because user-account payloads vary a lot between client
//! capabilities and API changes. Unknown fields are ignored.

use serde::Deserialize;

use crate::permissions::Permissions;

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
    /// Nitro tier: 0 or missing is none, 1 Classic, 2 Nitro, 3 Basic. Only sent
    /// for the current user.
    #[serde(default)]
    pub premium_type: Option<u8>,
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
    #[serde(default)]
    pub permission_overwrites: Vec<PermissionOverwrite>,
    #[serde(default)]
    pub last_message_id: Option<Id>,
    #[serde(default)]
    pub topic: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverwriteKind {
    Role,
    Member,
}

impl<'de> Deserialize<'de> for OverwriteKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match u8::deserialize(deserializer)? {
            0 => Ok(Self::Role),
            1 => Ok(Self::Member),
            other => Err(serde::de::Error::custom(format!(
                "unknown overwrite type {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct PermissionOverwrite {
    /// A role id (the guild id for `@everyone`) or a user id.
    pub id: Id,
    #[serde(rename = "type")]
    pub kind: OverwriteKind,
    #[serde(default)]
    pub allow: Permissions,
    #[serde(default)]
    pub deny: Permissions,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Role {
    pub id: Id,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub position: i32,
    #[serde(default)]
    pub color: u32,
    /// Whether anyone may @mention it. Members with Mention Everyone can
    /// mention any role.
    #[serde(default)]
    pub mentionable: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Member {
    #[serde(default)]
    pub user: Option<User>,
    /// Some payloads (e.g. `merged_members`) give the user id directly.
    #[serde(default)]
    pub user_id: Option<Id>,
    #[serde(default)]
    pub roles: Vec<Id>,
    #[serde(default)]
    pub nick: Option<String>,
}

impl Member {
    pub fn user_id(&self) -> Option<&str> {
        self.user
            .as_ref()
            .map(|u| u.id.as_str())
            .or(self.user_id.as_deref())
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct VoiceState {
    #[serde(default)]
    pub guild_id: Option<Id>,
    /// `None` means the user left voice.
    #[serde(default)]
    pub channel_id: Option<Id>,
    pub user_id: Id,
    #[serde(default)]
    pub member: Option<Member>,
    #[serde(default)]
    pub self_mute: bool,
    #[serde(default)]
    pub self_deaf: bool,
    #[serde(default)]
    pub mute: bool,
    #[serde(default)]
    pub deaf: bool,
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
    owner_id: Option<Id>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    pub channels: Vec<Channel>,
    #[serde(default)]
    pub roles: Vec<Role>,
    #[serde(default)]
    pub members: Vec<Member>,
    #[serde(default)]
    pub voice_states: Vec<VoiceState>,
    #[serde(default)]
    pub emojis: Vec<GuildEmoji>,
    #[serde(default)]
    pub unavailable: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct GuildProperties {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    owner_id: Option<Id>,
    #[serde(default)]
    icon: Option<String>,
}

impl Guild {
    pub fn name(&self) -> &str {
        self.name
            .as_deref()
            .or_else(|| self.properties.as_ref()?.name.as_deref())
            .unwrap_or("(unavailable server)")
    }

    pub fn owner_id(&self) -> Option<&str> {
        self.owner_id
            .as_deref()
            .or_else(|| self.properties.as_ref()?.owner_id.as_deref())
    }

    /// The icon hash, if the server has an icon.
    pub fn icon(&self) -> Option<&str> {
        self.icon
            .as_deref()
            .or_else(|| self.properties.as_ref()?.icon.as_deref())
    }

    /// Channels and voice states inside guild payloads don't carry their
    /// `guild_id`; fill it in.
    pub(crate) fn fill_guild_ids(&mut self) {
        for channel in &mut self.channels {
            channel.guild_id.get_or_insert_with(|| self.id.clone());
        }
        for state in &mut self.voice_states {
            state.guild_id.get_or_insert_with(|| self.id.clone());
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Emoji {
    /// Set for custom emoji, `None` for unicode ones.
    #[serde(default)]
    pub id: Option<Id>,
    /// The unicode emoji itself, or the custom emoji's name.
    #[serde(default)]
    pub name: Option<String>,
}

impl Emoji {
    pub fn same_as(&self, other: &Emoji) -> bool {
        match (&self.id, &other.id) {
            (Some(a), Some(b)) => a == b,
            (None, None) => self.name == other.name,
            _ => false,
        }
    }

    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or("?")
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Reaction {
    pub emoji: Emoji,
    #[serde(default)]
    pub count: u32,
    /// Whether the current user reacted with this emoji.
    #[serde(default)]
    pub me: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Attachment {
    pub filename: String,
    pub url: String,
    /// The same file through Discord's media proxy, which can resize images.
    #[serde(default)]
    pub proxy_url: Option<String>,
    /// Set for images and videos.
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub content_type: Option<String>,
    /// In bytes.
    #[serde(default)]
    pub size: u64,
}

/// A link preview or a bot's rich embed. Every field is optional; Discord
/// leaves out whatever an embed doesn't have.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Embed {
    /// `rich`, `image`, `gifv`, `video`, `link`, `article`, and newer ones.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub url: Option<String>,
    /// `0xRRGGBB`.
    pub color: Option<u32>,
    pub author: Option<EmbedAuthor>,
    pub provider: Option<EmbedProvider>,
    pub footer: Option<EmbedFooter>,
    pub fields: Vec<EmbedField>,
    pub image: Option<EmbedMedia>,
    pub thumbnail: Option<EmbedMedia>,
    pub video: Option<EmbedMedia>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EmbedAuthor {
    pub name: String,
    pub url: Option<String>,
    pub proxy_icon_url: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EmbedProvider {
    pub name: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EmbedFooter {
    pub text: String,
    pub proxy_icon_url: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EmbedField {
    pub name: String,
    pub value: String,
    pub inline: bool,
}

/// An embed's image, thumbnail or video. `url` is the original location;
/// only `proxy_url` (Discord's media proxy) is ever downloaded.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EmbedMedia {
    pub url: Option<String>,
    pub proxy_url: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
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
    pub edited_timestamp: Option<String>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub embeds: Vec<Embed>,
    #[serde(default)]
    pub reactions: Vec<Reaction>,
}

/// `MESSAGE_UPDATE` only carries the fields that changed.
#[derive(Debug, Clone, Deserialize)]
pub struct MessageUpdate {
    pub id: Id,
    pub channel_id: Id,
    #[serde(default)]
    pub guild_id: Option<Id>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub edited_timestamp: Option<String>,
    #[serde(default)]
    pub attachments: Option<Vec<Attachment>>,
    /// Sent on its own when Discord finishes unfurling a link.
    #[serde(default, deserialize_with = "lenient_option_vec")]
    pub embeds: Option<Vec<Embed>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MessageDelete {
    pub id: Id,
    pub channel_id: Id,
    #[serde(default)]
    pub guild_id: Option<Id>,
}

/// `MESSAGE_REACTION_ADD` and `MESSAGE_REACTION_REMOVE`.
#[derive(Debug, Clone, Deserialize)]
pub struct ReactionChange {
    pub user_id: Id,
    pub channel_id: Id,
    pub message_id: Id,
    #[serde(default)]
    pub guild_id: Option<Id>,
    pub emoji: Emoji,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TypingStart {
    pub channel_id: Id,
    pub user_id: Id,
    #[serde(default)]
    pub guild_id: Option<Id>,
    /// Set in guilds, so the name can be shown without a lookup.
    #[serde(default)]
    pub member: Option<Member>,
}

/// `GUILD_ROLE_CREATE` and `GUILD_ROLE_UPDATE`.
#[derive(Debug, Clone, Deserialize)]
pub struct RoleChange {
    pub guild_id: Id,
    pub role: Role,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RoleDelete {
    pub guild_id: Id,
    pub role_id: Id,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MemberUpdate {
    pub guild_id: Id,
    pub user: User,
    #[serde(default)]
    pub roles: Vec<Id>,
    #[serde(default)]
    pub nick: Option<String>,
}

/// A server's custom emoji.
#[derive(Debug, Clone, Deserialize)]
pub struct GuildEmoji {
    pub id: Id,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub animated: bool,
    /// `false` when the server lost the boost level the emoji needs.
    #[serde(default = "yes")]
    pub available: bool,
    /// If set, only members with one of these roles may use it.
    #[serde(default)]
    pub roles: Vec<Id>,
}

fn yes() -> bool {
    true
}

impl GuildEmoji {
    /// How the emoji is written in a message.
    pub fn markup(&self) -> String {
        let prefix = if self.animated { "a" } else { "" };
        format!("<{prefix}:{}:{}>", self.name, self.id)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct GuildEmojisUpdate {
    pub guild_id: Id,
    pub emojis: Vec<GuildEmoji>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GuildDelete {
    pub id: Id,
    /// `true` means an outage, not that we left the guild.
    #[serde(default)]
    pub unavailable: bool,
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
    /// Sent instead of per-guild `members` with some capability flags; one
    /// list per entry in `guilds`, in the same order.
    #[serde(default)]
    pub merged_members: Vec<Vec<Member>>,
}

impl Ready {
    pub(crate) fn fill_guild_ids(&mut self) {
        for guild in &mut self.guilds {
            guild.fill_guild_ids();
        }
    }
}

/// A list where entries that don't parse are dropped instead of failing the
/// whole object. Embeds come from bots and link previews, so their shape
/// varies more than anything else Discord sends.
fn lenient_vec<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    Ok(lenient_option_vec(deserializer)?.unwrap_or_default())
}

fn lenient_option_vec<'de, D, T>(deserializer: D) -> Result<Option<Vec<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let values: Option<Vec<serde_json::Value>> = Option::deserialize(deserializer)?;
    Ok(values.map(|values| {
        values
            .into_iter()
            .filter_map(|value| serde_json::from_value(value).ok())
            .collect()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embeds_parse_leniently() {
        let message: Message = serde_json::from_str(
            r#"{"id":"1","channel_id":"2","timestamp":"2025-01-01T00:00:00+00:00",
                "author":{"id":"3","username":"bot"},
                "embeds":[
                    {"type":"rich","title":"Hi","color":16711680,
                     "fields":[{"name":"a","value":"b","inline":true}],
                     "thumbnail":{"url":"https://example.com/a.png",
                                  "proxy_url":"https://images-ext-1.discordapp.net/x","width":80,"height":80}},
                    {"title":["not","a","string"]},
                    {"type":"image","url":null,"description":null}
                ]}"#,
        )
        .unwrap();
        assert_eq!(message.embeds.len(), 2);
        let rich = &message.embeds[0];
        assert_eq!(rich.color, Some(0xff0000));
        assert!(rich.fields[0].inline);
        assert_eq!(rich.thumbnail.as_ref().and_then(|t| t.width), Some(80));
        assert_eq!(message.embeds[1].kind.as_deref(), Some("image"));

        let update: MessageUpdate =
            serde_json::from_str(r#"{"id":"1","channel_id":"2","embeds":[]}"#).unwrap();
        assert_eq!(update.embeds.map(|e| e.len()), Some(0));
        let update: MessageUpdate = serde_json::from_str(r#"{"id":"1","channel_id":"2"}"#).unwrap();
        assert!(update.embeds.is_none());
    }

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

    #[test]
    fn parses_overwrites_and_roles() {
        let ch: Channel = serde_json::from_str(
            r#"{"id":"1","type":0,"permission_overwrites":[
                {"id":"10","type":0,"allow":"0","deny":"2048"},
                {"id":"7","type":1,"allow":"1024","deny":"0"}]}"#,
        )
        .unwrap();
        assert_eq!(ch.permission_overwrites[0].kind, OverwriteKind::Role);
        assert_eq!(ch.permission_overwrites[1].kind, OverwriteKind::Member);
        assert!(ch.permission_overwrites[0]
            .deny
            .contains(Permissions::SEND_MESSAGES));

        let role: Role =
            serde_json::from_str(r#"{"id":"3","name":"mod","permissions":"8"}"#).unwrap();
        assert!(role.permissions.contains(Permissions::ADMINISTRATOR));
    }

    #[test]
    fn emoji_identity() {
        let thumbs = Emoji {
            id: None,
            name: Some("thumbsup".into()),
        };
        let custom_a = Emoji {
            id: Some("5".into()),
            name: Some("blob".into()),
        };
        let custom_b = Emoji {
            id: Some("5".into()),
            name: None,
        };
        assert!(thumbs.same_as(&thumbs.clone()));
        assert!(custom_a.same_as(&custom_b));
        assert!(!thumbs.same_as(&custom_a));
    }
}
