mod account;
mod error;
mod login;
mod store;

pub use account::{Account, MIN_NEXTCLOUD_MAJOR, check_server, parse_server_url};
pub use error::AuthError;
pub use login::{
    LOGIN_FLOW_LIFETIME, LOGIN_POLL_INTERVAL, LogoutOutcome, PendingLogin, Session,
    login_with_app_password, logout, start_browser_login,
};
pub use store::{CredentialStore, KeyringStore, MemoryStore, StoredLogin};

pub type Result<T> = std::result::Result<T, AuthError>;
