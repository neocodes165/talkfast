use std::collections::HashMap;

use talk_api::{Message, Parent, RichObject, RoomType};
use talk_store::{CachedRoom, OutboxEntry, OutboxState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomKind {
    OneToOne,
    Group,
    Public,
    NoteToSelf,
    Other,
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
    // Placeholders such as {mention-user1} are already replaced.
    pub text: String,
    pub system: bool,
    pub deleted: bool,
    pub edited: bool,
    // False when the text contains mentions, files or other rich objects: `text` shows
    // them resolved, and saving it would turn them into plain text.
    pub text_editable: bool,
    pub reply_to: Option<ReplyPreview>,
    pub reactions: Vec<Reaction>,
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
                    Some(object) => out.push_str(&render_object(object)),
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
    out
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
        text: render_text(&message.message, &message.message_parameters),
        system: !message.system_message.is_empty(),
        deleted: message.is_deleted(),
        edited: message.last_edit_timestamp.is_some(),
        text_editable: message.message_parameters.is_empty(),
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
}
