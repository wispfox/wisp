//! The main screen: server rail, channel sidebar, messages and the input box.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::task::{self, Task};
use iced::widget::image::Handle;
use iced::widget::operation::RelativeOffset;
use iced::widget::scrollable::{Anchor, Viewport};
use iced::widget::tooltip::Position;
use iced::widget::{
    button, center, column, container, image, keyed_column, mouse_area, operation, row, scrollable,
    stack, text, text_input, tooltip, Column, Id, Space,
};
use iced::{Center, Color, Element, Fill, Font, Length, Subscription};
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use wisp_core::cdn::{self, Cdn};
use wisp_core::emoji;
use wisp_core::gateway::{Event, GatewayHandle};
use wisp_core::http::Http;
use wisp_core::markdown::{self, Block, SpanKind};
use wisp_core::model::{
    Attachment, Channel, ChannelKind, GuildEmoji, Id as DiscordId, Message as ChatMessage, User,
    VoiceState,
};
use wisp_core::permissions::Permissions;
use wisp_core::store::Store;
use wisp_core::text::clean;
use wisp_core::upload::{self, Upload};
use wisp_core::Error;

use crate::app::Message;
use crate::embed;
use crate::icons::{self, Icon};
use crate::images::Images;
use crate::picker;
use crate::rich;
use crate::suggest;
use crate::tasks::{self, Session, PAGE_SIZE};
use crate::theme::{self, Tokens, Variant};

/// Messages rendered at once. Scrolling to the top shows more, so long
/// channels don't lay out thousands of messages.
const SHOWN_STEP: usize = 50;
/// Avatar size on screen, and the size fetched (sharper on high-DPI screens).
const AVATAR: f32 = 40.0;
pub(crate) const AVATAR_FETCH: u16 = 80;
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
const COMPOSER: &str = "composer";
/// Minimum time between showing or loading another page of older messages.
const PAGE_COOLDOWN: Duration = Duration::from_millis(300);

/// Message id to the content it was parsed from and the result.
type MarkdownCache = RefCell<HashMap<DiscordId, (String, Rc<Vec<Block>>)>>;
/// (channel, draft, suggestions).
type SuggestionCache = RefCell<Option<(DiscordId, String, Rc<Vec<suggest::Suggestion>>)>>;

use crate::theme::BOLD;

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
    /// A send finished. Carries what the user typed and where, so a failed
    /// send is put back only into the channel it was meant for (#7).
    Sent {
        channel: DiscordId,
        typed: String,
        files: Vec<Upload>,
        result: Result<(), String>,
    },
    /// Open the file dialog to attach files.
    PickFiles,
    /// Files picked in the dialog or dropped on the window.
    FilesChosen(Vec<PathBuf>),
    RemoveAttachment(usize),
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
    TogglePicker,
    HoverRail {
        key: String,
        inside: bool,
    },
    HoverMessage {
        id: DiscordId,
        inside: bool,
    },
    ToggleCategory(DiscordId),
    OpenSettings,
    CloseSettings,
    /// Picked in Settings, Appearance. Handled by the app, which owns the
    /// theme.
    SetStyle(theme::Variant),
    PickerSearch(String),
    PickerTab(picker::Tab),
    PickEmoji(picker::Choice),
    PickerHover(picker::Choice),
    PickerScrolled(Viewport),
    AcceptSuggestion(suggest::Suggestion),
    /// A key the window listens for, see [`key_pressed`].
    Key(KeyPress),
    /// Enter in the emoji picker's search box.
    PickerSubmit,
    Logout,
}

#[derive(Debug, Clone, PartialEq)]
pub enum KeyPress {
    Tab,
    Escape,
    Arrow(picker::Arrow),
    /// Text typed while no input had focus.
    Text(String),
}

