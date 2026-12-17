// Runs against a real Nextcloud with Talk. Start one with `scripts/dev-server.sh up`,
// then: set -a; . target/dev-server.env; set +a;
// cargo test -p talk-api --test live -- --ignored --test-threads=1
// One thread: the tests share the one-to-one conversation of the two test users.

use std::time::Duration;

use talk_api::{
    Credentials, Fetch, NotificationsPage, OutgoingMessage, Parent, RoomType, SecretString,
    ServerClient, TalkClient,
};

struct Env {
    url: String,
    alice: (String, String),
    bob: (String, String),
}

fn env() -> Env {
    let var = |name: &str| {
        std::env::var(name).unwrap_or_else(|_| panic!("{name} fehlt, siehe Kopfkommentar"))
    };
    Env {
        url: var("TALKFAST_IT_URL"),
        alice: (var("TALKFAST_IT_USER"), var("TALKFAST_IT_PASSWORD")),
        bob: (var("TALKFAST_IT_USER2"), var("TALKFAST_IT_PASSWORD2")),
    }
}

fn client(url: &str, (user, password): &(String, String)) -> TalkClient {
    TalkClient::new(
        url,
        Credentials {
            login_name: user.clone(),
            app_password: SecretString::new(password.clone()),
        },
    )
    .unwrap()
}

fn reference_id(tag: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{tag}-{nanos}")
}

async fn create_one_to_one(env: &Env) -> String {
    client(&env.url, &env.alice)
        .create_one_to_one(&env.bob.0)
        .await
        .expect("1:1-Unterhaltung")
        .token
}

fn text(message: &str, reference: &str) -> OutgoingMessage {
    OutgoingMessage {
        message: message.into(),
        reply_to: None,
        reference_id: reference.into(),
        silent: false,
    }
}

#[tokio::test]
#[ignore = "braucht einen laufenden Server, siehe Kopfkommentar"]
async fn chat_round_trip_against_real_server() {
    let env = env();
    let alice = client(&env.url, &env.alice);
    let bob = client(&env.url, &env.bob);

    let status = ServerClient::new(&env.url).unwrap().status().await.unwrap();
    assert!(status.installed && !status.maintenance);

    let caps = alice.capabilities().await.unwrap();
    let spreed = caps.spreed.expect("Talk ist installiert");
    for feature in [
        "chat-v2",
        "chat-read-marker",
        "chat-reference-id",
        "reactions",
    ] {
        assert!(spreed.has(feature), "Capability {feature} fehlt");
    }

    let token = create_one_to_one(&env).await;
    let first_ref = reference_id("first");
    let first = alice
        .send_message(&token, &text("Hallo Bob 👋", &first_ref))
        .await
        .unwrap()
        .expect("gesendete Nachricht");
    assert_eq!(first.reference_id, first_ref);
    let reply = alice
        .send_message(
            &token,
            &OutgoingMessage {
                reply_to: Some(first.id),
                ..text(&format!("@{} schau mal", env.bob.0), &reference_id("reply"))
            },
        )
        .await
        .unwrap()
        .expect("gesendete Nachricht");
    assert_eq!(reply.parent.as_ref().map(Parent::id), Some(first.id));
    assert!(
        reply
            .message_parameters
            .values()
            .any(|p| p.object_type == "user" && p.id == env.bob.0),
        "Mention wurde nicht als Rich Object geliefert: {:?}",
        reply.message_parameters
    );

    let rooms = bob.rooms(None).await.unwrap();
    assert!(rooms.modified_before.is_some());
    let room = rooms
        .rooms
        .iter()
        .find(|r| r.token == token)
        .expect("Raum für Bob sichtbar");
    assert_eq!(room.room_type, RoomType::OneToOne);
    assert!(room.unread_messages >= 2);
    assert_eq!(room.last_message.as_ref().map(|m| m.id), Some(reply.id));

    let history = match bob.chat_history(&token, None, 50).await.unwrap() {
        Fetch::Data(page) => page,
        Fetch::NotModified => panic!("Verlauf erwartet"),
    };
    assert!(history.last_given.is_some());
    let ids: Vec<i64> = history.messages.iter().map(|m| m.id).collect();
    assert!(ids.contains(&first.id) && ids.contains(&reply.id));
    // The conversation also starts with system messages ("conversation created").
    assert!(history.messages.iter().any(|m| m.is_system()));

    let quiet_start = std::time::Instant::now();
    let quiet = bob.chat_poll(&token, reply.id, 1).await.unwrap();
    eprintln!("quiet_poll_ms={}", quiet_start.elapsed().as_millis());
    assert!(matches!(quiet, Fetch::NotModified));

    let sender = alice.clone();
    let token_for_sender = token.clone();
    let late_ref = reference_id("late");
    let late_ref_for_sender = late_ref.clone();
    let send_later = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        sender
            .send_message(&token_for_sender, &text("Noch da?", &late_ref_for_sender))
            .await
            .unwrap()
            .expect("gesendete Nachricht")
    });
    let poll_start = std::time::Instant::now();
    let polled = match bob.chat_poll(&token, reply.id, 15).await.unwrap() {
        Fetch::Data(page) => page,
        Fetch::NotModified => panic!("Long-Poll hat die neue Nachricht nicht geliefert"),
    };
    let late = send_later.await.unwrap();
    let poll_latency = poll_start.elapsed();
    eprintln!("long_poll_returned_after_ms={}", poll_latency.as_millis());
    assert!(
        poll_latency < Duration::from_secs(10),
        "Long-Poll hat bis zum Timeout gewartet statt die Nachricht sofort zu liefern"
    );
    assert!(
        polled
            .messages
            .iter()
            .any(|m| m.id == late.id && m.reference_id == late_ref)
    );

    bob.mark_read(&token, late.id).await.unwrap();
    let after_read = bob.room(&token).await.unwrap();
    assert_eq!(after_read.last_read_message, late.id);
    assert_eq!(after_read.unread_messages, 0);

    let delta = bob.rooms(rooms.modified_before).await.unwrap();
    assert!(delta.rooms.iter().any(|r| r.token == token));

    match bob.notifications(None).await.unwrap() {
        Fetch::Data(NotificationsPage::Items { notifications, .. }) => {
            assert!(
                notifications.iter().all(|n| !n.app.is_empty()),
                "Benachrichtigungen ohne App-Kennung"
            );
        }
        other => panic!("Benachrichtigungen erwartet, erhalten: {other:?}"),
    }
}

