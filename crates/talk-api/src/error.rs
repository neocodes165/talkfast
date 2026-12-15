use std::time::Duration;

// Display texts are German because they are shown to users and operators.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("Ungültige Serveradresse: {0}")]
    InvalidUrl(String),

    #[error("Netzwerkfehler: {0}")]
    Network(#[from] reqwest::Error),

    #[error("Der Server leitet auf eine andere Adresse um: {location}")]
    Redirected { location: String },

    #[error("Anmeldung abgelehnt: App-Passwort ungültig oder widerrufen")]
    Unauthorized,

    #[error("Nicht gefunden")]
    NotFound,

    #[error("Die Unterhaltung ist durch die Lobby gesperrt")]
    LobbyActive,

    #[error("Die Nachricht ist zu lang")]
    MessageTooLong,

    #[error("Diese App-Version wird vom Server nicht mehr unterstützt: {0}")]
    ClientTooOld(String),

    #[error("Zu viele Anfragen, bitte später erneut versuchen")]
    RateLimited { retry_after: Option<Duration> },

    #[error("Der Server befindet sich im Wartungsmodus")]
    Maintenance,

    #[error("Unerwartete Serverantwort {status}: {message}")]
    Status { status: u16, message: String },

    #[error("Antwort des Servers nicht lesbar: {0}")]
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
