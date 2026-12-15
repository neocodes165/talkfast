use talk_api::SecretString;
use url::Url;

use crate::view::{MessageView, PendingMessage, RoomSummary};

// A Talk notification for the desktop. Title and body are localised by the server
// in the user's Nextcloud language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationView {
    pub id: i64,
    // Room to open on activation, when the notification belongs to one.
    pub token: Option<String>,
    pub title: String,
    pub body: String,
}

#[derive(Debug)]
pub enum Command {
    // Login Flow v2; answered with LoginPageReady, then LoggedIn or LoginFailed.
    StartBrowserLogin {
        server: String,
    },
    CancelLogin,
    LoginWithAppPassword {
        server: String,
        login_name: String,
        app_password: SecretString,
    },
    Logout,
    // Shows the cached timeline at once, then syncs and long-polls this room.
    OpenRoom {
        token: String,
    },
    CloseRoom,
    // Messages older than `before`, from the cache first, then from the server.
    LoadOlder {
        token: String,
        before: i64,
    },
    Send {
        token: String,
        text: String,
        reply_to: Option<i64>,
    },
    RetrySend {
        local_id: i64,
    },
    DiscardPending {
        local_id: i64,
    },
    MarkRead {
        token: String,
        message_id: i64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountInfo {
    pub server: Url,
    pub login_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    Online,
    // The message explains the last error; cached content stays usable.
    Offline { message: String },
}

// Timeline events address messages by id: Appended and Updated replace a message
// with the same id if the UI already shows it.
#[derive(Debug, Clone)]
pub enum Event {
    // Without a Secret Service no login can be stored; the UI explains the setup.
    KeyringUnavailable {
        message: String,
    },
    LoginRequired {
        reason: Option<String>,
    },
    LoginPageReady {
        url: Url,
    },
    LoginFailed {
        message: String,
    },
    LoggedIn {
        account: AccountInfo,
    },
    // Set when the app password could not be revoked on the server.
    LoggedOut {
        warning: Option<String>,
    },
    // The cache was discarded (missing or wrong key, other account); it refills from
    // the server.
    CacheReset {
        reason: String,
    },
    Rooms(Vec<RoomSummary>),
    TimelineReset {
        token: String,
        messages: Vec<MessageView>,
        complete: bool,
    },
    TimelineAppended {
        token: String,
        messages: Vec<MessageView>,
    },
    TimelinePrepended {
        token: String,
        messages: Vec<MessageView>,
        complete: bool,
    },
    TimelineUpdated {
        token: String,
        messages: Vec<MessageView>,
    },
    Outbox {
        token: String,
        pending: Vec<PendingMessage>,
    },
    Connection(ConnectionState),
    // New notifications to show on the desktop, oldest first.
    Notifications(Vec<NotificationView>),
    // Server-side notification ids that were read or removed elsewhere.
    NotificationsWithdrawn(Vec<i64>),
    Error {
        message: String,
    },
}
