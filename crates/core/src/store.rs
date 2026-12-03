//! In-memory state built from gateway events.
//!
//! Feed every [`Event`] to [`Store::apply`] and read the current state back
//! through the query methods. The store doesn't do any I/O; loading older
//! messages over REST goes through [`Store::insert_history`].

use std::collections::{HashMap, HashSet, VecDeque};

use crate::gateway::Event;
use crate::model::{
    Channel, ChannelKind, Emoji, Guild, GuildEmoji, Id, Member, Message, Reaction, Ready, Role,
    User, VoiceState,
};
use crate::permissions::{self, Permissions};

/// Live messages kept per channel. Older ones are dropped as new ones arrive.
pub const LIVE_MESSAGE_LIMIT: usize = 500;
/// Hard limit per channel, including history loaded by scrolling back.
pub const MESSAGE_LIMIT: usize = 5000;

/// Voice states in DM and group calls have no guild.
const NO_GUILD: &str = "";
/// Most messages [`Store::known_people`] looks at per call.
const PEOPLE_SCAN: usize = 2000;

#[derive(Debug, Clone)]
pub struct GuildEntry {
    pub id: Id,
    pub name: String,
    /// Icon hash, for `cdn::guild_icon_url`.
    pub icon: Option<String>,
    pub owner_id: Option<Id>,
    pub roles: HashMap<Id, Role>,
    /// The current user's roles in this guild.
    pub my_roles: Vec<Id>,
    pub emojis: Vec<GuildEmoji>,
    pub unavailable: bool,
}

#[derive(Default)]
pub struct Store {
    me: Option<User>,
    guild_order: Vec<Id>,
    guilds: HashMap<Id, GuildEntry>,
    channels: HashMap<Id, Channel>,
    /// Channel ids per guild, so a guild's channel list doesn't scan every
    /// channel of every guild.
    by_guild: HashMap<Id, HashSet<Id>>,
    dms: Vec<Id>,
    users: HashMap<Id, User>,
    /// Oldest first.
    messages: HashMap<Id, VecDeque<Message>>,
    /// Guild id (or [`NO_GUILD`]) to user id to voice state.
    voice: HashMap<Id, HashMap<Id, VoiceState>>,
}

/// Snowflakes sort by creation time when compared as numbers.
fn snowflake(id: &str) -> u64 {
    id.parse().unwrap_or(0)
}

impl Store {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn apply(&mut self, event: &Event) {
        match event {
            Event::Ready(ready) => self.load_ready(ready),
            Event::GuildCreate(guild) => self.insert_guild(guild, None),
            Event::GuildDelete(delete) => {
                if delete.unavailable {
                    if let Some(guild) = self.guilds.get_mut(&delete.id) {
                        guild.unavailable = true;
                    }
                } else {
                    self.remove_guild(&delete.id);
                }
            }
            Event::ChannelCreate(channel) | Event::ChannelUpdate(channel) => {
                self.insert_channel(channel.as_ref().clone());
            }
            Event::ChannelDelete(channel) => {
                self.remove_channel(&channel.id);
                self.dms.retain(|id| *id != channel.id);
                self.messages.remove(&channel.id);
            }
            Event::RoleCreate(change) | Event::RoleUpdate(change) => {
                if let Some(guild) = self.guilds.get_mut(&change.guild_id) {
                    guild
                        .roles
                        .insert(change.role.id.clone(), change.role.clone());
                }
            }
            Event::GuildEmojisUpdate(update) => {
                if let Some(guild) = self.guilds.get_mut(&update.guild_id) {
                    guild.emojis = update.emojis.clone();
                }
            }
            Event::RoleDelete(delete) => {
                if let Some(guild) = self.guilds.get_mut(&delete.guild_id) {
                    guild.roles.remove(&delete.role_id);
                    guild.my_roles.retain(|id| *id != delete.role_id);
                }
            }
            Event::MemberUpdate(update) => {
                self.remember_user(&update.user);
                if self.is_me(&update.user.id) {
                    if let Some(guild) = self.guilds.get_mut(&update.guild_id) {
                        guild.my_roles = update.roles.clone();
                    }
                }
            }
            Event::MessageCreate(message) => self.insert_live_message(message.as_ref().clone()),
            Event::MessageUpdate(update) => {
                if let Some(message) = self.message_mut(&update.channel_id, &update.id) {
                    if let Some(content) = &update.content {
                        message.content = content.clone();
                    }
                    if update.edited_timestamp.is_some() {
                        message.edited_timestamp = update.edited_timestamp.clone();
                    }
                    if let Some(attachments) = &update.attachments {
                        message.attachments = attachments.clone();
                    }
                    if let Some(embeds) = &update.embeds {
                        message.embeds = embeds.clone();
                    }
                }
            }
            Event::MessageDelete(delete) => {
                if let Some(messages) = self.messages.get_mut(&delete.channel_id) {
                    messages.retain(|m| m.id != delete.id);
                }
            }
            Event::ReactionAdd(change) => {
                let mine = self.is_me(&change.user_id);
                if let Some(message) = self.message_mut(&change.channel_id, &change.message_id) {
                    add_reaction(&mut message.reactions, &change.emoji, mine);
                }
            }
            Event::ReactionRemove(change) => {
                let mine = self.is_me(&change.user_id);
                if let Some(message) = self.message_mut(&change.channel_id, &change.message_id) {
                    remove_reaction(&mut message.reactions, &change.emoji, mine);
                }
            }
            Event::VoiceStateUpdate(state) => self.insert_voice_state(state.as_ref().clone()),
            Event::TypingStart(_)
            | Event::Resumed
            | Event::Reconnecting { .. }
            | Event::Closed(_) => {}
        }
    }

