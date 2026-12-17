use std::collections::HashMap;

use talk_api::{Message, Parent, RichObject, RoomType};
use talk_store::{CachedRoom, OutboxEntry, OutboxState};

use crate::rich::{self, TextSpan};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomKind {
    OneToOne,
    Group,
    Public,
    NoteToSelf,
    Other,
}

// User status as Nextcloud reports it (user_status app).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Online,
    Away,
    Busy,
    DoNotDisturb,
    // Only ever the own status; others see an invisible user as offline.
    Invisible,
    Offline,
}

impl Presence {
    pub fn from_api(status: &str) -> Option<Self> {
        Some(match status {
            "online" => Self::Online,
            "away" => Self::Away,
            "busy" => Self::Busy,
            "dnd" => Self::DoNotDisturb,
            "invisible" => Self::Invisible,
            "offline" => Self::Offline,
            _ => return None,
        })
    }

    pub fn as_api(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Away => "away",
            Self::Busy => "busy",
            Self::DoNotDisturb => "dnd",
            Self::Invisible => "invisible",
            Self::Offline => "offline",
        }
    }
}

// Per conversation (spreed docs/constants.md, "Participant notification levels").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationLevel {
    // Never set by the user. The server notifies always in one-to-one conversations and
    // per admin setting in groups (spreed lib/Chat/Notifier.php). It cannot be set back.
    Default,
    Always,
    Mentions,
    Never,
}

impl NotificationLevel {
    pub fn from_api(level: i32) -> Self {
        match level {
            1 => Self::Always,
            2 => Self::Mentions,
            3 => Self::Never,
            _ => Self::Default,
        }
    }

