//! The main screen: server rail, channel sidebar, messages and the input box.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::font::Weight;
use iced::task::{self, Task};
use iced::widget::image::Handle;
use iced::widget::operation::RelativeOffset;
use iced::widget::scrollable::Viewport;
use iced::widget::tooltip::Position;
use iced::widget::{
    button, center, column, container, image, keyed_column, operation, row, scrollable, text,
    text_input, tooltip, Column, Id, Space,
};
use iced::{Center, Element, Fill, Font, Subscription};
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use wisp_core::cdn::{self, Cdn};
use wisp_core::emoji;
use wisp_core::gateway::{Event, GatewayHandle};
use wisp_core::http::Http;
use wisp_core::markdown::{self, Block, SpanKind};
use wisp_core::model::{
    Attachment, Channel, ChannelKind, GuildEmoji, Id as DiscordId, Message as ChatMessage, User,
};
use wisp_core::store::Store;
use wisp_core::text::clean;
use wisp_core::Error;

use crate::app::Message;
use crate::images::Images;
use crate::rich;
use crate::tasks::{self, Session, PAGE_SIZE};
use crate::theme::{self, Tokens};

/// Messages rendered at once. Scrolling to the top shows more, so long
/// channels don't lay out thousands of messages.
const SHOWN_STEP: usize = 50;
/// Avatar size on screen, and the size fetched (sharper on high-DPI screens).
const AVATAR: f32 = 40.0;
const AVATAR_FETCH: u16 = 80;
/// Fetch sizes for server icons, reaction emoji and emoji-only messages.
const ICON_FETCH: u16 = 96;
const EMOJI_SIZE: u16 = 32;
const JUMBO_EMOJI: u16 = 96;
/// Text size for normal emoji in emoji-only messages, about as big as the
/// 48 px custom emoji.
const JUMBO_TEXT: f32 = 40.0;
/// Discord shows emoji-only messages big up to this many emoji.
const MAX_JUMBO: usize = 27;
/// How close to the top (in pixels) counts as "scrolled to the top".
const LOAD_MORE_MARGIN: f32 = 120.0;
/// Discord shows typing for about 10 seconds after the last TYPING_START.
const TYPING_TIMEOUT: Duration = Duration::from_secs(10);
/// Discord's own client re-sends typing at most this often.
const TYPING_RESEND: Duration = Duration::from_secs(8);
/// Messages from the same author closer together than this are grouped.
const GROUP_WINDOW_SECS: i64 = 7 * 60;
const MAX_MESSAGE_CHARS: usize = 2000;
/// Parsed messages kept before the markdown cache starts over.
const MARKDOWN_CACHE_LIMIT: usize = 5000;

const MESSAGES: &str = "messages";
/// Key for the "beginning of channel" and loading lines. Snowflakes are never 0.
const HEADER_KEY: u64 = 0;
/// Minimum time between showing or loading another page of older messages.
const PAGE_COOLDOWN: Duration = Duration::from_millis(300);

/// Message id to the content it was parsed from and the result.
type MarkdownCache = RefCell<HashMap<DiscordId, (String, Rc<Vec<Block>>)>>;

const BOLD: Font = Font {
    weight: Weight::Bold,
    ..Font::DEFAULT
};

#[derive(Debug, Clone)]
pub enum Msg {
    GatewayStarted(GatewayHandle),
    Gateway(Arc<Event>),
    SelectHome,
    SelectGuild(DiscordId),
    SelectChannel(DiscordId),
    History {
        channel_id: DiscordId,
        older: bool,
        result: Result<Vec<ChatMessage>, String>,
    },
    Scrolled(Viewport),
    DraftChanged(String),
    Send,
    Sent(Result<(), String>),
    Tick,
    DismissNotice,
    LinkClicked {
        message_id: DiscordId,
        link: rich::Link,
    },
    OpenConfirmedLink,
    CancelLink,
    ImageLoaded {
        url: String,
        result: Result<Vec<u8>, String>,
    },
    Logout,
}

pub enum Outcome {
    Task(Task<Message>),
    /// Back to the login screen, forgetting the saved token.
    Leave {
        error: Option<String>,
    },
}

enum Status {
    Connecting,
    Online,
    Reconnecting(String),
    Offline(String),
}

pub struct Chat {
    me: User,
    http: Http,
    gateway: Option<GatewayHandle>,
    /// Closes the gateway connection when the chat screen goes away.
    _connection: task::Handle,
    store: Store,
    status: Status,
    guild: Option<DiscordId>,
    channel: Option<DiscordId>,
    draft: String,
    /// Kept until the send succeeds, so it can be put back on failure.
    pending: Option<String>,
    shown: usize,
    /// Channels whose latest messages were fetched this session.
    loaded: HashSet<DiscordId>,
    /// Channels where scrolling back reached the first message.
    exhausted: HashSet<DiscordId>,
    loading_older: bool,
    last_page: Option<Instant>,
    /// Channel id to (user id, name, when they started typing).
    typing: HashMap<DiscordId, Vec<(DiscordId, String, Instant)>>,
    typing_sent: Option<(DiscordId, Instant)>,
    notice: Option<String>,
    /// A masked link waiting for the user to confirm where it goes.
    confirm_link: Option<String>,
    /// Spoilers clicked open, as (message id, spoiler index).
    revealed: HashSet<(DiscordId, u16)>,
    /// Parsed markdown per message id, with the content it was parsed from.
    /// `view` only gets `&self`, hence the `RefCell`.
    markdown: MarkdownCache,
    images: Images,
}