    fn load_ready(&mut self, ready: &Ready) {
        *self = Self::default();
        self.remember_user(&ready.user);
        self.me = Some(ready.user.clone());
        for (i, guild) in ready.guilds.iter().enumerate() {
            self.insert_guild(guild, ready.merged_members.get(i).map(Vec::as_slice));
        }
        for channel in &ready.private_channels {
            self.insert_channel(channel.clone());
        }
    }

    fn insert_guild(&mut self, guild: &Guild, merged_members: Option<&[Member]>) {
        let me = self.me.as_ref().map(|u| u.id.clone());
        let members = if guild.members.is_empty() {
            merged_members.unwrap_or_default()
        } else {
            &guild.members
        };
        let my_roles = me
            .as_deref()
            .and_then(|me| members.iter().find(|m| m.user_id() == Some(me)))
            .map(|m| m.roles.clone())
            .unwrap_or_default();

        let entry = GuildEntry {
            id: guild.id.clone(),
            name: guild.name().to_owned(),
            icon: guild.icon().map(str::to_owned),
            owner_id: guild.owner_id().map(str::to_owned),
            roles: guild
                .roles
                .iter()
                .map(|r| (r.id.clone(), r.clone()))
                .collect(),
            my_roles,
            emojis: guild.emojis.clone(),
            unavailable: guild.unavailable,
        };
        if !self.guilds.contains_key(&guild.id) {
            self.guild_order.push(guild.id.clone());
        }
        self.guilds.insert(guild.id.clone(), entry);

        for channel in &guild.channels {
            self.insert_channel(channel.clone());
        }
        for member in members {
            if let Some(user) = &member.user {
                self.remember_user(user);
            }
        }
        for state in &guild.voice_states {
            self.insert_voice_state(state.clone());
        }
    }

    fn remove_guild(&mut self, guild_id: &str) {
        self.guilds.remove(guild_id);
        self.guild_order.retain(|id| id != guild_id);
        let removed = self.by_guild.remove(guild_id).unwrap_or_default();
        for id in removed {
            self.channels.remove(&id);
            self.messages.remove(&id);
        }
        self.voice.remove(guild_id);
    }

    fn insert_channel(&mut self, channel: Channel) {
        for user in &channel.recipients {
            self.remember_user(user);
        }
        if channel.guild_id.is_none() && !self.dms.contains(&channel.id) {
            self.dms.push(channel.id.clone());
        }
        // An update can move nothing between guilds, but drop any stale entry
        // anyway so the index always matches `channels`.
        self.unindex(&channel.id);
        if let Some(guild) = &channel.guild_id {
            self.by_guild
                .entry(guild.clone())
                .or_default()
                .insert(channel.id.clone());
        }
        self.channels.insert(channel.id.clone(), channel);
    }

    fn remove_channel(&mut self, id: &str) {
        self.unindex(id);
        self.channels.remove(id);
    }

    fn unindex(&mut self, id: &str) {
        if let Some(guild) = self.channels.get(id).and_then(|c| c.guild_id.as_deref()) {
            if let Some(ids) = self.by_guild.get_mut(guild) {
                ids.remove(id);
            }
        }
    }

    fn insert_live_message(&mut self, message: Message) {
        self.remember_user(&message.author);
        if let Some(channel) = self.channels.get_mut(&message.channel_id) {
            channel.last_message_id = Some(message.id.clone());
        }
        let messages = self.messages.entry(message.channel_id.clone()).or_default();
        if messages.iter().any(|m| m.id == message.id) {
            // Resumed sessions can replay events we already have.
            return;
        }
        messages.push_back(message);
        while messages.len() > LIVE_MESSAGE_LIMIT {
            messages.pop_front();
        }
    }

