use reqwest::Method;
use serde::Serialize;

use crate::Result;
use crate::client::{TalkClient, decode_ocs, header_i64, header_string};
use crate::types::{Room, RoomType};

const ROOMS: &str = "ocs/v2.php/apps/spreed/api/v4/room";

#[derive(Debug)]
pub struct RoomList {
    pub rooms: Vec<Room>,
    // Value for the next `modified_since`.
    pub modified_before: Option<i64>,
    // Changes when server config changes; capabilities must then be refetched.
    pub talk_hash: Option<String>,
}

impl TalkClient {
    // With `modified_since` only rooms with newer activity are returned. Deleted rooms
    // and removed memberships are not reported that way, so callers must still do a
    // full fetch regularly (the Talk docs suggest every 5 minutes).
    pub async fn rooms(&self, modified_since: Option<i64>) -> Result<RoomList> {
        let mut query = vec![
            ("noStatusUpdate", "1".to_owned()),
            ("includeStatus", "1".to_owned()),
        ];
        if let Some(since) = modified_since {
            query.push(("modifiedSince", since.to_string()));
        }
        let response = Self::send(self.ocs(Method::GET, ROOMS)?.query(&query)).await?;
        let modified_before = header_i64(&response, "X-Nextcloud-Talk-Modified-Before");
        let talk_hash = header_string(&response, "X-Nextcloud-Talk-Hash");
        let rooms = decode_ocs(response).await?;
        Ok(RoomList {
            rooms,
            modified_before,
            talk_hash,
        })
    }

    pub async fn room(&self, token: &str) -> Result<Room> {
        let path = format!("{ROOMS}/{}", encode(token));
        let response = Self::send(self.ocs(Method::GET, &path)?).await?;
        decode_ocs(response).await
    }
}

// Body of POST /room (spreed docs/conversation.md, "Creating a new conversation").
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NewRoom<'a> {
    room_type: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    invite: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    room_name: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NewParticipant<'a> {
    new_participant: &'a str,
    source: &'a str,
}

impl TalkClient {
    // Returns the existing conversation (HTTP 200) when there already is one with this
    // user; 404 when the user does not exist.
    pub async fn create_one_to_one(&self, user_id: &str) -> Result<Room> {
        self.create_room(NewRoom {
            room_type: RoomType::OneToOne.into(),
            invite: Some(user_id),
            room_name: None,
        })
        .await
    }

    // An empty group conversation (capability `empty-group-room`); members are added
    // with `add_participant`. Names are limited to 255 characters by the server.
    pub async fn create_group(&self, name: &str) -> Result<Room> {
        self.create_room(NewRoom {
            room_type: RoomType::Group.into(),
            invite: None,
            room_name: Some(name),
        })
        .await
    }

    async fn create_room(&self, room: NewRoom<'_>) -> Result<Room> {
        let request = self.ocs(Method::POST, ROOMS)?.json(&room);
        decode_ocs(Self::send(request).await?).await
    }

    // `source` as returned by the people search (`users`, `groups`, ...); 404 when the
    // user or group does not exist, 403 without moderator rights.
    pub async fn add_participant(&self, token: &str, id: &str, source: &str) -> Result<()> {
        let path = format!("{ROOMS}/{}/participants", encode(token));
        let request = self.ocs(Method::POST, &path)?.json(&NewParticipant {
            new_participant: id,
            source,
        });
        Self::send(request).await?;
        Ok(())
    }
}

// Room tokens are alphanumeric today; encoding keeps a malformed token from changing
// the request path.
pub(crate) fn encode(segment: &str) -> String {
    url::form_urlencoded::byte_serialize(segment.as_bytes()).collect()
}
