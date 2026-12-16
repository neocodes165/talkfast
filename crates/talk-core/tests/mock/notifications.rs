use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use talk_core::Event;
use wiremock::matchers::{method, path};
use wiremock::{Mock, Request, Respond, ResponseTemplate};

use crate::common::{Client, TOKEN, ocs, server, start, wait_for};

// Notifications endpoint whose answer the test changes while the core polls it.
#[derive(Clone, Default)]
pub struct Feed {
    ids: Arc<Mutex<Vec<i64>>>,
    dnd: Arc<Mutex<bool>>,
    polls: Arc<AtomicUsize>,
}

impl Feed {
    pub fn set(&self, ids: &[i64], dnd: bool) {
        *self.ids.lock().unwrap() = ids.to_vec();
        *self.dnd.lock().unwrap() = dnd;
    }

    // Waits until the core has seen the current state at least once.
    pub fn wait_for_poll(&self) {
        let start = self.polls.load(Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.polls.load(Ordering::SeqCst) < start + 2 {
            assert!(
                Instant::now() < deadline,
                "Benachrichtigungen wurden nicht abgefragt"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Respond for Feed {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        self.polls.fetch_add(1, Ordering::SeqCst);
        let items: Vec<Value> = self
            .ids
            .lock()
            .unwrap()
            .iter()
            .map(|id| {
                json!({
                    "notification_id": id, "app": "spreed", "user": "alice",
                    "datetime": "2026-12-15T14:20:30+00:00", "object_type": "chat",
                    "object_id": format!("{TOKEN}/{id}"),
                    "subject": "Bob sent you a private message", "message": format!("Nachricht {id}")
                })
            })
            .collect();
        let status = if *self.dnd.lock().unwrap() {
            "dnd"
        } else {
            "online"
        };
        ResponseTemplate::new(200)
            .insert_header("X-Nextcloud-User-Status", status)
            .set_body_json(ocs(Value::Array(items)))
    }
}

async fn started(feed: &Feed, dir: &std::path::Path) -> (wiremock::MockServer, Client) {
    let server = server().await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/apps/notifications/api/v2/notifications"))
        .respond_with(feed.clone())
        .with_priority(2)
        .mount(&server)
        .await;
    let client = start(&server, dir);
    (server, client)
}

// Notification ids shown during the given time.
fn shown_within(client: &Client, duration: Duration) -> Vec<i64> {
    let deadline = Instant::now() + duration;
    let mut shown = Vec::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match client.events.recv_timeout(left) {
            Ok(Event::Notifications(items)) => shown.extend(items.iter().map(|n| n.id)),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    shown
}

#[tokio::test(flavor = "multi_thread")]
async fn new_notifications_are_shown_once_and_withdrawn() {
    let feed = Feed::default();
    feed.set(&[5], false);
    let dir = tempfile::tempdir().unwrap();
    let (_server, client) = started(&feed, dir.path()).await;
    // Notifications from before the first login are not shown.
    feed.wait_for_poll();
    assert!(shown_within(&client, Duration::from_millis(300)).is_empty());

    feed.set(&[5, 6], false);
    let shown = wait_for(&client, "neue Benachrichtigung", |e| match e {
        Event::Notifications(items) => Some(items.clone()),
        _ => None,
    });
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].id, 6);
    assert_eq!(shown[0].token.as_deref(), Some(TOKEN));
    assert_eq!(shown[0].body, "Nachricht 6");
    assert!(shown_within(&client, Duration::from_millis(400)).is_empty());

    feed.set(&[5], false);
    let withdrawn = wait_for(&client, "zurückgezogene Benachrichtigung", |e| match e {
        Event::NotificationsWithdrawn(ids) => Some(ids.clone()),
        _ => None,
    });
    assert_eq!(withdrawn, [6]);
}

#[tokio::test(flavor = "multi_thread")]
async fn do_not_disturb_suppresses_notifications() {
    let feed = Feed::default();
    feed.set(&[5], false);
    let dir = tempfile::tempdir().unwrap();
    let (_server, client) = started(&feed, dir.path()).await;
    feed.wait_for_poll();

    feed.set(&[5, 6], true);
    feed.wait_for_poll();
    assert!(shown_within(&client, Duration::from_millis(300)).is_empty());

    // After do-not-disturb only notifications that arrive later are shown.
    feed.set(&[5, 6, 7], false);
    let shown = wait_for(&client, "neue Benachrichtigung", |e| match e {
        Event::Notifications(items) => Some(items.iter().map(|n| n.id).collect::<Vec<_>>()),
        _ => None,
    });
    assert_eq!(shown, [7]);
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_notifications_app_is_not_an_error() {
    let server = server().await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/apps/notifications/api/v2/notifications"))
        .respond_with(ResponseTemplate::new(404))
        .with_priority(1)
        .expect(1..)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    let deadline = Instant::now() + Duration::from_millis(600);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match client.events.recv_timeout(left) {
            Ok(Event::Error { message }) => panic!("unerwarteter Fehler: {message}"),
            Ok(Event::Connection(talk_core::ConnectionState::Offline { message })) => {
                panic!("unerwartet offline: {message}")
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn notifications_continue_after_a_401() {
    let feed = Feed::default();
    feed.set(&[5], false);
    let dir = tempfile::tempdir().unwrap();
    let (server, client) = started(&feed, dir.path()).await;
    feed.wait_for_poll();
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/apps/notifications/api/v2/notifications"))
        .respond_with(ResponseTemplate::new(401))
        .with_priority(1)
        .up_to_n_times(2)
        .expect(2)
        .mount(&server)
        .await;
    feed.set(&[5, 6], false);
    let shown = wait_for(&client, "Benachrichtigung nach 401", |e| match e {
        Event::Notifications(items) => Some(items.clone()),
        _ => None,
    });
    assert_eq!(shown[0].id, 6);
}