    /// Merges messages fetched over REST (in any order) into the cache.
    pub fn insert_history(&mut self, channel_id: &str, history: Vec<Message>) {
        for message in &history {
            self.remember_user(&message.author);
        }
        let messages = self.messages.entry(channel_id.to_owned()).or_default();
        let mut merged: Vec<Message> = messages.drain(..).chain(history).collect();
        merged.sort_by_key(|m| snowflake(&m.id));
        merged.dedup_by(|a, b| a.id == b.id);
        let excess = merged.len().saturating_sub(MESSAGE_LIMIT);
        messages.extend(merged.into_iter().skip(excess));
    }

    fn insert_voice_state(&mut self, state: VoiceState) {
        if let Some(user) = state.member.as_ref().and_then(|m| m.user.as_ref()) {
            self.remember_user(user);
        }
        let guild = state
            .guild_id
            .clone()
            .unwrap_or_else(|| NO_GUILD.to_owned());
        let states = self.voice.entry(guild).or_default();
        if state.channel_id.is_some() {
            states.insert(state.user_id.clone(), state);
        } else {
            states.remove(&state.user_id);
        }
    }

    fn remember_user(&mut self, user: &User) {
        self.users.insert(user.id.clone(), user.clone());
    }

    fn message_mut(&mut self, channel_id: &str, message_id: &str) -> Option<&mut Message> {
        self.messages
            .get_mut(channel_id)?
            .iter_mut()
            .find(|m| m.id == message_id)
    }

    fn is_me(&self, user_id: &str) -> bool {
        self.me.as_ref().is_some_and(|me| me.id == user_id)
    }

    pub fn current_user(&self) -> Option<&User> {
        self.me.as_ref()
    }

    pub fn user(&self, id: &str) -> Option<&User> {
        self.users.get(id)
    }

    /// Guilds in the order Discord sent them.
    pub fn guilds(&self) -> impl Iterator<Item = &GuildEntry> {
        self.guild_order.iter().filter_map(|id| self.guilds.get(id))
    }

    pub fn guild(&self, id: &str) -> Option<&GuildEntry> {
        self.guilds.get(id)
    }

    pub fn channel(&self, id: &str) -> Option<&Channel> {
        self.channels.get(id)
    }

    /// A guild's channels in sidebar order: channels without a category
    /// first, then each category followed by its channels. Text channels come
    /// before voice channels within each group.
    pub fn guild_channels(&self, guild_id: &str) -> Vec<&Channel> {
        let in_guild = self
            .by_guild
            .get(guild_id)
            .into_iter()
            .flatten()
            .filter_map(|id| self.channels.get(id))
            .filter(|c| c.kind != ChannelKind::Thread);
        let mut categories: Vec<&Channel> = Vec::new();
        let mut children: HashMap<Option<&str>, Vec<&Channel>> = HashMap::new();
        let mut others = Vec::new();
        for channel in in_guild {
            if channel.kind == ChannelKind::Category {
                categories.push(channel);
            } else {
                others.push(channel);
            }
        }
        categories.sort_by_key(|c| (c.position, snowflake(&c.id)));
        let known: HashSet<&str> = categories.iter().map(|c| c.id.as_str()).collect();
        for channel in others {
            // Channels whose category we don't know go at the top too.
            let parent = channel.parent_id.as_deref().filter(|p| known.contains(p));
            children.entry(parent).or_default().push(channel);
        }
        let mut ordered = sorted_group(children.remove(&None).unwrap_or_default());
        for category in &categories {
            ordered.push(category);
            let group = children
                .remove(&Some(category.id.as_str()))
                .unwrap_or_default();
            ordered.extend(sorted_group(group));
        }
        ordered
    }

    /// DMs and group DMs, most recently active first.
    pub fn dms(&self) -> Vec<&Channel> {
        let mut dms: Vec<&Channel> = self
            .dms
            .iter()
            .filter_map(|id| self.channels.get(id))
            .collect();
        dms.sort_by_key(|c| std::cmp::Reverse(c.last_message_id.as_deref().map_or(0, snowflake)));
        dms
    }

    /// Cached messages in a channel, oldest first.
    pub fn messages(&self, channel_id: &str) -> impl Iterator<Item = &Message> {
        self.messages.get(channel_id).into_iter().flatten()
    }

    pub fn oldest_message_id(&self, channel_id: &str) -> Option<&str> {
        self.messages
            .get(channel_id)?
            .front()
            .map(|m| m.id.as_str())
    }