pub enum Outcome {
    Task(Task<Message>),
    /// Back to the login screen, forgetting the saved token.
    Leave {
        error: Option<String>,
    },
    /// The look was changed in Settings: save it and reload the theme.
    Style(theme::Variant),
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
    shown: usize,
    /// Channels whose latest messages were fetched this session.
    loaded: HashSet<DiscordId>,
    /// Channels where scrolling back reached the first message.
    exhausted: HashSet<DiscordId>,
    /// The channel an older page is being fetched for. One at a time, and it
    /// survives switching channels so a late reply isn't fetched twice (#7).
    loading_older: Option<DiscordId>,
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
    /// The suggestions for the current channel and draft, see
    /// [`Chat::suggestions`].
    suggestion_cache: SuggestionCache,
    images: Images,
    picker: picker::Picker,
    /// The `:` suggestion Tab or Enter takes, moved with the arrow keys.
    suggestion: usize,
    /// Mentions picked from the suggestions, by the label put in the draft,
    /// to send as their markup.
    mentions: HashMap<String, String>,
    /// Files waiting to be sent with the next message.
    attachments: Vec<Upload>,
    /// Sends with files still going, for the "Uploading" line.
    uploading: usize,
    /// Server rail entry (guild id or "home") and message under the mouse.
    hovered_rail: Option<String>,
    hovered_message: Option<DiscordId>,
    /// Categories folded shut in the channel list.
    collapsed: HashSet<DiscordId>,
    /// The settings page covers the window while open, like Discord's.
    settings_open: bool,
    /// The look picked in Settings, and whether a `theme.toml` overrides it.
    style: theme::Variant,
    custom_theme: bool,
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
            shown: SHOWN_STEP,
            loaded: HashSet::new(),
            exhausted: HashSet::new(),
            loading_older: None,
            last_page: None,
            typing: HashMap::new(),
            typing_sent: None,
            notice: None,
            confirm_link: None,
            revealed: HashSet::new(),
            markdown: RefCell::new(HashMap::new()),
            suggestion_cache: RefCell::new(None),
            // Only fails if the TLS backend can't start, and Http::new above
            // already started the same one.
            picker: picker::Picker::default(),
            suggestion: 0,
            mentions: HashMap::new(),
            attachments: Vec::new(),
            uploading: 0,
            hovered_rail: None,
            hovered_message: None,
            collapsed: HashSet::new(),
            settings_open: false,
            style: theme::Variant::default(),
            custom_theme: false,
            images: Images::new(Cdn::new().expect("TLS was already initialised")),
        };
        (chat, task)
    }

    pub fn notify(&mut self, notice: String) {
        self.notice = Some(notice);
    }

    /// What Settings shows as the picked look, and whether a `theme.toml`
    /// is overriding it.
    pub fn set_appearance(&mut self, style: theme::Variant, custom_theme: bool) {
        self.style = style;
        self.custom_theme = custom_theme;
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let tab = iced::event::listen_with(key_pressed);
        if self.typing.is_empty() {
            tab
        } else {
            Subscription::batch([
                tab,
                iced::time::every(Duration::from_secs(1)).map(|_| Message::Chat(Msg::Tick)),
            ])
        }
    }

    /// What's suggested above the message box. Built once per channel and
    /// draft: the view, key handling and image loading all ask, and `@`
    /// suggestions walk recent messages.
    fn suggestions(&self) -> Rc<Vec<suggest::Suggestion>> {
        let Some(channel) = self.channel.as_deref() else {
            return Rc::default();
        };
        if let Some((cached_channel, draft, list)) = &*self.suggestion_cache.borrow() {
            if cached_channel == channel && *draft == self.draft {
                return Rc::clone(list);
            }
        }
        let list = Rc::new(suggest::suggestions(&self.store, channel, &self.draft));
        *self.suggestion_cache.borrow_mut() =
            Some((channel.to_owned(), self.draft.clone(), Rc::clone(&list)));
        list
    }

    /// Replaces the `:query` being typed with the highlighted suggestion, if
    /// there is one, and puts the cursor after it.
    fn complete_suggestion(&mut self) -> Option<Task<Message>> {
        let suggestions = self.suggestions();
        let choice = suggestions
            .get(self.suggestion)
            .or_else(|| suggestions.first())?
            .clone();
        Some(self.accept_suggestion(&choice))
    }

    fn accept_suggestion(&mut self, suggestion: &suggest::Suggestion) -> Task<Message> {
        let (draft, picked) = suggest::accept(&self.draft, suggestion);
        self.draft = draft;
        if let Some((label, markup)) = picked {
            self.mentions.insert(label, markup);
        }
        self.suggestion = 0;
        focus_composer()
    }

    fn on_key(&mut self, press: KeyPress) -> Task<Message> {
        if self.settings_open {
            return match press {
                KeyPress::Escape => {
                    self.settings_open = false;
                    focus_composer()
                }
                _ => Task::none(),
            };
        }
        let Some(channel) = self.channel.clone() else {
            return Task::none();
        };
        if self.picker.open {
            return match press {
                KeyPress::Arrow(arrow) => {
                    picker::move_cursor(&self.store, &channel, &mut self.picker, arrow)
                }
                KeyPress::Escape => {
                    self.picker.open = false;
                    focus_composer()
                }
                KeyPress::Tab | KeyPress::Text(_) => Task::none(),
            };
        }
        let suggestions = self.suggestions().len();
        match press {
            KeyPress::Tab => self.complete_suggestion().unwrap_or_else(Task::none),
            KeyPress::Arrow(arrow) if suggestions > 0 => {
                let current = self.suggestion.min(suggestions - 1);
                self.suggestion = match arrow {
                    picker::Arrow::Up => (current + suggestions - 1) % suggestions,
                    picker::Arrow::Down => (current + 1) % suggestions,
                    picker::Arrow::Left | picker::Arrow::Right => current,
                };
                Task::none()
            }
            // Typing while nothing has focus goes to the message box.
            KeyPress::Text(text)
                if self.store.can_send(&channel)
                    && self
                        .store
                        .channel(&channel)
                        .is_some_and(|c| c.kind.is_text()) =>
            {
                self.draft.push_str(&text);
                self.suggestion = 0;
                Task::batch([focus_composer(), self.maybe_send_typing()])
            }
            _ => Task::none(),
        }
    }

    pub fn update(&mut self, msg: Msg) -> Outcome {
        // Hovering, the typing timer and finished downloads can't change
        // which images are on screen, and they're by far the most frequent
        // messages, so they skip the walk over every shown message.
        let may_show_images = !matches!(
            msg,
            Msg::HoverMessage { .. }
                | Msg::HoverRail { .. }
                | Msg::PickerHover(_)
                | Msg::Tick
                | Msg::ImageLoaded { .. }
        );
        match self.handle(msg) {
            Outcome::Task(task) => {
                if may_show_images {
                    self.want_images();
                }
                Outcome::Task(Task::batch([task, self.images.pump()]))
            }
            other => other,
        }
    }

    fn handle(&mut self, msg: Msg) -> Outcome {
        let task = match msg {
            Msg::ImageLoaded { url, result } => {
                self.images.loaded(url, result);
                Task::none()
            }
            // An exit can arrive after the next entry's enter, so it only
            // clears what it set.
            Msg::HoverRail { key, inside } => {
                if inside {
                    self.hovered_rail = Some(key);
                } else if self.hovered_rail.as_ref() == Some(&key) {
                    self.hovered_rail = None;
                }
                Task::none()
            }
            Msg::HoverMessage { id, inside } => {
                if inside {
                    self.hovered_message = Some(id);
                } else if self.hovered_message.as_ref() == Some(&id) {
                    self.hovered_message = None;
                }
                Task::none()
            }
            Msg::ToggleCategory(id) => {
                if !self.collapsed.remove(&id) {
                    self.collapsed.insert(id);
                }
                Task::none()
            }
            Msg::OpenSettings => {
                self.settings_open = true;
                self.picker.open = false;
                Task::none()
            }
            Msg::CloseSettings => {
                self.settings_open = false;
                focus_composer()
            }
            Msg::SetStyle(style) => {
                self.style = style;
                return Outcome::Style(style);
            }
            Msg::TogglePicker => {
                self.picker.open = !self.picker.open;
                self.picker.search.clear();
                self.picker.cursor = None;
                // A reopened picker starts at the top, like a fresh list.
                self.picker.offset = 0.0;
                // Typing goes to the search while it's open, like Discord.
                if self.picker.open {
                    operation::focus(Id::new(picker::SEARCH))
                } else {
                    focus_composer()
                }
            }
            Msg::PickerSearch(value) => {
                self.picker.search = value;
                picker::reset_scroll(&mut self.picker)
            }
            Msg::PickerTab(tab) => match self.channel.clone() {
                Some(channel) => picker::jump_to(&self.store, &channel, &mut self.picker, tab),
                None => Task::none(),
            },
            Msg::PickerScrolled(viewport) => {
                picker::scrolled(&mut self.picker, viewport);
                Task::none()
            }
            Msg::PickerHover(choice) => {
                self.picker.hovered = Some(choice);
                Task::none()
            }
            Msg::PickEmoji(choice) => {
                self.draft.push_str(&choice.text());
                self.picker.open = false;
                focus_composer()
            }
            Msg::AcceptSuggestion(suggestion) => self.accept_suggestion(&suggestion),
            Msg::Key(press) => self.on_key(press),
            Msg::PickerSubmit => {
                match self
                    .channel
                    .as_deref()
                    .and_then(|channel| picker::chosen(&self.store, channel, &self.picker))
                {
                    Some(choice) => {
                        self.draft.push_str(&choice.text());
                        self.picker.open = false;
                        focus_composer()
                    }
                    None => Task::none(),
                }
            }
            Msg::GatewayStarted(handle) => {
                self.gateway = Some(handle);
                Task::none()
            }
            Msg::Gateway(event) => {
                // New people, roles or channels can change the suggestions.
                self.suggestion_cache.replace(None);
                return self.on_event(&event);
            }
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
                if older && self.loading_older.as_ref() == Some(&channel_id) {
                    self.loading_older = None;
                }
                match result {
                    Ok(history) => {
                        if older {
                            if history.len() < usize::from(PAGE_SIZE) {
                                self.exhausted.insert(channel_id.clone());
                            }
                            // Only grows the list on screen if it's still the one
                            // that asked.
                            if self.channel.as_ref() == Some(&channel_id) {
                                self.shown += history.len();
                            }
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
                self.suggestion = 0;
                self.maybe_send_typing()
            }
            Msg::PickFiles => {
                if self.can_attach() {
                    tasks::pick_files()
                } else {
                    Task::none()
                }
            }
            Msg::FilesChosen(paths) => {
                self.add_files(&paths);
                focus_composer()
            }
            Msg::RemoveAttachment(index) => {
                if index < self.attachments.len() {
                    self.attachments.remove(index);
                }
                focus_composer()
            }
            Msg::Send => self.send(),
            Msg::Sent {
                files,
                result: Ok(()),
                ..
            } => {
                if !files.is_empty() {
                    self.uploading = self.uploading.saturating_sub(1);
                }
                Task::none()
            }
            Msg::Sent {
                channel,
                typed,
                files,
                result: Err(err),
            } => {
                if !files.is_empty() {
                    self.uploading = self.uploading.saturating_sub(1);
                }
                if self.channel.as_ref() == Some(&channel) {
                    if self.draft.is_empty() {
                        self.draft = typed;
                    }
                    if self.attachments.is_empty() {
                        self.attachments = files;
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
        self.parsed_text(message.id.clone(), &message.content)
    }

    /// Parses markdown, cached under `key` (a message id, or a message id
    /// plus a suffix for its embeds) until the source changes.
    fn parsed_text(&self, key: String, source: &str) -> Rc<Vec<Block>> {
        let mut cache = self.markdown.borrow_mut();
        match cache.get(&key) {
            Some((cached, blocks)) if cached == source => Rc::clone(blocks),
            _ => {
                if cache.len() > MARKDOWN_CACHE_LIMIT {
                    cache.clear();
                }
                let blocks = Rc::new(markdown::parse(&clean(source)));
                cache.insert(key, (source.to_owned(), Rc::clone(&blocks)));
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
                for e in &message.embeds {
                    urls.extend(embed::media(e).urls());
                }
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
            urls.extend(picker::wanted_images(&self.store, channel, &self.picker));
            urls.extend(suggest::wanted_images(&self.suggestions()));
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
        // Avatars in the sidebar: yours, DM recipients and people in voice.
        urls.push(cdn::avatar_url(&self.me, AVATAR_FETCH));
        match self.guild.as_deref() {
            None => {
                for dm in self.store.dms() {
                    if let [only] = dm.recipients.as_slice() {
                        urls.push(cdn::avatar_url(only, AVATAR_FETCH));
                    }
                }
            }
            Some(guild) => {
                for channel in self.store.guild_channels(guild) {
                    for state in self.store.voice_members(&channel.id) {
                        let user = state
                            .member
                            .as_ref()
                            .and_then(|m| m.user.as_ref())
                            .or_else(|| self.store.user(&state.user_id));
                        if let Some(user) = user {
                            urls.push(cdn::avatar_url(user, AVATAR_FETCH));
                        }
                    }
                }
            }
        }
        for url in urls {
            self.images.want(url);
        }
    }

    /// The message's text and its embeds.
    fn message_body<'a>(
        &self,
        message: &ChatMessage,
        guild_id: Option<&str>,
        tokens: &'a Tokens,
    ) -> Option<Element<'a, Message>> {
        let text = self.message_text(message, guild_id, tokens);
        let visible: Vec<_> = message
            .embeds
            .iter()
            .enumerate()
            .filter(|(_, e)| embed::is_visible(e, &embed::media(e)))
            .collect();
        if visible.is_empty() {
            return text;
        }
        let rich = rich::Context {
            store: &self.store,
            tokens,
            guild_id,
            message_id: &message.id,
            revealed: &self.revealed,
        };
        let parse = |key: String, source: &str| self.parsed_text(key, source);
        let blocks = self.parsed(message);
        let visible_links = markdown::visible_links(&blocks);
        let ctx = embed::Context {
            rich: &rich,
            images: &self.images,
            parse: &parse,
            visible_links: &visible_links,
        };
        let mut col = Column::new().spacing(8).width(Fill).push(text);
        for (index, e) in visible {
            col = col.push(embed::view(e, index, &ctx));
        }
        Some(col.into())
    }

    fn message_text<'a>(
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
            self.mentions.clear();
            self.attachments.clear();
        }
        self.channel = Some(id.clone());
        self.shown = SHOWN_STEP;
        self.picker.open = false;
        let is_text = self.store.channel(&id).is_some_and(|c| c.kind.is_text());
        let mut tasks = vec![scroll_to_newest()];
        // Like Discord, an open channel always has the message box focused.
        if self.store.can_send(&id) {
            tasks.push(focus_composer());
        }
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
        if self.loading_older.is_some()
            || self.exhausted.contains(&channel)
            || !self.loaded.contains(&channel)
        {
            return Task::none();
        }
        let Some(oldest) = self.store.oldest_message_id(&channel).map(str::to_owned) else {
            return Task::none();
        };
        self.loading_older = Some(channel.clone());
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

    /// Whether files can be attached in the open channel.
    fn can_attach(&self) -> bool {
        self.channel.as_deref().is_some_and(|channel| {
            self.store.can_send(channel)
                && self
                    .store
                    .permissions(channel)
                    .contains(Permissions::ATTACH_FILES)
        })
    }

    /// Adds picked or dropped files to the next message, leaving out what
    /// Discord would refuse and saying why.
    fn add_files(&mut self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        if !self.can_attach() {
            self.notice = Some("You can't attach files in this channel.".into());
            return;
        }
        let limit = upload::max_file_size(self.me.premium_type);
        let mut problems = Vec::new();
        for path in paths {
            if self.attachments.len() >= upload::MAX_FILES {
                problems.push(format!(
                    "A message can have at most {} files.",
                    upload::MAX_FILES
                ));
                break;
            }
            match Upload::from_path(path) {
                Ok(file) if file.size > limit => problems.push(format!(
                    "{} is {}, over your {} limit.",
                    file.filename,
                    format_size(file.size),
                    format_size(limit)
                )),
                Ok(file) if self.attachments.contains(&file) => {}
                Ok(file) => self.attachments.push(file),
                Err(err) => problems.push(err.to_string()),
            }
        }
        if !problems.is_empty() {
            self.notice = Some(problems.join(" "));
        }
    }

    fn send(&mut self) -> Task<Message> {
        let Some(channel) = self.channel.clone() else {
            return Task::none();
        };
        // While suggestions are open, Enter picks the first one, like Discord.
        if let Some(task) = self.complete_suggestion() {
            return task;
        }
        let typed = self.draft.trim().to_owned();
        if (typed.is_empty() && self.attachments.is_empty()) || !self.store.can_send(&channel) {
            return Task::none();
        }
        // Mentions first: their markup is `<...>`, which shortcode expansion
        // then leaves alone.
        let with_mentions = suggest::expand_mentions(&typed, &self.mentions);
        let content = emoji::expand_shortcodes(&with_mentions, |name| {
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
        let files = std::mem::take(&mut self.attachments);
        if !files.is_empty() {
            self.uploading += 1;
        }
        Task::batch([
            tasks::send_message(self.http.clone(), channel, content, typed, files),
            scroll_to_newest(),
        ])
    }

    pub fn view<'a>(&'a self, tokens: &'a Tokens) -> Element<'a, Message> {
        if self.settings_open {
            return self.settings_view(tokens);
        }
        row![
            self.server_rail(tokens),
            self.sidebar(tokens),
            self.main_area(tokens)
        ]
        .into()
    }

    /// Settings cover the whole window, like Discord's: categories on the
    /// left, the page on the right, and a close button with its key.
    fn settings_view<'a>(&'a self, tokens: &'a Tokens) -> Element<'a, Message> {
        let c = tokens.colors;
        let m = tokens.metrics();
        let item = |label: &'static str, selected: bool| {
            button(
                container(text(label).size(tokens.text.size))
                    .height(Fill)
                    .align_y(Center),
            )
            .width(Fill)
            .height(m.drawer_item)
            .padding([0, 12])
            .style(theme::nav_button(c, m.drawer_item_radius, selected))
        };
        let sidebar = column![
            text("USER SETTINGS")
                .size(tokens.text.small - 2.0)
                .font(BOLD)
                .color(c.text_muted),
            item("Appearance", true),
            Space::new().height(Fill),
            item("Log out", false).on_press(Message::Chat(Msg::Logout)),
        ]
        .spacing(4)
        .padding([60, 12])
        .width(Fill);

        let option = |style: theme::Variant, title: &'static str, about: &'static str| {
            let selected = self.style == style;
            button(
                column![
                    text(title)
                        .size(tokens.text.size)
                        .font(BOLD)
                        .color(c.text_strong),
                    text(about).size(tokens.text.small).color(c.text_muted),
                ]
                .spacing(4),
            )
            .width(Fill)
            .padding(16)
            .style(theme::option_card(c, selected, tokens.shape.radius))
            .on_press(Message::Chat(Msg::SetStyle(style)))
        };
        let mut page = column![
            text("Appearance")
                .size(tokens.text.header)
                .font(BOLD)
                .color(c.text_strong),
            text("INTERFACE")
                .size(tokens.text.small - 2.0)
                .font(BOLD)
                .color(c.text_muted),
            option(
                theme::Variant::Discord,
                "Discord",
                "As close to Discord's own client as Wisp gets: its colours, sizes and shapes.",
            ),
            option(
                theme::Variant::Material,
                "Material",
                "Material Design 3: a navigation rail and drawer, rounded pills and chips.",
            ),
        ]
        .spacing(12)
        .max_width(660);
        if self.custom_theme {
            page = page.push(
                text(
                    "A theme.toml in your config folder is in use, so it decides the look \
                     until you remove it.",
                )
                .size(tokens.text.small)
                .color(c.warning),
            );
        }

        let close = column![
            button(container(text("\u{2715}").size(tokens.text.size)).center(36))
                .width(36)
                .height(36)
                .padding(0)
                .style(theme::icon_button(c, false))
                .on_press(Message::Chat(Msg::CloseSettings)),
            text("ESC")
                .size(tokens.text.small - 2.0)
                .color(c.text_muted),
        ]
        .spacing(4)
        .align_x(Center);

        row![
            container(sidebar)
                .width(Length::FillPortion(2))
                .height(Fill)
                .align_right(Fill)
                .style(theme::panel(c.sidebar, c.text)),
            container(row![page, close].spacing(24))
                .width(Length::FillPortion(3))
                .height(Fill)
                .padding([60, 40])
                .style(theme::panel(c.chat, c.text)),
        ]
        .into()
    }

    fn server_rail<'a>(&'a self, tokens: &'a Tokens) -> Element<'a, Message> {
        let c = tokens.colors;
        let s = tokens.shape;
        let variant = c.variant;
        let entry = |key: String, face: Face, name: String, selected: bool, on_press: Msg| {
            let hovered = self.hovered_rail.as_deref() == Some(key.as_str());
            let active = selected || hovered;
            // Both looks morph the icon: round at rest, a rounded square
            // when hovered or open.
            let active_radius = match variant {
                Variant::Material => s.radius + 4.0,
                Variant::Discord => 16.0,
            };
            let face: Element<'a, Message> = match face {
                Face::Picture(handle) => image(handle)
                    .width(s.server_icon)
                    .height(s.server_icon)
                    .border_radius(if active {
                        active_radius
                    } else {
                        s.server_icon / 2.0
                    })
                    .into(),
                Face::Initials(label) => {
                    center(text(label).size(tokens.text.small).font(BOLD)).into()
                }
                Face::Icon(kind) => center(icons::icon(
                    kind,
                    24.0,
                    if active { c.text_strong } else { c.text_muted },
                ))
                .into(),
            };
            let button = tooltip(
                button(face)
                    .width(s.server_icon)
                    .height(s.server_icon)
                    .padding(0)
                    .style(theme::server_button(c, s.server_icon, s.radius, selected))
                    .on_press(Message::Chat(on_press)),
                container(text(name).size(tokens.text.small - 2.0))
                    .padding([4, 8])
                    .style(theme::tooltip(c)),
                Position::Right,
            );
            let entry: Element<'a, Message> = match variant {
                // The open destination sits on Material's tonal indicator.
                Variant::Material => {
                    container(
                        container(button)
                            .padding(4)
                            .style(move |_| container::Style {
                                background: selected.then(|| c.selected.into()),
                                border: iced::Border::default().rounded(s.radius + 8.0),
                                ..container::Style::default()
                            }),
                    )
                    .center_x(Fill)
                    .into()
                }
                // Discord's pill on the left edge: tall for the open server,
                // short on hover.
                Variant::Discord => {
                    let pill = if selected {
                        40.0
                    } else if hovered {
                        20.0
                    } else {
                        0.0
                    };
                    row![
                        container(Space::new().width(4).height(pill))
                            .style(theme::edge_pill(c.text_strong)),
                        container(button).center_x(Fill),
                    ]
                    .align_y(Center)
                    .into()
                }
            };
            mouse_area(entry)
                .on_enter(Message::Chat(Msg::HoverRail {
                    key: key.clone(),
                    inside: true,
                }))
                .on_exit(Message::Chat(Msg::HoverRail { key, inside: false }))
        };

        let mut rail = Column::new().spacing(8).padding([12, 0]).width(Fill);
        rail = rail.push(entry(
            "home".into(),
            Face::Icon(Icon::Chat),
            "Direct Messages".into(),
            self.guild.is_none(),
            Msg::SelectHome,
        ));
        rail = rail.push(
            container(
                container(Space::new().width(32).height(2))
                    .style(theme::rounded_panel(c.divider, c.text, 1.0)),
            )
            .center_x(Fill),
        );
        for guild in self.store.guilds() {
            let name = clean(&guild.name).into_owned();
            let picture = guild
                .icon
                .as_deref()
                .and_then(|hash| cdn::guild_icon_url(&guild.id, hash, ICON_FETCH))
                .and_then(|url| self.images.get(&url).cloned());
            let face = match picture {
                Some(handle) => Face::Picture(handle),
                None => Face::Initials(initials(&name)),
            };
            rail = rail.push(entry(
                guild.id.clone(),
                face,
                name,
                self.guild.as_deref() == Some(guild.id.as_str()),
                Msg::SelectGuild(guild.id.clone()),
            ));
        }

        container(
            scrollable(rail)
                .height(Fill)
                // Scrolls with the wheel; a bar would crowd the 48 px icons.
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::hidden(),
                )),
        )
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
            None => "Direct messages".to_owned(),
        };
        let m = tokens.metrics();
        // Material's drawer headline, or Discord's server name bar with a
        // line under it.
        let header = container(
            text(title)
                .size(tokens.text.size)
                .font(BOLD)
                .color(c.text_strong)
                .wrapping(iced::widget::text::Wrapping::None),
        )
        .height(m.drawer_header)
        .padding(match c.variant {
            Variant::Material => [0, 28],
            Variant::Discord => [0, 16],
        })
        .align_y(Center)
        .width(Fill);
        let header: Element<'a, Message> = match c.variant {
            Variant::Material => header.into(),
            Variant::Discord => column![header, divider_line(c)].into(),
        };

        let list = match &self.guild {
            Some(guild) => self.guild_channel_list(guild, tokens),
            None => self.dm_list(tokens),
        };

        let mut panel = column![
            header,
            scrollable(list)
                .height(Fill)
                .direction(thin_scrollbar(Anchor::Start)),
        ];
        panel = panel.push(self.user_panel(tokens));

        container(panel.height(Fill))
            .width(s.sidebar_width)
            .height(Fill)
            .style(theme::panel(c.sidebar, c.text))
            .into()
    }

    fn channel_button<'a>(
        &self,
        tokens: &'a Tokens,
        leading: Element<'a, Message>,
        leading_width: f32,
        label: String,
        id: &DiscordId,
    ) -> Element<'a, Message> {
        let c = tokens.colors;
        let m = tokens.metrics();
        let selected = self.channel.as_ref() == Some(id);
        // Material's drawer item is a tall pill with bold text when open;
        // Discord's is a short row with small corners, brighter when open.
        let (padding, spacing, size, font) = match c.variant {
            Variant::Material => (
                16.0,
                12.0,
                tokens.text.small,
                if selected { BOLD } else { theme::FONT },
            ),
            Variant::Discord => (8.0, 6.0, tokens.text.size, theme::FONT),
        };
        // List padding, button padding, spacing and room for the scrollbar.
        let room =
            tokens.shape.sidebar_width - 16.0 - 2.0 * padding - spacing - 8.0 - leading_width;
        let color = match (c.variant, selected) {
            (Variant::Discord, true) => c.text_strong,
            (Variant::Discord, false) => c.text_muted,
            (Variant::Material, _) => c.text,
        };
        button(
            container(
                row![
                    leading,
                    text(ellipsize(&label, room, size))
                        .size(size)
                        .font(font)
                        .color(color)
                        .wrapping(iced::widget::text::Wrapping::None)
                ]
                .spacing(spacing)
                .align_y(Center),
            )
            .height(Fill)
            .align_y(Center)
            .clip(true),
        )
        .width(Fill)
        .height(m.drawer_item)
        .padding([0.0, padding])
        .style(theme::nav_button(c, m.drawer_item_radius, selected))
        .on_press(Message::Chat(Msg::SelectChannel(id.clone())))
        .into()
    }

    fn guild_channel_list<'a>(&'a self, guild: &str, tokens: &'a Tokens) -> Element<'a, Message> {
        let c = tokens.colors;
        let channels = self.store.guild_channels(guild);
        let mut list = Column::new().spacing(2).padding([8, 8]);
        let mut collapsed = false;
        for (i, channel) in channels.iter().enumerate() {
            match channel.kind {
                ChannelKind::Category => {
                    collapsed = self.collapsed.contains(&channel.id);
                    let has_visible = channels[i + 1..]
                        .iter()
                        .take_while(|c| c.kind != ChannelKind::Category)
                        .any(|c| self.store.can_view(&c.id));
                    if has_visible {
                        list = list.push(category_heading(
                            &clean(&channel.label()),
                            collapsed,
                            Msg::ToggleCategory(channel.id.clone()),
                            tokens,
                        ));
                    }
                }
                _ if !self.store.can_view(&channel.id) => {}
                // A collapsed category still shows the open channel, like Discord.
                _ if collapsed && self.channel.as_ref() != Some(&channel.id) => {}
                ChannelKind::GuildVoice | ChannelKind::Stage => {
                    list = list.push(self.channel_button(
                        tokens,
                        icons::icon(Icon::Speaker, 20.0, c.text_muted),
                        20.0,
                        clean(&channel.label()).into_owned(),
                        &channel.id,
                    ));
                    for state in self.store.voice_members(&channel.id) {
                        list = list.push(self.voice_member(state, tokens));
                    }
                }
                kind if kind.is_text() => {
                    list = list.push(self.channel_button(
                        tokens,
                        icons::icon(Icon::Hash, 20.0, c.text_muted),
                        20.0,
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
        let c = tokens.colors;
        let m = tokens.metrics();
        let mut list = Column::new().spacing(2).padding([8, 8]);
        let (label, size, padding) = match c.variant {
            Variant::Material => ("Conversations", tokens.text.small, 16),
            Variant::Discord => ("DIRECT MESSAGES", tokens.text.small - 1.0, 8),
        };
        list = list.push(
            container(text(label).size(size).font(BOLD).color(c.text_muted))
                .height(m.category_height + 8.0)
                .padding([0, padding])
                .align_y(Center),
        );
        for dm in self.store.dms() {
            let leading = match dm.recipients.as_slice() {
                [only] => avatar(only, 32.0, &self.images, tokens),
                _ => initials_circle(&initials(&dm.label()), 32.0, tokens),
            };
            list = list.push(self.channel_button(
                tokens,
                leading,
                32.0,
                clean(&dm.label()).into_owned(),
                &dm.id,
            ));
        }
        list.into()
    }

    /// Who's in a voice channel, as listed under it.
    fn voice_member<'a>(&self, state: &VoiceState, tokens: &'a Tokens) -> Element<'a, Message> {
        let c = tokens.colors;
        let user = state
            .member
            .as_ref()
            .and_then(|m| m.user.as_ref())
            .or_else(|| self.store.user(&state.user_id));
        let name = user.map_or_else(|| state.user_id.clone(), |u| u.display_name().to_owned());
        let leading = match user {
            Some(user) => avatar(user, 24.0, &self.images, tokens),
            None => initials_circle("?", 24.0, tokens),
        };
        let mut line = row![
            leading,
            text(clean(&name).into_owned())
                .size(tokens.text.small + 1.0)
                .color(c.text_muted)
                .wrapping(iced::widget::text::Wrapping::None)
                .width(Fill),
        ]
        .spacing(8)
        .align_y(Center);
        if state.self_deaf || state.deaf {
            line = line.push(icons::icon(Icon::Headphones, 14.0, c.danger));
        } else if state.self_mute || state.mute {
            line = line.push(icons::icon(Icon::Mic, 14.0, c.danger));
        }
        container(line)
            .padding(iced::Padding {
                top: 2.0,
                right: 8.0,
                bottom: 2.0,
                left: 36.0,
            })
            .into()
    }

    fn user_panel<'a>(&'a self, tokens: &'a Tokens) -> Element<'a, Message> {
        let c = tokens.colors;
        let (status, color) = match &self.status {
            Status::Connecting => ("Connecting...".to_owned(), c.text_muted),
            Status::Online => ("Online".to_owned(), c.text_muted),
            Status::Reconnecting(reason) => (format!("Reconnecting ({reason})"), c.warning),
            Status::Offline(reason) => (format!("Disconnected: {reason}"), c.danger),
        };
        let dot = match &self.status {
            Status::Online => c.success,
            Status::Connecting | Status::Reconnecting(_) => c.warning,
            Status::Offline(_) => c.danger,
        };
        // Voice isn't there yet, so these two are shown disabled: Material
        // draws disabled icons at 38% opacity.
        let disabled =
            |kind: Icon| container(icons::icon(kind, 24.0, Color { a: 0.38, ..c.text })).padding(8);
        container(
            row![
                stack![
                    avatar(&self.me, 32.0, &self.images, tokens),
                    // The ring is on the inner container: styling the outer
                    // one would paint over the whole avatar.
                    container(
                        container(
                            container(Space::new().width(10).height(10))
                                .style(theme::rounded_panel(dot, c.text, 5.0))
                        )
                        .padding(2)
                        .style(theme::rounded_panel(
                            c.user_panel,
                            c.text,
                            7.0
                        ))
                    )
                    .align_right(32)
                    .align_bottom(32),
                ],
                column![
                    text(clean(self.me.display_name()).into_owned())
                        .font(BOLD)
                        .size(tokens.text.small + 1.0)
                        .color(c.text_strong)
                        .wrapping(iced::widget::text::Wrapping::None),
                    text(status)
                        .size(tokens.text.small - 1.0)
                        .color(color)
                        .wrapping(iced::widget::text::Wrapping::None),
                ]
                .spacing(0)
                .width(Fill),
                disabled(Icon::Mic),
                disabled(Icon::Headphones),
                button(icons::icon(Icon::Gear, 24.0, c.text_muted))
                    .padding(8)
                    .style(theme::icon_button(c, false))
                    .on_press(Message::Chat(Msg::OpenSettings)),
            ]
            .spacing(4)
            .align_y(Center),
        )
        .height(tokens.metrics().user_panel)
        .padding([0, 12])
        .align_y(Center)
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
            let leading: Element<'a, Message> = match channel.kind {
                ChannelKind::Dm | ChannelKind::GroupDm => {
                    text("@").size(22).color(c.text_muted).into()
                }
                ChannelKind::GuildVoice | ChannelKind::Stage => {
                    icons::icon(Icon::Speaker, 24.0, c.text_muted)
                }
                _ => icons::icon(Icon::Hash, 24.0, c.text_muted),
            };
            let title = text(clean(&channel.label()).into_owned())
                .size(tokens.text.header)
                .font(match c.variant {
                    Variant::Material => theme::FONT,
                    Variant::Discord => BOLD,
                })
                .color(c.text_strong)
                .wrapping(iced::widget::text::Wrapping::None);
            let topic = channel
                .topic
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .map(|topic| {
                    let first_line = topic.lines().next().unwrap_or_default();
                    text(clean(first_line).into_owned())
                        .size(tokens.text.small - 1.0)
                        .color(c.text_muted)
                        .wrapping(iced::widget::text::Wrapping::None)
                });
            let bar: Element<'a, Message> = match c.variant {
                // Material's top app bar: the topic on a second line.
                Variant::Material => {
                    let titles = column![title].push(topic);
                    row![leading, titles].spacing(16).align_y(Center).into()
                }
                // Discord's: the topic on the same line, after a divider.
                Variant::Discord => {
                    let mut line = row![leading, title].spacing(8).align_y(Center);
                    if let Some(topic) = topic {
                        line = line
                            .push(
                                container(Space::new().width(1).height(24))
                                    .style(theme::panel(c.divider, c.text)),
                            )
                            .push(topic);
                    }
                    line.into()
                }
            };
            area = area.push(
                container(bar)
                    .height(tokens.metrics().header_height)
                    .padding([0, 16])
                    .align_y(Center)
                    .width(Fill)
                    .clip(true),
            );
            if c.variant == Variant::Discord {
                area = area.push(divider_line(c));
            }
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
        let members = self.store.voice_members(&channel.id);
        let mut col = column![].spacing(8).align_x(Center).width(280);
        if members.is_empty() {
            col = col.push(text("Nobody is in this voice channel.").color(c.text_muted));
        } else {
            col = col.push(text("In the call:").color(c.text_muted));
            for state in members {
                col = col.push(self.voice_member(state, tokens));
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
        let all: Vec<&ChatMessage> = self.store.messages(&channel.id).collect();
        let start = all.len().saturating_sub(self.shown);

        // Keyed by message id so iced keeps each message's laid-out text when
        // older messages are added above it, instead of redoing all of them.
        // Horizontal padding lives on each message, so the hover background
        // reaches the edges like Discord's.
        let header: Option<Element<'a, Message>> =
            if start == 0 && self.exhausted.contains(&channel.id) {
                Some(
                    container(
                        text(format!(
                            "This is the beginning of {}.",
                            clean(&channel.label())
                        ))
                        .color(c.text_muted),
                    )
                    .padding([16, 16])
                    .into(),
                )
            } else if self.loading_older.as_ref() == Some(&channel.id) {
                Some(
                    container(text("Loading older messages...").color(c.text_muted))
                        .padding([16, 16])
                        .into(),
                )
            } else {
                None
            };
        let mut rows = Vec::with_capacity(all.len() - start);
        let mut previous = start.checked_sub(1).map(|i| all[i]);
        for message in &all[start..] {
            let key = message.id.parse().unwrap_or(0);
            let body = self.message_body(message, channel.guild_id.as_deref(), tokens);
            let hovered = self.hovered_message.as_deref() == Some(message.id.as_str());
            rows.push((
                key,
                message_view(message, previous, body, hovered, &self.images, tokens),
            ));
            previous = Some(message);
        }

        let messages = scrollable(message_list(header, rows))
            .id(Id::new(MESSAGES))
            .on_scroll(|viewport| Message::Chat(Msg::Scrolled(viewport)))
            .direction(thin_scrollbar(Anchor::End))
            .height(Fill)
            .width(Fill);

        let status = match self.uploading {
            0 => typing_text(self.typing.get(&channel.id)),
            1 => "Uploading...".to_owned(),
            n => format!("Uploading {n} messages..."),
        };
        let typing = container(text(status).size(tokens.text.small).color(c.text_muted))
            .padding([2, 16])
            .height(22);

        let can_send = self.store.can_send(&channel.id);
        let input: Element<'a, Message> = if can_send {
            let prefix = match channel.kind {
                ChannelKind::Dm | ChannelKind::GroupDm => "@",
                _ => "#",
            };
            // One bar (a pill in Material, a rounded box in Discord) with the
            // attach button on the left and the emoji button on the right.
            container(
                row![
                    {
                        let attach = button(icons::icon(Icon::PlusCircle, 24.0, c.text_muted))
                            .padding(8)
                            .style(theme::icon_button(c, false));
                        // Disabled where the channel doesn't allow files.
                        if self.can_attach() {
                            attach.on_press(Message::Chat(Msg::PickFiles))
                        } else {
                            attach
                        }
                    },
                    text_input(
                        &format!("Message {prefix}{}", clean(&channel.label())),
                        &self.draft
                    )
                    .id(Id::new(COMPOSER))
                    .on_input(|value| Message::Chat(Msg::DraftChanged(value)))
                    .on_submit(Message::Chat(Msg::Send))
                    .padding([11, 0])
                    .size(tokens.text.size)
                    .style(theme::bare_input(c)),
                    button(icons::icon(
                        Icon::Smile,
                        24.0,
                        if self.picker.open {
                            c.text_strong
                        } else {
                            c.text_muted
                        }
                    ))
                    .padding(8)
                    .style(theme::icon_button(c, self.picker.open))
                    .on_press(Message::Chat(Msg::TogglePicker)),
                ]
                .spacing(8)
                .align_y(Center),
            )
            .height(tokens.metrics().composer_height)
            .align_y(Center)
            .padding([0, 8])
            .width(Fill)
            .style(theme::rounded_panel(
                c.input,
                c.text,
                tokens.metrics().composer_radius,
            ))
            .into()
        } else {
            container(
                text("You don't have permission to send messages in this channel.")
                    .color(c.text_muted),
            )
            .padding([16, 24])
            .width(Fill)
            .style(theme::rounded_panel(
                c.input,
                c.text_muted,
                tokens.metrics().composer_radius,
            ))
            .into()
        };

        let mut composer = Column::new().spacing(6);
        if can_send && !self.attachments.is_empty() {
            composer = composer.push(attachment_tray(&self.attachments, tokens));
        }
        if can_send {
            let suggestions = self.suggestions();
            if !suggestions.is_empty() {
                let selected = self.suggestion.min(suggestions.len() - 1);
                composer =
                    composer.push(suggest::view(&suggestions, selected, &self.images, tokens));
            }
        }
        composer = composer.push(input);

        let body = column![
            messages,
            container(composer).padding(iced::Padding {
                top: 0.0,
                right: 16.0,
                bottom: 0.0,
                left: 16.0,
            }),
            typing,
        ]
        .height(Fill);

        // Always a stack, even with the picker closed: switching between a
        // column and a stack would rebuild the message list's state and lose
        // the scroll position.
        let layers = stack![body];
        if !(can_send && self.picker.open) {
            return layers.into();
        }
        // The picker floats above the message box on the right, like
        // Discord's popup. Clicking anywhere else closes it.
        layers
            .push(
                mouse_area(Space::new().width(Fill).height(Fill))
                    .on_press(Message::Chat(Msg::TogglePicker)),
            )
            .push(
                container(picker::view(
                    &self.store,
                    &channel.id,
                    &self.picker,
                    &self.images,
                    tokens,
                ))
                .align_right(Fill)
                .align_bottom(Fill)
                .padding(iced::Padding {
                    top: 0.0,
                    right: 16.0,
                    bottom: 78.0,
                    left: 0.0,
                }),
            )
            .into()
    }
}

fn message_view<'a>(
    message: &'a ChatMessage,
    previous: Option<&ChatMessage>,
    body: Option<Element<'a, Message>>,
    hovered: bool,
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
                    .size(tokens.text.size)
                    .color(c.text_strong),
                text(sent.clone().map(format_time).unwrap_or_default())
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
        let mut reactions = row![].spacing(8);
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
                // Material filter chips: tonal when it's your reaction.
                .padding([4, 12])
                .height(32)
                .align_y(Center)
                .style(theme::chip(c, reaction.me)),
            );
        }
        col = col.push(reactions);
    }

    // Grouped messages line up with the text of the first one, and show
    // their time in the gutter while hovered.
    let side: Element<'a, Message> = if grouped {
        let time = if hovered {
            sent.map(|t| t.strftime("%H:%M").to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };
        container(text(time).size(11).color(c.text_muted))
            .width(AVATAR)
            .center_x(AVATAR)
            .padding([3, 0])
            .into()
    } else {
        avatar(&message.author, AVATAR, images, tokens)
    };
    let id = message.id.clone();
    mouse_area(
        container(row![side, col].spacing(16))
            .padding(iced::Padding {
                top: if grouped { 2.0 } else { 16.0 },
                right: 16.0,
                bottom: 2.0,
                left: 16.0,
            })
            .width(Fill)
            .style(move |_| container::Style {
                background: hovered.then(|| c.message_hover.into()),
                ..container::Style::default()
            }),
    )
    .on_enter(Message::Chat(Msg::HoverMessage {
        id: id.clone(),
        inside: true,
    }))
    .on_exit(Message::Chat(Msg::HoverMessage { id, inside: false }))
    .into()
}

