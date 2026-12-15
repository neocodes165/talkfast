use talk_api::ApiError;

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("Ungültige Serveradresse: {0}")]
    InvalidServerUrl(String),

    #[error("Nextcloud ist auf diesem Server nicht vollständig installiert")]
    NotInstalled,

    #[error("Der Server wird gerade gewartet, bitte später erneut versuchen")]
    Maintenance,

    #[error("Nextcloud {found} ist zu alt, TalkFast braucht mindestens Version {minimum}")]
    ServerTooOld { found: String, minimum: u32 },

    #[error(
        "Nextcloud Talk ist auf diesem Server nicht installiert oder für dieses Konto gesperrt"
    )]
    TalkMissing,

    #[error("Anmeldung abgelehnt: Anmeldename oder App-Passwort ist falsch oder wurde widerrufen")]
    InvalidCredentials,

    #[error("Die Anmeldung im Browser wurde nicht innerhalb von 20 Minuten abgeschlossen")]
    LoginExpired,

    #[error(
        "Kein Schlüsselbund erreichbar ({0}). Bitte einen Secret-Service-Dienst wie GNOME Keyring oder KWallet einrichten und entsperren"
    )]
    KeyringUnavailable(String),

    #[error("Das Entsperren des Schlüsselbunds wurde abgebrochen")]
    KeyringDismissed,

    #[error("Fehler im Schlüsselbund: {0}")]
    Keyring(String),

    #[error("Der gespeicherte Zugang im Schlüsselbund ist unvollständig")]
    CorruptEntry,

    #[error(transparent)]
    Api(ApiError),
}

impl AuthError {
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
