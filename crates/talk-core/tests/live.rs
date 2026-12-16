// End-to-end run of two cores against a real server. Start it with
// `scripts/dev-server.sh up`, then:
// set -a; . target/dev-server.env; set +a; cargo test -p talk-core --test live -- --ignored

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde_json::Value;
use talk_api::SecretString;
use talk_auth::{CredentialStore, MemoryStore};
use talk_core::{Command, Core, CoreConfig, Event, SyncIntervals};

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} fehlt, siehe Kopfkommentar"))
}

async fn ocs(method: reqwest::Method, path: &str, user: &(String, String), body: Value) -> Value {
    reqwest::Client::new()
        .request(method, format!("{}{path}", var("TALKFAST_IT_URL")))
        .basic_auth(&user.0, Some(&user.1))
        .header("OCS-APIRequest", "true")
        .header("Accept", "application/json")
        .json(&body)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn app_password(user: &(String, String)) -> SecretString {
    let response = ocs(
        reqwest::Method::GET,
        "/ocs/v2.php/core/getapppassword",
        user,
        Value::Null,
    )
    .await;
    SecretString::new(response["ocs"]["data"]["apppassword"].as_str().unwrap())
}

struct Client {
    core: Core,
    events: Receiver<Event>,
}

fn start(dir: &std::path::Path, store: Arc<MemoryStore>) -> Client {
    let (sender, events) = channel();
    let sender = std::sync::Mutex::new(sender);
    let config = CoreConfig {
        data_dir: dir.to_owned(),
        intervals: SyncIntervals {
            room_delta: Duration::from_millis(500),
            room_full: Duration::from_secs(5),
            poll_timeout_secs: 10,
            backoff_min: Duration::from_millis(200),
            backoff_max: Duration::from_secs(2),
            notifications: Duration::from_millis(500),
            notifications_unavailable: Duration::from_secs(5),
            notifications_with_push: Duration::from_millis(500),
            push_recheck: Duration::from_secs(3600),
        },
    };
    let core = Core::start(config, async move { Ok(store) }, move |event| {
        let _test_ended = sender.lock().unwrap().send(event);
    })
    .unwrap();
    Client { core, events }
}

// Waits for the first event matching `pick`; earlier events are dropped.
fn wait_for<T>(client: &Client, what: &str, mut pick: impl FnMut(&Event) -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match client.events.recv_timeout(left) {
            Ok(Event::Error { message }) => panic!("Fehler statt {what}: {message}"),
            Ok(event) => {
                if let Some(value) = pick(&event) {
                    return value;
                }
            }
            Err(_) => panic!("Zeitüberschreitung beim Warten auf {what}"),
        }
    }
}

