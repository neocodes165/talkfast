use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use talk_core::Event;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common::{ocs, server, start, wait_for};
use crate::notifications::Feed;

// What the fake notify_push server saw, and a channel to send it frames.
struct PushServer {
    url: String,
    logins: mpsc::UnboundedReceiver<(String, String)>,
    frames: mpsc::UnboundedSender<Message>,
    pongs: mpsc::UnboundedReceiver<Vec<u8>>,
}

// Answers the login with `reply` and then forwards test frames to the client.
async fn push_server(reply: &'static str) -> PushServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/push/ws", listener.local_addr().unwrap());
    let (login_tx, logins) = mpsc::unbounded_channel();
    let (frames, mut frame_rx) = mpsc::unbounded_channel::<Message>();
    let (pong_tx, pongs) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        let mut texts = Vec::new();
        while texts.len() < 2 {
            if let Some(Ok(Message::Text(text))) = socket.next().await {
                texts.push(text.to_string());
            }
        }
        let _test_ended = login_tx.send((texts[0].clone(), texts[1].clone()));
        socket.send(Message::text(reply)).await.unwrap();
        loop {
            tokio::select! {
                Some(frame) = frame_rx.recv() => {
                    if socket.send(frame).await.is_err() {
                        return;
                    }
                }
                incoming = socket.next() => match incoming {
                    Some(Ok(Message::Pong(data))) => {
                        let _test_ended = pong_tx.send(data.to_vec());
                    }
                    Some(Ok(_)) => {}
                    _ => return,
                },
            }
        }
    });
    PushServer {
        url,
        logins,
        frames,
        pongs,
    }
}

async fn advertise(server: &MockServer, websocket: &str, types: &[&str]) {
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/cloud/capabilities"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(ocs(json!({"capabilities": {
                "spreed": {"features": ["chat-v2"], "config": {}},
                "notify_push": {"type": types, "endpoints": {"websocket": websocket}}
            }}))),
        )
        .with_priority(1)
        .mount(server)
        .await;
}

async fn feed(server: &MockServer) -> Feed {
    let feed = Feed::default();
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/apps/notifications/api/v2/notifications"))
        .respond_with(feed.clone())
        .with_priority(2)
        .mount(server)
        .await;
    feed
}

#[tokio::test(flavor = "multi_thread")]
async fn notification_event_wakes_the_poll_at_once() {
    let mut push = push_server("authenticated").await;
    let server = server().await;
    advertise(&server, &push.url, &["notifications"]).await;
    let feed = feed(&server).await;
    feed.set(&[5], false);
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());

    let (login, password) = tokio::time::timeout(Duration::from_secs(5), push.logins.recv())
        .await
        .expect("keine Anmeldung bei notify_push")
        .unwrap();
    assert_eq!((login.as_str(), password.as_str()), ("alice", "secret"));
    // The first poll sets the baseline; with push connected the next one only comes
    // with an event (wait_for_poll would need two polls).
    tokio::time::sleep(Duration::from_millis(500)).await;

    // With a push connection the poll interval is 30 s in this harness: only the event
    // can bring the new notification within the wait below.
    feed.set(&[5, 6], false);
    push.frames
        .send(Message::text("notify_notification"))
        .unwrap();
    let shown = wait_for(
        &client,
        "Benachrichtigung nach notify_notification",
        |e| match e {
            Event::Notifications(items) => Some(items.clone()),
            _ => None,
        },
    );
    assert_eq!(shown[0].id, 6);

    push.frames
        .send(Message::Ping(vec![1, 2, 3, 4].into()))
        .unwrap();
    let pong = tokio::time::timeout(Duration::from_secs(5), push.pongs.recv())
        .await
        .expect("kein Pong auf Ping")
        .unwrap();
    assert_eq!(pong, [1, 2, 3, 4]);
}

#[tokio::test(flavor = "multi_thread")]
async fn rejected_push_login_neither_errors_nor_logs_out() {
    let mut push = push_server("err: Invalid credentials").await;
    let server = server().await;
    advertise(&server, &push.url, &["notifications"]).await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    tokio::time::timeout(Duration::from_secs(5), push.logins.recv())
        .await
        .expect("keine Anmeldung bei notify_push");
    // No error toast and no logout: a revoked app password shows up on the HTTP side.
    let deadline = std::time::Instant::now() + Duration::from_millis(1500);
    while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
        match client.events.recv_timeout(left) {
            Ok(Event::Error { message }) => panic!("unerwarteter Fehler: {message}"),
            Ok(Event::LoginRequired { .. }) => panic!("unerwartet abgemeldet"),
            Ok(_) => {}
            Err(_) => break,
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn push_without_notification_events_is_not_used() {
    let mut push = push_server("authenticated").await;
    let server = server().await;
    advertise(&server, &push.url, &["files"]).await;
    let dir = tempfile::tempdir().unwrap();
    let _client = start(&server, dir.path());
    assert!(
        tokio::time::timeout(Duration::from_millis(1500), push.logins.recv())
            .await
            .is_err(),
        "notify_push ohne Benachrichtigungen wurde verbunden"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn lost_push_connection_restores_the_short_poll() {
    let mut push = push_server("authenticated").await;
    let server = server().await;
    advertise(&server, &push.url, &["notifications"]).await;
    let feed = feed(&server).await;
    feed.set(&[5], false);
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    tokio::time::timeout(Duration::from_secs(5), push.logins.recv())
        .await
        .expect("keine Anmeldung bei notify_push")
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;

    // Without a wake on disconnect the poll would sleep the 30 s push interval.
    push.frames.send(Message::Close(None)).unwrap();
    feed.set(&[5, 6], false);
    let shown = wait_for(
        &client,
        "Benachrichtigung nach Verbindungsabbruch",
        |e| match e {
            Event::Notifications(items) => Some(items.clone()),
            _ => None,
        },
    );
    assert_eq!(shown[0].id, 6);
}
