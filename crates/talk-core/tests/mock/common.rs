// Mock server and core harness shared by the mock tests.
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use talk_api::SecretString;
use talk_auth::MemoryStore;
use talk_core::{Command, Core, CoreConfig, Event, SyncIntervals};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub const TOKEN: &str = "room1";

pub fn ocs(data: Value) -> Value {
    json!({"ocs": {"meta": {"status": "ok", "statuscode": 200, "message": "OK"}, "data": data}})
}

pub fn message(id: i64, text: &str, reference_id: &str) -> Value {
    json!({
        "id": id, "token": TOKEN, "actorType": "users", "actorId": "alice",
        "actorDisplayName": "Alice", "timestamp": 1_700_000_000 + id, "systemMessage": "",
        "messageType": "comment", "message": text, "messageParameters": [],
        "referenceId": reference_id, "lastEditTimestamp": null
    })
}

pub async fn server() -> MockServer {
    let server = MockServer::start().await;
    let routes = [
        (
            "GET",
            "/status.php",
            json!({"installed": true, "maintenance": false, "version": "35.0.2.2",
                   "versionstring": "35.0.2", "productname": "Nextcloud"}),
        ),
        (
            "GET",
            "/ocs/v2.php/cloud/capabilities",
            ocs(json!({"capabilities": {"spreed": {"features": ["chat-v2"], "config": {}}}})),
        ),
        (
            "GET",
            "/ocs/v2.php/apps/spreed/api/v4/room",
            ocs(json!([{
                "id": 1, "token": TOKEN, "type": 2, "name": "r", "displayName": "Raum",
                "lastActivity": 1, "lastMessage": message(1, "Start", ""), "status": null,
                "statusMessage": null, "actorType": "users", "actorId": "alice"
            }])),
        ),
    ];
    let single_room = routes[2].2["ocs"]["data"][0].clone();
    Mock::given(method("GET"))
        .and(path(format!("/ocs/v2.php/apps/spreed/api/v4/room/{TOKEN}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(single_room)))
        .mount(&server)
        .await;
    for (verb, route, body) in routes {
        Mock::given(method(verb))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/apps/notifications/api/v2/notifications"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!([]))))
        .mount(&server)
        .await;
    // History, then long polls that time out without news.
    Mock::given(method("GET"))
        .and(path(format!("/ocs/v2.php/apps/spreed/api/v1/chat/{TOKEN}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(ocs(json!([message(1, "Start", "")]))),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/ocs/v2.php/apps/spreed/api/v1/chat/{TOKEN}")))
        .respond_with(ResponseTemplate::new(304).set_delay(Duration::from_millis(300)))
        .mount(&server)
        .await;
    server
}

pub struct Client {
    pub events: Receiver<Event>,
    pub core: Core,
}

pub fn start(server: &MockServer, dir: &std::path::Path) -> Client {
    let client = login(server, dir);
    client.core.send(Command::OpenRoom {
        token: TOKEN.into(),
    });
    wait_for(&client, "Verlauf", |e| match e {
        Event::TimelineReset { messages, .. } if !messages.is_empty() => Some(()),
        _ => None,
    });
    client
}

// Returns right after LoggedIn; later session events are still in the channel.
pub fn login(server: &MockServer, dir: &std::path::Path) -> Client {
    let (sender, events) = channel();
    let sender = std::sync::Mutex::new(sender);
    let config = CoreConfig {
        data_dir: dir.to_owned(),
        intervals: SyncIntervals {
            room_delta: Duration::from_secs(5),
            room_full: Duration::from_secs(30),
            poll_timeout_secs: 1,
            backoff_min: Duration::from_millis(50),
            backoff_max: Duration::from_millis(200),
            notifications: Duration::from_millis(100),
            notifications_unavailable: Duration::from_millis(100),
            notifications_with_push: Duration::from_secs(30),
            push_recheck: Duration::from_secs(3600),
        },
    };
    let store = Arc::new(MemoryStore::default());
    let core = Core::start(config, async move { Ok(store) }, move |event| {
        let _test_ended = sender.lock().unwrap().send(event);
    })
    .unwrap();
    core.send(Command::LoginWithAppPassword {
        server: server.uri(),
        login_name: "alice".into(),
        app_password: SecretString::new("secret"),
    });
    let client = Client { events, core };
    wait_for(&client, "LoggedIn", |e| {
        matches!(e, Event::LoggedIn { .. }).then_some(())
    });
    client
}

pub fn wait_for<T>(client: &Client, what: &str, mut pick: impl FnMut(&Event) -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match client.events.recv_timeout(left) {
            Ok(event) => {
                if let Some(value) = pick(&event) {
                    return value;
                }
            }
            Err(_) => panic!("Zeitüberschreitung beim Warten auf {what}"),
        }
    }
}
