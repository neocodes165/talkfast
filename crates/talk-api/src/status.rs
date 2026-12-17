use reqwest::Method;
use serde::{Deserialize, Serialize};

use crate::client::{TalkClient, decode_ocs};
use crate::rooms::encode;
use crate::{ApiError, Result};

const USER_STATUS: &str = "ocs/v2.php/apps/user_status/api/v1/user_status";

// Own status (Nextcloud developer manual, OCS user status API).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserStatus {
    // online, away, dnd, busy, invisible or offline.
    pub status: String,
    pub message: Option<String>,
    pub icon: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatusType<'a> {
    status_type: &'a str,
}

#[derive(Serialize)]
struct Level {
    level: i32,
}

impl TalkClient {
    // None when the user never had a status; the server answers 404 then.
    pub async fn user_status(&self) -> Result<Option<UserStatus>> {
        match Self::send(self.ocs(Method::GET, USER_STATUS)?).await {
            Ok(response) => decode_ocs(response).await.map(Some),
            Err(ApiError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub async fn set_user_status(&self, status_type: &str) -> Result<UserStatus> {
        let path = format!("{USER_STATUS}/status");
        let request = self
            .ocs(Method::PUT, &path)?
            .json(&StatusType { status_type });
        decode_ocs(Self::send(request).await?).await
    }

    // 1 always, 2 mentions, 3 never (spreed docs/constants.md); 0 (default) is refused
    // with 400 (spreed ParticipantService::updateNotificationLevel).
    pub async fn set_notification_level(&self, token: &str, level: i32) -> Result<()> {
        let path = format!(
            "ocs/v2.php/apps/spreed/api/v4/room/{}/notify",
            encode(token)
        );
        let request = self.ocs(Method::POST, &path)?.json(&Level { level });
        Self::send(request).await?;
        Ok(())
    }
}
