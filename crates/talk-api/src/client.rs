use std::time::Duration;

use reqwest::header::{ACCEPT, HeaderMap, HeaderValue, RETRY_AFTER, USER_AGENT};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use url::Url;

use crate::text::tr;
use crate::types::{Capabilities, SecretString, ServerStatus};
use crate::{ApiError, Result};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

// Nextcloud names the app password after the User-Agent of the login flow.
fn user_agent() -> String {
    format!("TalkFast/{} (Linux)", env!("CARGO_PKG_VERSION"))
}

#[derive(Clone, Debug)]
pub struct Credentials {
    pub login_name: String,
    pub app_password: SecretString,
}

// Result of requests that support conditional or long-poll semantics.
#[derive(Debug)]
pub enum Fetch<T> {
    Data(T),
    NotModified,
}

#[derive(Deserialize)]
struct OcsEnvelope<T> {
    ocs: Ocs<T>,
}

#[derive(Deserialize)]
struct Ocs<T> {
    data: T,
}

#[derive(Deserialize)]
struct OcsErrorEnvelope {
    ocs: OcsError,
}

#[derive(Deserialize)]
struct OcsError {
    meta: OcsMeta,
}

#[derive(Deserialize)]
struct OcsMeta {
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize)]
struct CapabilitiesData {
    capabilities: Capabilities,
}

#[derive(Clone)]
pub(crate) struct Http {
    pub client: reqwest::Client,
    base: Url,
}

impl Http {
    fn new(server: &str) -> Result<Self> {
        let mut base =
            Url::parse(server).map_err(|e| ApiError::InvalidUrl(e.to_string().into()))?;
        match base.scheme() {
            "https" => {}
            // Basic auth would send the app password in clear text; plain HTTP is only
            // accepted for local development servers.
            "http" if is_loopback(&base) => {}
            "http" => {
                return Err(ApiError::InvalidUrl(tr(
                    "Unencrypted connections (http://) are only allowed for local servers",
                )));
            }
            scheme => {
                return Err(ApiError::InvalidUrl(
                    tr("Unsupported scheme: {scheme}").arg("scheme", scheme),
                ));
            }
        }
        // Nextcloud may live in a sub-path; a trailing slash keeps it on join().
        if !base.path().ends_with('/') {
            let path = format!("{}/", base.path());
            base.set_path(&path);
        }
        let mut headers = HeaderMap::new();
        headers.insert(
            USER_AGENT,
            HeaderValue::from_str(&user_agent()).expect("static user agent"),
        );
        let client = reqwest::Client::builder()
            .default_headers(headers)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            // Redirects would drop the Authorization header on another host or port and
            // turn POSTs into GETs; they are reported instead (ApiError::Redirected).
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self { client, base })
    }

    pub fn url(&self, path: &str) -> Result<Url> {
        self.base
            .join(path)
            .map_err(|e| ApiError::InvalidUrl(e.to_string().into()))
    }

    pub fn base(&self) -> &Url {
        &self.base
    }
}

// Room tokens give access to public conversations and must not end up in logs.
pub(crate) fn redacted_path(path: &str) -> String {
    let mut previous = "";
    path.split('/')
        .map(|segment| {
            let token_follows = matches!(previous, "chat" | "room" | "reaction");
            previous = segment;
            if token_follows && !segment.is_empty() {
                "{token}"
            } else {
                segment
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(domain)) => domain == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

pub(crate) async fn error_for(response: Response) -> ApiError {
    let status = response.status();
    if status.is_redirection() {
        let location = header_string(&response, "Location").unwrap_or_default();
        return ApiError::Redirected { location };
    }
    let maintenance = response
        .headers()
        .get("X-Nextcloud-Maintenance-Mode")
        .is_some_and(|v| v == "1");
    let retry_after = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok())
        .map(Duration::from_secs);
    let body = response.bytes().await.unwrap_or_default();
    let message = serde_json::from_slice::<OcsErrorEnvelope>(&body)
        .ok()
        .and_then(|e| e.ocs.meta.message)
        .unwrap_or_default();
    match status {
        StatusCode::UNAUTHORIZED => ApiError::Unauthorized,
        StatusCode::NOT_FOUND => ApiError::NotFound,
        StatusCode::PRECONDITION_FAILED => ApiError::LobbyActive,
        StatusCode::PAYLOAD_TOO_LARGE => ApiError::MessageTooLong,
        StatusCode::UPGRADE_REQUIRED => ApiError::ClientTooOld(message),
        StatusCode::TOO_MANY_REQUESTS => ApiError::RateLimited { retry_after },
        StatusCode::SERVICE_UNAVAILABLE if maintenance => ApiError::Maintenance,
        _ => ApiError::Status {
            status: status.as_u16(),
            message,
        },
    }
}

pub(crate) async fn decode<T: DeserializeOwned>(response: Response) -> Result<T> {
    let body = response.bytes().await?;
    serde_json::from_slice(&body).map_err(|e| ApiError::Decode(e.to_string()))
}

pub(crate) async fn decode_ocs<T: DeserializeOwned>(response: Response) -> Result<T> {
    decode::<OcsEnvelope<T>>(response).await.map(|e| e.ocs.data)
}

pub(crate) fn header_i64(response: &Response, name: &str) -> Option<i64> {
    response
        .headers()
        .get(name)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

pub(crate) fn header_string(response: &Response, name: &str) -> Option<String> {
    Some(response.headers().get(name)?.to_str().ok()?.to_owned())
}

// Unauthenticated requests: server status and the login flow.
#[derive(Clone)]
pub struct ServerClient {
    pub(crate) http: Http,
}

impl ServerClient {
    pub fn new(server: &str) -> Result<Self> {
        Ok(Self {
            http: Http::new(server)?,
        })
    }

    pub fn server_url(&self) -> &Url {
        self.http.base()
    }

    pub async fn status(&self) -> Result<ServerStatus> {
        let response = self
            .http
            .client
            .get(self.http.url("status.php")?)
            .header(ACCEPT, "application/json")
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(error_for(response).await);
        }
        decode(response).await
    }
}

#[derive(Clone)]
pub struct TalkClient {
    pub(crate) http: Http,
    credentials: Credentials,
}

impl std::fmt::Debug for TalkClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TalkClient")
            .field("server", &self.http.base().as_str())
            .field("login_name", &self.credentials.login_name)
            .finish_non_exhaustive()
    }
}

