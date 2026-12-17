use std::time::Duration;

use crate::text::{Text, tr};

// Display is English for logs; `text()` is the message for the user, translated in the UI.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("Invalid server address: {0}")]
    InvalidUrl(Text),

    #[error("Network error: {0}")]
    Network(#[from] reqwest::Error),

    #[error("The server redirects to another address: {location}")]
    Redirected { location: String },

    #[error("Login rejected: app password invalid or revoked")]
    Unauthorized,

    #[error("Not found")]
    NotFound,

    #[error("The conversation is locked by the lobby")]
    LobbyActive,

    #[error("The message is too long")]
    MessageTooLong,

    #[error("The server no longer supports this app version: {0}")]
    ClientTooOld(String),

    #[error("Too many requests, please try again later")]
    RateLimited { retry_after: Option<Duration> },

    #[error("The server is in maintenance mode")]
    Maintenance,

    #[error("Unexpected server response {status}: {message}")]
    Status { status: u16, message: String },

    #[error("Server response not readable: {0}")]
    Decode(String),
}

impl ApiError {
    // Errors worth retrying with backoff; everything else needs user action or a
    // code fix and must not be retried in a loop.
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Network(error) => {
                (error.is_timeout() || error.is_connect() || error.is_request())
                    && !is_certificate_error(error)
            }
            Self::RateLimited { .. } | Self::Maintenance => true,
            Self::Status { status, .. } => *status >= 500,
            _ => false,
        }
    }

    pub fn text(&self) -> Text {
        match self {
            Self::InvalidUrl(reason) => {
                tr("Invalid server address: {reason}").arg("reason", reason.clone())
            }
            Self::Network(error) if is_certificate_error(error) => {
                tr("The server certificate is not trusted: {error}").arg("error", error.to_string())
            }
            Self::Network(error) => tr("Network error: {error}").arg("error", error.to_string()),
            Self::Redirected { location } => {
                tr("The server redirects to another address: {location}")
                    .arg("location", location.as_str())
            }
            Self::Unauthorized => tr("Login rejected: app password invalid or revoked"),
            Self::NotFound => tr("Not found"),
            Self::LobbyActive => tr("The conversation is locked by the lobby"),
            Self::MessageTooLong => tr("The message is too long"),
            Self::ClientTooOld(version) => {
                tr("The server no longer supports this app version: {version}")
                    .arg("version", version.as_str())
            }
            Self::RateLimited { .. } => tr("Too many requests, please try again later"),
            Self::Maintenance => tr("The server is in maintenance mode"),
            Self::Status { status, message } => {
                tr("Unexpected server response {status}: {message}")
                    .arg("status", status.to_string())
                    .arg("message", message.as_str())
            }
            Self::Decode(error) => {
                tr("Server response not readable: {error}").arg("error", error.as_str())
            }
        }
    }

    pub fn is_certificate_error(&self) -> bool {
        matches!(self, Self::Network(error) if is_certificate_error(error))
    }
}

// reqwest exposes TLS failures only as connect errors; the rustls error text in the
// source chain is the only signal without depending on rustls directly.
fn is_certificate_error(error: &reqwest::Error) -> bool {
    let mut source: Option<&dyn std::error::Error> = Some(error);
    while let Some(current) = source {
        if current.to_string().to_lowercase().contains("certificate") {
            return true;
        }
        source = current.source();
    }
    false
}
