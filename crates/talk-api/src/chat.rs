use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde::Serialize;

use serde_json::Value;

use crate::client::{Fetch, REQUEST_TIMEOUT, TalkClient, decode_ocs, header_i64};
use crate::rooms::encode;
use crate::types::Message;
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

    pub async fn mark_read(&self, token: &str, last_read_message: i64) -> Result<()> {
        let path = format!("{}/read", chat_path(token));
        let request = self
            .ocs(Method::POST, &path)?
            .json(&ReadMarker { last_read_message });
        Self::send(request).await?;
        Ok(())
    }
}