impl Chat {
    pub fn start(session: Session) -> (Self, Task<Message>) {
        let (task, handle) = tasks::connect(session.token.clone());
        // Only fails for tokens that aren't valid header values, and this one
        // was just used to fetch the current user.
        let http = Http::new(&session.token).expect("the token was already accepted");
        let chat = Self {
            me: session.user,
            http,
            gateway: None,
            _connection: handle.abort_on_drop(),
            store: Store::new(),
            status: Status::Connecting,
            guild: None,
            channel: None,
            draft: String::new(),
            pending: None,
            shown: SHOWN_STEP,
            loaded: HashSet::new(),
            exhausted: HashSet::new(),
            loading_older: false,
            last_page: None,
            typing: HashMap::new(),
            typing_sent: None,
            notice: None,
            confirm_link: None,
            revealed: HashSet::new(),
            markdown: RefCell::new(HashMap::new()),
            // Only fails if the TLS backend can't start, and Http::new above
            // already started the same one.
            images: Images::new(Cdn::new().expect("TLS was already initialised")),
        };
        (chat, task)
    }

    pub fn notify(&mut self, notice: String) {
        self.notice = Some(notice);
    }

    pub fn subscription(&self) -> Subscription<Message> {
        if self.typing.is_empty() {
            Subscription::none()
        } else {
            iced::time::every(Duration::from_secs(1)).map(|_| Message::Chat(Msg::Tick))
        }
    }

    pub fn update(&mut self, msg: Msg) -> Outcome {
        match self.handle(msg) {
            Outcome::Task(task) => {
                self.want_images();
                Outcome::Task(Task::batch([task, self.images.pump()]))
            }
            leave => leave,
        }
    }

    fn handle(&mut self, msg: Msg) -> Outcome {
        let task = match msg {
            Msg::ImageLoaded { url, result } => {
                self.images.loaded(url, result);
                Task::none()
            }
            Msg::GatewayStarted(handle) => {
                self.gateway = Some(handle);
                Task::none()
            }
            Msg::Gateway(event) => return self.on_event(&event),
            Msg::SelectHome => {
                self.guild = None;
                self.channel = None;
                Task::none()
            }
            Msg::SelectGuild(id) => {
                let first = self
                    .store
                    .guild_channels(&id)
                    .into_iter()
                    .find(|c| c.kind.is_text() && self.store.can_view(&c.id))
                    .map(|c| c.id.clone());
                self.guild = Some(id);
                self.channel = None;
                match first {
                    Some(channel) => self.open_channel(channel),
                    None => Task::none(),
                }
            }
            Msg::SelectChannel(id) => self.open_channel(id),
            Msg::History {
                channel_id,
                older,
                result,
            } => {
                if older {
                    self.loading_older = false;
                }
                match result {
                    Ok(history) => {
                        if older {
                            if history.len() < usize::from(PAGE_SIZE) {
                                self.exhausted.insert(channel_id.clone());
                            }
                            self.shown += history.len();
                        }
                        self.store.insert_history(&channel_id, history);
                    }
                    Err(err) => {
                        if !older {
                            self.loaded.remove(&channel_id);
                        }
                        self.notice = Some(format!("Couldn't load messages: {err}"));
                    }
                }
                Task::none()
            }
            Msg::Scrolled(viewport) => self.on_scroll(viewport),
            Msg::DraftChanged(value) => {
                self.draft = value;
                self.maybe_send_typing()
            }
            Msg::Send => self.send(),
            Msg::Sent(Ok(())) => {
                self.pending = None;
                Task::none()
            }
            Msg::Sent(Err(err)) => {
                if let Some(content) = self.pending.take() {
                    if self.draft.is_empty() {
                        self.draft = content;
                    }
                }
                self.notice = Some(format!("Couldn't send the message: {err}"));
                Task::none()
            }
            Msg::Tick => {
                let now = Instant::now();
                for typists in self.typing.values_mut() {
                    typists.retain(|(_, _, since)| now.duration_since(*since) < TYPING_TIMEOUT);
                }
                self.typing.retain(|_, typists| !typists.is_empty());
                Task::none()
            }
            Msg::DismissNotice => {
                self.notice = None;
                Task::none()
            }
            Msg::LinkClicked { message_id, link } => self.on_link(message_id, link),
            Msg::OpenConfirmedLink => {
                if let Some(url) = self.confirm_link.take() {
                    self.open_url(&url);
                }
                Task::none()
            }
            Msg::CancelLink => {
                self.confirm_link = None;
                Task::none()
            }
            Msg::Logout => return Outcome::Leave { error: None },
        };
        Outcome::Task(task)
    }

    fn on_link(&mut self, message_id: DiscordId, link: rich::Link) -> Task<Message> {
        match link {
            rich::Link::Spoiler(index) => {
                self.revealed.insert((message_id, index));
            }
            // A masked link's label can say anything, so show the real
            // target first, like Discord's "leaving Discord" dialog.
            rich::Link::Url { url, masked: true } => self.confirm_link = Some(url),
            rich::Link::Url { url, masked: false } => self.open_url(&url),
            rich::Link::Channel(id) => {
                if let Some(channel) = self.store.channel(&id) {
                    if self.store.can_view(&id) {
                        self.guild = channel.guild_id.clone();
                        return self.open_channel(id);
                    }
                }
            }
        }
        Task::none()
    }

    fn open_url(&mut self, url: &str) {
        if !rich::is_openable(url) {
            self.notice = Some("Only web links can be opened.".into());
            return;
        }
        if let Err(err) = open::that_detached(url) {
            self.notice = Some(format!("Couldn't open the link: {err}"));
        }
    }

    /// The message text as rendered markdown, parsing it only when it changed.
    /// A message's parsed markdown, from the cache unless the content changed.
    fn parsed(&self, message: &ChatMessage) -> Rc<Vec<Block>> {
        let mut cache = self.markdown.borrow_mut();
        match cache.get(&message.id) {
            Some((content, blocks)) if *content == message.content => Rc::clone(blocks),
            _ => {
                if cache.len() > MARKDOWN_CACHE_LIMIT {
                    cache.clear();
                }
                let blocks = Rc::new(markdown::parse(&clean(&message.content)));
                cache.insert(
                    message.id.clone(),
                    (message.content.clone(), Rc::clone(&blocks)),
                );
                blocks
            }
        }
    }

