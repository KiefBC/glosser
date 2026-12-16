use thiserror::Error;

/// Base error type for the miner application
#[derive(Error, Debug)]
pub enum MinerError {
    #[error("Application was requested to exit")]
    ExitRequest,

    #[error("Application was requested to reload entirely")]
    ReloadRequest,

    #[error("Unknown miner error: {0}")]
    Unknown(String),

    #[error("Request error: {0}")]
    Request(String),

    #[error("Request became invalid during its retry loop")]
    RequestInvalid,

    #[error("Websocket has been closed")]
    WebsocketClosed {
        received: bool,
    },

    #[error("Login error: {0}")]
    Login(String),

    #[error("Captcha is required")]
    CaptchaRequired,

    #[error("GQL error: {0}")]
    GQL(String),
}

impl MinerError {
    pub fn unknown<S: Into<String>>(msg: S) -> Self {
        MinerError::Unknown(msg.into())
    }

    pub fn request<S: Into<String>>(msg: S) -> Self {
        MinerError::Request(msg.into())
    }

    pub fn login<S: Into<String>>(msg: S) -> Self {
        MinerError::Login(msg.into())
    }

    pub fn gql<S: Into<String>>(msg: S) -> Self {
        MinerError::GQL(msg.into())
    }

    pub fn websocket_closed(received: bool) -> Self {
        MinerError::WebsocketClosed { received }
    }
}

/// Result type alias for miner operations
pub type Result<T> = std::result::Result<T, MinerError>;

/// Extension trait to convert various errors to MinerError
pub trait MinerErrorExt {
    fn into_miner_error(self) -> MinerError;
}

impl<T> MinerErrorExt for std::result::Result<T, MinerError> {
    fn into_miner_error(self) -> MinerError {
        match self {
            Ok(_val) => MinerError::Unknown("Success".to_string()),
            Err(err) => err,
        }
    }
}

impl From<reqwest::Error> for MinerError {
    fn from(err: reqwest::Error) -> Self {
        MinerError::Request(err.to_string())
    }
}

impl From<serde_json::Error> for MinerError {
    fn from(err: serde_json::Error) -> Self {
        MinerError::Request(format!("JSON error: {}", err))
    }
}

impl From<tokio_tungstenite::tungstenite::Error> for MinerError {
    fn from(err: tokio_tungstenite::tungstenite::Error) -> Self {
        if let tokio_tungstenite::tungstenite::Error::ConnectionClosed = err {
            MinerError::WebsocketClosed { received: false }
        } else {
            MinerError::Request(format!("WebSocket error: {}", err))
        }
    }
}

impl From<anyhow::Error> for MinerError {
    fn from(err: anyhow::Error) -> Self {
        MinerError::Unknown(err.to_string())
    }
}