    /// The current user's permissions in a channel.
    pub fn permissions(&self, channel_id: &str) -> Permissions {
        let Some(channel) = self.channels.get(channel_id) else {
            return Permissions::NONE;
        };
        let Some(guild_id) = channel.guild_id.as_deref() else {
            return Permissions::DM;
        };
        let (Some(guild), Some(me)) = (self.guilds.get(guild_id), self.me.as_ref()) else {
            return Permissions::NONE;
        };
        let member = permissions::Member {
            user_id: &me.id,
            guild_id,
            owner_id: guild.owner_id.as_deref(),
            roles: &guild.my_roles,
        };
        let base = permissions::guild_permissions(&member, |id| {
            guild.roles.get(id).map(|r| r.permissions)
        });
        // Threads use their parent channel's overwrites.
        let overwrites_from = match channel.kind {
            ChannelKind::Thread => channel
                .parent_id
                .as_deref()
                .and_then(|p| self.channels.get(p))
                .unwrap_or(channel),
            _ => channel,
        };
        permissions::channel_permissions(base, &member, &overwrites_from.permission_overwrites)
    }

    pub fn can_view(&self, channel_id: &str) -> bool {
        self.permissions(channel_id)
            .contains(Permissions::VIEW_CHANNEL)
    }

    pub fn can_send(&self, channel_id: &str) -> bool {
        let needed = match self.channels.get(channel_id).map(|c| c.kind) {
            Some(ChannelKind::Thread) => Permissions::SEND_MESSAGES_IN_THREADS,
            _ => Permissions::SEND_MESSAGES,
        };
        self.permissions(channel_id)
            .contains(Permissions::VIEW_CHANNEL | needed)
    }

    /// A custom emoji named `name` that the current user may send in this
    /// channel, preferring the channel's own server.
    ///
    /// Discord's rules: without Nitro (any tier), only the current server's
    /// emoji and no animated ones. Unavailable emoji, and ones limited to
    /// roles the user doesn't have, never count.
    pub fn usable_emoji(&self, name: &str, channel_id: &str) -> Option<&GuildEmoji> {
        let (here, nitro) = self.emoji_context(channel_id);
        if let Some(found) = here
            .and_then(|id| self.guilds.get(id))
            .and_then(|guild| usable_in(guild, name, here, nitro))
        {
            return Some(found);
        }
        if !nitro {
            return None;
        }
        self.guilds()
            .find_map(|guild| usable_in(guild, name, here, nitro))
    }

    /// Every custom emoji the current user may send in this channel, with
    /// the server it's from: the channel's own server first, then (with
    /// Nitro) the others in sidebar order. Same rules as [`Store::usable_emoji`].
    pub fn usable_emojis(&self, channel_id: &str) -> Vec<(&GuildEntry, &GuildEmoji)> {
        let (here, nitro) = self.emoji_context(channel_id);
        let mut guilds: Vec<&GuildEntry> = here
            .and_then(|id| self.guilds.get(id))
            .into_iter()
            .collect();
        if nitro {
            guilds.extend(self.guilds().filter(|g| Some(g.id.as_str()) != here));
        }
        guilds
            .into_iter()
            .flat_map(|guild| {
                guild
                    .emojis
                    .iter()
                    .filter(move |emoji| is_usable(guild, emoji, here, nitro))
                    .map(move |emoji| (guild, emoji))
            })
            .collect()
    }

    /// The channel's server, and whether the current user has Nitro.
    fn emoji_context(&self, channel_id: &str) -> (Option<&str>, bool) {
        let nitro = self
            .me
            .as_ref()
            .and_then(|me| me.premium_type)
            .is_some_and(|tier| tier > 0);
        let here = self
            .channels
            .get(channel_id)
            .and_then(|c| c.guild_id.as_deref());
        (here, nitro)
    }

    /// Who's connected to a voice channel.
    pub fn voice_members(&self, channel_id: &str) -> Vec<&VoiceState> {
        let guild = self
            .channels
            .get(channel_id)
            .and_then(|c| c.guild_id.as_deref())
            .unwrap_or(NO_GUILD);
        let mut members: Vec<&VoiceState> = self
            .voice
            .get(guild)
            .into_iter()
            .flat_map(|states| states.values())
            .filter(|s| s.channel_id.as_deref() == Some(channel_id))
            .collect();
        members.sort_by(|a, b| a.user_id.cmp(&b.user_id));
        members
    }