    /// Queues every image the current screen shows, newest messages first so
    /// what's on screen loads before what's scrolled away.
    fn want_images(&mut self) {
        let mut urls = Vec::new();
        if let Some(channel) = self.channel.as_deref() {
            let all: Vec<&ChatMessage> = self.store.messages(channel).collect();
            let start = all.len().saturating_sub(self.shown);
            for message in all[start..].iter().rev() {
                urls.push(cdn::avatar_url(&message.author, AVATAR_FETCH));
                urls.extend(message.attachments.iter().filter_map(cdn::preview_url));
                urls.extend(
                    message
                        .reactions
                        .iter()
                        .filter_map(|r| cdn::emoji_url(r.emoji.id.as_deref()?, EMOJI_SIZE)),
                );
                if message.content.contains(':') {
                    if let Some(emoji) = jumbo_emoji(&self.parsed(message)) {
                        urls.extend(emoji.iter().filter_map(|item| match item {
                            Jumbo::Custom { id, .. } => cdn::emoji_url(id, JUMBO_EMOJI),
                            Jumbo::Unicode(_) => None,
                        }));
                    }
                }
            }
        }
        for guild in self.store.guilds() {
            if let Some(url) = guild
                .icon
                .as_deref()
                .and_then(|hash| cdn::guild_icon_url(&guild.id, hash, ICON_FETCH))
            {
                urls.push(url);
            }
        }
        for url in urls {
            self.images.want(url);
        }
    }