    pub fn as_api(self) -> i32 {
        match self {
            Self::Default => 0,
            Self::Always => 1,
            Self::Mentions => 2,
            Self::Never => 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomSummary {
    pub token: String,
    pub name: String,
    pub kind: RoomKind,
    pub last_activity: i64,
    pub unread: i64,
    pub mentioned: bool,
    // "Author: text" of the latest message.
    pub preview: Option<String>,
    pub read_only: bool,
    pub favorite: bool,
    pub notification_level: NotificationLevel,
    // The other person's status, one-to-one conversations only.
    pub presence: Option<Presence>,
    pub status_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reaction {
    pub emoji: String,
    pub count: i64,
    pub own: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyPreview {
    pub id: i64,
    pub author: String,
    pub text: String,
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageView {
    pub id: i64,
    pub author: String,
    pub author_id: String,
    pub own: bool,
    pub timestamp: i64,
    // As shown: placeholders such as {mention-user1} replaced, Markdown markers removed.
    pub text: String,
    // Formatting of `text`: mentions, links, Markdown emphasis and code.
    pub spans: Vec<TextSpan>,
    // For the clipboard: as typed, with Markdown and link targets, mentions as names.
    pub copy_text: String,
    pub system: bool,
    pub deleted: bool,
    pub edited: bool,
    // Text for the composer when editing, with mentions as `@id`; None when the message
    // holds files or other objects that can not be written by hand.
    pub edit_text: Option<String>,
    pub reply_to: Option<ReplyPreview>,
    pub reactions: Vec<Reaction>,
    // Files shared with the message, in order of appearance in the text.
    pub attachments: Vec<Attachment>,
    // The text holds nothing but the file names, so it need not be shown twice.
    pub text_is_attachments: bool,
}

// A file shared in the chat, from the `file` rich object (format checked against
// Talk 25; the docs do not describe it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub file_id: String,
    pub name: String,
    pub mimetype: String,
    pub size: Option<u64>,
    // Opens the file in the Nextcloud web interface.
    pub link: Option<String>,
    // Changes with the file content; previews are cached per etag.
    pub etag: String,
    pub has_preview: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

// Files in the order their placeholders appear, then files without a placeholder: a
// share with a caption has the caption as text and the file only as a parameter
// (checked against Talk 25).
fn attachments(text: &str, parameters: &HashMap<String, RichObject>) -> Vec<Attachment> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else { break };
        let key = &after[..close];
        if let Some(object) = parameters.get(key)
            && object.object_type == "file"
            && !found.iter().any(|a: &Attachment| a.file_id == object.id)
        {
            found.push(attachment(object));
        }
        rest = &after[close + 1..];
    }
    let mut unplaced: Vec<(&String, &RichObject)> = parameters
        .iter()
        .filter(|(_, object)| object.object_type == "file")
        .filter(|(_, object)| !found.iter().any(|a| a.file_id == object.id))
        .collect();
    unplaced.sort_by_key(|(key, _)| *key);
    found.extend(unplaced.into_iter().map(|(_, object)| attachment(object)));
    found
}

fn attachment(object: &RichObject) -> Attachment {
    // Talk sends these as strings; numbers are accepted too.
    let field = |name: &str| {
        let value = object.extra.get(name)?;
        value
            .as_str()
            .map(str::to_owned)
            .or_else(|| value.as_u64().map(|n| n.to_string()))
    };
    Attachment {
        file_id: object.id.clone(),
        name: object.name.clone(),
        mimetype: field("mimetype").unwrap_or_default(),
        size: field("size").and_then(|s| s.parse().ok()),
        link: field("link").filter(|l| l.starts_with("https://") || l.starts_with("http://")),
        etag: field("etag").unwrap_or_default(),
        has_preview: field("preview-available").as_deref() == Some("yes"),
        width: field("width").and_then(|s| s.parse().ok()),
        height: field("height").and_then(|s| s.parse().ok()),
    }
}

// True when only file placeholders and whitespace make up the text.
fn only_files(text: &str, parameters: &HashMap<String, RichObject>) -> bool {
    let mut rest = text.trim();
    let mut any = false;
    while let Some(after) = rest.strip_prefix('{') {
        let Some(close) = after.find('}') else {
            return false;
        };
        if parameters
            .get(&after[..close])
            .is_none_or(|o| o.object_type != "file")
        {
            return false;
        }
        any = true;
        rest = after[close + 1..].trim_start();
    }
    any && rest.is_empty()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingMessage {
    pub local_id: i64,
    pub text: String,
    pub reply_to: Option<i64>,
    pub failed: bool,
}

// System messages that only announce a change of their parent message (verified
// against Talk 25: the parent carries the updated message). They are not shown;
// their parent replaces the earlier version instead. reaction_deleted is assumed to
// behave like reaction_revoked.
pub(crate) fn is_update_notice(message: &Message) -> bool {
    matches!(
        message.system_message.as_str(),
        "message_edited" | "message_deleted" | "reaction" | "reaction_revoked" | "reaction_deleted"
    )
}

pub(crate) fn render_text(text: &str, parameters: &HashMap<String, RichObject>) -> String {
    substitute(text, parameters, |object| Some(render_object(object)))
        .expect("render_object always yields text")
}

// The text to put into the composer for editing: mentions go back to the `@"id"` form
// the server parses (spreed docs/chat.md, mentionId). None when that would lose a
// mention or the message holds files, polls or other objects that can not be typed.
pub(crate) fn edit_text(text: &str, parameters: &HashMap<String, RichObject>) -> Option<String> {
    let mut lost = false;
    let edited = substitute_with_context(text, parameters, |object, before| {
        // The server only parses a mention at the start or after whitespace.
        if !before.is_none_or(char::is_whitespace) {
            lost = true;
            return None;
        }
        let id = object.extra.get("mention-id")?.as_str()?;
        mention_markup(id)
    });
    edited.filter(|_| !lost)
}

// Always quoted: unquoted, the server would take a following `.` or `'` into the id
// (checked against Talk 25). Ids outside the characters known to be parsed are
// refused. [Assumption: set taken from the ids seen so far, not from server docs.]
pub(crate) fn mention_markup(id: &str) -> Option<String> {
    let parsable = |c: char| c.is_ascii_alphanumeric() || "_-@.' /:".contains(c);
    (!id.is_empty() && id.chars().all(parsable)).then(|| format!("@\"{id}\""))
}

// Replaces `{key}` placeholders with `replace(parameter)`; None when a parameter can
// not be replaced. Unknown keys and literal braces stay as they are.
fn substitute(
    text: &str,
    parameters: &HashMap<String, RichObject>,
    replace: impl Fn(&RichObject) -> Option<String>,
) -> Option<String> {
    substitute_with_context(text, parameters, |object, _| replace(object))
}

// Like substitute, with the character before the placeholder in the output.
fn substitute_with_context(
    text: &str,
    parameters: &HashMap<String, RichObject>,
    mut replace: impl FnMut(&RichObject, Option<char>) -> Option<String>,
) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            // An earlier literal "{" must not swallow the next placeholder.
            Some(close) if after[..close].contains('{') => {
                let inner = after[..close].rfind('{').expect("checked above");
                out.push('{');
                out.push_str(&after[..inner]);
                rest = &after[inner..];
            }
            Some(close) => {
                let key = &after[..close];
                match parameters.get(key) {
                    Some(object) => {
                        let before = out.chars().last();
                        out.push_str(&replace(object, before)?);
                    }
                    None => {
                        out.push('{');
                        out.push_str(key);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            }
            None => {
                out.push_str(&rest[open..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    Some(out)
}

fn render_object(object: &RichObject) -> String {
    let name = if object.name.is_empty() {
        &object.id
    } else {
        &object.name
    };
    match object.object_type.as_str() {
        "user" | "guest" | "call" | "user-group" | "group" | "email" | "federated_user" => {
            format!("@{name}")
        }
        _ => name.clone(),
    }
}

pub(crate) fn message_view(message: &Message, own_id: &str) -> MessageView {
    let (text, spans) = rich::format(
        &message.message,
        &message.message_parameters,
        message.markdown,
        render_object,
    );
    let mut reactions: Vec<Reaction> = message
        .reactions
        .iter()
        .map(|(emoji, count)| Reaction {
            emoji: emoji.clone(),
            count: *count,
            own: message.reactions_self.contains(emoji),
        })
        .collect();
    reactions.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.emoji.cmp(&b.emoji)));
    MessageView {
        id: message.id,
        author: message.actor_display_name.clone(),
        author_id: message.actor_id.clone(),
        own: message.actor_type == "users" && message.actor_id == own_id,
        timestamp: message.timestamp,
        text,
        spans,
        copy_text: render_text(&message.message, &message.message_parameters),
        system: !message.system_message.is_empty(),
        deleted: message.is_deleted(),
        edited: message.last_edit_timestamp.is_some(),
        edit_text: edit_text(&message.message, &message.message_parameters),
        reply_to: message.parent.as_ref().map(|parent| match parent {
            Parent::Message(parent) => ReplyPreview {
                id: parent.id,
                author: parent.actor_display_name.clone(),
                text: render_text(&parent.message, &parent.message_parameters),
                deleted: parent.is_deleted(),
            },
            Parent::Deleted { id, .. } => ReplyPreview {
                id: *id,
                author: String::new(),
                text: String::new(),
                deleted: true,
            },
        }),
        reactions,
        attachments: attachments(&message.message, &message.message_parameters),
        text_is_attachments: only_files(&message.message, &message.message_parameters),
    }
}

pub(crate) fn timeline(messages: &[Message], own_id: &str) -> Vec<MessageView> {
    messages
        .iter()
        .filter(|m| !is_update_notice(m))
        .map(|m| message_view(m, own_id))
        .collect()
}

pub(crate) fn room_summary(cached: &CachedRoom) -> RoomSummary {
    let room = &cached.room;
    let last_id = room.last_message.as_ref().map_or(0, |m| m.id);
    let read_locally = cached.read_marker() >= last_id && last_id > 0;
    RoomSummary {
        token: room.token.clone(),
        name: room.display_name.clone(),
        kind: match room.room_type {
            RoomType::OneToOne | RoomType::FormerOneToOne => RoomKind::OneToOne,
            RoomType::Group => RoomKind::Group,
            RoomType::Public => RoomKind::Public,
            RoomType::NoteToSelf => RoomKind::NoteToSelf,
            _ => RoomKind::Other,
        },
        last_activity: room.last_activity,
        unread: if read_locally {
            0
        } else {
            room.unread_messages
        },
        mentioned: !read_locally && room.unread_mention,
        preview: room.last_message.as_ref().map(|m| {
            let text = render_text(&m.message, &m.message_parameters);
            if m.system_message.is_empty() && !m.actor_display_name.is_empty() {
                format!("{}: {text}", m.actor_display_name)
            } else {
                text
            }
        }),
        read_only: room.is_read_only(),
        favorite: room.is_favorite,
        notification_level: NotificationLevel::from_api(room.notification_level),
        presence: matches!(room.room_type, RoomType::OneToOne)
            .then(|| room.status.as_deref().and_then(Presence::from_api))
            .flatten(),
        status_message: matches!(room.room_type, RoomType::OneToOne)
            .then(|| room.status_message.clone())
            .flatten()
            .filter(|m| !m.trim().is_empty()),
    }
}

pub(crate) fn pending(entries: &[OutboxEntry]) -> Vec<PendingMessage> {
    entries
        .iter()
        .map(|e| PendingMessage {
            local_id: e.local_id,
            text: e.message.clone(),
            reply_to: e.reply_to,
            failed: e.state == OutboxState::Failed,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(kind: &str, id: &str, name: &str) -> RichObject {
        serde_json::from_value(serde_json::json!({"type": kind, "id": id, "name": name})).unwrap()
    }

    fn mention(id: &str, name: &str) -> RichObject {
        serde_json::from_value(serde_json::json!({
            "type": "user", "id": id, "name": name, "mention-id": id
        }))
        .unwrap()
    }

    #[test]
    fn edit_text_restores_mentions_and_refuses_other_objects() {
        let parameters = HashMap::from([
            ("mention-user1".to_owned(), mention("bob", "Bob")),
            ("mention-user2".to_owned(), mention("anna maier", "Anna")),
            ("mention-call1".to_owned(), {
                let mut call = mention("i5gp3gtz", "Raum");
                call.extra.insert("mention-id".into(), "all".into());
                call
            }),
        ]);
        assert_eq!(
            edit_text(
                "Hi {mention-user1}, {mention-user2} und {mention-call1} {x}",
                &parameters
            )
            .as_deref(),
            Some("Hi @\"bob\", @\"anna maier\" und @\"all\" {x}")
        );
        let bracketed = HashMap::from([("mention-user1".to_owned(), mention("bob", "Bob"))]);
        assert_eq!(edit_text("({mention-user1})", &bracketed), None);
        assert_eq!(
            edit_text("Frag {mention-user1}.", &bracketed).as_deref(),
            Some("Frag @\"bob\".")
        );
        let file = HashMap::from([("file".to_owned(), object("file", "42", "a.pdf"))]);
        assert_eq!(edit_text("siehe {file}", &file), None);
        assert_eq!(
            mention_markup("guest/abc").as_deref(),
            Some("@\"guest/abc\"")
        );
        assert_eq!(mention_markup("a\"b"), None);
        assert_eq!(mention_markup("jörg"), None);
    }

    #[test]
    fn file_objects_become_attachments() {
        let file: RichObject = serde_json::from_value(serde_json::json!({
            "type": "file", "id": "244", "name": "probe.png", "size": "161",
            "link": "http://localhost:18080/f/244", "etag": "e", "mimetype": "image/png",
            "preview-available": "yes", "width": "64", "height": "48"
        }))
        .unwrap();
        let parameters = HashMap::from([("file".to_owned(), file)]);
        let found = attachments("{file}", &parameters);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].size, Some(161));
        assert_eq!((found[0].width, found[0].height), (Some(64), Some(48)));
        assert!(found[0].has_preview);
        // Caption: the text does not name the file, it is still an attachment.
        assert_eq!(attachments("Schau mal", &parameters).len(), 1);
        assert!(only_files(" {file} ", &parameters));
        assert!(!only_files("Schau mal {file}", &parameters));
        assert!(!only_files("", &parameters));
    }

    #[test]
    fn placeholders_are_rendered() {
        let parameters = HashMap::from([
            ("mention-user1".to_owned(), object("user", "bob", "Bob")),
            ("file".to_owned(), object("file", "42", "Bericht.pdf")),
        ]);
        assert_eq!(
            render_text("{mention-user1} siehe {file} und {unknown} {", &parameters),
            "@Bob siehe Bericht.pdf und {unknown} {"
        );
        assert_eq!(
            render_text("if (x) { {mention-user1} }", &parameters),
            "if (x) { @Bob }"
        );
    }

    fn cached(room_type: i32, status: &str, level: i32) -> CachedRoom {
        CachedRoom {
            room: serde_json::from_value(serde_json::json!({
                "id": 1, "token": "t", "type": room_type, "name": "n", "displayName": "N",
                "notificationLevel": level, "status": status, "statusMessage": "  ", "lastActivity": 0,
            }))
            .unwrap(),
            local_read_marker: 0,
        }
    }

    #[test]
    fn presence_only_for_one_to_one_and_levels_map() {
        let direct = room_summary(&cached(1, "dnd", 3));
        assert_eq!(direct.presence, Some(Presence::DoNotDisturb));
        assert_eq!(direct.status_message, None);
        assert_eq!(direct.notification_level, NotificationLevel::Never);
        let group = room_summary(&cached(2, "online", 0));
        assert_eq!(group.presence, None);
        assert_eq!(group.notification_level, NotificationLevel::Default);
        for presence in [
            Presence::Online,
            Presence::Away,
            Presence::Busy,
            Presence::DoNotDisturb,
            Presence::Invisible,
            Presence::Offline,
        ] {
            assert_eq!(Presence::from_api(presence.as_api()), Some(presence));
        }
        assert_eq!(Presence::from_api("unbekannt"), None);
        for level in 0..4 {
            assert_eq!(NotificationLevel::from_api(level).as_api(), level);
        }
    }
}