#[tokio::test]
#[ignore = "braucht einen laufenden Server, siehe Kopfkommentar"]
async fn group_creation_and_people_search_against_real_server() {
    let env = env();
    let alice = client(&env.url, &env.alice);
    let bob = client(&env.url, &env.bob);

    let found = alice.search_people(&env.bob.0, true, 20).await.unwrap();
    assert!(
        found
            .iter()
            .any(|p| p.id == env.bob.0 && p.source == "users"),
        "{found:?}"
    );

    // The one-to-one room is returned again instead of created twice.
    let first = create_one_to_one(&env).await;
    assert_eq!(create_one_to_one(&env).await, first);

    let name = reference_id("Gruppe");
    let group = alice.create_group(&name).await.unwrap();
    assert_eq!(group.room_type, RoomType::Group);
    alice
        .add_participant(&group.token, &env.bob.0, "users")
        .await
        .unwrap();
    let error = alice
        .add_participant(&group.token, "gibt-es-nicht", "users")
        .await
        .unwrap_err();
    assert!(matches!(error, talk_api::ApiError::NotFound), "{error:?}");
    let seen_by_bob = bob.room(&group.token).await.unwrap();
    assert_eq!(seen_by_bob.display_name, name);
}

#[tokio::test]
#[ignore = "braucht einen laufenden Server, siehe Kopfkommentar"]
async fn reactions_edits_deletions_and_unread_against_real_server() {
    let env = env();
    let alice = client(&env.url, &env.alice);
    let bob = client(&env.url, &env.bob);
    let token = create_one_to_one(&env).await;
    let reference = reference_id("aktionen");
    let sent = alice
        .send_message(&token, &text("Aktionen", &reference))
        .await
        .unwrap()
        .expect("gesendete Nachricht");

    bob.add_reaction(&token, sent.id, "🎉").await.unwrap();
    let page = match alice.chat_history(&token, None, 20).await.unwrap() {
        Fetch::Data(page) => page,
        Fetch::NotModified => panic!("Verlauf leer"),
    };
    let reacted = page.messages.iter().find(|m| m.id == sent.id).unwrap();
    assert_eq!(reacted.reactions.get("🎉"), Some(&1));
    bob.remove_reaction(&token, sent.id, "🎉").await.unwrap();

    alice
        .edit_message(&token, sent.id, "Aktionen bearbeitet")
        .await
        .unwrap();
    alice.delete_message(&token, sent.id).await.unwrap();
    let error = alice
        .edit_message(&token, sent.id, "nach dem Löschen")
        .await
        .unwrap_err();
    assert!(
        matches!(error, talk_api::ApiError::Status { status: 405, .. }),
        "{error:?}"
    );

    // Bob reads everything, then marks the conversation as unread again: the server
    // moves the marker before the newest message (here the deletion notice).
    let newest = bob.room(&token).await.unwrap().last_message.unwrap().id;
    bob.mark_read(&token, newest).await.unwrap();
    let room = bob.mark_unread(&token).await.unwrap();
    assert!(
        room.last_read_message < newest,
        "{} < {newest}",
        room.last_read_message
    );
}