impl TalkClient {
    pub fn new(server: &str, credentials: Credentials) -> Result<Self> {
        Ok(Self {
            http: Http::new(server)?,
            credentials,
        })
    }

    pub fn server_url(&self) -> &Url {
        self.http.base()
    }

    pub fn login_name(&self) -> &str {
        &self.credentials.login_name
    }

    // For the notify_push login, which takes the same app password.
    pub fn credentials(&self) -> &Credentials {
        &self.credentials
    }

    pub(crate) fn ocs(&self, method: Method, path: &str) -> Result<RequestBuilder> {
        Ok(self
            .authenticated(method, path)?
            .header("OCS-APIRequest", "true")
            .header(ACCEPT, "application/json"))
    }

    pub(crate) fn authenticated(&self, method: Method, path: &str) -> Result<RequestBuilder> {
        Ok(self
            .http
            .client
            .request(method, self.http.url(path)?)
            .basic_auth(
                &self.credentials.login_name,
                Some(self.credentials.app_password.expose()),
            ))
    }

    // Failed requests are logged with method, path and status only: the query, headers
    // and bodies can hold message texts or credentials.
    pub(crate) async fn send(request: RequestBuilder) -> Result<Response> {
        let (client, request) = request.build_split();
        let request = request?;
        let method = request.method().clone();
        let path = redacted_path(request.url().path());
        let response = match client.execute(request).await {
            Ok(response) => response,
            Err(error) => {
                let error = error.without_url();
                tracing::warn!(%method, %path, %error, "Request failed");
                return Err(error.into());
            }
        };
        let status = response.status();
        if status.is_success() || status == StatusCode::NOT_MODIFIED {
            tracing::debug!(%method, %path, status = status.as_u16(), "Request answered");
            return Ok(response);
        }
        tracing::warn!(%method, %path, status = status.as_u16(), "Server rejected the request");
        Err(error_for(response).await)
    }

    // Checks the stored credentials with an endpoint that needs a login. Used to tell a
    // revoked app password from a single endpoint that answers 401.
    pub async fn check_login(&self) -> Result<()> {
        Self::send(self.ocs(Method::GET, "ocs/v2.php/cloud/user")?).await?;
        Ok(())
    }

    pub async fn capabilities(&self) -> Result<Capabilities> {
        let response = Self::send(self.ocs(Method::GET, "ocs/v2.php/cloud/capabilities")?).await?;
        decode_ocs::<CapabilitiesData>(response)
            .await
            .map(|d| d.capabilities)
    }

    pub async fn delete_app_password(&self) -> Result<()> {
        Self::send(self.ocs(Method::DELETE, "ocs/v2.php/core/apppassword")?).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::redacted_path;

    #[test]
    fn room_tokens_are_removed_from_logged_paths() {
        assert_eq!(
            redacted_path("/ocs/v2.php/apps/spreed/api/v1/chat/abc123/read"),
            "/ocs/v2.php/apps/spreed/api/v1/chat/{token}/read"
        );
        assert_eq!(
            redacted_path("/nc/ocs/v2.php/apps/spreed/api/v4/room/abc123"),
            "/nc/ocs/v2.php/apps/spreed/api/v4/room/{token}"
        );
        assert_eq!(
            redacted_path("/ocs/v2.php/apps/spreed/api/v1/reaction/abc123/42"),
            "/ocs/v2.php/apps/spreed/api/v1/reaction/{token}/42"
        );
        assert_eq!(
            redacted_path("/ocs/v2.php/apps/spreed/api/v4/room"),
            "/ocs/v2.php/apps/spreed/api/v4/room"
        );
        assert_eq!(
            redacted_path("/ocs/v2.php/cloud/user"),
            "/ocs/v2.php/cloud/user"
        );
    }
}
