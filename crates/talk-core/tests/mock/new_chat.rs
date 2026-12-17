use serde_json::{Value, json};
use talk_core::{Command, Event, NewChat, PersonView};
use wiremock::matchers::{body_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common::{login, ocs, server, start, wait_for};

fn room(token: &str, kind: i32, name: &str) -> Value {
    json!({
        "id": 9, "token": token, "type": kind, "name": name, "displayName": name,
        "lastActivity": 2, "lastMessage": [], "status": null, "statusMessage": null,
        "actorType": "users", "actorId": "alice"
    })
}

fn person(id: &str, label: &str, source: &str) -> PersonView {
    PersonView {
        id: id.into(),
        label: label.into(),
        source: source.into(),
        detail: None,
    }
}

async fn mount_create(server: &MockServer, body: Value, status: u16, room: Value) {
    Mock::given(method("POST"))
        .and(path("/ocs/v2.php/apps/spreed/api/v4/room"))
        .and(body_json(body))
        .respond_with(ResponseTemplate::new(status).set_body_json(ocs(room)))
        .mount(server)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn group_is_created_and_refused_members_are_reported() {
    let server = server().await;
    mount_create(
        &server,
        json!({"roomType": 2, "roomName": "Team"}),
        201,
        room("grp1", 2, "Team"),
    )
    .await;
    Mock::given(method("POST"))
        .and(path(
            "/ocs/v2.php/apps/spreed/api/v4/room/grp1/participants",
        ))
        .and(body_json(
            json!({"newParticipant": "bob", "source": "users"}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!([]))))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(
            "/ocs/v2.php/apps/spreed/api/v4/room/grp1/participants",
        ))
        .and(body_json(
            json!({"newParticipant": "gone", "source": "users"}),
        ))
        .respond_with(ResponseTemplate::new(404).set_body_json(ocs(json!([]))))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    client.core.send(Command::CreateChat(NewChat::Group {
        name: "  Team ".into(),
        members: vec![
            person("bob", "Bob", "users"),
            person("gone", "Gone", "users"),
        ],
    }));
    let (token, not_added) = wait_for(&client, "ChatCreated", |e| match e {
        Event::ChatCreated { token, not_added } => Some((token.clone(), not_added.clone())),
        _ => None,
    });
    assert_eq!(token, "grp1");
    assert_eq!(not_added, ["Gone"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn created_room_shows_up_in_the_room_list_at_once() {
    let server = server().await;
    mount_create(
        &server,
        json!({"roomType": 1, "invite": "bob"}),
        200,
        room("dm1", 1, "Bob"),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    client.core.send(Command::CreateChat(NewChat::OneToOne {
        user_id: "bob".into(),
    }));
    // The room list mock does not know dm1: only the stored creation result can list it.
    wait_for(&client, "room list with dm1", |e| match e {
        Event::Rooms(rooms) if rooms.iter().any(|r| r.token == "dm1") => Some(()),
        _ => None,
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_person_gives_a_readable_error() {
    let server = server().await;
    Mock::given(method("POST"))
        .and(path("/ocs/v2.php/apps/spreed/api/v4/room"))
        .respond_with(ResponseTemplate::new(404).set_body_json(ocs(json!([]))))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    client.core.send(Command::CreateChat(NewChat::OneToOne {
        user_id: "nobody".into(),
    }));
    let message = wait_for(&client, "ChatCreationFailed", |e| match e {
        Event::ChatCreationFailed { message } => Some(message.clone()),
        Event::Error { message } => panic!("error instead of a dialog message: {message}"),
        _ => None,
    });
    assert!(message.to_string().contains("not found"), "{message}");
}

#[tokio::test(flavor = "multi_thread")]
async fn empty_group_name_is_rejected_before_any_request() {
    let server = server().await;
    Mock::given(method("POST"))
        .and(path("/ocs/v2.php/apps/spreed/api/v4/room"))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    client.core.send(Command::CreateChat(NewChat::Group {
        name: "   ".into(),
        members: vec![],
    }));
    wait_for(&client, "ChatCreationFailed", |e| match e {
        Event::ChatCreationFailed { .. } => Some(()),
        _ => None,
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn search_skips_oneself_and_reports_the_query() {
    let server = server().await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/core/autocomplete/get"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!([
            {"id": "alice", "label": "Alice", "source": "users"},
            {"id": "alina", "label": "Alina", "source": "users",
             "shareWithDisplayNameUnique": "alina@example.com"}
        ]))))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    client.core.send(Command::SearchPeople {
        query: "ali".into(),
        include_groups: false,
    });
    let (query, people) = wait_for(&client, "PeopleFound", |e| match e {
        Event::PeopleFound { query, result } => Some((query.clone(), result.clone())),
        _ => None,
    });
    assert_eq!(query, "ali");
    let people = people.unwrap();
    assert_eq!(people.len(), 1);
    assert_eq!(people[0].id, "alina");
    assert_eq!(people[0].detail.as_deref(), Some("alina@example.com"));
}

#[tokio::test(flavor = "multi_thread")]
async fn server_without_group_creation_is_reported() {
    let server = server().await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/cloud/capabilities"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!({"capabilities": {
            "spreed": {"features": ["chat-v2"], "config": {"conversations": {"can-create": false}}}
        }}))))
        .with_priority(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = login(&server, dir.path());
    let allowed = wait_for(&client, "ServerFeatures", |e| match e {
        Event::ServerFeatures(features) => Some(features.can_create_groups),
        _ => None,
    });
    assert!(!allowed);
}

#[tokio::test(flavor = "multi_thread")]
async fn unauthorized_member_request_stops_the_group_setup() {
    let server = server().await;
    mount_create(
        &server,
        json!({"roomType": 2, "roomName": "Team"}),
        201,
        room("grp1", 2, "Team"),
    )
    .await;
    Mock::given(method("POST"))
        .and(path(
            "/ocs/v2.php/apps/spreed/api/v4/room/grp1/participants",
        ))
        .respond_with(ResponseTemplate::new(401))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/cloud/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!({"id": "alice"}))))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = start(&server, dir.path());
    client.core.send(Command::CreateChat(NewChat::Group {
        name: "Team".into(),
        members: vec![
            person("bob", "Bob", "users"),
            person("carol", "Carol", "users"),
        ],
    }));
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
    while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
        match client.events.recv_timeout(left) {
            Ok(Event::ChatCreated { .. }) => panic!("ChatCreated trotz 401"),
            Ok(_) => {}
            Err(_) => break,
        }
    }
}
