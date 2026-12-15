use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use talk_api::SecretString;
use talk_auth::MemoryStore;
use talk_core::{Command, ConnectionState, Core, CoreConfig, Event, SyncIntervals};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const TOKEN: &str = "room1";

fn ocs(data: Value) -> Value {
    json!({"ocs": {"meta": {"status": "ok", "statuscode": 200, "message": "OK"}, "data": data}})
}

fn message(id: i64, text: &str, reference_id: &str) -> Value {
    json!({
        "id": id, "token": TOKEN, "actorType": "users", "actorId": "alice",
        "actorDisplayName": "Alice", "timestamp": 1_700_000_000 + id, "systemMessage": "",
        "messageType": "comment", "message": text, "messageParameters": [],
        "referenceId": reference_id, "lastEditTimestamp": null
    })
}

async fn server() -> MockServer {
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

struct Client {
    events: Receiver<Event>,
    core: Core,
}

fn start(server: &MockServer, dir: &std::path::Path) -> Client {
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
    client.core.send(Command::OpenRoom {
        token: TOKEN.into(),
    });
    wait_for(&client, "Verlauf", |e| match e {
        Event::TimelineReset { messages, .. } if !messages.is_empty() => Some(()),
        _ => None,
    });
    client
}

fn wait_for<T>(client: &Client, what: &str, mut pick: impl FnMut(&Event) -> Option<T>) -> T {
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

#[tokio::test(flavor = "multi_thread")]
async fn message_waits_in_outbox_while_server_is_down() {
    let server = server().await;
    let send_path = format!("/ocs/v2.php/apps/spreed/api/v1/chat/{TOKEN}");
    Mock::given(method("POST"))
        .and(path(&send_path))
        .respond_with(ResponseTemplate::new(503))
        .with_priority(1)
        .up_to_n_times(3)
        .expect(3)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(&send_path))
        .respond_with(ResponseTemplate::new(201).set_body_json(ocs(message(
            2,
            "Offline geschrieben",
            "r",
        ))))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());

    client.core.send(Command::Send {
        token: TOKEN.into(),
        text: "  Offline geschrieben  ".into(),
        reply_to: None,
    });
    let queued = wait_for(&client, "Outbox-Eintrag", |e| match e {
        Event::Outbox { pending, .. } if !pending.is_empty() => Some(pending[0].clone()),
        _ => None,
    });
    assert_eq!(queued.text, "Offline geschrieben");
    wait_for(&client, "Offline-Zustand", |e| {
        matches!(e, Event::Connection(ConnectionState::Offline { .. })).then_some(())
    });
    let echoed = wait_for(&client, "gesendete Nachricht", |e| match e {
        Event::TimelineAppended { messages, .. } => messages.iter().find(|m| m.id == 2).cloned(),
        _ => None,
    });
    assert!(echoed.own);
    wait_for(&client, "leere Outbox", |e| match e {
        Event::Outbox { pending, .. } if pending.is_empty() => Some(()),
        _ => None,
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn rejected_message_is_marked_failed_and_can_be_discarded() {
    let server = server().await;
    Mock::given(method("POST"))
        .and(path(format!("/ocs/v2.php/apps/spreed/api/v1/chat/{TOKEN}")))
        .respond_with(ResponseTemplate::new(413))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());

    client.core.send(Command::Send {
        token: TOKEN.into(),
        text: "Viel zu lang".into(),
        reply_to: None,
    });
    let failed = wait_for(&client, "fehlgeschlagener Eintrag", |e| match e {
        Event::Outbox { pending, .. } => pending.iter().find(|p| p.failed).cloned(),
        _ => None,
    });
    client.core.send(Command::DiscardPending {
        local_id: failed.local_id,
    });
    wait_for(&client, "leere Outbox", |e| match e {
        Event::Outbox { pending, .. } if pending.is_empty() => Some(()),
        _ => None,
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn logout_without_session_still_answers_and_cleans_up() {
    let dir = tempfile::tempdir().unwrap();
    let (sender, events) = channel();
    let sender = std::sync::Mutex::new(sender);
    let store = Arc::new(MemoryStore::default());
    let core = Core::start(
        CoreConfig {
            data_dir: dir.path().to_owned(),
            intervals: SyncIntervals::default(),
        },
        {
            let store = store.clone();
            async move { Ok(store) }
        },
        move |event| {
            let _test_ended = sender.lock().unwrap().send(event);
        },
    )
    .unwrap();
    let client = Client { events, core };
    wait_for(&client, "LoginRequired", |e| {
        matches!(e, Event::LoginRequired { .. }).then_some(())
    });
    client.core.send(Command::Logout);
    let warning = wait_for(&client, "LoggedOut", |e| match e {
        Event::LoggedOut { warning } => Some(warning.clone()),
        _ => None,
    });
    assert!(warning.is_none(), "{warning:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_a_room_that_is_gone_reports_once_and_stops() {
    let server = server().await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/apps/spreed/api/v4/room/gone"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    client.core.send(Command::OpenRoom {
        token: "gone".into(),
    });
    let message = wait_for(&client, "Fehlermeldung", |e| match e {
        Event::Error { message } => Some(message.clone()),
        _ => None,
    });
    assert!(message.contains("nicht mehr verfügbar"), "{message}");
}

// The cache reuses outbox ids once the table is empty; a later message with the same
// id as an already delivered one must still be sent.
#[tokio::test(flavor = "multi_thread")]
async fn second_message_after_delivery_is_sent() {
    let server = server().await;
    let send_path = format!("/ocs/v2.php/apps/spreed/api/v1/chat/{TOKEN}");
    Mock::given(method("POST"))
        .and(path(&send_path))
        .respond_with(ResponseTemplate::new(201).set_body_json(ocs(message(2, "Erste", "a"))))
        .with_priority(1)
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(&send_path))
        .respond_with(ResponseTemplate::new(201).set_body_json(ocs(message(3, "Zweite", "b"))))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());

    for text in ["Erste", "Zweite"] {
        client.core.send(Command::Send {
            token: TOKEN.into(),
            text: text.into(),
            reply_to: None,
        });
        wait_for(&client, "Outbox-Eintrag", |e| match e {
            Event::Outbox { pending, .. } if pending.iter().any(|p| p.text == text) => Some(()),
            _ => None,
        });
        wait_for(&client, "leere Outbox", |e| match e {
            Event::Outbox { pending, .. } if pending.is_empty() => Some(()),
            _ => None,
        });
    }
}

// The server stores the message but the response is lost; the retry finds it by its
// reference id instead of posting it a second time.
#[tokio::test(flavor = "multi_thread")]
async fn lost_response_is_not_sent_twice() {
    #[derive(Clone, Default)]
    struct Delivered(Arc<std::sync::Mutex<Option<String>>>);
    impl Respond for Delivered {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            if request.method.as_str() == "POST" {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                *self.0.lock().unwrap() = Some(body["referenceId"].as_str().unwrap().to_owned());
                return ResponseTemplate::new(502);
            }
            let mut messages = vec![message(1, "Start", "")];
            if let Some(reference) = self.0.lock().unwrap().as_deref() {
                messages.push(message(2, "Nur einmal", reference));
            }
            ResponseTemplate::new(200).set_body_json(ocs(Value::Array(messages)))
        }
    }

    let server = server().await;
    let delivered = Delivered::default();
    let chat_path = format!("/ocs/v2.php/apps/spreed/api/v1/chat/{TOKEN}");
    Mock::given(method("POST"))
        .and(path(&chat_path))
        .respond_with(delivered.clone())
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(&chat_path))
        .and(query_param("lookIntoFuture", "0"))
        .respond_with(delivered)
        .with_priority(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());

    client.core.send(Command::Send {
        token: TOKEN.into(),
        text: "Nur einmal".into(),
        reply_to: None,
    });
    let echoed = wait_for(&client, "gefundene Nachricht", |e| match e {
        Event::TimelineAppended { messages, .. } => messages.iter().find(|m| m.id == 2).cloned(),
        _ => None,
    });
    assert_eq!(echoed.text, "Nur einmal");
    wait_for(&client, "leere Outbox", |e| match e {
        Event::Outbox { pending, .. } if pending.is_empty() => Some(()),
        _ => None,
    });
}