    /// People who can be @mentioned from a channel, as far as we know them,
    /// most recently seen first: a DM's recipients, or in a server everyone
    /// seen posting in its channels and everyone in its voice channels. The
    /// member list (lazy guild subscriptions) would be the full answer.
    pub fn known_people(&self, channel_id: &str) -> Vec<&User> {
        let Some(channel) = self.channels.get(channel_id) else {
            return Vec::new();
        };
        let mut people = People {
            me: self.me.as_ref().map(|me| me.id.as_str()),
            seen: HashSet::new(),
            list: Vec::new(),
        };
        let Some(guild) = channel.guild_id.as_deref() else {
            for user in &channel.recipients {
                people.add(user);
            }
            for user in channel
                .recipient_ids
                .iter()
                .filter_map(|id| self.users.get(id))
            {
                people.add(user);
            }
            return people.list;
        };
        // This channel's authors first, newest first, then the rest of the
        // server's.
        let in_guild = self
            .channels
            .values()
            .filter(|c| c.guild_id.as_deref() == Some(guild) && c.id != channel.id);
        // Recent authors are enough to find who's active, and walking every
        // cached message of a big server on each keystroke isn't.
        let mut budget = PEOPLE_SCAN;
        'channels: for c in std::iter::once(channel).chain(in_guild) {
            for message in self.messages.get(&c.id).into_iter().flatten().rev() {
                if budget == 0 {
                    break 'channels;
                }
                budget -= 1;
                people.add(&message.author);
            }
        }
        for state in self.voice.get(guild).into_iter().flat_map(|s| s.values()) {
            if let Some(user) = state
                .member
                .as_ref()
                .and_then(|m| m.user.as_ref())
                .or_else(|| self.users.get(&state.user_id))
            {
                people.add(user);
            }
        }
        people.list
    }

    /// Roles that can be @mentioned from a channel: the mentionable ones, or
    /// all of them with Mention Everyone. Never `@everyone` itself, whose id
    /// is the guild's.
    pub fn mentionable_roles(&self, channel_id: &str) -> Vec<&Role> {
        let Some(guild) = self
            .channels
            .get(channel_id)
            .and_then(|c| c.guild_id.as_deref())
            .and_then(|id| self.guilds.get(id))
        else {
            return Vec::new();
        };
        let any = self.can_mention_everyone(channel_id);
        let mut roles: Vec<&Role> = guild
            .roles
            .values()
            .filter(|r| r.id != guild.id && (any || r.mentionable))
            .collect();
        roles.sort_by_key(|r| std::cmp::Reverse(r.position));
        roles
    }

    /// Whether `@everyone`, `@here` and every role ping from this channel.
    pub fn can_mention_everyone(&self, channel_id: &str) -> bool {
        self.channels
            .get(channel_id)
            .is_some_and(|c| c.guild_id.is_some())
            && self
                .permissions(channel_id)
                .contains(Permissions::MENTION_EVERYONE)
    }
}

/// Channels under one category in sidebar order: text before voice, then by
/// position, then by age.
fn sorted_group(mut group: Vec<&Channel>) -> Vec<&Channel> {
    group.sort_by_key(|c| {
        let voice = matches!(c.kind, ChannelKind::GuildVoice | ChannelKind::Stage);
        (voice, c.position, snowflake(&c.id))
    });
    group
}

/// Collects users once each, leaving out the current user.
struct People<'a> {
    me: Option<&'a str>,
    seen: HashSet<&'a str>,
    list: Vec<&'a User>,
}

impl<'a> People<'a> {
    fn add(&mut self, user: &'a User) {
        if Some(user.id.as_str()) != self.me && self.seen.insert(user.id.as_str()) {
            self.list.push(user);
        }
    }
}

/// See [`Store::usable_emoji`] for the rules.
fn is_usable(guild: &GuildEntry, emoji: &GuildEmoji, here: Option<&str>, nitro: bool) -> bool {
    let in_this_server = here == Some(guild.id.as_str());
    emoji.available
        && (emoji.roles.is_empty() || emoji.roles.iter().any(|r| guild.my_roles.contains(r)))
        && (nitro || (in_this_server && !emoji.animated))
}

fn usable_in<'a>(
    guild: &'a GuildEntry,
    name: &str,
    here: Option<&str>,
    nitro: bool,
) -> Option<&'a GuildEmoji> {
    guild
        .emojis
        .iter()
        .find(|emoji| emoji.name == name && is_usable(guild, emoji, here, nitro))
}

fn add_reaction(reactions: &mut Vec<Reaction>, emoji: &Emoji, mine: bool) {
    match reactions.iter_mut().find(|r| r.emoji.same_as(emoji)) {
        Some(reaction) => {
            reaction.count += 1;
            reaction.me |= mine;
        }
        None => reactions.push(Reaction {
            emoji: emoji.clone(),
            count: 1,
            me: mine,
        }),
    }
}

