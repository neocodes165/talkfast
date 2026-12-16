use reqwest::Method;
use serde::Deserialize;

use crate::Result;
use crate::client::{TalkClient, decode_ocs};

// Nextcloud core autocomplete (developer manual, OCS API overview, "Auto-complete and
// user search"); Talk documents its `source` values for adding participants.
const AUTOCOMPLETE: &str = "ocs/v2.php/core/autocomplete/get";
const SHARE_TYPE_USERS: &str = "0";
const SHARE_TYPE_GROUPS: &str = "1";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub id: String,
    pub label: String,
    // `users` or `groups`; passed back unchanged when adding a participant.
    pub source: String,
    // Tells apart people with the same display name (often the email address).
    #[serde(default)]
    pub share_with_display_name_unique: Option<String>,
}

impl TalkClient {
    pub async fn search_people(
        &self,
        search: &str,
        include_groups: bool,
        limit: u32,
    ) -> Result<Vec<Person>> {
        let mut query = vec![
            ("search", search.to_owned()),
            ("limit", limit.to_string()),
            ("shareTypes[]", SHARE_TYPE_USERS.to_owned()),
        ];
        if include_groups {
            query.push(("shareTypes[]", SHARE_TYPE_GROUPS.to_owned()));
        }
        let request = self.ocs(Method::GET, AUTOCOMPLETE)?.query(&query);
        decode_ocs(Self::send(request).await?).await
    }
}
