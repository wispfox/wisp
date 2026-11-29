//! The login screen: QR code by default, pasting a token as a fallback.

use std::fmt;

use iced::task::{self, Task};
use iced::widget::{button, center, column, container, qr_code, text, text_input};
use iced::{Center, Element, Fill};
use wisp_core::auth::remote::{PendingUser, RemoteAuthEvent};
use wisp_core::text::clean;
use wisp_core::Token;

use crate::app::Message;
use crate::tasks;
use crate::theme::{self, Tokens};

pub struct Login {
    mode: Mode,
    qr: Option<qr_code::Data>,
    scanned: Option<PendingUser>,
    error: Option<String>,
    token_input: String,
    checking: bool,
    /// Aborts the QR login when dropped.
    qr_task: Option<task::Handle>,
    /// The local captcha page, while Discord waits for one to be solved.
    captcha_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Qr,
    Token,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Remote(RemoteAuthEvent),
    QrDone(Result<Token, String>),
    RetryQr,
    UseToken,
    TokenChanged(Secret),
    SubmitToken,
    /// Discord wants a captcha, served on this local page.
    Captcha(String),
    CaptchaFailed(String),
    OpenCaptcha,
}

/// What's typed into the token field. Every keystroke becomes a UI message, so
/// `Debug` is redacted to keep the token out of anything that logs messages.
#[derive(Clone)]
pub struct Secret(String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

pub enum Outcome {
    Task(Task<Message>),
    /// The user has a token to check.
    Token(Token),
}

impl Login {
    pub fn start(error: Option<String>) -> (Self, Task<Message>) {
        let mut login = Self {
            mode: Mode::Qr,
            qr: None,
            scanned: None,
            error,
            token_input: String::new(),
            checking: false,
            qr_task: None,
            captcha_url: None,
        };
        let task = login.restart_qr();
        (login, task)
    }

    fn restart_qr(&mut self) -> Task<Message> {
        let (task, handle) = tasks::qr_login();
        self.mode = Mode::Qr;
        self.qr = None;
        self.captcha_url = None;
        self.scanned = None;
        self.qr_task = Some(handle.abort_on_drop());
        task
    }

    pub fn update(&mut self, msg: Msg) -> Outcome {
        match msg {
            Msg::Remote(RemoteAuthEvent::QrCode { url }) => {
                self.qr = qr_code::Data::new(url).ok();
                self.scanned = None;
                self.error = None;
            }
            Msg::Remote(RemoteAuthEvent::Scanned(user)) => self.scanned = Some(user),
            Msg::Captcha(url) => {
                self.error = open_captcha(&url).err();
                self.captcha_url = Some(url);
            }
            Msg::OpenCaptcha => {
                if let Some(url) = &self.captcha_url {
                    self.error = open_captcha(url).err();
                }
            }
            Msg::CaptchaFailed(err) => self.error = Some(err),
            Msg::QrDone(Ok(token)) => {
                self.qr_task = None;
                self.captcha_url = None;
                return Outcome::Token(token);
            }
            Msg::QrDone(Err(err)) => {
                self.qr_task = None;
                self.captcha_url = None;
                self.qr = None;
                self.scanned = None;
                self.error = Some(err);
            }
            Msg::RetryQr => {
                self.error = None;
                return Outcome::Task(self.restart_qr());
            }
            Msg::UseToken => {
                self.mode = Mode::Token;
                self.qr_task = None;
                self.qr = None;
                self.scanned = None;
                self.error = None;
            }
            Msg::TokenChanged(Secret(value)) => self.token_input = value,
            Msg::SubmitToken => {
                let token = Token::new(&self.token_input);
                if token.is_empty() {
                    self.error = Some("Paste a token first.".into());
                } else {
                    self.token_input.clear();
                    return Outcome::Token(token);
                }
            }
        }
        Outcome::Task(Task::none())
    }

    pub fn checking(&mut self) {
        self.checking = true;
        self.error = None;
    }

    /// Logging in with the token failed. QR login needs a fresh code.
    pub fn failed(&mut self, error: String) -> Task<Message> {
        self.checking = false;
        self.error = Some(error);
        match self.mode {
            Mode::Qr => self.restart_qr(),
            Mode::Token => Task::none(),
        }
    }

    pub fn view<'a>(&'a self, tokens: &'a Tokens) -> Element<'a, Message> {
        let c = tokens.colors;
        let s = tokens.shape;
        let bold = theme::BOLD;

        let mut card = column![
            text("Welcome to Wisp")
                .size(24)
                .font(bold)
                .color(c.text_strong),
            text(match self.mode {
                Mode::Qr => "Scan the QR code with the Discord mobile app to log in.",
                Mode::Token => "Paste your Discord token to log in.",
            })
            .color(c.text_muted),
        ]
        .spacing(16)
        .align_x(Center)
        .width(440);

        if self.checking {
            card = card.push(text("Logging in...").color(c.text));
        } else {
            card = card.push(match self.mode {
                Mode::Qr => self.qr_view(tokens),
                Mode::Token => self.token_view(tokens),
            });
        }

        if let Some(error) = &self.error {
            card = card.push(text(clean(error).into_owned()).color(c.danger));
            if self.mode == Mode::Qr && self.qr_task.is_none() && !self.checking {
                card = card.push(
                    button(text("Try again"))
                        .padding([8, 16])
                        .style(theme::primary_button(c, s.radius))
                        .on_press(Message::Login(Msg::RetryQr)),
                );
            }
        }

        let switch = match self.mode {
            Mode::Qr => button(text("Log in with a token instead").size(tokens.text.small))
                .style(theme::link_button(c))
                .on_press(Message::Login(Msg::UseToken)),
            Mode::Token => button(text("Log in with a QR code instead").size(tokens.text.small))
                .style(theme::link_button(c))
                .on_press(Message::Login(Msg::RetryQr)),
        };
        card = card.push(switch);

        container(center(
            // Material dialogs use a 28 px corner.
            container(card)
                .padding(32)
                .style(theme::elevated(c, c.sidebar, 28.0)),
        ))
        .width(Fill)
        .height(Fill)
        .style(theme::panel(c.rail, c.text))
        .into()
    }

    fn qr_view<'a>(&'a self, tokens: &'a Tokens) -> Element<'a, Message> {
        let c = tokens.colors;
        if self.captcha_url.is_some() {
            return column![
                text("Discord wants a captcha")
                    .size(tokens.text.header)
                    .color(c.text_strong),
                text("Solve it in the browser tab that just opened. This window continues by itself afterwards.")
                    .color(c.text_muted),
                button(text("Open the captcha again").size(tokens.text.small))
                    .style(theme::link_button(c))
                    .on_press(Message::Login(Msg::OpenCaptcha)),
            ]
            .spacing(8)
            .align_x(Center)
            .into();
        }
        if let Some(user) = &self.scanned {
            return column![
                text(format!("Logging in as {}", clean(&user.username)))
                    .size(tokens.text.header)
                    .color(c.text_strong),
                text("Confirm the login on your phone.").color(c.text_muted),
            ]
            .spacing(8)
            .align_x(Center)
            .into();
        }
        match &self.qr {
            Some(data) => container(qr_code(data).cell_size(5).style(move |_| qr_code::Style {
                cell: c.qr_cell,
                background: c.qr_background,
            }))
            .padding(12)
            .style(theme::rounded_panel(
                c.qr_background,
                c.qr_cell,
                tokens.shape.radius,
            ))
            .into(),
            None if self.qr_task.is_some() => {
                text("Getting a QR code...").color(c.text_muted).into()
            }
            None => column![].into(),
        }
    }

    fn token_view<'a>(&'a self, tokens: &'a Tokens) -> Element<'a, Message> {
        let c = tokens.colors;
        let s = tokens.shape;
        column![
            text_input("Token", &self.token_input)
                .secure(true)
                .on_input(|value| Message::Login(Msg::TokenChanged(Secret(value))))
                .on_submit(Message::Login(Msg::SubmitToken))
                .padding(10)
                .style(theme::input(c, s.radius)),
            button(center(text("Log in")).height(20))
                .width(Fill)
                .padding(10)
                .style(theme::primary_button(c, s.radius))
                .on_press(Message::Login(Msg::SubmitToken)),
            text("Pasting a token copied from another session can log that session out.")
                .size(tokens.text.small)
                .color(c.text_muted),
        ]
        .spacing(12)
        .into()
    }
}

/// Opens the local captcha page in the browser. Only our own 127.0.0.1 page is
/// opened from here.
fn open_captcha(url: &str) -> Result<(), String> {
    if !is_local_page(url) {
        return Err("That isn't the local captcha page.".into());
    }
    open::that_detached(url)
        .map_err(|e| format!("Couldn't open your browser ({e}). Open {url} yourself."))
}

/// `http://127.0.0.1:<port>/...` and nothing else. A prefix check isn't
/// enough: in `http://127.0.0.1:1@evil.example/` the host is `evil.example`
/// (#10), so everything up to the path has to be just the port.
fn is_local_page(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://127.0.0.1:") else {
        return false;
    };
    let port = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_local_captcha_page_opens() {
        assert!(open_captcha("https://evil.example/").is_err());
        assert!(open_captcha("file:///etc/passwd").is_err());
        assert!(is_local_page("http://127.0.0.1:51234/abc123/"));
        assert!(!is_local_page("http://127.0.0.1:1@evil.example/"));
        assert!(!is_local_page("http://127.0.0.1:80\\@evil.example/"));
        assert!(!is_local_page("http://127.0.0.1:99999/"));
        assert!(!is_local_page("http://127.0.0.1:/"));
        assert!(!is_local_page("http://127.0.0.1.evil.example:80/"));
    }

    #[test]
    fn typed_token_is_redacted_in_debug() {
        let msg = Msg::TokenChanged(Secret("mfa.supersecret".into()));
        assert!(!format!("{msg:?}").contains("supersecret"));
    }
}
