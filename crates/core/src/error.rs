use tokio_tungstenite::tungstenite;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("websocket error: {0}")]
    WebSocket(Box<tungstenite::Error>),

    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("invalid json from discord: {0}")]
    Json(#[from] serde_json::Error),

    #[error("discord api returned {status}: {message}")]
    Api { status: u16, message: String },

    #[error("token is invalid or expired")]
    InvalidToken,

    #[error("qr login failed: {0}")]
    RemoteAuth(String),

    #[error("gateway: {0}")]
    Gateway(String),

    #[error("credential store: {0}")]
    Storage(String),

    #[error("captcha: {0}")]
    Captcha(String),

    #[error("media: {0}")]
    Media(String),

    #[error("upload: {0}")]
    Upload(String),
}

impl From<tungstenite::Error> for Error {
    fn from(err: tungstenite::Error) -> Self {
        Self::WebSocket(Box::new(err))
    }
}

pub type Result<T> = std::result::Result<T, Error>;
