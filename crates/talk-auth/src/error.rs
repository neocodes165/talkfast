use talk_api::{ApiError, Text, tr};

// Display is English for logs; `text()` is the message for the user, translated in the UI.
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("Invalid server address: {0}")]
    InvalidServerUrl(Text),

    #[error("Nextcloud is not fully installed on this server")]
    NotInstalled,

    #[error("The server is under maintenance, please try again later")]
    Maintenance,

    #[error("Nextcloud {found} is too old, TalkFast needs at least version {minimum}")]
    ServerTooOld { found: String, minimum: u32 },

    #[error("Nextcloud Talk is not installed on this server or not enabled for this account")]
    TalkMissing,

    #[error("Login rejected: login name or app password is wrong or was revoked")]
    InvalidCredentials,

    #[error("The browser login was not completed within 20 minutes")]
    LoginExpired,

    #[error("No keyring available ({0})")]
    KeyringUnavailable(String),

    #[error("Unlocking the keyring was cancelled")]
    KeyringDismissed,

    #[error("Keyring error: {0}")]
    Keyring(String),

    #[error("The stored login in the keyring is incomplete")]
    CorruptEntry,

    #[error(transparent)]
    Api(ApiError),
}

impl AuthError {
    pub fn text(&self) -> Text {
        match self {
            Self::InvalidServerUrl(reason) => {
                tr("Invalid server address: {reason}").arg("reason", reason.clone())
            }
            Self::NotInstalled => tr("Nextcloud is not fully installed on this server"),
            Self::Maintenance => tr("The server is under maintenance, please try again later"),
            Self::ServerTooOld { found, minimum } => {
                tr("Nextcloud {found} is too old, TalkFast needs at least version {minimum}")
                    .arg("found", found.as_str())
                    .arg("minimum", minimum.to_string())
            }
            Self::TalkMissing => tr(
                "Nextcloud Talk is not installed on this server or not enabled for this account",
            ),
            Self::InvalidCredentials => {
                tr("Login rejected: login name or app password is wrong or was revoked")
            }
            Self::LoginExpired => tr("The browser login was not completed within 20 minutes"),
            Self::KeyringUnavailable(reason) => tr(
                "No keyring available ({reason}). Please set up and unlock a Secret Service such as GNOME Keyring or KWallet",
            )
            .arg("reason", reason.as_str()),
            Self::KeyringDismissed => tr("Unlocking the keyring was cancelled"),
            Self::Keyring(error) => tr("Keyring error: {error}").arg("error", error.as_str()),
            Self::CorruptEntry => tr("The stored login in the keyring is incomplete"),
            Self::Api(error) => error.text(),
        }
    }

    pub fn is_transient(&self) -> bool {
        match self {
            Self::Api(error) => error.is_transient(),
            Self::Maintenance => true,
            _ => false,
        }
    }
}

impl From<ApiError> for AuthError {
    fn from(error: ApiError) -> Self {
        match error {
            ApiError::Unauthorized => Self::InvalidCredentials,
            ApiError::InvalidUrl(message) => Self::InvalidServerUrl(message),
            ApiError::Maintenance => Self::Maintenance,
            other => Self::Api(other),
        }
    }
}

impl From<oo7::Error> for AuthError {
    fn from(error: oo7::Error) -> Self {
        use oo7::dbus::Error as DBus;
        match error {
            oo7::Error::DBus(DBus::Dismissed) => Self::KeyringDismissed,
            oo7::Error::DBus(DBus::ZBus(e)) => Self::KeyringUnavailable(e.to_string()),
            oo7::Error::DBus(DBus::NotFound(name)) => Self::KeyringUnavailable(name),
            other => Self::Keyring(other.to_string()),
        }
    }
}
