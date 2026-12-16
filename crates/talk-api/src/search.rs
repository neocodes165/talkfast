// Message search through the server's unified search (provider "talk-message"). Not in
// the Talk docs; the format was checked against Talk 25.
use reqwest::Method;
use serde::Deserialize;

use crate::Result;
use crate::client::{TalkClient, decode_ocs};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub token: String,
    pub message_id: i64,
    pub actor_id: String,
    // "Name" or "Name in Conversation", as the server words it.
    pub title: String,
    // Message text with placeholders already resolved by the server.
    pub text: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SearchPage {
    pub hits: Vec<SearchHit>,
    // Pass back to get the next page; None when there is none.
    pub cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPage {
    #[serde(default)]
    entries: Vec<RawEntry>,
    #[serde(default)]
    is_paginated: bool,
    #[serde(default)]
    cursor: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct RawEntry {
    #[serde(default)]
    title: String,
    #[serde(default)]
    subline: String,
    #[serde(default)]
    attributes: RawAttributes,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawAttributes {
    #[serde(default)]
    conversation: Option<String>,
    #[serde(default)]
    message_id: Option<serde_json::Value>,
    #[serde(default)]
    actor_id: Option<String>,
    #[serde(default)]
    timestamp: Option<serde_json::Value>,
}

// Numbers arrive as strings in Talk 25; both forms are accepted.
fn number(value: Option<&serde_json::Value>) -> Option<i64> {
    match value? {
        serde_json::Value::Number(n) => n.as_i64(),
        serde_json::Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

impl TalkClient {
    pub async fn search_messages(
        &self,
        term: &str,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<SearchPage> {
        let mut query = vec![("term", term.to_owned()), ("limit", limit.to_string())];
        if let Some(cursor) = cursor {
            query.push(("cursor", cursor.to_owned()));
        }
        let request = self
            .ocs(
                Method::GET,
                "/ocs/v2.php/search/providers/talk-message/search",
            )?
            .query(&query);
        let raw: RawPage = decode_ocs(Self::send(request).await?).await?;
        let hits: Vec<SearchHit> = raw
            .entries
            .into_iter()
            .filter_map(|entry| {
                let attributes = entry.attributes;
                Some(SearchHit {
                    token: attributes.conversation?,
                    message_id: number(attributes.message_id.as_ref())?,
                    actor_id: attributes.actor_id.unwrap_or_default(),
                    title: entry.title,
                    text: entry.subline,
                    timestamp: number(attributes.timestamp.as_ref()).unwrap_or(0),
                })
            })
            .collect();
        // Only an empty page ends the search: the server may drop entries it cannot
        // show, so a short page can still be followed by more.
        let more = raw.is_paginated && !hits.is_empty();
        let cursor = raw.cursor.filter(|_| more).and_then(|value| match value {
            serde_json::Value::String(s) => Some(s),
            serde_json::Value::Number(n) => Some(n.to_string()),
            _ => None,
        });
        Ok(SearchPage { hits, cursor })
    }
}
