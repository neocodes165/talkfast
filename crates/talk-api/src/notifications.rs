use reqwest::header::{ETAG, IF_NONE_MATCH};
use reqwest::{Method, StatusCode};

use crate::Result;
use crate::client::{Fetch, TalkClient, decode_ocs, header_string};
use crate::types::Notification;

const NOTIFICATIONS: &str = "ocs/v2.php/apps/notifications/api/v2/notifications";

#[derive(Debug)]
pub enum NotificationsPage {
    Items {
        notifications: Vec<Notification>,
        etag: Option<String>,
        // "dnd" means notifications must not be shown directly.
        user_status: Option<String>,
    },
    // 204: no app can create notifications; the docs ask to poll at most hourly.
    Unavailable,
}

impl TalkClient {
    pub async fn notifications(&self, etag: Option<&str>) -> Result<Fetch<NotificationsPage>> {
        let mut request = self.ocs(Method::GET, NOTIFICATIONS)?;
        if let Some(etag) = etag {
            request = request.header(IF_NONE_MATCH, etag);
        }
        let response = Self::send(request).await?;
        match response.status() {
            StatusCode::NOT_MODIFIED => return Ok(Fetch::NotModified),
            StatusCode::NO_CONTENT => return Ok(Fetch::Data(NotificationsPage::Unavailable)),
            _ => {}
        }
        let etag = response
            .headers()
            .get(ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let user_status = header_string(&response, "X-Nextcloud-User-Status");
        let notifications = decode_ocs(response).await?;
        Ok(Fetch::Data(NotificationsPage::Items {
            notifications,
            etag,
            user_status,
        }))
    }

    pub async fn delete_notification(&self, id: i64) -> Result<()> {
        let path = format!("{NOTIFICATIONS}/{id}");
        Self::send(self.ocs(Method::DELETE, &path)?).await?;
        Ok(())
    }
}