/// What a server rail entry shows.
enum Face {
    Picture(Handle),
    Initials(String),
    Icon(Icon),
}

/// The message list. Keyed by message id so iced keeps each message's
/// laid-out text when older messages are added above it.
///
/// The header line stays outside the keyed column: iced 0.14's
/// `keyed_column` reuses a child's state without checking that the widget
/// type matches, so its children must all be the same kind of widget (#3).
fn message_list<'a>(
    header: Option<Element<'a, Message>>,
    rows: Vec<(u64, Element<'a, Message>)>,
) -> Element<'a, Message> {
    let mut list = keyed_column(std::iter::empty()).width(Fill);
    for (key, row) in rows {
        list = list.push(key, row);
    }
    // Horizontal padding lives on each message, so the hover background
    // reaches the edges.
    Column::new()
        .push(header)
        .push(list)
        .padding(iced::Padding {
            top: 8.0,
            right: 0.0,
            bottom: 16.0,
            left: 0.0,
        })
        .width(Fill)
        .into()
}

/// The keys the chat screen reacts to wherever focus is: Tab, Escape and
/// the arrows (the message box doesn't use Tab, Up or Down, and the
/// handlers only act while suggestions or the picker are showing), and text
/// typed while no input took it, which goes to the message box like in
/// Discord. Also files dropped on the window, to attach them.
fn key_pressed(
    event: iced::Event,
    status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<Message> {
    use iced::keyboard::{key::Named, Event, Key};
    if let iced::Event::Window(iced::window::Event::FileDropped(path)) = event {
        return Some(Message::Chat(Msg::FilesChosen(vec![path])));
    }
    let iced::Event::Keyboard(Event::KeyPressed {
        key,
        modifiers,
        text,
        ..
    }) = event
    else {
        return None;
    };
    let press = match key {
        Key::Named(Named::Tab) if !modifiers.shift() => KeyPress::Tab,
        Key::Named(Named::Escape) => KeyPress::Escape,
        Key::Named(Named::ArrowUp) => KeyPress::Arrow(picker::Arrow::Up),
        Key::Named(Named::ArrowDown) => KeyPress::Arrow(picker::Arrow::Down),
        Key::Named(Named::ArrowLeft) => KeyPress::Arrow(picker::Arrow::Left),
        Key::Named(Named::ArrowRight) => KeyPress::Arrow(picker::Arrow::Right),
        // Shortcuts like Ctrl+C aren't typing.
        _ if status == iced::event::Status::Ignored
            && !(modifiers.control() || modifiers.alt() || modifiers.logo()) =>
        {
            let text = text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control))?;
            KeyPress::Text(text.to_string())
        }
        _ => return None,
    };
    Some(Message::Chat(Msg::Key(press)))
}