    fn message_body<'a>(
        &self,
        message: &ChatMessage,
        guild_id: Option<&str>,
        tokens: &'a Tokens,
    ) -> Option<Element<'a, Message>> {
        if message.content.is_empty() {
            return None;
        }
        let blocks = self.parsed(message);
        if let Some(emoji) = jumbo_emoji(&blocks) {
            // Emoji-only messages show big emoji, like Discord does.
            let mut row = row![].spacing(4).align_y(Center);
            for item in emoji {
                row = row.push(match item {
                    Jumbo::Unicode(emoji) => Element::from(text(emoji).size(JUMBO_TEXT)),
                    Jumbo::Custom { id, name } => {
                        let picture = cdn::emoji_url(&id, JUMBO_EMOJI)
                            .and_then(|url| self.images.get(&url).cloned());
                        match picture {
                            Some(handle) => Element::from(image(handle).width(48).height(48)),
                            None => container(
                                text(format!(":{}:", clean(&name))).color(tokens.colors.text_muted),
                            )
                            .height(48)
                            .align_y(Center)
                            .into(),
                        }
                    }
                });
            }
            return Some(row.into());
        }
        let ctx = rich::Context {
            store: &self.store,
            tokens,
            guild_id,
            message_id: &message.id,
            revealed: &self.revealed,
        };
        Some(rich::blocks(&blocks, &ctx))
    }

    fn on_event(&mut self, event: &Event) -> Outcome {
        if let Event::Closed(Error::InvalidToken) = event {
            return Outcome::Leave {
                error: Some("Discord ended this session. Log in again.".into()),
            };
        }
        self.store.apply(event);

        let mut task = Task::none();
        match event {
            Event::Ready(_) => {
                self.status = Status::Online;
                // A new session replaces all state, so cached history is gone.
                self.loaded.clear();
                self.exhausted.clear();
                if self
                    .guild
                    .as_deref()
                    .is_some_and(|g| self.store.guild(g).is_none())
                {
                    self.guild = None;
                    self.channel = None;
                }
                if let Some(channel) = self.channel.clone() {
                    if self.store.channel(&channel).is_some() {
                        task = self.open_channel(channel);
                    } else {
                        self.channel = None;
                    }
                }
            }
            Event::Resumed => self.status = Status::Online,
            Event::Reconnecting { delay, reason, .. } => {
                self.status = Status::Reconnecting(reconnect_text(reason, *delay));
            }
            Event::Closed(err) => {
                self.status = Status::Offline(clean(&err.to_string()).into_owned());
            }
            Event::MessageCreate(message) => {
                if let Some(typists) = self.typing.get_mut(&message.channel_id) {
                    typists.retain(|(user, _, _)| *user != message.author.id);
                }
            }
            Event::TypingStart(typing) if typing.user_id != self.me.id => {
                let name = typing
                    .member
                    .as_ref()
                    .and_then(|m| {
                        m.nick
                            .clone()
                            .or_else(|| m.user.as_ref().map(|u| u.display_name().to_owned()))
                    })
                    .or_else(|| {
                        self.store
                            .user(&typing.user_id)
                            .map(|u| u.display_name().to_owned())
                    })
                    .unwrap_or_else(|| "Someone".to_owned());
                let typists = self.typing.entry(typing.channel_id.clone()).or_default();
                typists.retain(|(user, _, _)| *user != typing.user_id);
                typists.push((typing.user_id.clone(), name, Instant::now()));
            }
            Event::GuildDelete(delete) if !delete.unavailable => {
                if self.guild.as_deref() == Some(delete.id.as_str()) {
                    self.guild = None;
                    self.channel = None;
                }
            }
            Event::ChannelDelete(channel)
                if self.channel.as_deref() == Some(channel.id.as_str()) =>
            {
                self.channel = None;
            }
            _ => {}
        }
        Outcome::Task(task)
    }

    fn open_channel(&mut self, id: DiscordId) -> Task<Message> {
        if self.channel.as_ref() != Some(&id) {
            self.draft.clear();
        }
        self.channel = Some(id.clone());
        self.shown = SHOWN_STEP;
        self.loading_older = false;
        let is_text = self.store.channel(&id).is_some_and(|c| c.kind.is_text());
        let mut tasks = vec![scroll_to_newest()];
        if is_text && self.loaded.insert(id.clone()) {
            tasks.push(tasks::load_messages(self.http.clone(), id, None));
        }
        Task::batch(tasks)
    }

    fn on_scroll(&mut self, viewport: Viewport) -> Task<Message> {
        // The list is anchored to the bottom, so the reported offset counts
        // from the bottom; the reversed one counts from the top.
        if viewport.absolute_offset_reversed().y > LOAD_MORE_MARGIN {
            return Task::none();
        }
        let Some(channel) = self.channel.clone() else {
            return Task::none();
        };
        // One page per pause in scrolling. Without this, every scroll event
        // while at the top grows the list again.
        if self
            .last_page
            .is_some_and(|at| at.elapsed() < PAGE_COOLDOWN)
        {
            return Task::none();
        }
        let cached = self.store.messages(&channel).count();
        if self.shown < cached {
            self.last_page = Some(Instant::now());
            self.shown = (self.shown + SHOWN_STEP).min(cached);
            return Task::none();
        }
        if self.loading_older
            || self.exhausted.contains(&channel)
            || !self.loaded.contains(&channel)
        {
            return Task::none();
        }
        let Some(oldest) = self.store.oldest_message_id(&channel).map(str::to_owned) else {
            return Task::none();
        };
        self.loading_older = true;
        self.last_page = Some(Instant::now());
        tasks::load_messages(self.http.clone(), channel, Some(oldest))
    }

    fn maybe_send_typing(&mut self) -> Task<Message> {
        let Some(channel) = self.channel.clone() else {
            return Task::none();
        };
        if self.draft.trim().is_empty() || !self.store.can_send(&channel) {
            return Task::none();
        }
        let recently_sent = self
            .typing_sent
            .as_ref()
            .is_some_and(|(id, at)| *id == channel && at.elapsed() < TYPING_RESEND);
        if recently_sent {
            return Task::none();
        }
        self.typing_sent = Some((channel.clone(), Instant::now()));
        tasks::trigger_typing(self.http.clone(), channel)
    }

    fn send(&mut self) -> Task<Message> {
        let Some(channel) = self.channel.clone() else {
            return Task::none();
        };
        let typed = self.draft.trim().to_owned();
        if typed.is_empty() || !self.store.can_send(&channel) {
            return Task::none();
        }
        let content = emoji::expand_shortcodes(&typed, |name| {
            self.store
                .usable_emoji(name, &channel)
                .map(GuildEmoji::markup)
        });
        // Checked after expanding, since `<:name:id>` is longer than `:name:`.
        if content.chars().count() > MAX_MESSAGE_CHARS {
            self.notice = Some(format!(
                "Messages can be at most {MAX_MESSAGE_CHARS} characters."
            ));
            return Task::none();
        }
        self.draft.clear();
        self.typing_sent = None;
        // What the user typed, to put back if sending fails.
        self.pending = Some(typed);
        Task::batch([
            tasks::send_message(self.http.clone(), channel, content),
            scroll_to_newest(),
        ])
    }

    pub fn view<'a>(&'a self, tokens: &'a Tokens) -> Element<'a, Message> {
        row![
            self.server_rail(tokens),
            self.sidebar(tokens),
            self.main_area(tokens)
        ]
        .into()
    }

    fn server_rail<'a>(&'a self, tokens: &'a Tokens) -> Element<'a, Message> {
        let c = tokens.colors;
        let s = tokens.shape;
        let icon = |label: String,
                    picture: Option<Handle>,
                    name: String,
                    selected: bool,
                    on_press: Msg| {
            let face: Element<'a, Message> = match picture {
                // Round normally, rounded square when selected, like the
                // initials buttons.
                Some(handle) => image(handle)
                    .width(s.server_icon)
                    .height(s.server_icon)
                    .border_radius(if selected {
                        s.radius * 2.0
                    } else {
                        s.server_icon / 2.0
                    })
                    .into(),
                None => center(text(label).size(tokens.text.small).font(BOLD)).into(),
            };
            tooltip(
                button(face)
                    .width(s.server_icon)
                    .height(s.server_icon)
                    .padding(0)
                    .style(theme::server_button(c, s.server_icon, s.radius, selected))
                    .on_press(Message::Chat(on_press)),
                container(text(name).color(c.text_strong))
                    .padding([6, 10])
                    .style(theme::rounded_panel(c.rail, c.text_strong, s.radius)),
                Position::Right,
            )
        };

        let mut rail = Column::new()
            .spacing(8)
            .padding([12, 0])
            .align_x(Center)
            .width(Fill);
        rail = rail.push(icon(
            "DM".into(),
            None,
            "Direct Messages".into(),
            self.guild.is_none(),
            Msg::SelectHome,
        ));
        rail = rail.push(
            container(Space::new().width(32).height(2))
                .style(theme::rounded_panel(c.selected, c.text, 1.0)),
        );
        for guild in self.store.guilds() {
            let name = clean(&guild.name).into_owned();
            let picture = guild
                .icon
                .as_deref()
                .and_then(|hash| cdn::guild_icon_url(&guild.id, hash, ICON_FETCH))
                .and_then(|url| self.images.get(&url).cloned());
            rail = rail.push(icon(
                initials(&name),
                picture,
                name,
                self.guild.as_deref() == Some(guild.id.as_str()),
                Msg::SelectGuild(guild.id.clone()),
            ));
        }

        container(scrollable(rail).height(Fill))
            .width(s.rail_width)
            .height(Fill)
            .style(theme::panel(c.rail, c.text))
            .into()
    }

    fn sidebar<'a>(&'a self, tokens: &'a Tokens) -> Element<'a, Message> {
        let c = tokens.colors;
        let s = tokens.shape;
        let title = match &self.guild {
            Some(id) => self
                .store
                .guild(id)
                .map(|g| clean(&g.name).into_owned())
                .unwrap_or_default(),
            None => "Direct Messages".to_owned(),
        };
        let header = container(
            text(title)
                .size(tokens.text.header)
                .font(BOLD)
                .color(c.text_strong),
        )
        .padding([14, 16])
        .width(Fill);

        let list = match &self.guild {
            Some(guild) => self.guild_channel_list(guild, tokens),
            None => self.dm_list(tokens),
        };

        container(
            column![
                header,
                scrollable(list).height(Fill),
                self.user_panel(tokens)
            ]
            .height(Fill),
        )
        .width(s.sidebar_width)
        .height(Fill)
        .style(theme::panel(c.sidebar, c.text))
        .into()
    }

    fn channel_button<'a>(
        &self,
        tokens: &'a Tokens,
        prefix: &'static str,
        label: String,
        id: &DiscordId,
    ) -> Element<'a, Message> {
        let c = tokens.colors;
        let selected = self.channel.as_ref() == Some(id);
        button(
            row![
                text(prefix).color(c.text_muted).size(tokens.text.small),
                text(label).size(tokens.text.size)
            ]
            .spacing(8)
            .align_y(Center),
        )
        .width(Fill)
        .padding([6, 8])
        .style(theme::nav_button(c, tokens.shape.radius / 2.0, selected))
        .on_press(Message::Chat(Msg::SelectChannel(id.clone())))
        .into()
    }

    fn guild_channel_list<'a>(&'a self, guild: &str, tokens: &'a Tokens) -> Element<'a, Message> {
        let c = tokens.colors;
        let channels = self.store.guild_channels(guild);
        let mut list = Column::new().spacing(2).padding([0, 8]);
        for (i, channel) in channels.iter().enumerate() {
            match channel.kind {
                ChannelKind::Category => {
                    let has_visible = channels[i + 1..]
                        .iter()
                        .take_while(|c| c.kind != ChannelKind::Category)
                        .any(|c| self.store.can_view(&c.id));
                    if has_visible {
                        list = list.push(
                            container(
                                text(clean(&channel.label()).to_uppercase())
                                    .size(tokens.text.small - 1.0)
                                    .font(BOLD)
                                    .color(c.text_muted),
                            )
                            .padding([12, 4]),
                        );
                    }
                }
                _ if !self.store.can_view(&channel.id) => {}
                ChannelKind::GuildVoice | ChannelKind::Stage => {
                    list = list.push(self.channel_button(
                        tokens,
                        "vc",
                        clean(&channel.label()).into_owned(),
                        &channel.id,
                    ));
                    for name in self.voice_member_names(channel) {
                        list = list.push(
                            container(text(name).size(tokens.text.small).color(c.text_muted))
                                .padding([1, 36]),
                        );
                    }
                }
                kind if kind.is_text() => {
                    list = list.push(self.channel_button(
                        tokens,
                        "#",
                        clean(&channel.label()).into_owned(),
                        &channel.id,
                    ));
                }
                _ => {}
            }
        }
        list.into()
    }

    fn dm_list<'a>(&'a self, tokens: &'a Tokens) -> Element<'a, Message> {
        let mut list = Column::new().spacing(2).padding([0, 8]);
        for dm in self.store.dms() {
            list = list.push(self.channel_button(
                tokens,
                "@",
                clean(&dm.label()).into_owned(),
                &dm.id,
            ));
        }
        list.into()
    }

    fn voice_member_names(&self, channel: &Channel) -> Vec<String> {
        self.store
            .voice_members(&channel.id)
            .iter()
            .map(|state| {
                let user = state
                    .member
                    .as_ref()
                    .and_then(|m| m.user.as_ref())
                    .or_else(|| self.store.user(&state.user_id));
                let name =
                    user.map_or_else(|| state.user_id.clone(), |u| u.display_name().to_owned());
                let suffix = if state.self_deaf || state.deaf {
                    " (deafened)"
                } else if state.self_mute || state.mute {
                    " (muted)"
                } else {
                    ""
                };
                format!("{}{suffix}", clean(&name))
            })
            .collect()
    }

    fn user_panel<'a>(&'a self, tokens: &'a Tokens) -> Element<'a, Message> {
        let c = tokens.colors;
        let (status, color) = match &self.status {
            Status::Connecting => ("Connecting...".to_owned(), c.text_muted),
            Status::Online => ("Online".to_owned(), c.success),
            Status::Reconnecting(reason) => (format!("Reconnecting ({reason})"), c.warning),
            Status::Offline(reason) => (format!("Disconnected: {reason}"), c.danger),
        };
        container(
            row![
                column![
                    text(clean(self.me.display_name()).into_owned())
                        .font(BOLD)
                        .size(tokens.text.small)
                        .color(c.text_strong),
                    text(status).size(tokens.text.small - 1.0).color(color),
                ]
                .spacing(2)
                .width(Fill),
                button(text("Log out").size(tokens.text.small))
                    .style(theme::link_button(c))
                    .on_press(Message::Chat(Msg::Logout)),
            ]
            .align_y(Center),
        )
        .padding([10, 12])
        .width(Fill)
        .style(theme::panel(c.user_panel, c.text))
        .into()
    }

    fn main_area<'a>(&'a self, tokens: &'a Tokens) -> Element<'a, Message> {
        let c = tokens.colors;
        let mut area = Column::new().width(Fill).height(Fill);

        let channel = self
            .channel
            .as_deref()
            .and_then(|id| self.store.channel(id));
        if let Some(channel) = channel {
            let prefix = match channel.kind {
                ChannelKind::Dm | ChannelKind::GroupDm => "@",
                ChannelKind::GuildVoice | ChannelKind::Stage => "vc",
                _ => "#",
            };
            area = area.push(
                container(
                    row![
                        text(prefix).color(c.text_muted),
                        text(clean(&channel.label()).into_owned())
                            .font(BOLD)
                            .size(tokens.text.header)
                            .color(c.text_strong),
                    ]
                    .spacing(8)
                    .align_y(Center),
                )
                .padding([14, 16])
                .width(Fill),
            );
        }

        if let Some(url) = &self.confirm_link {
            area = area.push(
                container(
                    container(
                        column![
                            text("A link's text can hide where it really goes. This one opens:")
                                .size(tokens.text.small)
                                .color(c.text_muted),
                            text(clean(url).into_owned())
                                .font(Font::MONOSPACE)
                                .size(tokens.text.small)
                                .color(c.text_strong),
                            row![
                                button(text("Open link").size(tokens.text.small))
                                    .padding([6, 12])
                                    .style(theme::primary_button(c, tokens.shape.radius))
                                    .on_press(Message::Chat(Msg::OpenConfirmedLink)),
                                button(text("Cancel").size(tokens.text.small))
                                    .padding([6, 12])
                                    .style(theme::link_button(c))
                                    .on_press(Message::Chat(Msg::CancelLink)),
                            ]
                            .spacing(8),
                        ]
                        .spacing(6),
                    )
                    .padding([10, 12])
                    .width(Fill)
                    .style(theme::rounded_panel(
                        c.sidebar,
                        c.text,
                        tokens.shape.radius,
                    )),
                )
                .padding([0, 16]),
            );
        }

        if let Some(notice) = &self.notice {
            area = area.push(
                container(
                    container(
                        row![
                            text(clean(notice).into_owned())
                                .size(tokens.text.small)
                                .color(c.accent_text)
                                .width(Fill),
                            button(text("Dismiss").size(tokens.text.small))
                                .style(theme::link_button(c))
                                .on_press(Message::Chat(Msg::DismissNotice)),
                        ]
                        .align_y(Center),
                    )
                    .padding([8, 12])
                    .style(theme::rounded_panel(
                        c.danger,
                        c.accent_text,
                        tokens.shape.radius,
                    )),
                )
                .padding([0, 16]),
            );
        }

        let body: Element<'a, Message> = match channel {
            None => center(
                text(
                    if self.store.guilds().next().is_none() && self.store.dms().is_empty() {
                        "Loading your servers..."
                    } else {
                        "Pick a channel to start chatting."
                    },
                )
                .color(c.text_muted),
            )
            .into(),
            Some(channel) if !channel.kind.is_text() => self.voice_view(channel, tokens),
            Some(channel) => self.text_channel_view(channel, tokens),
        };
        area = area.push(body);

        container(area)
            .width(Fill)
            .height(Fill)
            .style(theme::panel(c.chat, c.text))
            .into()
    }

    fn voice_view<'a>(&'a self, channel: &Channel, tokens: &'a Tokens) -> Element<'a, Message> {
        let c = tokens.colors;
        let members = self.voice_member_names(channel);
        let mut col = column![].spacing(8).align_x(Center);
        if members.is_empty() {
            col = col.push(text("Nobody is in this voice channel.").color(c.text_muted));
        } else {
            col = col.push(text("In the call:").color(c.text_muted));
            for name in members {
                col = col.push(text(name).color(c.text));
            }
        }
        col = col.push(
            text("Joining voice isn't supported yet.")
                .size(tokens.text.small)
                .color(c.text_muted),
        );
        center(col).into()
    }

    fn text_channel_view<'a>(
        &'a self,
        channel: &Channel,
        tokens: &'a Tokens,
    ) -> Element<'a, Message> {
        let c = tokens.colors;
        let s = tokens.shape;
        let all: Vec<&ChatMessage> = self.store.messages(&channel.id).collect();
        let start = all.len().saturating_sub(self.shown);

        // Keyed by message id so iced keeps each message's laid-out text when
        // older messages are added above it, instead of redoing all of them.
        let mut list = keyed_column(std::iter::empty())
            .spacing(2)
            .padding([8, 16])
            .width(Fill);
        if start == 0 && self.exhausted.contains(&channel.id) {
            list = list.push(
                HEADER_KEY,
                container(
                    text(format!(
                        "This is the beginning of {}.",
                        clean(&channel.label())
                    ))
                    .color(c.text_muted),
                )
                .padding([16, 0]),
            );
        } else if self.loading_older {
            list = list.push(
                HEADER_KEY,
                container(text("Loading older messages...").color(c.text_muted)).padding([16, 0]),
            );
        }
        let mut previous = start.checked_sub(1).map(|i| all[i]);
        for message in &all[start..] {
            let key = message.id.parse().unwrap_or(HEADER_KEY);
            let body = self.message_body(message, channel.guild_id.as_deref(), tokens);
            list = list.push(
                key,
                message_view(message, previous, body, &self.images, tokens),
            );
            previous = Some(message);
        }

        let messages = scrollable(list)
            .id(Id::new(MESSAGES))
            .anchor_bottom()
            .on_scroll(|viewport| Message::Chat(Msg::Scrolled(viewport)))
            .height(Fill)
            .width(Fill);

        let typing = container(
            text(typing_text(self.typing.get(&channel.id)))
                .size(tokens.text.small)
                .color(c.text_muted),
        )
        .padding([2, 16])
        .height(22);

        let input: Element<'a, Message> = if self.store.can_send(&channel.id) {
            text_input(&format!("Message {}", clean(&channel.label())), &self.draft)
                .on_input(|value| Message::Chat(Msg::DraftChanged(value)))
                .on_submit(Message::Chat(Msg::Send))
                .padding(12)
                .size(tokens.text.size)
                .style(theme::input(c, s.radius))
                .into()
        } else {
            container(
                text("You don't have permission to send messages in this channel.")
                    .color(c.text_muted),
            )
            .padding(12)
            .width(Fill)
            .style(theme::rounded_panel(c.input, c.text_muted, s.radius))
            .into()
        };

        column![
            messages,
            typing,
            container(input).padding(iced::Padding {
                top: 0.0,
                right: 16.0,
                bottom: 16.0,
                left: 16.0,
            })
        ]
        .height(Fill)
        .into()
    }
}

