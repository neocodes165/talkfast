use std::time::Duration;

use talk_api::{
    ApiError, Capabilities, Credentials, LoginFlowStart, SecretString, ServerClient, TalkClient,
};
use tokio::time::Instant;
use url::Url;

use crate::account::{Account, check_server, parse_server_url};
use crate::store::CredentialStore;
use crate::{AuthError, Result};

// Lifetime of a Login Flow v2 token according to the Nextcloud developer manual.
pub const LOGIN_FLOW_LIFETIME: Duration = Duration::from_secs(20 * 60);
// Not prescribed by Nextcloud; short enough that the app reacts right after the
// browser login, long enough to stay negligible for the server.
pub const LOGIN_POLL_INTERVAL: Duration = Duration::from_secs(2);

// A verified login: the server runs Talk and accepted the credentials.
#[derive(Debug, Clone)]
pub struct Session {
    pub account: Account,
    pub client: TalkClient,
    pub capabilities: Capabilities,
    credentials: Credentials,
}

impl Session {
    pub fn app_password(&self) -> &SecretString {
        &self.credentials.app_password
    }

    pub async fn save(&self, store: &impl CredentialStore) -> Result<()> {
        store
            .save(&self.account, &self.credentials.app_password)
            .await
    }
}

// Login Flow v2: the user signs in on the server's own page in the system browser,
// which also covers SSO via user_oidc or user_saml.
pub struct PendingLogin {
    server: ServerClient,
    start: LoginFlowStart,
    page: Url,
    // The token lifetime counts from here, not from when finish() is called.
    started: Instant,
}

pub async fn start_browser_login(server_input: &str) -> Result<PendingLogin> {
    let url = parse_server_url(server_input)?;
    let server = ServerClient::new(url.as_str())?;
    check_server(&server).await?;
    let start = server.start_login_flow().await?;
    let started = Instant::now();
    let page = server.login_page_url(&start)?;
    Ok(PendingLogin {
        server,
        start,
        page,
        started,
    })
}

impl PendingLogin {
    pub fn page_url(&self) -> &Url {
        &self.page
    }

    // Cancel by dropping the future.
    pub async fn finish(self) -> Result<Session> {
        self.finish_with(LOGIN_POLL_INTERVAL, LOGIN_FLOW_LIFETIME)
            .await
    }

    pub async fn finish_with(self, interval: Duration, lifetime: Duration) -> Result<Session> {
        let deadline = self.started + lifetime;
        loop {
            let wait = match self.server.poll_login_flow(&self.start.poll).await {
                // The server field of the result is ignored on purpose: the credentials
                // stay bound to the server the user chose.
                Ok(Some(result)) => {
                    let server = self.server.server_url().clone();
                    return complete(server, result.login_name, result.app_password, interval)
                        .await;
                }
                Ok(None) => interval,
                Err(ApiError::RateLimited { retry_after }) => {
                    retry_after.unwrap_or(interval).max(interval)
                }
                Err(error) if error.is_transient() => interval,
                Err(error) => return Err(error.into()),
            };
            if Instant::now() + wait > deadline {
                return Err(AuthError::LoginExpired);
            }
            tokio::time::sleep(wait).await;
        }
    }
}

// Verification attempts after the browser login. The server hands out the result
// only once, so short outages must not cost the user a new login.
const VERIFY_ATTEMPTS: u32 = 5;

async fn complete(
    server: Url,
    login_name: String,
    app_password: SecretString,
    interval: Duration,
) -> Result<Session> {
    let mut attempt = 1;
    loop {
        match verify(server.clone(), login_name.clone(), app_password.clone()).await {
            Err(error) if error.is_transient() && attempt < VERIFY_ATTEMPTS => {
                attempt += 1;
                tokio::time::sleep(interval).await;
            }
            Err(error) => {
                // The new app password would otherwise stay valid on the server unused.
                revoke(&server, &login_name, app_password).await;
                return Err(error);
            }
            ok => return ok,
        }
    }
}

async fn revoke(server: &Url, login_name: &str, app_password: SecretString) {
    let credentials = Credentials {
        login_name: login_name.to_owned(),
        app_password,
    };
    if let Ok(client) = TalkClient::new(server.as_str(), credentials) {
        // Best effort: an unrevoked password is listed under "Sicherheit" in Nextcloud.
        let _revoke_failure_ignored = client.delete_app_password().await;
    }
}

pub async fn login_with_app_password(
    server_input: &str,
    login_name: &str,
    app_password: SecretString,
) -> Result<Session> {
    let url = parse_server_url(server_input)?;
    check_server(&ServerClient::new(url.as_str())?).await?;
    verify(url, login_name.trim().to_owned(), app_password).await
}

async fn verify(server: Url, login_name: String, app_password: SecretString) -> Result<Session> {
    let credentials = Credentials {
        login_name: login_name.clone(),
        app_password,
    };
    let client = TalkClient::new(server.as_str(), credentials.clone())?;
    let capabilities = client.capabilities().await?;
    if capabilities.spreed.is_none() {
        return Err(AuthError::TalkMissing);
    }
    Ok(Session {
        account: Account { server, login_name },
        client,
        capabilities,
        credentials,
    })
}

#[derive(Debug)]
pub struct LogoutOutcome {
    // Set when the app password could not be revoked on the server; the user then
    // has to revoke it under "Sicherheit" in the Nextcloud settings.
    pub server_error: Option<ApiError>,
}

// Local credentials are removed even if the server cannot be reached. The caller
// also removes the cache: Store::close, Store::destroy, then delete_database_key.
pub async fn logout(store: &impl CredentialStore, client: &TalkClient) -> Result<LogoutOutcome> {
    let server_error = match client.delete_app_password().await {
        Ok(()) | Err(ApiError::Unauthorized) => None,
        Err(error) => Some(error),
    };
    store.delete().await?;
    Ok(LogoutOutcome { server_error })
}
