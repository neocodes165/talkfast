mod chat;
mod client;
mod error;
mod login;
mod notifications;
mod people;
mod rooms;
mod search;
mod serde_util;
mod status;
mod text;
mod types;

pub use chat::{
    ChatPage, MAX_PAGE_SIZE, MAX_POLL_TIMEOUT_SECS, MAX_PREVIEW_BYTES, MentionSuggestion,
    OutgoingMessage,
};
pub use client::{Credentials, Fetch, ServerClient, TalkClient};
pub use error::ApiError;
pub use login::{LoginFlowPoll, LoginFlowResult, LoginFlowStart};
pub use notifications::NotificationsPage;
pub use people::Person;
pub use rooms::RoomList;
pub use search::{SearchHit, SearchPage};
pub use status::UserStatus;
pub use text::{Text, tr};
pub use types::{
    Capabilities, Message, Notification, NotifyPush, Parent, RichObject, Room, RoomType,
    SecretString, ServerStatus, SpreedCapabilities,
};

pub type Result<T> = std::result::Result<T, ApiError>;