fn message_view<'a>(
    message: &'a ChatMessage,
    previous: Option<&ChatMessage>,
    body: Option<Element<'a, Message>>,
    images: &Images,
    tokens: &'a Tokens,
) -> Element<'a, Message> {
    let c = tokens.colors;
    let sent = parse_time(&message.timestamp);
    let grouped = previous.is_some_and(|p| {
        p.author.id == message.author.id && close_in_time(&p.timestamp, &message.timestamp)
    });

    let mut col = Column::new().spacing(2).width(Fill);
    if !grouped {
        col = col.push(
            row![
                text(clean(message.author.display_name()).into_owned())
                    .font(BOLD)
                    .color(c.text_strong),
                text(sent.map(format_time).unwrap_or_default())
                    .size(tokens.text.small - 1.0)
                    .color(c.text_muted),
            ]
            .spacing(8)
            .align_y(Center),
        );
    }
    if let Some(body) = body {
        col = col.push(body);
    }
    if message.edited_timestamp.is_some() {
        col = col.push(
            text("(edited)")
                .size(tokens.text.small - 2.0)
                .color(c.text_muted),
        );
    }
    for attachment in &message.attachments {
        col = col.push(attachment_view(attachment, &message.id, images, tokens));
    }
    if !message.reactions.is_empty() {
        let mut reactions = row![].spacing(4);
        for reaction in &message.reactions {
            let emoji: Element<'a, Message> = match reaction
                .emoji
                .id
                .as_deref()
                .and_then(|id| cdn::emoji_url(id, EMOJI_SIZE))
                .and_then(|url| images.get(&url).cloned())
            {
                Some(handle) => image(handle).width(16).height(16).into(),
                None => text(clean(reaction.emoji.label()).into_owned())
                    .size(tokens.text.small)
                    .into(),
            };
            reactions = reactions.push(
                container(
                    row![
                        emoji,
                        text(reaction.count.to_string()).size(tokens.text.small)
                    ]
                    .spacing(4)
                    .align_y(Center),
                )
                .padding([2, 8])
                .style(theme::rounded_panel(
                    if reaction.me { c.selected } else { c.input },
                    c.text,
                    tokens.shape.radius,
                )),
            );
        }
        col = col.push(reactions);
    }

    // Grouped messages line up with the text of the first one.
    let side: Element<'a, Message> = if grouped {
        Space::new().width(AVATAR).into()
    } else {
        avatar(&message.author, images, tokens)
    };
    container(row![side, col].spacing(12))
        .padding(iced::Padding {
            top: if grouped { 0.0 } else { 12.0 },
            ..iced::Padding::ZERO
        })
        .width(Fill)
        .into()
}