fn remove_reaction(reactions: &mut Vec<Reaction>, emoji: &Emoji, mine: bool) {
    if let Some(reaction) = reactions.iter_mut().find(|r| r.emoji.same_as(emoji)) {
        reaction.count = reaction.count.saturating_sub(1);
        if mine {
            reaction.me = false;
        }
    }
    reactions.retain(|r| r.count > 0);
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::model::{MessageDelete, MessageUpdate, ReactionChange, RoleDelete};

    const ME: &str = "1";
    const GUILD: &str = "100";

    fn ready() -> Ready {
        serde_json::from_value(json!({
            "user": {"id": ME, "username": "me"},
            "session_id": "s",
            "guilds": [{
                "id": GUILD, "name": "Test", "owner_id": "999",
                "roles": [
                    {"id": GUILD, "name": "@everyone", "permissions": "3072"},
                    {"id": "200", "name": "mod", "permissions": "64"}
                ],
                "members": [{"user": {"id": ME, "username": "me"}, "roles": ["200"]}],
                "channels": [
                    {"id": "10", "type": 4, "name": "Text", "position": 0, "guild_id": GUILD},
                    {"id": "11", "type": 0, "name": "general", "position": 0, "parent_id": "10", "guild_id": GUILD},
                    {"id": "12", "type": 0, "name": "secret", "position": 1, "parent_id": "10", "guild_id": GUILD,
                     "permission_overwrites": [{"id": GUILD, "type": 0, "allow": "0", "deny": "1024"}]},
                    {"id": "13", "type": 0, "name": "announcements", "position": 2, "parent_id": "10", "guild_id": GUILD,
                     "permission_overwrites": [{"id": GUILD, "type": 0, "allow": "0", "deny": "2048"}]},
                    {"id": "14", "type": 2, "name": "Voice", "position": 0, "guild_id": GUILD},
                    {"id": "15", "type": 0, "name": "rules", "position": 5, "guild_id": GUILD}
                ],
                "voice_states": [{"user_id": "5", "channel_id": "14", "guild_id": GUILD}]
            }],
            "private_channels": [
                {"id": "50", "type": 1, "last_message_id": "300", "recipients": [{"id": "5", "username": "friend"}]},
                {"id": "51", "type": 1, "last_message_id": "900", "recipients": [{"id": "6", "username": "other"}]}
            ]
        }))
        .unwrap()
    }

    fn message(id: &str, channel: &str, content: &str) -> Message {
        serde_json::from_value(json!({
            "id": id, "channel_id": channel, "content": content,
            "timestamp": "2025-01-01T00:00:00+00:00",
            "author": {"id": "5", "username": "friend"}
        }))
        .unwrap()
    }

    fn store() -> Store {
        let mut store = Store::new();
        store.apply(&Event::Ready(Box::new(ready())));
        store
    }

    #[test]
    fn people_to_mention() {
        let mut store = store();
        let names = |store: &Store, channel| -> Vec<String> {
            store
                .known_people(channel)
                .iter()
                .map(|u| u.username.clone())
                .collect()
        };
        assert_eq!(names(&store, "50"), ["friend"], "a DM's recipient");
        assert_eq!(names(&store, "11"), ["friend"], "someone in voice");

        let mut newer = message("400", "11", "hi");
        newer.author = serde_json::from_value(json!({"id": "7", "username": "newer"})).unwrap();
        store.apply(&Event::MessageCreate(Box::new(newer)));
        let mut mine = message("401", "11", "me");
        mine.author = serde_json::from_value(json!({"id": ME, "username": "me"})).unwrap();
        store.apply(&Event::MessageCreate(Box::new(mine)));
        assert_eq!(
            names(&store, "11"),
            ["newer", "friend"],
            "recent authors first, never yourself"
        );
        assert!(store.known_people("nope").is_empty());
    }

    #[test]
    fn roles_to_mention() {
        let mut store = store();
        assert!(
            store.mentionable_roles("11").is_empty(),
            "mod isn't mentionable"
        );
        assert!(!store.can_mention_everyone("11"));

        let role = |permissions: &str, mentionable: bool| {
            serde_json::from_value(json!({
                "id": "200", "name": "mod", "permissions": permissions,
                "mentionable": mentionable
            }))
            .unwrap()
        };
        store.apply(&Event::RoleUpdate(crate::model::RoleChange {
            guild_id: GUILD.into(),
            role: role("64", true),
        }));
        let names: Vec<&str> = store
            .mentionable_roles("11")
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(names, ["mod"]);

        // Mention Everyone (1 << 17) on our own role allows every role,
        // but never @everyone itself.
        store.apply(&Event::RoleUpdate(crate::model::RoleChange {
            guild_id: GUILD.into(),
            role: role("131072", false),
        }));
        assert!(store.can_mention_everyone("11"));
        let ids: Vec<&str> = store
            .mentionable_roles("11")
            .iter()
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(ids, ["200"]);
        assert!(!store.can_mention_everyone("50"), "not in DMs");
    }

    #[test]
    fn loads_ready() {
        let store = store();
        assert_eq!(store.guilds().count(), 1);
        assert_eq!(store.guild(GUILD).unwrap().my_roles, vec!["200".to_owned()]);
        assert_eq!(store.user("5").unwrap().username, "friend");
        let dms: Vec<&str> = store.dms().iter().map(|c| c.id.as_str()).collect();
        assert_eq!(dms, ["51", "50"], "most recent DM first");
    }

    #[test]
    fn the_channel_index_follows_deletes() {
        let mut store = store();
        let ids = |store: &Store| -> Vec<String> {
            store
                .guild_channels(GUILD)
                .iter()
                .map(|c| c.id.clone())
                .collect()
        };
        assert!(ids(&store).contains(&"11".to_owned()));

        let general = store.channel("11").unwrap().clone();
        store.apply(&Event::ChannelDelete(Box::new(general)));
        assert!(!ids(&store).contains(&"11".to_owned()));
        assert!(store.channel("11").is_none());

        store.apply(&Event::GuildDelete(crate::model::GuildDelete {
            id: GUILD.into(),
            unavailable: false,
        }));
        assert!(ids(&store).is_empty());
        assert!(store.channel("15").is_none());
    }

    #[test]
    fn channels_in_sidebar_order() {
        let store = store();
        let names: Vec<String> = store
            .guild_channels(GUILD)
            .iter()
            .map(|c| c.label())
            .collect();
        assert_eq!(
            names,
            [
                "rules",
                "Voice",
                "Text",
                "general",
                "secret",
                "announcements"
            ]
        );
    }

    #[test]
    fn permissions_follow_overwrites() {
        let store = store();
        assert!(store.can_send("11"));
        assert!(!store.can_view("12"), "hidden from @everyone");
        assert!(store.can_view("13") && !store.can_send("13"), "read only");
        assert!(
            store.permissions("11").contains(Permissions::ADD_REACTIONS),
            "from the mod role"
        );
        assert_eq!(store.permissions("50"), Permissions::DM);
    }

    #[test]
    fn role_delete_removes_its_permissions() {
        let mut store = store();
        store.apply(&Event::RoleDelete(RoleDelete {
            guild_id: GUILD.into(),
            role_id: "200".into(),
        }));
        assert!(!store.permissions("11").contains(Permissions::ADD_REACTIONS));
    }

    #[test]
    fn message_lifecycle() {
        let mut store = store();
        store.apply(&Event::MessageCreate(Box::new(message("500", "11", "hi"))));
        store.apply(&Event::MessageCreate(Box::new(message("500", "11", "hi"))));
        assert_eq!(
            store.messages("11").count(),
            1,
            "replayed events are ignored"
        );

        store.apply(&Event::MessageUpdate(Box::new(MessageUpdate {
            id: "500".into(),
            channel_id: "11".into(),
            guild_id: None,
            content: Some("hello".into()),
            edited_timestamp: Some("2025-01-01T00:01:00+00:00".into()),
            attachments: None,
            embeds: None,
        })));
        let edited = store.messages("11").next().unwrap();
        assert_eq!(edited.content, "hello");
        assert!(edited.edited_timestamp.is_some());

        store.apply(&Event::MessageDelete(MessageDelete {
            id: "500".into(),
            channel_id: "11".into(),
            guild_id: None,
        }));
        assert_eq!(store.messages("11").count(), 0);
    }

    #[test]
    fn reactions_count_up_and_down() {
        let mut store = store();
        store.apply(&Event::MessageCreate(Box::new(message("500", "11", "hi"))));
        let change = |user: &str| ReactionChange {
            user_id: user.into(),
            channel_id: "11".into(),
            message_id: "500".into(),
            guild_id: None,
            emoji: Emoji {
                id: None,
                name: Some("x".into()),
            },
        };
        store.apply(&Event::ReactionAdd(change(ME)));
        store.apply(&Event::ReactionAdd(change("5")));
        let reaction = &store.messages("11").next().unwrap().reactions[0];
        assert_eq!((reaction.count, reaction.me), (2, true));

        store.apply(&Event::ReactionRemove(change(ME)));
        store.apply(&Event::ReactionRemove(change("5")));
        assert!(store.messages("11").next().unwrap().reactions.is_empty());
    }

    #[test]
    fn history_merges_in_order() {
        let mut store = store();
        store.apply(&Event::MessageCreate(Box::new(message(
            "500", "11", "live",
        ))));
        // REST returns newest first, and may overlap with what we have.
        store.insert_history(
            "11",
            vec![
                message("500", "11", "live"),
                message("400", "11", "older"),
                message("300", "11", "oldest"),
            ],
        );
        let ids: Vec<&str> = store.messages("11").map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["300", "400", "500"]);
        assert_eq!(store.oldest_message_id("11"), Some("300"));
    }

    #[test]
    fn voice_join_and_leave() {
        let mut store = store();
        assert_eq!(store.voice_members("14").len(), 1);
        let leave: VoiceState =
            serde_json::from_value(json!({"user_id": "5", "channel_id": null, "guild_id": GUILD}))
                .unwrap();
        store.apply(&Event::VoiceStateUpdate(Box::new(leave)));
        assert!(store.voice_members("14").is_empty());
    }

    #[test]
    fn custom_emoji_follow_discord_rules() {
        let mut ready = ready();
        ready.guilds[0].emojis = serde_json::from_value(json!([
            {"id": "70", "name": "blob"},
            {"id": "71", "name": "wave", "animated": true},
            {"id": "72", "name": "mods", "roles": ["200"]},
            {"id": "73", "name": "admins", "roles": ["300"]},
            {"id": "74", "name": "gone", "available": false}
        ]))
        .unwrap();
        ready.guilds.push(
            serde_json::from_value(json!({
                "id": "101", "name": "Other",
                "emojis": [{"id": "80", "name": "far"}],
                "channels": [{"id": "60", "type": 0, "name": "x", "guild_id": "101"}]
            }))
            .unwrap(),
        );
        let found = |store: &Store, name: &str, channel: &str| {
            store.usable_emoji(name, channel).map(|e| e.id.clone())
        };

        let mut store = Store::new();
        store.apply(&Event::Ready(Box::new(ready.clone())));
        assert_eq!(found(&store, "blob", "11").as_deref(), Some("70"));
        assert_eq!(found(&store, "wave", "11"), None, "animated needs Nitro");
        assert_eq!(
            found(&store, "mods", "11").as_deref(),
            Some("72"),
            "has the role"
        );
        assert_eq!(found(&store, "admins", "11"), None, "missing the role");
        assert_eq!(found(&store, "gone", "11"), None, "unavailable");
        assert_eq!(found(&store, "far", "11"), None, "other server needs Nitro");
        assert_eq!(found(&store, "blob", "50"), None, "DMs need Nitro");
        let listed = |store: &Store, channel: &str| -> Vec<String> {
            store
                .usable_emojis(channel)
                .iter()
                .map(|(_, e)| e.name.clone())
                .collect()
        };
        assert_eq!(listed(&store, "11"), ["blob", "mods"]);
        assert!(listed(&store, "50").is_empty());

        ready.user.premium_type = Some(2);
        store.apply(&Event::Ready(Box::new(ready)));
        assert_eq!(found(&store, "wave", "11").as_deref(), Some("71"));
        assert_eq!(found(&store, "far", "11").as_deref(), Some("80"));
        assert_eq!(found(&store, "blob", "50").as_deref(), Some("70"));
        assert_eq!(
            found(&store, "gone", "11"),
            None,
            "Nitro doesn't fix unavailable"
        );
        assert_eq!(
            listed(&store, "11"),
            ["blob", "wave", "mods", "far"],
            "this server first, then the others"
        );
    }

    #[test]
    fn emoji_updates_replace_the_list() {
        let mut store = store();
        let update: crate::model::GuildEmojisUpdate = serde_json::from_value(json!({
            "guild_id": GUILD, "emojis": [{"id": "90", "name": "new"}]
        }))
        .unwrap();
        store.apply(&Event::GuildEmojisUpdate(Box::new(update)));
        assert_eq!(
            store
                .usable_emoji("new", "11")
                .map(|e| e.markup())
                .as_deref(),
            Some("<:new:90>")
        );
    }

    #[test]
    fn owner_sees_everything() {
        let mut ready = ready();
        ready.guilds[0] = serde_json::from_value(json!({
            "id": GUILD, "name": "Mine", "owner_id": ME,
            "channels": [{"id": "12", "type": 0, "name": "secret", "guild_id": GUILD,
                "permission_overwrites": [{"id": GUILD, "type": 0, "allow": "0", "deny": "1024"}]}]
        }))
        .unwrap();
        let mut store = Store::new();
        store.apply(&Event::Ready(Box::new(ready)));
        assert!(store.can_send("12"));
    }
}
