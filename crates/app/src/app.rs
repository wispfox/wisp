//! Top-level state: which screen is showing, and routing messages to it.

use iced::widget::{center, container, text};
use iced::{Element, Fill, Subscription, Task, Theme};

use crate::settings::Settings;
use crate::tasks::{self, Session};
use crate::theme::{self, Tokens};
use crate::{chat, login};

pub struct App {
    settings: Settings,
    tokens: Tokens,
    theme: Theme,
    /// Problems with `theme.toml` or `settings.toml`, shown once the chat
    /// screen is up.
    theme_warning: Option<String>,
    screen: Screen,
}

enum Screen {
    /// Checking the saved login, or forgetting it after a logout.
    Starting,
    Login(Box<login::Login>),
    Chat(Box<chat::Chat>),
}

#[derive(Debug, Clone)]
pub enum Message {
    SavedLogin(Result<Option<Session>, String>),
    Login(login::Msg),
    LoggedIn(Result<Session, String>),
    Chat(chat::Msg),
    LoggedOut(Option<String>),
}

impl App {
    pub fn new() -> (Self, Task<Message>) {
        let (settings, settings_warning) = Settings::load();
        let (tokens, theme_warning) = Tokens::load(settings.style);
        let theme_warning = match (settings_warning, theme_warning) {
            (Some(a), Some(b)) => Some(format!("{a} {b}")),
            (a, b) => a.or(b),
        };
        if let Some(warning) = &theme_warning {
            tracing::warn!("{warning}");
        }
        let app = Self {
            settings,
            theme: tokens.iced_theme(),
            tokens,
            theme_warning,
            screen: Screen::Starting,
        };
        (
            app,
            Task::perform(tasks::saved_login(), Message::SavedLogin),
        )
    }

    pub fn theme(&self) -> Theme {
        self.theme.clone()
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SavedLogin(Ok(Some(session))) | Message::LoggedIn(Ok(session)) => {
                self.enter_chat(session)
            }
            Message::SavedLogin(Ok(None)) => self.show_login(None),
            Message::SavedLogin(Err(err)) => {
                self.show_login(Some(format!("Couldn't use the saved login: {err}")))
            }
            Message::LoggedIn(Err(err)) => match &mut self.screen {
                Screen::Login(login) => login.failed(err),
                _ => Task::none(),
            },
            Message::Login(msg) => {
                let Screen::Login(login) = &mut self.screen else {
                    return Task::none();
                };
                match login.update(msg) {
                    login::Outcome::Task(task) => task,
                    login::Outcome::Token(token) => {
                        login.checking();
                        Task::perform(tasks::log_in(token), Message::LoggedIn)
                    }
                }
            }
            Message::Chat(msg) => {
                let Screen::Chat(chat) = &mut self.screen else {
                    return Task::none();
                };
                match chat.update(msg) {
                    chat::Outcome::Task(task) => task,
                    chat::Outcome::Style(style) => {
                        self.settings.style = style;
                        if let Err(err) = self.settings.save() {
                            chat.notify(format!("Couldn't save the setting: {err}"));
                        }
                        let (tokens, warning) = Tokens::load(style);
                        if let Some(warning) = warning {
                            chat.notify(warning);
                        }
                        self.theme = tokens.iced_theme();
                        self.tokens = tokens;
                        Task::none()
                    }
                    chat::Outcome::Leave { error } => {
                        // Dropping the chat screen closes the gateway connection.
                        self.screen = Screen::Starting;
                        Task::perform(tasks::forget_login(), move |()| {
                            Message::LoggedOut(error.clone())
                        })
                    }
                }
            }
            Message::LoggedOut(error) => self.show_login(error),
        }
    }

    fn show_login(&mut self, error: Option<String>) -> Task<Message> {
        let (login, task) = login::Login::start(error);
        self.screen = Screen::Login(Box::new(login));
        task
    }

    fn enter_chat(&mut self, session: Session) -> Task<Message> {
        let (mut chat, task) = chat::Chat::start(session);
        if let Some(warning) = self.theme_warning.take() {
            chat.notify(warning);
        }
        chat.set_appearance(self.settings.style, custom_theme_in_use());
        self.screen = Screen::Chat(Box::new(chat));
        task
    }

    pub fn view(&self) -> Element<'_, Message> {
        match &self.screen {
            Screen::Starting => {
                let c = self.tokens.colors;
                container(center(text("Loading...").color(c.text_muted)))
                    .width(Fill)
                    .height(Fill)
                    .style(theme::panel(c.rail, c.text))
                    .into()
            }
            Screen::Login(login) => login.view(&self.tokens),
            Screen::Chat(chat) => chat.view(&self.tokens),
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        match &self.screen {
            Screen::Chat(chat) => chat.subscription(),
            _ => Subscription::none(),
        }
    }
}

/// Whether a `theme.toml` in the config folder decides the look instead of
/// the style picked in Settings.
fn custom_theme_in_use() -> bool {
    theme::user_theme_path().is_some_and(|path| path.is_file())
}