fn avatar<'a>(user: &User, images: &Images, tokens: &'a Tokens) -> Element<'a, Message> {
    let c = tokens.colors;
    match images.get(&cdn::avatar_url(user, AVATAR_FETCH)) {
        Some(handle) => image(handle.clone())
            .width(AVATAR)
            .height(AVATAR)
            .border_radius(AVATAR / 2.0)
            .into(),
        // Same size as the real thing, so nothing moves when it loads.
        None => container(Space::new().width(AVATAR).height(AVATAR))
            .style(theme::rounded_panel(c.input, c.text, AVATAR / 2.0))
            .into(),
    }
}

fn attachment_view<'a>(
    attachment: &Attachment,
    message_id: &str,
    images: &Images,
    tokens: &'a Tokens,
) -> Element<'a, Message> {
    let c = tokens.colors;
    let open = Message::Chat(Msg::LinkClicked {
        message_id: message_id.to_owned(),
        link: rich::Link::Url {
            url: attachment.url.clone(),
            masked: false,
        },
    });
    if let (true, Some(url), Some(w), Some(h)) = (
        cdn::is_image(attachment),
        cdn::preview_url(attachment),
        attachment.width,
        attachment.height,
    ) {
        let (width, height) = cdn::preview_size(w, h);
        // The size is known from the message, so the space is reserved before
        // the image arrives and the list doesn't jump.
        let (width, height) = (width as f32, height as f32);
        let preview: Element<'a, Message> = match images.get(&url) {
            Some(handle) => image(handle.clone())
                .width(width)
                .height(height)
                .border_radius(tokens.shape.radius / 2.0)
                .into(),
            None => container(Space::new().width(width).height(height))
                .style(theme::rounded_panel(
                    c.rail,
                    c.text_muted,
                    tokens.shape.radius / 2.0,
                ))
                .into(),
        };
        return button(preview)
            .padding(0)
            .style(theme::link_button(c))
            .on_press(open)
            .into();
    }
    button(
        text(format!(
            "{} ({})",
            clean(&attachment.filename),
            format_size(attachment.size)
        ))
        .size(tokens.text.small),
    )
    .padding([6, 10])
    .style(theme::nav_button(c, tokens.shape.radius / 2.0, false))
    .on_press(open)
    .into()
}

fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    // Precision loss only matters past 2^53 bytes.
    let bytes = bytes as f64;
    if bytes < KB {
        format!("{bytes} B")
    } else if bytes < KB * KB {
        format!("{:.1} KB", bytes / KB)
    } else {
        format!("{:.1} MB", bytes / (KB * KB))
    }
}

/// Jumps to the newest message. The list is anchored to the bottom, and iced
/// measures offsets from the anchor, so the newest end is offset zero (START),
/// not END.
fn scroll_to_newest() -> Task<Message> {
    operation::snap_to(Id::new(MESSAGES), RelativeOffset::START)
}

/// The reason comes from Discord's close frame, so it's cleaned like any other
/// text from Discord.
fn reconnect_text(reason: &str, delay: Duration) -> String {
    format!("{}, retrying in {}s", clean(reason), delay.as_secs().max(1))
}

fn parse_time(timestamp: &str) -> Option<Zoned> {
    let timestamp: Timestamp = timestamp.parse().ok()?;
    Some(timestamp.to_zoned(TimeZone::system()))
}

/// Whether two messages were sent close enough together to be grouped.
fn close_in_time(earlier: &str, later: &str) -> bool {
    match (earlier.parse::<Timestamp>(), later.parse::<Timestamp>()) {
        (Ok(a), Ok(b)) => b.as_second() - a.as_second() < GROUP_WINDOW_SECS,
        _ => false,
    }
}

