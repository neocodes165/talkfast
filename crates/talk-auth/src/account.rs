use talk_api::{ServerClient, ServerStatus};
use url::Url;

use crate::{AuthError, Result};
use talk_api::tr;

// Oldest Nextcloud still supported upstream as of 2026-12 (see PLAN.md, "Mindestversion").
pub const MIN_NEXTCLOUD_MAJOR: u32 = 33;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub server: Url,
    pub login_name: String,
}

// Accepts what users typically paste: a bare host name or a URL copied from the
// browser, e.g. https://cloud.example.com/nextcloud/index.php/apps/spreed/.
pub fn parse_server_url(input: &str) -> Result<Url> {
    let input = input.trim();
    if input.is_empty() {
        return Err(AuthError::InvalidServerUrl(tr(
            "Please enter a server address",
        )));
    }
    let with_scheme = if input.contains("://") {
        input.to_owned()
    } else {
        format!("https://{input}")
    };
    let mut url =
        Url::parse(&with_scheme).map_err(|e| AuthError::InvalidServerUrl(e.to_string().into()))?;
    if url.host_str().is_none_or(str::is_empty) {
        return Err(AuthError::InvalidServerUrl(tr(
            "The address contains no server name",
        )));
    }
    url.set_query(None);
    url.set_fragment(None);
    // Only whole segments mark the end of the install root, so a path like
    // /loginsrv/nextcloud/ stays intact.
    let root: Vec<&str> = url
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .take_while(|segment| !matches!(*segment, "index.php" | "apps" | "login"))
        .collect();
    let root = if root.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}/", root.join("/"))
    };
    url.set_path(&root);
    Ok(url)
}

pub async fn check_server(server: &ServerClient) -> Result<ServerStatus> {
    let status = server.status().await?;
    if !status.installed {
        return Err(AuthError::NotInstalled);
    }
    if status.maintenance || status.needs_db_upgrade {
        return Err(AuthError::Maintenance);
    }
    match status.major_version() {
        Some(major) if major >= MIN_NEXTCLOUD_MAJOR => Ok(status),
        _ => Err(AuthError::ServerTooOld {
            found: status.version_string.clone(),
            minimum: MIN_NEXTCLOUD_MAJOR,
        }),
    }
}
