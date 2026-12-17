use std::time::{Duration, Instant};

use serde_json::json;
use talk_core::Event;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common::{Client, TOKEN, ocs, server, start, wait_for};

async fn reject_chat(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path(format!("/ocs/v2.php/apps/spreed/api/v1/chat/{TOKEN}")))
        .respond_with(ResponseTemplate::new(401))
        .with_priority(1)
        .mount(server)
        .await;
}

async fn login_check(server: &MockServer, status: u16) {
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/cloud/user"))
        .respond_with(ResponseTemplate::new(status).set_body_json(ocs(json!({"id": "alice"}))))
        .expect(1..)
        .mount(server)
        .await;
}

fn no_login_required_for(client: &Client, duration: Duration) -> Vec<String> {
    let mut errors = Vec::new();
    let deadline = Instant::now() + duration;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match client.events.recv_timeout(left) {
            Ok(Event::LoginRequired { reason }) => panic!("login dropped: {reason:?}"),
            Ok(Event::Error { message }) => errors.push(message.to_string()),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    errors
}

#[tokio::test(flavor = "multi_thread")]
async fn single_endpoint_401_keeps_a_valid_login() {
    let server = server().await;
    login_check(&server, 200).await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    reject_chat(&server).await;
    let errors = no_login_required_for(&client, Duration::from_secs(2));
    assert_eq!(
        errors
            .iter()
            .filter(|m| m.contains("rejected a request as unauthorized"))
            .count(),
        1,
        "{errors:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn revoked_app_password_ends_the_session() {
    let server = server().await;
    login_check(&server, 401).await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    reject_chat(&server).await;
    wait_for(&client, "LoginRequired", |e| match e {
        Event::LoginRequired { reason } => reason.clone(),
        _ => None,
    });
}
