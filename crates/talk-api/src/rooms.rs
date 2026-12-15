use reqwest::Method;

use crate::Result;
use crate::client::{TalkClient, decode_ocs, header_i64, header_string};
use crate::types::Room;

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

// Room tokens are alphanumeric today; encoding keeps a malformed token from changing
// the request path.
pub(crate) fn encode(segment: &str) -> String {
    url::form_urlencoded::byte_serialize(segment.as_bytes()).collect()
}
