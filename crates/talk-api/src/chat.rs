use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};

use serde_json::Value;

use crate::client::{Fetch, REQUEST_TIMEOUT, TalkClient, decode_ocs, header_i64};
use crate::rooms::encode;
use crate::types::{Message, Room};
use crate::{ApiError, Result};

const CHAT: &str = "ocs/v2.php/apps/spreed/api/v1/chat";

// The Talk docs allow up to 60 s, but the server code caps the timeout at 30 s.
pub const MAX_POLL_TIMEOUT_SECS: u32 = 30;
pub const MAX_PAGE_SIZE: u32 = 200;

#[derive(Debug)]
pub struct ChatPage {
    pub messages: Vec<Message>,
    // Offset for the next page (`lastKnownMessageId`).
    pub last_given: Option<i64>,
    pub last_common_read: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingMessage {
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<i64>,
    // Random id that lets the outbox recognise its own message in the next poll.
    pub reference_id: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub silent: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReadMarker {
    last_read_message: i64,
}

#[derive(Serialize)]
struct ReactionBody<'a> {
    reaction: &'a str,
}

#[derive(Serialize)]
struct EditBody<'a> {
    message: &'a str,
}

fn reaction_path(token: &str, message_id: i64) -> String {
    format!(
        "ocs/v2.php/apps/spreed/api/v1/reaction/{}/{message_id}",
        encode(token)
    )
}

fn chat_path(token: &str) -> String {
    format!("{CHAT}/{}", encode(token))
}

impl TalkClient {
    // Older messages, newest first. Read markers and notifications are left untouched;
    // the client sets the read marker explicitly.
    pub async fn chat_history(
        &self,
        token: &str,
        before: Option<i64>,
        limit: u32,
    ) -> Result<Fetch<ChatPage>> {
        let mut query = vec![
            ("lookIntoFuture", "0".to_owned()),
            ("limit", limit.min(MAX_PAGE_SIZE).to_string()),
        ];
        if let Some(before) = before {
            query.push(("lastKnownMessageId", before.to_string()));
        }
        self.fetch_chat(token, query, REQUEST_TIMEOUT).await
    }

    // Long poll for messages newer than `after`. Returns NotModified when the server
    // timeout passed without new messages.
    pub async fn chat_poll(
        &self,
        token: &str,
        after: i64,
        timeout_secs: u32,
    ) -> Result<Fetch<ChatPage>> {
        let timeout_secs = timeout_secs.min(MAX_POLL_TIMEOUT_SECS);
        let query = vec![
            ("lookIntoFuture", "1".to_owned()),
            ("limit", "100".to_owned()),
            ("lastKnownMessageId", after.to_string()),
            ("timeout", timeout_secs.to_string()),
        ];
        let http_timeout = Duration::from_secs(u64::from(timeout_secs)) + REQUEST_TIMEOUT;
        self.fetch_chat(token, query, http_timeout).await
    }

    async fn fetch_chat(
        &self,
        token: &str,
        mut query: Vec<(&str, String)>,
        timeout: Duration,
    ) -> Result<Fetch<ChatPage>> {
        query.extend([
            ("setReadMarker", "0".to_owned()),
            ("noStatusUpdate", "1".to_owned()),
            ("markNotificationsAsRead", "0".to_owned()),
            ("includeLastKnown", "0".to_owned()),
        ]);
        let request = self
            .ocs(Method::GET, &chat_path(token))?
            .query(&query)
            .timeout(timeout);
        let response = Self::send(request).await?;
        if response.status() == StatusCode::NOT_MODIFIED {
            return Ok(Fetch::NotModified);
        }
        let last_given = header_i64(&response, "X-Chat-Last-Given");
        let last_common_read = header_i64(&response, "X-Chat-Last-Common-Read");
        let messages = decode_ocs(response).await?;
        Ok(Fetch::Data(ChatPage {
            messages,
            last_given,
            last_common_read,
        }))
    }

    // Ok(None) when the server stored the message but returned no body (Talk does
    // this e.g. when the sender cannot see the new message). The message must then not
    // be resent; it arrives with its reference id in the next poll.
    pub async fn send_message(
        &self,
        token: &str,
        message: &OutgoingMessage,
    ) -> Result<Option<Message>> {
        let request = self.ocs(Method::POST, &chat_path(token))?.json(message);
        let data: Value = decode_ocs(Self::send(request).await?).await?;
        match data {
            Value::Null => Ok(None),
            Value::Array(items) if items.is_empty() => Ok(None),
            data => serde_json::from_value(data)
                .map(Some)
                .map_err(|e| ApiError::Decode(e.to_string())),
        }
    }