#[tokio::test]
#[ignore = "braucht einen laufenden Server, siehe Kopfkommentar"]
async fn mentions_are_suggested_sent_and_edited_against_real_server() {
    let env = env();
    let alice = client(&env.url, &env.alice);
    let token = create_one_to_one(&env).await;
    let bob_id = &env.bob.0;
    let found = alice
        .mention_suggestions(&token, &bob_id[..1], 10)
        .await
        .unwrap();
    let bob = found
        .iter()
        .find(|s| s.source == "users" && &s.id == bob_id)
        .expect("Bob wird vorgeschlagen");
    let id = bob.mention_id.as_deref().unwrap_or(&bob.id);

    let reference = reference_id("erwaehnung");
    let sent = alice
        .send_message(&token, &text(&format!("Hallo @\"{id}\""), &reference))
        .await
        .unwrap()
        .expect("gesendete Nachricht");
    let mention = sent
        .message_parameters
        .values()
        .find(|p| p.object_type == "user")
        .expect("Erwähnung als Parameter");
    assert_eq!(mention.id, *bob_id);

    // Editing with the `@"id"` form keeps the mention, also before punctuation.
    alice
        .edit_message(&token, sent.id, &format!("Hallo nochmal @\"{id}\"."))
        .await
        .unwrap();
    let page = match alice.chat_history(&token, None, 20).await.unwrap() {
        Fetch::Data(page) => page,
        Fetch::NotModified => panic!("Verlauf leer"),
    };
    let edited = page.messages.iter().find(|m| m.id == sent.id).unwrap();
    assert!(
        edited.message.starts_with("Hallo nochmal {mention-"),
        "{}",
        edited.message
    );
}

// Uploads a small PNG over WebDAV and shares it into the conversation, as the web
// client does; the app itself does not upload files yet.
async fn share_test_image(env: &Env, token: &str) {
    // 1×1 PNG.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x08, 0xd7, 0x63, 0xf8,
        0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xdd, 0x8d, 0xb0, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let (user, password) = &env.alice;
    let http = reqwest::Client::new();
    let name = format!("{}.png", reference_id("bild"));
    http.put(format!("{}/remote.php/dav/files/{user}/{name}", env.url))
        .basic_auth(user, Some(password))
        .body(PNG)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    http.post(format!(
        "{}/ocs/v2.php/apps/files_sharing/api/v1/shares",
        env.url
    ))
    .basic_auth(user, Some(password))
    .header("OCS-APIRequest", "true")
    .form(&[
        ("shareType", "10"),
        ("shareWith", token),
        ("path", &format!("/{name}")),
    ])
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap();
}

#[tokio::test]
#[ignore = "braucht einen laufenden Server, siehe Kopfkommentar"]
async fn shared_files_have_previews_for_recipients_against_real_server() {
    let env = env();
    let token = create_one_to_one(&env).await;
    share_test_image(&env, &token).await;
    let bob = client(&env.url, &env.bob);
    let page = match bob.chat_history(&token, None, 10).await.unwrap() {
        Fetch::Data(page) => page,
        Fetch::NotModified => panic!("Verlauf leer"),
    };
    let file = page
        .messages
        .iter()
        .find_map(|m| {
            m.message_parameters
                .get("file")
                .filter(|_| m.message == "{file}")
        })
        .expect("Dateinachricht");
    assert_eq!(file.object_type, "file");
    let preview = bob.file_preview(&file.id, 64).await.unwrap();
    assert!(preview.starts_with(&[0x89, b'P', b'N', b'G']) || preview.starts_with(&[0xff, 0xd8]));
}

#[tokio::test]
#[ignore = "braucht einen laufenden Server, siehe Kopfkommentar"]
async fn messages_are_found_by_search_against_real_server() {
    let env = env();
    let token = create_one_to_one(&env).await;
    let alice = client(&env.url, &env.alice);
    let word = reference_id("suchwort").replace('-', "");
    let sent = alice
        .send_message(
            &token,
            &text(&format!("Treffer {word} hier"), &reference_id("s")),
        )
        .await
        .unwrap()
        .expect("gesendete Nachricht");
    let bob = client(&env.url, &env.bob);
    let page = bob.search_messages(&word, None, 10).await.unwrap();
    let hit = page
        .hits
        .iter()
        .find(|hit| hit.message_id == sent.id)
        .expect("Treffer");
    assert_eq!(hit.token, token);
    assert!(hit.text.contains(&word));
}

#[tokio::test]
#[ignore = "braucht einen laufenden Server, siehe Kopfkommentar"]
async fn status_and_notification_level_against_real_server() {
    let env = env();
    let alice = client(&env.url, &env.alice);
    let bob = client(&env.url, &env.bob);
    let token = create_one_to_one(&env).await;

    assert_eq!(alice.set_user_status("away").await.unwrap().status, "away");
    assert_eq!(alice.user_status().await.unwrap().unwrap().status, "away");
    let seen = bob.room(&token).await.unwrap();
    assert_eq!(seen.status.as_deref(), Some("away"));
    alice.set_user_status("online").await.unwrap();

    alice.set_notification_level(&token, 3).await.unwrap();
    assert_eq!(alice.room(&token).await.unwrap().notification_level, 3);
    // Default (0) cannot be set back; 1 is what it means in one-to-one conversations.
    assert!(alice.set_notification_level(&token, 0).await.is_err());
    alice.set_notification_level(&token, 1).await.unwrap();
    assert_eq!(alice.room(&token).await.unwrap().notification_level, 1);
}