/// Thin vertical scrollbars.
///
/// The anchor is part of the scrollbar config: `Scrollable::direction`
/// replaces it, so an `anchor_bottom()` called before it is lost (#4).
fn thin_scrollbar(anchor: Anchor) -> scrollable::Direction {
    scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(4)
            .scroller_width(4)
            .margin(2)
            .anchor(anchor),
    )
}

/// Cuts `label` short with "..." when it probably won't fit in `width`
/// pixels at font size `size`. iced can't measure text here, so this
/// estimates from average glyph widths and leans towards cutting early; the
/// caller still clips, so a wrong guess never draws over anything.
fn ellipsize(label: &str, width: f32, size: f32) -> String {
    // Average widths in Roboto, as fractions of the font size.
    let glyph = |c: char| {
        let em = match c as u32 {
            // CJK, Hangul, full-width forms and emoji take a full em.
            0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF01..=0xFF60 => 1.0,
            0x1F000.. => 1.0,
            _ if c.is_whitespace() || ".,:;'|!ilIj()[]".contains(c) => 0.28,
            _ if c.is_uppercase() || c.is_ascii_digit() || c == 'm' || c == 'w' => 0.6,
            _ => 0.5,
        };
        size * em
    };
    if label.chars().map(glyph).sum::<f32>() <= width {
        return label.to_owned();
    }
    let room = width - size * 0.9;
    let mut used = 0.0;
    let mut out = String::new();
    for c in label.chars() {
        used += glyph(c);
        if used > room {
            break;
        }
        out.push(c);
    }
    format!("{}...", out.trim_end())
}

