use reqwest::StatusCode;
use serde::Deserialize;
use url::Url;

use crate::client::{ServerClient, decode, error_for};
use crate::types::SecretString;
use crate::{ApiError, Result};

// Response of POST /index.php/login/v2 (Login Flow v2).
#[derive(Debug, Clone, Deserialize)]
pub struct LoginFlowStart {
    pub poll: LoginFlowPoll,
    // Page the user opens in the system browser.
    pub login: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LoginFlowPoll {
    pub token: SecretString,
    pub endpoint: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginFlowResult {
    pub server: String,
    pub login_name: String,
    pub app_password: SecretString,
}

impl ServerClient {
    pub async fn start_login_flow(&self) -> Result<LoginFlowStart> {
        let response = self
            .http
            .client
            .post(self.http.url("index.php/login/v2")?)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(error_for(response).await);
        }
        decode(response).await
    }

    // Ok(None) while the user has not finished the login in the browser. The server
    // returns the result exactly once; the poll token expires after 20 minutes.
    pub async fn poll_login_flow(&self, poll: &LoginFlowPoll) -> Result<Option<LoginFlowResult>> {
        let endpoint = self.on_server(&poll.endpoint)?;
        let response = self
            .http
            .client
            .post(endpoint)
            .form(&[("token", poll.token.expose())])
            .send()
            .await?;
        match response.status() {
            StatusCode::NOT_FOUND => Ok(None),
            status if status.is_success() => decode(response).await.map(Some),
            _ => Err(error_for(response).await),
        }
    }

    // Page to open in the system browser, moved onto the chosen server like the poll
    // endpoint, so a misconfigured proxy cannot send the user to an internal host.
    pub fn login_page_url(&self, start: &LoginFlowStart) -> Result<Url> {
        self.on_server(&start.login)
    }

    // Only the path of an advertised URL is used: the poll token must not leave the
    // server the user chose, and servers behind a misconfigured proxy often advertise
    // http:// or an internal host name, sometimes without their sub-path.
    // Callers must give up after the 20-minute token lifetime, as an expired token
    // also answers 404.
    fn on_server(&self, endpoint: &str) -> Result<Url> {
        let advertised =
            Url::parse(endpoint).map_err(|e| ApiError::InvalidUrl(e.to_string().into()))?;
        let base = self.http.base();
        if advertised.path().starts_with(base.path()) {
            let mut url = base.clone();
            url.set_path(advertised.path());
            url.set_query(advertised.query());
            return Ok(url);
        }
        self.http.url(advertised.path().trim_start_matches('/'))
    }
}
