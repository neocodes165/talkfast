use std::sync::Arc;
use std::sync::mpsc::channel;

use crate::common::{Client, TOKEN, message, ocs, server, start, wait_for};
use serde_json::Value;
use talk_auth::MemoryStore;
use talk_core::{Command, ConnectionState, Core, CoreConfig, Event, SyncIntervals};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, Request, Respond, ResponseTemplate};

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
    let message = wait_for(&client, "error message", |e| match e {
        Event::Error { message } => Some(message.clone()),
        _ => None,
    });
    assert!(
        message.to_string().contains("no longer available"),
        "{message}"
    );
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

#[tokio::test(flavor = "multi_thread")]
async fn room_answering_401_does_not_block_other_rooms() {
    const BLOCKED: &str = "fed1";
    let server = server().await;
    let blocked_room = serde_json::json!({
        "id": 2, "token": BLOCKED, "type": 2, "name": "f", "displayName": "Föderiert",
        "lastActivity": 1, "lastMessage": null, "status": null, "statusMessage": null,
        "actorType": "users", "actorId": "alice"
    });
    Mock::given(method("GET"))
        .and(path(format!(
            "/ocs/v2.php/apps/spreed/api/v4/room/{BLOCKED}"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(blocked_room.clone())))
        .mount(&server)
        .await;
    let normal_room = serde_json::json!({
        "id": 1, "token": TOKEN, "type": 2, "name": "r", "displayName": "Raum",
        "lastActivity": 1, "lastMessage": message(1, "Start", ""), "status": null,
        "statusMessage": null, "actorType": "users", "actorId": "alice"
    });
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/apps/spreed/api/v4/room"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(ocs(serde_json::json!([normal_room, blocked_room]))),
        )
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!(
            "/ocs/v2.php/apps/spreed/api/v1/chat/{BLOCKED}"
        )))
        .respond_with(ResponseTemplate::new(401))
        .expect(1..)
        .mount(&server)
        .await;
    // The retry first looks for an earlier delivery; a refused room refuses that too.
    Mock::given(method("GET"))
        .and(path(format!(
            "/ocs/v2.php/apps/spreed/api/v1/chat/{BLOCKED}"
        )))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/cloud/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(serde_json::json!({}))))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/ocs/v2.php/apps/spreed/api/v1/chat/{TOKEN}")))
        .respond_with(ResponseTemplate::new(201).set_body_json(ocs(message(2, "Normal", "r"))))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    client.core.send(Command::Send {
        token: BLOCKED.into(),
        text: "Abgelehnt".into(),
        reply_to: None,
    });
    client.core.send(Command::Send {
        token: TOKEN.into(),
        text: "Normal".into(),
        reply_to: None,
    });
    wait_for(
        &client,
        "gesendete Nachricht im anderen Raum",
        |e| match e {
            Event::TimelineAppended { token, messages } if token == TOKEN => {
                messages.iter().any(|m| m.text == "Normal").then_some(())
            }
            _ => None,
        },
    );
}