/// A round placeholder with letters, for group DMs and unknown users.
fn initials_circle<'a>(label: &str, size: f32, tokens: &'a Tokens) -> Element<'a, Message> {
    let c = tokens.colors;
    // Two letters at most fit in a circle; three spill out at small sizes.
    let label: String = label.chars().take(2).collect();
    let scale = if label.chars().count() > 1 {
        0.36
    } else {
        0.42
    };
    container(
        text(label)
            .size(size * scale)
            .font(BOLD)
            .color(c.accent_text),
    )
    .center(size)
    .style(theme::rounded_panel(c.accent, c.accent_text, size / 2.0))
    .into()
}

fn avatar<'a>(user: &User, size: f32, images: &Images, tokens: &'a Tokens) -> Element<'a, Message> {
    let c = tokens.colors;
    match images.get(&cdn::avatar_url(user, AVATAR_FETCH)) {
        Some(handle) => image(handle.clone())
            .width(size)
            .height(size)
            .border_radius(size / 2.0)
            .into(),
        // Same size as the real thing, so nothing moves when it loads.
        None => container(Space::new().width(size).height(size))
            .style(theme::rounded_panel(c.input, c.text, size / 2.0))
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
    .padding([10, 24])
    .style(theme::tonal_button(c))
    .on_press(open)
    .into()
}