async fn login(client: &Client, user: &(String, String)) {
    client.core.send(Command::LoginWithAppPassword {
        server: var("TALKFAST_IT_URL"),
        login_name: user.0.clone(),
        app_password: app_password(user).await,
    });
    wait_for(client, "LoggedIn", |e| {
        matches!(e, Event::LoggedIn { .. }).then_some(())
    });
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "braucht einen laufenden Server, siehe Kopfkommentar"]
async fn two_cores_chat_mark_read_restart_and_logout() {
    let alice_user = (var("TALKFAST_IT_USER"), var("TALKFAST_IT_PASSWORD"));
    let bob_user = (var("TALKFAST_IT_USER2"), var("TALKFAST_IT_PASSWORD2"));
    let room = ocs(
        reqwest::Method::POST,
        "/ocs/v2.php/apps/spreed/api/v4/room",
        &alice_user,
        serde_json::json!({"roomType": 2, "roomName": format!("Kern-Test {}", std::process::id())}),
    )
    .await;
    let token = room["ocs"]["data"]["token"].as_str().unwrap().to_owned();
    ocs(
        reqwest::Method::POST,
        &format!("/ocs/v2.php/apps/spreed/api/v4/room/{token}/participants"),
        &alice_user,
        serde_json::json!({"newParticipant": bob_user.0, "source": "users"}),
    )
    .await;

    let alice_dir = tempfile::tempdir().unwrap();
    let bob_dir = tempfile::tempdir().unwrap();
    let alice_store = Arc::new(MemoryStore::default());
    let bob_store = Arc::new(MemoryStore::default());
    let alice = start(alice_dir.path(), alice_store.clone());
    let bob = start(bob_dir.path(), bob_store.clone());
    wait_for(&alice, "LoginRequired", |e| {
        matches!(e, Event::LoginRequired { .. }).then_some(())
    });
    login(&alice, &alice_user).await;
    login(&bob, &bob_user).await;

    wait_for(&bob, "Raum in Bobs Liste", |e| match e {
        Event::Rooms(rooms) => rooms.iter().any(|r| r.token == token).then_some(()),
        _ => None,
    });
    bob.core.send(Command::OpenRoom {
        token: token.clone(),
    });
    wait_for(&bob, "Bobs Verlauf", |e| match e {
        Event::TimelineReset {
            token: t, messages, ..
        } if *t == token && !messages.is_empty() => Some(()),
        _ => None,
    });

    let sent_at = Instant::now();
    alice.core.send(Command::Send {
        token: token.clone(),
        text: "Hallo aus dem Kern-Test".into(),
        reply_to: None,
    });
    let received = wait_for(&bob, "Nachricht bei Bob", |e| match e {
        Event::TimelineAppended { token: t, messages } if *t == token => messages
            .iter()
            .find(|m| m.text == "Hallo aus dem Kern-Test")
            .cloned(),
        _ => None,
    });
    eprintln!("delivery_ms={}", sent_at.elapsed().as_millis());
    assert!(!received.own);
    assert_eq!(received.author_id, alice_user.0);
    wait_for(&alice, "leere Outbox bei Alice", |e| match e {
        Event::Outbox { token: t, pending } if *t == token && pending.is_empty() => Some(()),
        _ => None,
    });

    wait_for(&bob, "ungelesene Nachricht bei Bob", |e| match e {
        Event::Rooms(rooms) => rooms
            .iter()
            .any(|r| r.token == token && r.unread > 0)
            .then_some(()),
        _ => None,
    });
    bob.core.send(Command::MarkRead {
        token: token.clone(),
        message_id: received.id,
    });
    wait_for(&bob, "gelesen bei Bob", |e| match e {
        Event::Rooms(rooms) => rooms
            .iter()
            .any(|r| r.token == token && r.unread == 0)
            .then_some(()),
        _ => None,
    });

    // A mention creates a Talk notification for Bob; reading removes it again.
    let mention = format!("Frage an @{}", bob_user.0);
    alice.core.send(Command::Send {
        token: token.clone(),
        text: mention.clone(),
        reply_to: None,
    });
    // Message and notification arrive in either order.
    let (mut notified, mut mentioned) = (None, None);
    wait_for(&bob, "Erwähnung und Benachrichtigung bei Bob", |e| {
        match e {
            Event::Notifications(items) => {
                notified = items
                    .iter()
                    .find(|n| n.token.as_deref() == Some(token.as_str()))
                    .cloned()
                    .or(notified.take());
            }
            Event::TimelineAppended { token: t, messages } if *t == token => {
                mentioned = messages
                    .iter()
                    .find(|m| m.text.starts_with("Frage an"))
                    .cloned()
                    .or(mentioned.take());
            }
            _ => {}
        }
        (notified.is_some() && mentioned.is_some()).then_some(())
    });
    let (notified, mentioned) = (notified.unwrap(), mentioned.unwrap());
    eprintln!("notification: {:?} / {:?}", notified.title, notified.body);
    bob.core.send(Command::MarkRead {
        token: token.clone(),
        message_id: mentioned.id,
    });
    let withdrawn = wait_for(&bob, "zurückgezogene Benachrichtigung", |e| match e {
        Event::NotificationsWithdrawn(ids) => Some(ids.clone()),
        _ => None,
    });
    assert!(withdrawn.contains(&notified.id));

    // Restart: the room list must come from the cache right after LoggedIn.
    drop(bob);
    let bob = start(bob_dir.path(), bob_store.clone());
    let started = Instant::now();
    wait_for(&bob, "LoggedIn nach Neustart", |e| {
        matches!(e, Event::LoggedIn { .. }).then_some(())
    });
    let cached = match bob.events.recv_timeout(Duration::from_secs(5)).unwrap() {
        Event::Rooms(rooms) => rooms,
        other => panic!("Raumliste aus dem Cache erwartet, erhalten: {other:?}"),
    };
    eprintln!("cached_rooms_after_ms={}", started.elapsed().as_millis());
    let room = cached
        .iter()
        .find(|r| r.token == token)
        .expect("Raum im Cache");
    assert_eq!(room.unread, 0);
    assert!(
        room.preview
            .as_deref()
            .unwrap_or_default()
            .contains("Frage an")
    );

    alice.core.send(Command::Logout);
    let warning = wait_for(&alice, "LoggedOut", |e| match e {
        Event::LoggedOut { warning } => Some(warning.clone()),
        _ => None,
    });
    assert!(warning.is_none(), "{warning:?}");
    assert!(alice_store.load().await.unwrap().is_none());
    let cache = alice_dir.path().join("cache.db");
    assert!(
        alice_store
            .load_database_key(&cache.to_string_lossy())
            .await
            .unwrap()
            .is_none()
    );
    assert!(!alice_dir.path().join("cache.db").exists());
}
