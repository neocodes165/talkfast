use std::collections::HashMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::serde_util::{map_or_empty_list, object_or_empty, string_or_number};

// Wraps credentials so they never end up in Debug output or logs.
#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretString(***)")
    }
}

// Fields of status.php, see nextcloud/server status.php.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerStatus {
    pub installed: bool,
    pub maintenance: bool,
    #[serde(default)]
    pub needs_db_upgrade: bool,
    pub version: String,
    #[serde(rename = "versionstring")]
    pub version_string: String,
    #[serde(rename = "productname", default)]
    pub product_name: String,
}

impl ServerStatus {
    pub fn major_version(&self) -> Option<u32> {
        self.version.split('.').next()?.parse().ok()
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Capabilities {
    #[serde(default, deserialize_with = "object_or_empty")]
    pub spreed: Option<SpreedCapabilities>,
    #[serde(default, deserialize_with = "object_or_empty")]
    pub notify_push: Option<NotifyPush>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct SpreedCapabilities {
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub config: SpreedConfig,
}

impl SpreedCapabilities {
    pub fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct SpreedConfig {
    #[serde(default)]
    pub chat: ChatConfig,
    #[serde(default)]
    pub signaling: SignalingConfig,
    #[serde(default)]
    pub conversations: ConversationsConfig,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ConversationsConfig {
    // False: the user may only start one-to-one conversations (capabilities.md, 9.0).
    #[serde(rename = "can-create")]
    pub can_create: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ChatConfig {
    #[serde(rename = "max-length")]
    pub max_length: Option<u32>,
    #[serde(rename = "read-privacy")]
    pub read_privacy: Option<i32>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct SignalingConfig {
    pub mode: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct NotifyPush {
    #[serde(rename = "type", default)]
    pub types: Vec<String>,
    pub endpoints: NotifyPushEndpoints,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct NotifyPushEndpoints {
    pub websocket: String,
    pub pre_auth: Option<String>,
}

// Conversation types from spreed docs/constants.md.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "i32", into = "i32")]
pub enum RoomType {
    OneToOne,
    Group,
    Public,
    Changelog,
    FormerOneToOne,
    NoteToSelf,
    Unknown(i32),
}

impl From<RoomType> for i32 {
    fn from(value: RoomType) -> Self {
        match value {
            RoomType::OneToOne => 1,
            RoomType::Group => 2,
            RoomType::Public => 3,
            RoomType::Changelog => 4,
            RoomType::FormerOneToOne => 5,
            RoomType::NoteToSelf => 6,
            RoomType::Unknown(other) => other,
        }
    }
}

impl From<i32> for RoomType {
    fn from(value: i32) -> Self {
        match value {
            1 => Self::OneToOne,
            2 => Self::Group,
            3 => Self::Public,
            4 => Self::Changelog,
            5 => Self::FormerOneToOne,
            6 => Self::NoteToSelf,
            other => Self::Unknown(other),
        }
    }
}

// Subset of the conversation object (spreed docs/conversation.md) the client uses.
// Fields added in later Talk versions default so older servers still parse.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Room {
    pub id: i64,
    pub token: String,
    #[serde(rename = "type")]
    pub room_type: RoomType,
    #[serde(default)]
    pub name: String,
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    pub last_activity: i64,
    #[serde(default)]
    pub unread_messages: i64,
    #[serde(default)]
    pub unread_mention: bool,
    #[serde(default)]
    pub unread_mention_direct: bool,
    #[serde(default)]
    pub last_read_message: i64,
    #[serde(default)]
    pub last_common_read_message: i64,
    #[serde(default)]
    pub read_only: i32,
    #[serde(default)]
    pub notification_level: i32,
    #[serde(default)]
    pub is_favorite: bool,
    #[serde(default)]
    pub is_archived: bool,
    #[serde(default)]
    pub permissions: i64,
    #[serde(default)]
    pub lobby_state: i32,
    #[serde(default, deserialize_with = "object_or_empty")]
    pub last_message: Option<Box<Message>>,
    pub status: Option<String>,
    pub status_message: Option<String>,
    // The current user as a participant; differs from the login name with some
    // user backends (e.g. user_oidc).
    #[serde(default)]
    pub actor_type: String,
    #[serde(default)]
    pub actor_id: String,
}

impl Room {
    pub fn is_read_only(&self) -> bool {
        self.read_only == 1
    }
}

// Message object from spreed docs/chat.md.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: i64,
    pub token: String,
    pub actor_type: String,
    pub actor_id: String,
    #[serde(default)]
    pub actor_display_name: String,
    pub timestamp: i64,
    #[serde(default)]
    pub system_message: String,
    pub message_type: String,
    #[serde(default)]
    pub is_replyable: bool,
    #[serde(default)]
    pub reference_id: String,
    pub message: String,
    #[serde(default, deserialize_with = "map_or_empty_list")]
    pub message_parameters: HashMap<String, RichObject>,
    #[serde(default)]
    pub expiration_timestamp: i64,
    #[serde(default, deserialize_with = "object_or_empty")]
    pub parent: Option<Parent>,
    #[serde(default, deserialize_with = "map_or_empty_list")]
    pub reactions: HashMap<String, i64>,
    #[serde(default)]
    pub reactions_self: Vec<String>,
    #[serde(default)]
    pub markdown: bool,
    pub last_edit_timestamp: Option<i64>,
    #[serde(default)]
    pub silent: bool,
}

impl Message {
    pub fn is_system(&self) -> bool {
        self.message_type == "system"
    }

    pub fn is_deleted(&self) -> bool {
        self.message_type == "comment_deleted"
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Parent {
    Message(Box<Message>),
    Deleted { id: i64, deleted: bool },
}

impl Parent {
    pub fn id(&self) -> i64 {
        match self {
            Self::Message(message) => message.id,
            Self::Deleted { id, .. } => *id,
        }
    }
}

// Rich object parameter referenced by `{key}` placeholders in message texts.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RichObject {
    #[serde(rename = "type")]
    pub object_type: String,
    #[serde(deserialize_with = "string_or_number")]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

// Notification object from nextcloud/notifications docs/ocs-endpoint-v2.md.
#[derive(Debug, Clone, Deserialize)]
pub struct Notification {
    pub notification_id: i64,
    pub app: String,
    pub user: String,
    pub datetime: String,
    pub object_type: String,
    pub object_id: String,
    pub subject: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub link: String,
    #[serde(rename = "subjectRich", default)]
    pub subject_rich: String,
    #[serde(
        rename = "subjectRichParameters",
        default,
        deserialize_with = "map_or_empty_list"
    )]
    pub subject_rich_parameters: HashMap<String, RichObject>,
    // Only in the documentation's example, not its field table.
    #[serde(rename = "shouldNotify")]
    pub should_notify: Option<bool>,
}