/// Files waiting to be sent, as cards above the message box, like Discord's.
/// Images show a preview read straight from disk.
fn attachment_tray<'a>(files: &[Upload], tokens: &'a Tokens) -> Element<'a, Message> {
    const CARD: f32 = 160.0;
    const PREVIEW: f32 = 112.0;
    let c = tokens.colors;
    let mut cards = row![].spacing(8);
    for (index, file) in files.iter().enumerate() {
        let preview: Element<'a, Message> = if file.is_image() {
            image(Handle::from_path(&file.path))
                .width(Fill)
                .height(PREVIEW)
                .content_fit(iced::ContentFit::Contain)
                .into()
        } else {
            container(text(extension_label(&file.filename)).size(tokens.text.header))
                .center_x(Fill)
                .center_y(PREVIEW)
                .style(theme::rounded_panel(
                    c.rail,
                    c.text_muted,
                    tokens.shape.radius / 2.0,
                ))
                .into()
        };
        let remove = button(text("\u{2715}").size(tokens.text.small))
            .padding([2, 8])
            .style(theme::icon_button(c, false))
            .on_press(Message::Chat(Msg::RemoveAttachment(index)));
        cards = cards.push(
            container(
                column![
                    preview,
                    row![
                        column![
                            text(ellipsize(&file.filename, CARD - 48.0, tokens.text.small))
                                .size(tokens.text.small)
                                .wrapping(iced::widget::text::Wrapping::None),
                            text(format_size(file.size))
                                .size(tokens.text.small - 2.0)
                                .color(c.text_muted),
                        ]
                        .width(Fill),
                        remove,
                    ]
                    .align_y(Center),
                ]
                .spacing(6),
            )
            .width(CARD)
            .padding(8)
            .clip(true)
            .style(theme::rounded_panel(
                c.user_panel,
                c.text,
                tokens.shape.radius,
            )),
        );
    }
    scrollable(cards)
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new().width(4).scroller_width(4),
        ))
        .width(Fill)
        .into()
}

