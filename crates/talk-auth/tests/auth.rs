use std::time::{Duration, Instant};

use serde_json::{Value, json};
use talk_api::{ApiError, SecretString};
use talk_auth::{
    AuthError, CredentialStore, MemoryStore, login_with_app_password, logout, parse_server_url,
    start_browser_login,
};
use wiremock::matchers::{body_string, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn status(version: &str) -> Value {
    json!({
        "installed": true, "maintenance": false, "needsDbUpgrade": false,
        "version": version, "versionstring": version, "productname": "Nextcloud"
    })
}

fn capabilities(with_talk: bool) -> Value {
    let mut caps = json!({"core": {"pollinterval": 60}});
    if with_talk {
        caps["spreed"] = json!({"features": ["chat-v2"], "config": {}});
    }
    json!({"ocs": {"meta": {"status": "ok", "statuscode": 200, "message": "OK"},
                   "data": {"capabilities": caps}}})
}

async fn server_with(version: &str, with_talk: bool) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/status.php"))
        .respond_with(ResponseTemplate::new(200).set_body_json(status(version)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/cloud/capabilities"))
        .and(header("authorization", "Basic YWxpY2U6YXBwLXNlY3JldA=="))
        .respond_with(ResponseTemplate::new(200).set_body_json(capabilities(with_talk)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/cloud/capabilities"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    server
}

#[test]
fn server_urls_are_normalized() {
    let cases = [
        ("cloud.example.com", "https://cloud.example.com/"),
        (
            "  https://cloud.example.com/  ",
            "https://cloud.example.com/",
        ),
        (
            "https://cloud.example.com/nextcloud/index.php/apps/spreed/?x=1#c",
            "https://cloud.example.com/nextcloud/",
        ),
        (
            "https://cloud.example.com/apps/spreed",
            "https://cloud.example.com/",
        ),
        (
            "https://cloud.example.com/login?redirect_url=x",
            "https://cloud.example.com/",
        ),
        ("http://localhost:18080", "http://localhost:18080/"),
        (
            "https://host.example/loginsrv/nextcloud/",
            "https://host.example/loginsrv/nextcloud/",
        ),
        (
            "https://host.example/nextcloud/index.php",
            "https://host.example/nextcloud/",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(
            parse_server_url(input).unwrap().as_str(),
            expected,
            "{input}"
        );
    }
    for input in ["", "   ", "https://"] {
        assert!(
            matches!(parse_server_url(input), Err(AuthError::InvalidServerUrl(_))),
            "{input:?}"
        );
    }
}

#[tokio::test]
async fn old_server_is_rejected_before_login() {
    let server = server_with("32.0.5.1", true).await;
    let result = start_browser_login(&server.uri()).await;
    assert!(
        matches!(result, Err(AuthError::ServerTooOld { minimum: 33, .. })),
        "{:?}",
        result.err()
    );
}

#[tokio::test]
async fn plain_http_to_remote_host_is_rejected() {
    let result = start_browser_login("http://cloud.example.com").await;
    assert!(matches!(result, Err(AuthError::InvalidServerUrl(_))));
}

#[tokio::test]
async fn browser_login_polls_until_done_and_verifies() {
    let server = server_with("35.0.2.2", true).await;
    Mock::given(method("POST"))
        .and(path("/index.php/login/v2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "poll": {"token": "poll-token", "endpoint": "https://internal.example/login/v2/poll"},
            "login": "https://internal.example/login/v2/flow/abc"
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/login/v2/poll"))
        .and(body_string("token=poll-token"))
        .respond_with(ResponseTemplate::new(404))
        .up_to_n_times(2)
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/login/v2/poll"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            // A misconfigured proxy may report another server; it must be ignored.
            "server": "https://internal.example",
            "loginName": "alice",
            "appPassword": "app-secret"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let pending = start_browser_login(&server.uri()).await.unwrap();
    assert_eq!(
        pending.page_url().as_str(),
        format!("{}/login/v2/flow/abc", server.uri())
    );
    let session = pending
        .finish_with(Duration::from_millis(5), Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(session.account.login_name, "alice");
    assert_eq!(
        session.account.server.as_str(),
        format!("{}/", server.uri())
    );
    assert_eq!(session.app_password().expose(), "app-secret");
    assert!(session.capabilities.spreed.is_some());

    let store = MemoryStore::default();
    session.save(&store).await.unwrap();
    let stored = store.load().await.unwrap().expect("saved login");
    assert_eq!(stored.account, session.account);
    assert_eq!(stored.app_password.expose(), "app-secret");
}

#[tokio::test]
async fn browser_login_expires() {
    let server = server_with("35.0.2.2", true).await;
    Mock::given(method("POST"))
        .and(path("/index.php/login/v2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "poll": {"token": "t", "endpoint": format!("{}/login/v2/poll", server.uri())},
            "login": format!("{}/login/v2/flow/abc", server.uri())
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/login/v2/poll"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let result = start_browser_login(&server.uri())
        .await
        .unwrap()
        .finish_with(Duration::from_millis(5), Duration::from_millis(40))
        .await;
    assert!(matches!(result, Err(AuthError::LoginExpired)));
}

#[tokio::test]
async fn app_password_login_checks_credentials_and_talk() {
    let server = server_with("35.0.2.2", true).await;
    let wrong = login_with_app_password(&server.uri(), "alice", SecretString::new("nope")).await;
    assert!(matches!(wrong, Err(AuthError::InvalidCredentials)));

    let session =
        login_with_app_password(&server.uri(), " alice ", SecretString::new("app-secret"))
            .await
            .unwrap();
    assert_eq!(session.account.login_name, "alice");

    let without_talk = server_with("35.0.2.2", false).await;
    let result = login_with_app_password(
        &without_talk.uri(),
        "alice",
        SecretString::new("app-secret"),
    )
    .await;
    assert!(matches!(result, Err(AuthError::TalkMissing)));
}

#[tokio::test]
async fn logout_clears_local_login_even_if_server_fails() {
    let server = server_with("35.0.2.2", true).await;
    Mock::given(method("DELETE"))
        .and(path("/ocs/v2.php/core/apppassword"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let session = login_with_app_password(&server.uri(), "alice", SecretString::new("app-secret"))
        .await
        .unwrap();
    let store = MemoryStore::default();
    session.save(&store).await.unwrap();

    let outcome = logout(&store, &session.client).await.unwrap();
    assert!(matches!(
        outcome.server_error,
        Some(ApiError::Status { status: 500, .. })
    ));
    assert!(store.load().await.unwrap().is_none());
}

#[tokio::test]
async fn logout_counts_already_revoked_password_as_success() {
    let server = server_with("35.0.2.2", true).await;
    Mock::given(method("DELETE"))
        .and(path("/ocs/v2.php/core/apppassword"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    let session = login_with_app_password(&server.uri(), "alice", SecretString::new("app-secret"))
        .await
        .unwrap();
    let store = MemoryStore::default();
    session.save(&store).await.unwrap();

    let outcome = logout(&store, &session.client).await.unwrap();
    assert!(outcome.server_error.is_none());
    assert!(store.load().await.unwrap().is_none());
}

async fn mount_login_flow(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/index.php/login/v2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "poll": {"token": "t", "endpoint": format!("{}/login/v2/poll", server.uri())},
            "login": format!("{}/login/v2/flow/abc", server.uri())
        })))
        .mount(server)
        .await;
}

fn login_result() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "server": "ignored", "loginName": "alice", "appPassword": "app-secret"
    }))
}

#[tokio::test]
async fn verification_after_browser_login_retries_short_outages() {
    let server = server_with("35.0.2.2", true).await;
    mount_login_flow(&server).await;
    Mock::given(method("POST"))
        .and(path("/login/v2/poll"))
        .respond_with(login_result())
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/cloud/capabilities"))
        .respond_with(ResponseTemplate::new(502))
        .with_priority(1)
        .up_to_n_times(2)
        .expect(2)
        .mount(&server)
        .await;

    let session = start_browser_login(&server.uri())
        .await
        .unwrap()
        .finish_with(Duration::from_millis(5), Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(session.account.login_name, "alice");
}

#[tokio::test]
async fn failed_verification_revokes_the_new_app_password() {
    let server = server_with("35.0.2.2", false).await;
    mount_login_flow(&server).await;
    Mock::given(method("POST"))
        .and(path("/login/v2/poll"))
        .respond_with(login_result())
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/ocs/v2.php/core/apppassword"))
        .and(header("authorization", "Basic YWxpY2U6YXBwLXNlY3JldA=="))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ocs": {"meta": {"status": "ok", "statuscode": 200, "message": "OK"}, "data": []}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let result = start_browser_login(&server.uri())
        .await
        .unwrap()
        .finish_with(Duration::from_millis(5), Duration::from_secs(5))
        .await;
    assert!(matches!(result, Err(AuthError::TalkMissing)));
}

#[tokio::test]
async fn login_lifetime_counts_from_start_not_from_finish() {
    let server = server_with("35.0.2.2", true).await;
    mount_login_flow(&server).await;
    Mock::given(method("POST"))
        .and(path("/login/v2/poll"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let pending = start_browser_login(&server.uri()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;
    let finish_called = Instant::now();
    let result = pending
        .finish_with(Duration::from_millis(5), Duration::from_millis(50))
        .await;
    assert!(matches!(result, Err(AuthError::LoginExpired)));
    assert!(finish_called.elapsed() < Duration::from_millis(40));
}

#[tokio::test]
async fn login_poll_honours_retry_after() {
    let server = server_with("35.0.2.2", true).await;
    mount_login_flow(&server).await;
    Mock::given(method("POST"))
        .and(path("/login/v2/poll"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "30"))
        .expect(1)
        .mount(&server)
        .await;

    // The 30 s back-off does not fit into the remaining lifetime, so polling stops
    // instead of hammering the throttled server every 5 ms.
    let result = start_browser_login(&server.uri())
        .await
        .unwrap()
        .finish_with(Duration::from_millis(5), Duration::from_secs(2))
        .await;
    assert!(matches!(result, Err(AuthError::LoginExpired)));
}
