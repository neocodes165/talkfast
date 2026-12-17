use talk_api::SecretString;
use url::Url;

use crate::view::{MessageView, NotificationLevel, PendingMessage, Presence, RoomSummary};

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
    // Results arrive as TimelineUpdated through the open chat; failures as Error.
    SetReaction {
        token: String,
        message_id: i64,
        emoji: String,
        add: bool,
    },
    EditMessage {
        token: String,
        message_id: i64,
        text: String,
    },
    DeleteMessage {
        token: String,
        message_id: i64,
    },
    // Moves the read marker back on the server (capability `chat-unread`).
    MarkUnread {
        token: String,
    },
    // Answered with PeopleFound for this query.
    SearchPeople {
        query: String,
        include_groups: bool,
    },
    // Answered with ChatCreated or ChatCreationFailed.
    CreateChat(NewChat),
    // Answered with MentionsFound for this room and query.
    SearchMentions {
        token: String,
        query: String,
    },
    // Searches all conversations on the server. Answered with MessagesFound; `cursor`
    // from an earlier answer gets the next page.
    SearchMessages {
        query: String,
        cursor: Option<String>,
    },
    // Answered with OwnStatus; failures as Error.
    SetStatus(Presence),
    // The room list follows; failures as Error.
    SetNotificationLevel {
        token: String,
        level: NotificationLevel,
    },
    // Answered with PreviewLoaded or PreviewFailed (logged).
    LoadPreview {
        file_id: String,
        etag: String,
        size: u32,
    },
}

// What the server allows, from its capabilities. Defaults for servers that do not
// report a value: the server decides and reports an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerFeatures {
    // False: only one-to-one conversations may be started.
    pub can_create_groups: bool,
    pub reactions: bool,
    // Own messages, up to 24 hours old (spreed docs/chat.md).
    pub edit_messages: bool,
    // Without it, own messages can only be deleted for 6 hours (spreed docs/chat.md).
    pub delete_messages_unlimited: bool,
    pub mark_unread: bool,
}

impl Default for ServerFeatures {
    fn default() -> Self {
        Self {
            can_create_groups: true,
            reactions: true,
            edit_messages: true,
            delete_messages_unlimited: false,
            mark_unread: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewChat {
    // Opens the existing conversation when there already is one.
    OneToOne {
        user_id: String,
    },
    Group {
        name: String,
        members: Vec<PersonView>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SearchResults {
    pub hits: Vec<SearchHitView>,
    pub next_cursor: Option<String>,
}

// Hit of the message search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHitView {
    pub token: String,
    pub message_id: i64,
    // "Name" or "Name in Conversation", as the server words it.
    pub title: String,
    pub text: String,
    pub timestamp: i64,
}

// Entry of the mention autocomplete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionView {
    // The id as written after `@`; a typed word equal to it picks this entry.
    pub id: String,
    pub label: String,
    // What goes into the message, e.g. `@bob` or `@"anna maier"`.
    pub markup: String,
    // Extra line, e.g. "All 2 participants" for the everyone entry.
    pub detail: Option<String>,
}

// A user or group from the people search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonView {
    pub id: String,
    pub label: String,
    // `users` or `groups`.
    pub source: String,
    // Tells apart people with the same name, e.g. the email address.
    pub detail: Option<String>,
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
    // Sent after login.
    ServerFeatures(ServerFeatures),
    // Own status after login and after SetStatus; None without user_status or when it
    // could not be read.
    OwnStatus(Option<Presence>),
    // The preview could not be loaded; it may be asked for again later.
    PreviewFailed {
        file_id: String,
        etag: String,
    },
    // Encoded image (PNG or JPEG) as the server sent it.
    PreviewLoaded {
        file_id: String,
        etag: String,
        size: u32,
        data: std::sync::Arc<Vec<u8>>,
    },
    // `token` and `query` as sent, so answers to older searches can be dropped.
    // Empty on errors: the composer just shows no suggestions.
    MentionsFound {
        token: String,
        query: String,
        suggestions: Vec<MentionView>,
    },
    // `query` and `cursor` as sent, so answers to older searches can be dropped. The
    // error is a message for the user.
    MessagesFound {
        query: String,
        cursor: Option<String>,
        result: Result<SearchResults, String>,
    },
    // `query` as sent, so answers to older searches can be dropped.
    PeopleFound {
        query: String,
        result: Result<Vec<PersonView>, String>,
    },
    // `not_added`: labels of group members the server refused; the room exists anyway.
    ChatCreated {
        token: String,
        not_added: Vec<String>,
    },
    ChatCreationFailed {
        message: String,
    },
    Error {
        message: String,
    },
}