/// A file's extension in capitals, for files without a preview ("PDF").
fn extension_label(filename: &str) -> String {
    std::path::Path::new(filename)
        .extension()
        .map(|e| e.to_string_lossy().to_uppercase())
        .filter(|e| !e.is_empty() && e.len() <= 5)
        .unwrap_or_else(|| "FILE".to_owned())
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

/// Focuses the message box with the cursor at the end of the draft.
fn focus_composer() -> Task<Message> {
    Task::batch([
        operation::focus(Id::new(COMPOSER)),
        operation::move_cursor_to_end(Id::new(COMPOSER)),
    ])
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

/// A 1 px line across, under Discord-style headers.
fn divider_line<'a>(c: theme::Colors) -> Element<'a, Message> {
    container(Space::new().width(Fill).height(1))
        .style(theme::panel(c.divider, c.text))
        .into()
}

/// A category in the channel list, which folds its channels away on click.
/// Material: sentence case with the chevron on the right. Discord: small
/// capitals with a small chevron on the left, brightening on hover.
fn category_heading<'a>(
    label: &str,
    collapsed: bool,
    on_press: Msg,
    tokens: &'a Tokens,
) -> Element<'a, Message> {
    let c = tokens.colors;
    let m = tokens.metrics();
    let chevron = if collapsed {
        Icon::ChevronRight
    } else {
        Icon::ChevronDown
    };
    let room = tokens.shape.sidebar_width - 16.0 - 32.0 - 28.0;
    type Style = Box<dyn Fn(&iced::Theme, button::Status) -> button::Style>;
    let (content, padding, style): (Element<'a, Message>, u16, Style) = match c.variant {
        Variant::Material => (
            row![
                text(ellipsize(label, room, tokens.text.small))
                    .size(tokens.text.small)
                    .font(BOLD)
                    .width(Fill)
                    .wrapping(iced::widget::text::Wrapping::None),
                icons::icon(chevron, 20.0, c.text_muted),
            ]
            .align_y(Center)
            .into(),
            16,
            Box::new(theme::nav_button(c, m.category_height / 2.0, false)),
        ),
        Variant::Discord => {
            let size = tokens.text.small - 1.0;
            (
                row![
                    icons::icon(chevron, 12.0, c.text_muted),
                    text(ellipsize(&label.to_uppercase(), room, size))
                        .size(size)
                        .font(BOLD)
                        .width(Fill)
                        .wrapping(iced::widget::text::Wrapping::None),
                ]
                .spacing(2)
                .align_y(Center)
                .into(),
                2,
                Box::new(theme::quiet_button(c)),
            )
        }
    };
    container(
        button(container(content).height(Fill).align_y(Center).clip(true))
            .width(Fill)
            .height(m.category_height)
            .padding([0, padding])
            .style(style)
            .on_press(Message::Chat(on_press)),
    )
    .padding(iced::Padding {
        top: 12.0,
        ..iced::Padding::ZERO
    })
    .into()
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
    use iced_core::widget::Tree;

    #[test]
    fn thin_scrollbar_keeps_its_anchor() {
        // The message list counts offsets from the bottom; this broke when
        // the anchor was set before `direction()` replaced it.
        let bottom = thin_scrollbar(Anchor::End);
        let bar = bottom.vertical().expect("vertical scrollbar");
        assert_eq!(*bar, bar.anchor(Anchor::End));
        assert_ne!(*bar, bar.anchor(Anchor::Start));
    }

    fn row_widget<'a>() -> Element<'a, Message> {
        mouse_area(text("message")).into()
    }

    #[test]
    fn message_list_never_hands_a_message_the_header_state() {
        let before = message_list(
            Some(text("Loading older messages...").into()),
            vec![(1, row_widget()), (2, row_widget())],
        );
        let mut tree = Tree::new(&before);
        // Another channel: no header, different keys, more messages.
        let after = message_list(
            None,
            vec![(7, row_widget()), (8, row_widget()), (9, row_widget())],
        );
        tree.diff(&after);

        let expected = Tree::new(row_widget()).tag;
        let rows = tree.children.last().expect("keyed column");
        assert_eq!(rows.children.len(), 3);
        assert!(rows.children.iter().all(|child| child.tag == expected));
    }

    #[test]
    fn parses_discord_timestamps() {
        // Discord sends microseconds and an explicit offset.
        assert!(parse_time("2025-01-31T18:04:12.345000+00:00").is_some());
        assert!(parse_time("2025-01-31T18:04:12+00:00").is_some());
        assert!(parse_time("not a time").is_none());
    }

    /// A chat screen that never connects: `start`'s connection task is only
    /// built, not run.
    fn chat() -> Chat {
        let user: User =
            serde_json::from_value(serde_json::json!({"id": "1", "username": "me"})).unwrap();
        let session = tasks::Session {
            token: wisp_core::auth::Token::new("not-a-real-token"),
            user,
        };
        Chat::start(session).0
    }

    fn message(id: &str, channel: &str) -> ChatMessage {
        serde_json::from_value(serde_json::json!({
            "id": id, "channel_id": channel, "content": "hi",
            "timestamp": "2025-01-01T00:00:00+00:00",
            "author": {"id": "5", "username": "friend"}
        }))
        .unwrap()
    }

    #[test]
    fn failed_sends_go_back_only_where_they_came_from() {
        let mut chat = chat();
        chat.channel = Some("public".into());
        // Sent in a DM, failed after switching to #public (#7).
        let _ = chat.handle(Msg::Sent {
            channel: "dm".into(),
            typed: "secret".into(),
            files: Vec::new(),
            result: Err("network".into()),
        });
        assert_eq!(chat.draft, "");
        let _ = chat.handle(Msg::Sent {
            channel: "public".into(),
            typed: "hello".into(),
            files: Vec::new(),
            result: Err("network".into()),
        });
        assert_eq!(chat.draft, "hello");
    }

    /// A chat screen with one DM open, where files may be attached.
    fn chat_in_a_dm() -> Chat {
        let mut chat = chat();
        let ready = serde_json::from_value(serde_json::json!({
            "user": {"id": "1", "username": "me"},
            "session_id": "s",
            "guilds": [],
            "private_channels": [
                {"id": "50", "type": 1, "recipients": [{"id": "5", "username": "friend"}]}
            ]
        }))
        .unwrap();
        chat.store.apply(&Event::Ready(Box::new(ready)));
        chat.channel = Some("50".into());
        chat
    }

    fn temp_file(name: &str, size: usize) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wisp-attach-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, vec![0u8; size]).unwrap();
        path
    }

    #[test]
    fn attaching_checks_count_and_size() {
        let mut chat = chat_in_a_dm();
        assert!(chat.can_attach());
        let small = temp_file("small.png", 10);
        let _ = chat.handle(Msg::FilesChosen(vec![small.clone(), small.clone()]));
        assert_eq!(chat.attachments.len(), 1, "the same file once");
        assert!(chat.attachments[0].is_image());

        // Without Nitro the limit is 10 MB.
        let big = temp_file("big.bin", 10 * 1024 * 1024 + 1);
        let _ = chat.handle(Msg::FilesChosen(vec![big]));
        assert_eq!(chat.attachments.len(), 1);
        assert!(chat
            .notice
            .as_deref()
            .unwrap_or_default()
            .contains("big.bin"));

        let many: Vec<PathBuf> = (0..12)
            .map(|i| temp_file(&format!("f{i}.txt"), 1))
            .collect();
        let _ = chat.handle(Msg::FilesChosen(many));
        assert_eq!(chat.attachments.len(), upload::MAX_FILES);

        let _ = chat.handle(Msg::RemoveAttachment(0));
        let _ = chat.handle(Msg::RemoveAttachment(99));
        assert_eq!(chat.attachments.len(), upload::MAX_FILES - 1);
    }

    #[test]
    fn a_failed_upload_keeps_its_files() {
        let mut chat = chat_in_a_dm();
        let _ = chat.handle(Msg::FilesChosen(vec![temp_file("keep.txt", 3)]));
        let _ = chat.send();
        assert!(chat.attachments.is_empty(), "taken for sending");
        assert_eq!(chat.uploading, 1);

        let files = vec![Upload::from_path(&temp_file("keep.txt", 3)).unwrap()];
        let _ = chat.handle(Msg::Sent {
            channel: "50".into(),
            typed: String::new(),
            files,
            result: Err("network".into()),
        });
        assert_eq!(chat.attachments.len(), 1, "back for another try");
        assert_eq!(chat.uploading, 0);
    }

    #[test]
    fn settings_open_pick_a_style_and_close_with_escape() {
        let mut chat = chat_in_a_dm();
        let _ = chat.handle(Msg::OpenSettings);
        assert!(chat.settings_open);

        // The app owns the theme, so the choice goes up to it.
        assert!(matches!(
            chat.handle(Msg::SetStyle(Variant::Discord)),
            Outcome::Style(Variant::Discord)
        ));
        assert_eq!(chat.style, Variant::Discord);

        // Typing while settings are open doesn't reach the message box.
        let _ = chat.handle(Msg::Key(KeyPress::Text("x".into())));
        assert_eq!(chat.draft, "");
        let _ = chat.handle(Msg::Key(KeyPress::Escape));
        assert!(!chat.settings_open);
    }

    #[test]
    fn no_attaching_without_a_channel() {
        let mut chat = chat();
        let _ = chat.handle(Msg::FilesChosen(vec![temp_file("x.txt", 1)]));
        assert!(chat.attachments.is_empty());
    }

    #[test]
    fn late_older_pages_dont_grow_another_channel() {
        let mut chat = chat();
        chat.channel = Some("b".into());
        chat.loading_older = Some("a".into());
        let history = (0..10)
            .map(|i| message(&format!("{}", 100 + i), "a"))
            .collect();
        let _ = chat.handle(Msg::History {
            channel_id: "a".into(),
            older: true,
            result: Ok(history),
        });
        assert_eq!(chat.shown, SHOWN_STEP, "b's list keeps its size");
        assert_eq!(chat.loading_older, None);
    }

    #[test]
    fn keys_the_window_listens_for() {
        use iced::event::Status;
        use iced::keyboard::{key, Event as Key, Key as Name, Location, Modifiers};
        let event = |name: Name, modifiers, text: Option<&str>| {
            iced::Event::Keyboard(Key::KeyPressed {
                key: name.clone(),
                modified_key: name,
                physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
                location: Location::Standard,
                modifiers,
                text: text.map(Into::into),
                repeat: false,
            })
        };
        let named = |n| Name::Named(n);
        let window = iced::window::Id::unique();
        let get = |e, status| match key_pressed(e, status, window) {
            Some(Message::Chat(Msg::Key(press))) => Some(press),
            _ => None,
        };
        let plain = Modifiers::empty();

        assert_eq!(
            get(event(named(key::Named::Tab), plain, None), Status::Ignored),
            Some(KeyPress::Tab)
        );
        assert_eq!(
            get(
                event(named(key::Named::Tab), Modifiers::SHIFT, None),
                Status::Ignored
            ),
            None
        );
        assert_eq!(
            get(
                event(named(key::Named::ArrowDown), plain, None),
                Status::Captured
            ),
            Some(KeyPress::Arrow(picker::Arrow::Down))
        );
        let letter = || Name::Character("a".into());
        assert_eq!(
            get(event(letter(), plain, Some("a")), Status::Ignored),
            Some(KeyPress::Text("a".into()))
        );
        // Typed into an input already, or a shortcut: not ours.
        assert_eq!(
            get(event(letter(), plain, Some("a")), Status::Captured),
            None
        );
        assert_eq!(
            get(event(letter(), Modifiers::CTRL, Some("a")), Status::Ignored),
            None
        );
        assert_eq!(
            get(
                event(named(key::Named::Enter), plain, Some("\r")),
                Status::Ignored
            ),
            None
        );
    }

    #[test]
    fn long_names_get_an_ellipsis() {
        assert_eq!(ellipsize("general", 200.0, 14.0), "general");
        let long = "John Meneghins' Mana Transfer Dungeon Crawlers";
        let cut = ellipsize(long, 200.0, 14.0);
        assert!(cut.ends_with("..."));
        assert!(cut.len() < long.len());
        // Wide characters use up the room faster.
        let wide = ellipsize(&"\u{4e2d}".repeat(30), 200.0, 14.0);
        assert_eq!(wide.trim_end_matches("...").chars().count(), 13);
        assert_eq!(ellipsize("abc", 0.0, 14.0), "...");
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