    // Reactions, edits and deletions also post a system message whose parent is the
    // changed message; the long poll of the open chat delivers it (verified on Talk 25).
    pub async fn add_reaction(&self, token: &str, message_id: i64, emoji: &str) -> Result<()> {
        let path = reaction_path(token, message_id);
        let request = self
            .ocs(Method::POST, &path)?
            .json(&ReactionBody { reaction: emoji });
        Self::send(request).await?;
        Ok(())
    }

    pub async fn remove_reaction(&self, token: &str, message_id: i64, emoji: &str) -> Result<()> {
        let path = reaction_path(token, message_id);
        let request = self
            .ocs(Method::DELETE, &path)?
            .query(&[("reaction", emoji)]);
        Self::send(request).await?;
        Ok(())
    }

    // Capability `edit-messages`; the server refuses deleted messages (405).
    pub async fn edit_message(&self, token: &str, message_id: i64, text: &str) -> Result<()> {
        let path = format!("{}/{message_id}", chat_path(token));
        let request = self
            .ocs(Method::PUT, &path)?
            .json(&EditBody { message: text });
        Self::send(request).await?;
        Ok(())
    }

    pub async fn delete_message(&self, token: &str, message_id: i64) -> Result<()> {
        let path = format!("{}/{message_id}", chat_path(token));
        Self::send(self.ocs(Method::DELETE, &path)?).await?;
        Ok(())
    }

    // Capability `chat-unread`: moves the read marker back; returns the updated room.
    pub async fn mark_unread(&self, token: &str) -> Result<Room> {
        let path = format!("{}/read", chat_path(token));
        decode_ocs(Self::send(self.ocs(Method::DELETE, &path)?).await?).await
    }

    pub async fn mark_read(&self, token: &str, last_read_message: i64) -> Result<()> {
        let path = format!("{}/read", chat_path(token));
        let request = self
            .ocs(Method::POST, &path)?
            .json(&ReadMarker { last_read_message });
        Self::send(request).await?;
        Ok(())
    }
}

// Entry of the mention autocomplete (spreed docs/chat.md, "Get mention autocomplete
// suggestions").
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MentionSuggestion {
    pub id: String,
    pub label: String,
    // users, federated_users, group, guests or calls (everyone in the conversation).
    pub source: String,
    // To be written as `@<mentionId>` when present (federation-v1), else `id`.
    #[serde(default)]
    pub mention_id: Option<String>,
    // Only for the "everyone" entry, e.g. "All 2 participants".
    #[serde(default)]
    pub details: Option<String>,
}

impl TalkClient {
    pub async fn mention_suggestions(
        &self,
        token: &str,
        search: &str,
        limit: u32,
    ) -> Result<Vec<MentionSuggestion>> {
        let path = format!("{}/mentions", chat_path(token));
        let request = self
            .ocs(Method::GET, &path)?
            .query(&[("search", search.to_owned()), ("limit", limit.to_string())]);
        decode_ocs(Self::send(request).await?).await
    }
}

// Previews are small images; anything larger is refused instead of held in memory.
pub const MAX_PREVIEW_BYTES: usize = 4 * 1024 * 1024;

impl TalkClient {
    // Nextcloud core preview of a file shared in a chat (checked against Talk 25: works
    // with the app password for sender and recipients). `a=1` keeps the aspect ratio
    // within the box of `size` × `size` pixels.
    pub async fn file_preview(&self, file_id: &str, size: u32) -> Result<Vec<u8>> {
        let request = self
            .authenticated(Method::GET, "index.php/core/preview")?
            .header(reqwest::header::ACCEPT, "image/*")
            .query(&[
                ("fileId", file_id.to_owned()),
                ("x", size.to_string()),
                ("y", size.to_string()),
                ("a", "1".to_owned()),
            ]);
        let mut response = Self::send(request).await?;
        let too_large = || ApiError::Decode("preview too large".to_owned());
        if response
            .content_length()
            .is_some_and(|length| length > MAX_PREVIEW_BYTES as u64)
        {
            return Err(too_large());
        }
        // Read in chunks: without Content-Length the limit must hold while reading.
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if data.len() + chunk.len() > MAX_PREVIEW_BYTES {
                return Err(too_large());
            }
            data.extend_from_slice(&chunk);
        }
        Ok(data)
    }
}