fn format_time(time: Zoned) -> String {
    if time.date() == Zoned::now().date() {
        format!("Today at {}", time.strftime("%H:%M"))
    } else {
        time.strftime("%Y-%m-%d %H:%M").to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Jumbo {
    Custom { id: DiscordId, name: String },
    Unicode(String),
}

/// The emoji of a message that is nothing but emoji (custom or normal) and
/// spaces. Discord shows those big; anything else renders as text.
fn jumbo_emoji(blocks: &[Block]) -> Option<Vec<Jumbo>> {
    let [Block::Text(spans)] = blocks else {
        return None;
    };
    let mut emoji = Vec::new();
    for span in spans {
        // Emoji in code or behind a spoiler aren't enlarged.
        if span.style.code || span.style.spoiler.is_some() {
            return None;
        }
        match &span.kind {
            SpanKind::Emoji { id, name, .. } => emoji.push(Jumbo::Custom {
                id: id.clone(),
                name: name.clone(),
            }),
            SpanKind::Text => emoji.extend(
                emoji::only_emoji(&span.text)?
                    .into_iter()
                    .map(|e| Jumbo::Unicode(e.to_owned())),
            ),
            _ => return None,
        }
    }
    (!emoji.is_empty() && emoji.len() <= MAX_JUMBO).then_some(emoji)
}

/// Up to three letters for a server icon, like Discord does for servers
/// without an icon.
fn initials(name: &str) -> String {
    let letters: String = name
        .split_whitespace()
        .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()))
        .take(3)
        .collect();
    if letters.is_empty() {
        "?".to_owned()
    } else {
        letters
    }
}

fn typing_text(typists: Option<&Vec<(DiscordId, String, Instant)>>) -> String {
    let names: Vec<String> = typists
        .into_iter()
        .flatten()
        .map(|(_, name, _)| clean(name).into_owned())
        .collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => format!("{one} is typing..."),
        [a, b] => format!("{a} and {b} are typing..."),
        [a, b, c] => format!("{a}, {b} and {c} are typing..."),
        _ => "Several people are typing...".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_discord_timestamps() {
        // Discord sends microseconds and an explicit offset.
        assert!(parse_time("2025-01-31T18:04:12.345000+00:00").is_some());
        assert!(parse_time("2025-01-31T18:04:12+00:00").is_some());
        assert!(parse_time("not a time").is_none());
    }

    #[test]
    fn groups_messages_within_seven_minutes() {
        let base = "2025-01-31T18:00:00.000000+00:00";
        assert!(close_in_time(base, "2025-01-31T18:06:59.000000+00:00"));
        assert!(!close_in_time(base, "2025-01-31T18:07:00.000000+00:00"));
        assert!(!close_in_time(base, "garbage"));
    }

    #[test]
    fn emoji_only_messages_are_jumbo() {
        let custom = |id: &str, name: &str| Jumbo::Custom {
            id: id.into(),
            name: name.into(),
        };
        let only = markdown::parse("<:blob:1> <a:wave:2>");
        assert_eq!(
            jumbo_emoji(&only).unwrap(),
            [custom("1", "blob"), custom("2", "wave")]
        );
        let sob = "\u{1F62D}";
        assert_eq!(
            jumbo_emoji(&markdown::parse(sob)).unwrap(),
            [Jumbo::Unicode(sob.into())]
        );
        assert_eq!(
            jumbo_emoji(&markdown::parse(&format!("{sob} <:blob:1>"))).unwrap(),
            [Jumbo::Unicode(sob.into()), custom("1", "blob")]
        );
        for not_jumbo in [
            format!("hi {sob}"),
            format!("`{sob}`"),
            format!("||{sob}||"),
        ] {
            assert!(
                jumbo_emoji(&markdown::parse(&not_jumbo)).is_none(),
                "{not_jumbo:?}"
            );
        }
        assert!(jumbo_emoji(&markdown::parse("hi <:blob:1>")).is_none());
        assert!(jumbo_emoji(&markdown::parse("**<:blob:1>** plain")).is_none());
        let too_many = "<:a:1>".repeat(MAX_JUMBO + 1);
        assert!(jumbo_emoji(&markdown::parse(&too_many)).is_none());
    }

    #[test]
    fn file_sizes() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(5 * 1024 * 1024), "5.0 MB");
    }

    #[test]
    fn initials_from_words() {
        assert_eq!(initials("Rust Programming Language"), "RPL");
        assert_eq!(initials("my cool server here"), "mcs");
        assert_eq!(initials("  --  "), "?");
        assert_eq!(initials("(Gaming) Club"), "GC");
    }

    #[test]
    fn reconnect_reason_is_cleaned() {
        let text = reconnect_text("closed\u{1b}[2J\u{202E}", Duration::from_millis(400));
        assert_eq!(text, "closed[2J, retrying in 1s");
    }

    #[test]
    fn typing_sentences() {
        let entry = |name: &str| ("1".to_owned(), name.to_owned(), Instant::now());
        assert_eq!(typing_text(None), "");
        assert_eq!(typing_text(Some(&vec![entry("a")])), "a is typing...");
        assert_eq!(
            typing_text(Some(&vec![entry("a"), entry("b")])),
            "a and b are typing..."
        );
        let many = vec![entry("a"), entry("b"), entry("c"), entry("d")];
        assert_eq!(typing_text(Some(&many)), "Several people are typing...");
    }
}
