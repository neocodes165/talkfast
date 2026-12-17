use std::time::Duration;

use serde_json::json;
use talk_core::{Command, Event, Presence};
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

use crate::common::{TOKEN, message, ocs, server, start, wait_for};

#[tokio::test(flavor = "multi_thread")]
async fn reaction_change_goes_to_the_server() {
    let server = server().await;
    let route = format!("/ocs/v2.php/apps/spreed/api/v1/reaction/{TOKEN}/1");
    Mock::given(method("POST"))
        .and(path(route.clone()))
        .and(body_json(json!({"reaction": "🎉"})))
        .respond_with(ResponseTemplate::new(201).set_body_json(ocs(json!({}))))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(route))
        .and(query_param("reaction", "🎉"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!({}))))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    for add in [true, false] {
        client.core.send(Command::SetReaction {
            token: TOKEN.into(),
            message_id: 1,
            emoji: "🎉".into(),
            add,
        });
    }
    tokio::time::sleep(Duration::from_millis(800)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_edit_is_reported() {
    let server = server().await;
    Mock::given(method("PUT"))
        .and(path(format!(
            "/ocs/v2.php/apps/spreed/api/v1/chat/{TOKEN}/1"
        )))
        .respond_with(ResponseTemplate::new(405).set_body_json(ocs(json!([]))))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    client.core.send(Command::EditMessage {
        token: TOKEN.into(),
        message_id: 1,
        text: "neu".into(),
    });
    let message = wait_for(&client, "edit error", |e| match e {
        Event::Error { message } => Some(message.clone()),
        _ => None,
    });
    assert!(
        message.to_string().contains("could not be edited"),
        "{message}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn marking_unread_is_not_undone_by_the_local_read_marker() {
    let server = server().await;
    // Only the explicit MarkRead below may set the marker on the server.
    Mock::given(method("POST"))
        .and(path(format!(
            "/ocs/v2.php/apps/spreed/api/v1/chat/{TOKEN}/read"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!({}))))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!(
            "/ocs/v2.php/apps/spreed/api/v1/chat/{TOKEN}/read"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!({
            "id": 1, "token": TOKEN, "type": 2, "name": "r", "displayName": "Raum",
            "lastActivity": 1, "lastMessage": message(1, "Start", ""), "status": null,
            "statusMessage": null, "actorType": "users", "actorId": "alice",
            "unreadMessages": 1, "lastReadMessage": 0
        }))))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    client.core.send(Command::MarkRead {
        token: TOKEN.into(),
        message_id: 1,
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    client.core.send(Command::MarkUnread {
        token: TOKEN.into(),
    });
    wait_for(&client, "Raum als ungelesen", |e| match e {
        Event::Rooms(rooms) if rooms.iter().any(|r| r.token == TOKEN && r.unread > 0) => Some(()),
        _ => None,
    });
    // One room delta interval: the sync must not push the old local marker again.
    tokio::time::sleep(Duration::from_secs(6)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn quick_reaction_toggles_reach_the_server_in_order() {
    let server = server().await;
    let route = format!("/ocs/v2.php/apps/spreed/api/v1/reaction/{TOKEN}/1");
    Mock::given(method("POST"))
        .and(path(route.clone()))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_json(ocs(json!({})))
                .set_delay(Duration::from_millis(400)),
        )
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(route.clone()))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!({}))))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    for add in [true, false] {
        client.core.send(Command::SetReaction {
            token: TOKEN.into(),
            message_id: 1,
            emoji: "🎉".into(),
            add,
        });
    }
    let seen = || async {
        server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.url.path() == route)
            .map(|r| r.method.to_string())
            .collect::<Vec<_>>()
    };
    // While the add is unanswered, the removal must not be on its way yet.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(seen().await, ["POST"]);
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(seen().await, ["POST", "DELETE"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn mention_suggestions_become_markup() {
    let server = server().await;
    Mock::given(method("GET"))
        .and(path(format!(
            "/ocs/v2.php/apps/spreed/api/v1/chat/{TOKEN}/mentions"
        )))
        .and(query_param("search", "an"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!([
            {"id": "anna maier", "label": "Anna", "source": "users", "mentionId": "anna maier"},
            {"id": "andi", "label": "Andi", "source": "users"},
            {"id": "all", "label": "Team", "source": "calls", "mentionId": "all",
             "details": "All 3 participants"},
            {"id": "x\"y", "label": "Kaputt", "source": "users"},
            {"id": "jörg", "label": "Jörg", "source": "users"}
        ]))))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    client.core.send(Command::SearchMentions {
        token: TOKEN.into(),
        query: "an".into(),
    });
    let suggestions = wait_for(&client, "suggestions", |e| match e {
        Event::MentionsFound {
            token, suggestions, ..
        } if token == TOKEN => Some(suggestions.clone()),
        _ => None,
    });
    let markup: Vec<_> = suggestions.iter().map(|s| s.markup.as_str()).collect();
    // An id the server could not parse back is left out.
    assert_eq!(markup, ["@\"anna maier\"", "@\"andi\"", "@\"all\""]);
    assert_eq!(suggestions[2].detail.as_deref(), Some("All 3 participants"));
}

#[tokio::test(flavor = "multi_thread")]
async fn previews_are_fetched_once_and_then_served_from_the_cache() {
    let server = server().await;
    Mock::given(method("GET"))
        .and(path("/index.php/core/preview"))
        .and(query_param("fileId", "244"))
        .and(query_param("x", "320"))
        .and(query_param("a", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0x89, b'P', b'N', b'G']))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    for _ in 0..2 {
        client.core.send(Command::LoadPreview {
            file_id: "244".into(),
            etag: "e1".into(),
            size: 320,
        });
        let data = wait_for(&client, "Vorschau", |e| match e {
            Event::PreviewLoaded { file_id, data, .. } if file_id == "244" => Some(data.clone()),
            _ => None,
        });
        assert_eq!(data.as_slice(), [0x89, b'P', b'N', b'G']);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_preview_is_reported() {
    let server = server().await;
    Mock::given(method("GET"))
        .and(path("/index.php/core/preview"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    client.core.send(Command::LoadPreview {
        file_id: "9".into(),
        etag: "e".into(),
        size: 320,
    });
    wait_for(&client, "Vorschau-Fehler", |e| match e {
        Event::PreviewFailed { file_id, .. } if file_id == "9" => Some(()),
        _ => None,
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn message_search_answers_with_hits_and_errors() {
    let server = server().await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/search/providers/talk-message/search"))
        .and(query_param("term", "hallo"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!({
            "name": "Messages", "isPaginated": true, "cursor": 1,
            "entries": [{"title": "Bob", "subline": "hallo",
                "attributes": {"conversation": "r1", "messageId": "42", "actorId": "bob", "timestamp": "5"}}]
        }))))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/search/providers/talk-message/search"))
        .and(query_param("term", "kaputt"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    client.core.send(Command::SearchMessages {
        query: "hallo".into(),
        cursor: None,
    });
    let results = wait_for(&client, "Suchtreffer", |e| match e {
        Event::MessagesFound { query, result, .. } if query == "hallo" => Some(result.clone()),
        _ => None,
    })
    .unwrap();
    assert_eq!(results.hits.len(), 1);
    assert_eq!(results.hits[0].message_id, 42);
    client.core.send(Command::SearchMessages {
        query: "kaputt".into(),
        cursor: None,
    });
    let failed = wait_for(&client, "Suchfehler", |e| match e {
        Event::MessagesFound { query, result, .. } if query == "kaputt" => Some(result.clone()),
        _ => None,
    });
    assert!(failed.is_err());
}

fn status(value: &str) -> serde_json::Value {
    ocs(json!({"userId": "alice", "status": value, "message": null, "icon": null}))
}

#[tokio::test(flavor = "multi_thread")]
async fn status_answers_arrive_in_request_order() {
    let server = server().await;
    let route = "/ocs/v2.php/apps/user_status/api/v1/user_status";
    // The startup read and the first change answer slowly; without ordering, their
    // answers would arrive after the last change and win.
    Mock::given(method("GET"))
        .and(path(route))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(status("online"))
                .set_delay(Duration::from_millis(400)),
        )
        .mount(&server)
        .await;
    let change = format!("{route}/status");
    Mock::given(method("PUT"))
        .and(path(change.clone()))
        .and(body_json(json!({"statusType": "away"})))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(status("away"))
                .set_delay(Duration::from_millis(300)),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(change))
        .and(body_json(json!({"statusType": "dnd"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(status("dnd")))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    client.core.send(Command::SetStatus(Presence::Away));
    client.core.send(Command::SetStatus(Presence::DoNotDisturb));
    let mut seen = Vec::new();
    while seen.len() < 3 {
        seen.push(wait_for(&client, "OwnStatus", |event| match event {
            Event::OwnStatus(presence) => Some(*presence),
            _ => None,
        }));
    }
    assert_eq!(
        seen,
        [
            Some(Presence::Online),
            Some(Presence::Away),
            Some(Presence::DoNotDisturb)
        ]
    );
}
