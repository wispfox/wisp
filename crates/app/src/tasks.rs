//! Async work started from the UI: logging in, the gateway connection and
//! REST calls. Errors are turned into strings here, since UI messages have to
//! be `Clone` and core's `Error` isn't.

use std::sync::Arc;

use iced::futures::channel::mpsc::Sender;
use iced::futures::SinkExt;
use iced::task::{self, Task};
use wisp_core::auth::captcha::{Challenge, Page};
use wisp_core::auth::{remote, storage};
use wisp_core::gateway;
use wisp_core::http::{Http, MessagesAnchor};
use wisp_core::model::{Id, User};
use wisp_core::upload::Upload;
use wisp_core::{Error, Token};

use crate::app::Message;
use crate::{chat, login};

/// Messages fetched per request when opening a channel or scrolling back.
pub const PAGE_SIZE: u8 = 50;

#[derive(Debug, Clone)]
pub struct Session {
    pub token: Token,
    pub user: User,
}

/// The credential store talks to the OS (D-Bus on Linux), so keep it off the
/// async runtime's worker threads.
async fn in_background<T: Send + 'static>(
    f: impl FnOnce() -> wisp_core::Result<T> + Send + 'static,
) -> wisp_core::Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| Err(Error::Storage(format!("credential store task failed: {e}"))))
}

/// Uses the saved token if there is one and Discord still accepts it.
pub async fn saved_login() -> Result<Option<Session>, String> {
    let Some(token) = in_background(storage::load)
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    let checked = async { Http::new(&token)?.current_user().await }.await;
    match checked {
        Ok(user) => Ok(Some(Session { token, user })),
        Err(Error::InvalidToken) => {
            let _ = in_background(storage::clear).await;
            Ok(None)
        }
        Err(err) => Err(err.to_string()),
    }
}

/// Checks a new token and saves it for next time.
pub async fn log_in(token: Token) -> Result<Session, String> {
    let checked = async { Http::new(&token)?.current_user().await }.await;
    let user = checked.map_err(|err| match err {
        Error::InvalidToken => "Discord didn't accept that token.".to_owned(),
        err => err.to_string(),
    })?;
    let saved = token.clone();
    if let Err(err) = in_background(move || storage::save(&saved)).await {
        tracing::warn!(%err, "couldn't save the login");
    }
    Ok(Session { token, user })
}

pub async fn forget_login() {
    if let Err(err) = in_background(storage::clear).await {
        tracing::warn!(%err, "couldn't remove the saved login");
    }
}

/// Runs QR login, reporting progress and the result as login messages.
pub fn qr_login() -> (Task<Message>, task::Handle) {
    Task::run(
        iced::stream::channel(16, async |mut output: Sender<Message>| {
            let mut updates = output.clone();
            let on_event = move |event| {
                let _ = updates.try_send(Message::Login(login::Msg::Remote(event)));
            };
            let captcha_output = output.clone();
            let solve_captcha = move |challenge: Challenge| {
                let mut output = captcha_output.clone();
                async move {
                    let page = match Page::open(&challenge).await {
                        Ok(page) => page,
                        Err(err) => {
                            let msg = login::Msg::CaptchaFailed(err.to_string());
                            let _ = output.send(Message::Login(msg)).await;
                            return None;
                        }
                    };
                    let shown = login::Msg::Captcha(page.url());
                    let _ = output.send(Message::Login(shown)).await;
                    page.wait().await
                }
            };
            let result = remote::login(on_event, solve_captcha).await;
            let result = result.map_err(|e| e.to_string());
            let _ = output
                .send(Message::Login(login::Msg::QrDone(result)))
                .await;
        }),
        std::convert::identity,
    )
    .abortable()
}

/// Connects to the gateway. Aborting the returned handle closes the connection.
pub fn connect(token: Token) -> (Task<Message>, task::Handle) {
    Task::run(
        iced::stream::channel(100, async move |mut output: Sender<Message>| {
            let (handle, mut events) = gateway::spawn(token);
            let started = Message::Chat(chat::Msg::GatewayStarted(handle));
            if output.send(started).await.is_err() {
                return;
            }
            while let Some(event) = events.recv().await {
                let event = Message::Chat(chat::Msg::Gateway(Arc::new(event)));
                if output.send(event).await.is_err() {
                    return;
                }
            }
        }),
        std::convert::identity,
    )
    .abortable()
}

/// Loads the latest messages, or the page before `before`.
pub fn load_messages(http: Http, channel_id: Id, before: Option<Id>) -> Task<Message> {
    Task::perform(
        async move {
            let anchor = match &before {
                Some(id) => MessagesAnchor::Before(id),
                None => MessagesAnchor::Latest,
            };
            let result = http
                .messages(&channel_id, anchor, PAGE_SIZE)
                .await
                .map_err(|e| e.to_string());
            (channel_id, before.is_some(), result)
        },
        |(channel_id, older, result)| {
            Message::Chat(chat::Msg::History {
                channel_id,
                older,
                result,
            })
        },
    )
}

/// Sends `content` with `files` attached. `typed` is what the user typed
/// (before mentions and `:shortcodes:` were expanded), handed back with the
/// files so a failed send can be put back.
pub fn send_message(
    http: Http,
    channel_id: Id,
    content: String,
    typed: String,
    files: Vec<Upload>,
) -> Task<Message> {
    let channel = channel_id.clone();
    let sent = files.clone();
    Task::perform(
        async move {
            http.send_message_with_files(&channel_id, &content, &sent)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        },
        move |result| {
            Message::Chat(chat::Msg::Sent {
                channel: channel.clone(),
                typed: typed.clone(),
                files: files.clone(),
                result,
            })
        },
    )
}

/// Opens the system's file dialog to pick files to attach.
pub fn pick_files() -> Task<Message> {
    Task::perform(
        async {
            rfd::AsyncFileDialog::new()
                .set_title("Attach files")
                .pick_files()
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|file| file.path().to_owned())
                .collect::<Vec<_>>()
        },
        |paths| Message::Chat(chat::Msg::FilesChosen(paths)),
    )
}

pub fn trigger_typing(http: Http, channel_id: Id) -> Task<Message> {
    Task::future(async move {
        if let Err(err) = http.trigger_typing(&channel_id).await {
            tracing::debug!(%err, "typing indicator failed");
        }
    })
    .discard()
}
