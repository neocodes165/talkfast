// Response bodies follow the field tables of the Talk, notifications and Login Flow
// docs; they are not recordings from a real server yet.

use std::time::Duration;

use serde_json::{Value, json};
use talk_api::{
    ApiError, Credentials, Fetch, MAX_PREVIEW_BYTES, NotificationsPage, OutgoingMessage, Parent,
    RoomType, SecretString, ServerClient, TalkClient,
};
use wiremock::matchers::{
    basic_auth, body_json, body_string, header, header_exists, method, path, query_param,
    query_param_is_missing,
};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn ocs(data: Value) -> Value {
    json!({"ocs": {"meta": {"status": "ok", "statuscode": 200, "message": "OK"}, "data": data}})
}

fn ocs_error(status: u16, message: &str) -> Value {
    json!({"ocs": {"meta": {"status": "failure", "statuscode": status, "message": message}, "data": []}})
}

fn client(server: &MockServer) -> TalkClient {
    TalkClient::new(
        &server.uri(),
        Credentials {
            login_name: "alice".into(),
            app_password: SecretString::new("app-secret"),
        },
    )
    .expect("valid client")
}

fn message(id: i64, text: &str) -> Value {
    json!({
        "id": id,
        "token": "abc123",
        "actorType": "users",
        "actorId": "bob",
        "actorDisplayName": "Bob",
        "timestamp": 1_700_000_000 + id,
        "systemMessage": "",
        "messageType": "comment",
        "isReplyable": true,
        "referenceId": "",
        "message": text,
        "messageParameters": [],
        "expirationTimestamp": 0,
        "reactions": [],
        "reactionsSelf": [],
        "markdown": true
    })
}

fn room(token: &str, last_message: Value) -> Value {
    json!({
        "id": 7,
        "token": token,
        "type": 2,
        "name": "Team",
        "displayName": "Team",
        "description": "",
        "lastActivity": 1_700_000_100,
        "unreadMessages": 3,
        "unreadMention": true,
        "unreadMentionDirect": false,
        "lastReadMessage": 40,
        "lastCommonReadMessage": 38,
        "readOnly": 0,
        "notificationLevel": 2,
        "isFavorite": false,
        "isArchived": false,
        "permissions": 254,
        "lobbyState": 0,
        "lastMessage": last_message
    })
}

#[tokio::test]
async fn rooms_send_ocs_headers_and_read_sync_headers() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/apps/spreed/api/v4/room"))
        .and(basic_auth("alice", "app-secret"))
        .and(header("OCS-APIRequest", "true"))
        .and(header("Accept", "application/json"))
        .and(header_exists("User-Agent"))
        .and(query_param("noStatusUpdate", "1"))
        .and(query_param("modifiedSince", "1700000000"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("X-Nextcloud-Talk-Modified-Before", "1700000200")
                .insert_header("X-Nextcloud-Talk-Hash", "hash1")
                .set_body_json(ocs(json!([
                    room("abc123", message(41, "Hallo")),
                    room("empty1", json!([])),
                ]))),
        )
        .expect(1)
        .mount(&server)
        .await;

    let list = client(&server).rooms(Some(1_700_000_000)).await.unwrap();

    assert_eq!(list.modified_before, Some(1_700_000_200));
    assert_eq!(list.talk_hash.as_deref(), Some("hash1"));
    assert_eq!(list.rooms.len(), 2);
    let first = &list.rooms[0];
    assert_eq!(first.room_type, RoomType::Group);
    assert_eq!(first.unread_messages, 3);
    assert!(first.unread_mention);
    assert_eq!(first.last_message.as_ref().unwrap().message, "Hallo");
    // PHP serialises a missing last message as an empty array.
    assert!(list.rooms[1].last_message.is_none());
}

#[tokio::test]
async fn full_room_fetch_omits_modified_since() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/apps/spreed/api/v4/room"))
        .and(query_param_is_missing("modifiedSince"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!([]))))
        .expect(1)
        .mount(&server)
        .await;

    let list = client(&server).rooms(None).await.unwrap();
    assert!(list.rooms.is_empty());
}

#[tokio::test]
async fn server_in_sub_path_keeps_prefix() {
    let server = MockServer::start().await;
    Mock::given(path("/nextcloud/ocs/v2.php/apps/spreed/api/v4/room"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!([]))))
        .expect(1)
        .mount(&server)
        .await;

    let credentials = Credentials {
        login_name: "alice".into(),
        app_password: SecretString::new("app-secret"),
    };
    let client = TalkClient::new(&format!("{}/nextcloud", server.uri()), credentials).unwrap();
    client.rooms(None).await.unwrap();
}

#[tokio::test]
async fn chat_history_parses_parents_reactions_and_paging_header() {
    let server = MockServer::start().await;
    let mut reply = message(42, "Antwort an {mention-user1}");
    reply["parent"] = message(41, "Frage");
    reply["reactions"] = json!({"👍": 2});
    reply["reactionsSelf"] = json!(["👍"]);
    reply["messageParameters"] = json!({
        "mention-user1": {"type": "user", "id": "carol", "name": "Carol"}
    });
    let mut orphan = message(43, "Bezieht sich auf Gelöschtes");
    orphan["parent"] = json!({"id": 12, "deleted": true});

    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/apps/spreed/api/v1/chat/abc123"))
        .and(query_param("lookIntoFuture", "0"))
        .and(query_param("lastKnownMessageId", "50"))
        .and(query_param("limit", "200"))
        .and(query_param("setReadMarker", "0"))
        .and(query_param("markNotificationsAsRead", "0"))
        .and(query_param("noStatusUpdate", "1"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("X-Chat-Last-Given", "42")
                .set_body_json(ocs(json!([orphan, reply]))),
        )
        .expect(1)
        .mount(&server)
        .await;

    // A limit above the documented maximum is clamped to 200.
    let page = match client(&server)
        .chat_history("abc123", Some(50), 500)
        .await
        .unwrap()
    {
        Fetch::Data(page) => page,
        Fetch::NotModified => panic!("expected data"),
    };

    assert_eq!(page.last_given, Some(42));
    let orphan = &page.messages[0];
    assert!(matches!(
        orphan.parent.as_ref(),
        Some(Parent::Deleted { id: 12, .. })
    ));
    let reply = &page.messages[1];
    assert_eq!(reply.parent.as_ref().unwrap().id(), 41);
    assert_eq!(reply.reactions.get("👍"), Some(&2));
    assert_eq!(reply.message_parameters["mention-user1"].id, "carol");
}

#[tokio::test]
async fn chat_poll_maps_304_to_not_modified_and_caps_timeout() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/apps/spreed/api/v1/chat/abc123"))
        .and(query_param("lookIntoFuture", "1"))
        .and(query_param("lastKnownMessageId", "42"))
        .and(query_param("timeout", "30"))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .mount(&server)
        .await;

    let result = client(&server).chat_poll("abc123", 42, 60).await.unwrap();
    assert!(matches!(result, Fetch::NotModified));
}

#[tokio::test]
async fn send_message_posts_json_and_returns_created_message() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/ocs/v2.php/apps/spreed/api/v1/chat/abc123"))
        .and(body_json(json!({
            "message": "Hallo 👋",
            "replyTo": 41,
            "referenceId": "ref-1"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(ocs(message(44, "Hallo 👋"))))
        .expect(1)
        .mount(&server)
        .await;

    let sent = client(&server)
        .send_message(
            "abc123",
            &OutgoingMessage {
                message: "Hallo 👋".into(),
                reply_to: Some(41),
                reference_id: "ref-1".into(),
                silent: false,
            },
        )
        .await
        .unwrap()
        .expect("created message");
    assert_eq!(sent.id, 44);
}

#[tokio::test]
async fn mark_read_posts_marker() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/ocs/v2.php/apps/spreed/api/v1/chat/abc123/read"))
        .and(body_json(json!({"lastReadMessage": 44})))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!([]))))
        .expect(1)
        .mount(&server)
        .await;

    client(&server).mark_read("abc123", 44).await.unwrap();
}

#[tokio::test]
async fn error_statuses_map_to_typed_errors() {
    let server = MockServer::start().await;
    let cases = [
        ("unauth", ResponseTemplate::new(401)),
        ("lobby", ResponseTemplate::new(412)),
        ("toolong", ResponseTemplate::new(413)),
        (
            "old",
            ResponseTemplate::new(426).set_body_json(ocs_error(426, "Talk 99 erforderlich")),
        ),
        (
            "limited",
            ResponseTemplate::new(429).insert_header("Retry-After", "17"),
        ),
        (
            "maintenance",
            ResponseTemplate::new(503).insert_header("X-Nextcloud-Maintenance-Mode", "1"),
        ),
        (
            "broken",
            ResponseTemplate::new(500).set_body_json(ocs_error(500, "Interner Fehler")),
        ),
    ];
    for (token, response) in cases {
        Mock::given(path(format!("/ocs/v2.php/apps/spreed/api/v4/room/{token}")))
            .respond_with(response)
            .mount(&server)
            .await;
    }
    let client = client(&server);

    assert!(matches!(
        client.room("unauth").await,
        Err(ApiError::Unauthorized)
    ));
    assert!(matches!(
        client.room("lobby").await,
        Err(ApiError::LobbyActive)
    ));
    assert!(matches!(
        client.room("toolong").await,
        Err(ApiError::MessageTooLong)
    ));
    assert!(
        matches!(client.room("old").await, Err(ApiError::ClientTooOld(m)) if m == "Talk 99 erforderlich")
    );
    assert!(matches!(
        client.room("limited").await,
        Err(ApiError::RateLimited { retry_after: Some(d) }) if d == Duration::from_secs(17)
    ));
    assert!(matches!(
        client.room("maintenance").await,
        Err(ApiError::Maintenance)
    ));
    let broken = client.room("broken").await.unwrap_err();
    assert!(
        matches!(&broken, ApiError::Status { status: 500, message } if message == "Interner Fehler")
    );
    assert!(broken.is_transient());
    assert!(!ApiError::Unauthorized.is_transient());
}

#[tokio::test]
async fn capabilities_expose_features_signaling_and_notify_push() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/cloud/capabilities"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!({
            "version": {"major": 35, "string": "35.0.2"},
            "capabilities": {
                "spreed": {
                    "features": ["chat-v2", "chat-read-marker", "reactions"],
                    "config": {
                        "chat": {"max-length": 32000, "read-privacy": 0},
                        "signaling": {"mode": "external"}
                    }
                },
                "notify_push": {
                    "type": ["files", "activities", "notifications"],
                    "endpoints": {
                        "websocket": "wss://cloud.example.com/push/ws",
                        "pre_auth": "https://cloud.example.com/apps/notify_push/pre_auth"
                    }
                }
            }
        }))))
        .mount(&server)
        .await;

    let caps = client(&server).capabilities().await.unwrap();
    let spreed = caps.spreed.unwrap();
    assert!(spreed.has("reactions"));
    assert!(!spreed.has("threads"));
    assert_eq!(spreed.config.chat.max_length, Some(32000));
    assert_eq!(spreed.config.signaling.mode.as_deref(), Some("external"));
    let push = caps.notify_push.unwrap();
    assert!(push.types.iter().any(|t| t == "notifications"));
    assert_eq!(push.endpoints.websocket, "wss://cloud.example.com/push/ws");
}

#[tokio::test]
async fn capabilities_without_talk_or_push() {
    let server = MockServer::start().await;
    Mock::given(path("/ocs/v2.php/cloud/capabilities"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!({"capabilities": {}}))))
        .mount(&server)
        .await;

    let caps = client(&server).capabilities().await.unwrap();
    assert!(caps.spreed.is_none());
    assert!(caps.notify_push.is_none());
}

#[tokio::test]
async fn notifications_use_etag_and_report_user_status() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/apps/notifications/api/v2/notifications"))
        .and(header("If-None-Match", "\"v1\""))
        .respond_with(ResponseTemplate::new(304))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/apps/notifications/api/v2/notifications"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("ETag", "\"v1\"")
                .insert_header("X-Nextcloud-User-Status", "dnd")
                .set_body_json(ocs(json!([{
                    "notification_id": 61,
                    "app": "spreed",
                    "user": "alice",
                    "datetime": "2026-12-15T10:00:00+00:00",
                    "object_type": "chat",
                    "object_id": "abc123/44",
                    "subject": "Bob hat dich erwähnt",
                    "subjectRich": "{user} hat dich erwähnt",
                    "subjectRichParameters": {"user": {"type": "user", "id": "bob", "name": "Bob"}},
                    "message": "Hallo @alice",
                    "messageRich": "",
                    "messageRichParameters": [],
                    "link": "https://cloud.example.com/call/abc123",
                    "icon": "",
                    "actions": [],
                    "shouldNotify": true
                }]))),
        )
        .mount(&server)
        .await;
    let client = client(&server);

    let first = client.notifications(None).await.unwrap();
    let Fetch::Data(NotificationsPage::Items {
        notifications,
        etag,
        user_status,
    }) = first
    else {
        panic!("expected notifications");
    };
    assert_eq!(etag.as_deref(), Some("\"v1\""));
    assert_eq!(user_status.as_deref(), Some("dnd"));
    assert_eq!(notifications[0].object_id, "abc123/44");
    assert_eq!(notifications[0].subject_rich_parameters["user"].name, "Bob");

    let second = client.notifications(etag.as_deref()).await.unwrap();
    assert!(matches!(second, Fetch::NotModified));
}

#[tokio::test]
async fn notifications_204_means_unavailable() {
    let server = MockServer::start().await;
    Mock::given(path("/ocs/v2.php/apps/notifications/api/v2/notifications"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let result = client(&server).notifications(None).await.unwrap();
    assert!(matches!(
        result,
        Fetch::Data(NotificationsPage::Unavailable)
    ));
}

#[tokio::test]
async fn status_and_login_flow() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/status.php"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "installed": true,
            "maintenance": false,
            "needsDbUpgrade": false,
            "version": "35.0.2.2",
            "versionstring": "35.0.2",
            "edition": "",
            "productname": "Nextcloud",
            "extendedSupport": false
        })))
        .mount(&server)
        .await;
    // The advertised endpoint uses another host, as behind a misconfigured proxy;
    // polling must still go to the server the user chose.
    Mock::given(method("POST"))
        .and(path("/index.php/login/v2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "poll": {"token": "poll-token", "endpoint": "http://internal.example/login/v2/poll"},
            "login": format!("{}/login/v2/flow/abc", server.uri())
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/login/v2/poll"))
        .and(body_string("token=poll-token"))
        .respond_with(ResponseTemplate::new(404))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/login/v2/poll"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "server": server.uri(),
            "loginName": "alice",
            "appPassword": "fresh-app-password"
        })))
        .mount(&server)
        .await;

    let client = ServerClient::new(&server.uri()).unwrap();
    let status = client.status().await.unwrap();
    assert_eq!(status.major_version(), Some(35));
    assert!(!status.maintenance);

    let start = client.start_login_flow().await.unwrap();
    assert!(client.poll_login_flow(&start.poll).await.unwrap().is_none());
    let result = client.poll_login_flow(&start.poll).await.unwrap().unwrap();
    assert_eq!(result.login_name, "alice");
    assert_eq!(result.app_password.expose(), "fresh-app-password");
    assert!(!format!("{result:?}").contains("fresh-app-password"));
}

#[test]
fn invalid_server_urls_are_rejected() {
    assert!(matches!(
        ServerClient::new("not a url"),
        Err(ApiError::InvalidUrl(_))
    ));
    assert!(matches!(
        ServerClient::new("ftp://cloud.example.com"),
        Err(ApiError::InvalidUrl(_))
    ));
}

#[test]
fn plain_http_is_only_allowed_for_loopback() {
    // Plain HTTP would expose the app password; only loopback servers may use it.
    assert!(matches!(
        ServerClient::new("http://cloud.example.com"),
        Err(ApiError::InvalidUrl(_))
    ));
    assert!(ServerClient::new("http://localhost:18080").is_ok());
    assert!(ServerClient::new("http://127.0.0.1:18080").is_ok());
    assert!(ServerClient::new("https://cloud.example.com/nextcloud").is_ok());
}

#[tokio::test]
async fn send_message_without_body_counts_as_sent() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/ocs/v2.php/apps/spreed/api/v1/chat/abc123"))
        .respond_with(ResponseTemplate::new(201).set_body_json(ocs(Value::Null)))
        .mount(&server)
        .await;

    let sent = client(&server)
        .send_message(
            "abc123",
            &OutgoingMessage {
                message: "Hallo".into(),
                reply_to: None,
                reference_id: "ref-2".into(),
                silent: false,
            },
        )
        .await
        .unwrap();
    assert!(sent.is_none());
}

#[tokio::test]
async fn redirects_are_reported_not_followed() {
    let server = MockServer::start().await;
    Mock::given(path("/ocs/v2.php/apps/spreed/api/v4/room"))
        .respond_with(
            ResponseTemplate::new(301).insert_header("Location", "https://other.example.com/"),
        )
        .mount(&server)
        .await;

    let error = client(&server).rooms(None).await.unwrap_err();
    assert!(
        matches!(&error, ApiError::Redirected { location } if location == "https://other.example.com/")
    );
    assert!(!error.is_transient());
}

#[tokio::test]
async fn unreachable_server_is_transient() {
    // Port 9 (discard) on loopback is closed on typical systems.
    let client = ServerClient::new("http://127.0.0.1:9").unwrap();
    let error = client.status().await.unwrap_err();
    assert!(matches!(error, ApiError::Network(_)), "{error:?}");
    assert!(error.is_transient());
    assert!(!error.is_certificate_error());
}

#[tokio::test]
async fn login_poll_keeps_sub_path_when_endpoint_lacks_it() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/nextcloud/index.php/login/v2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "poll": {"token": "poll-token", "endpoint": "https://internal.example/login/v2/poll"},
            "login": "https://internal.example/login/v2/flow/abc"
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/nextcloud/login/v2/poll"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&server)
        .await;

    let client = ServerClient::new(&format!("{}/nextcloud", server.uri())).unwrap();
    let start = client.start_login_flow().await.unwrap();
    assert!(client.poll_login_flow(&start.poll).await.unwrap().is_none());
}

#[tokio::test]
async fn check_login_uses_an_endpoint_that_needs_a_login() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/cloud/user"))
        .and(header("OCS-APIRequest", "true"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!({"id": "alice"}))))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/cloud/user"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    let client = client(&server);
    assert!(client.check_login().await.is_ok());
    assert!(matches!(
        client.check_login().await,
        Err(ApiError::Unauthorized)
    ));
}

#[tokio::test]
async fn one_to_one_and_group_creation_send_the_documented_fields() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/ocs/v2.php/apps/spreed/api/v4/room"))
        .and(body_json(json!({"roomType": 1, "invite": "bob"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(room("dm1", Value::Null))))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/ocs/v2.php/apps/spreed/api/v4/room"))
        .and(body_json(json!({"roomType": 2, "roomName": "Team"})))
        .respond_with(ResponseTemplate::new(201).set_body_json(ocs(room("grp1", Value::Null))))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(
            "/ocs/v2.php/apps/spreed/api/v4/room/grp1/participants",
        ))
        .and(body_json(
            json!({"newParticipant": "devs", "source": "groups"}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!([]))))
        .expect(1)
        .mount(&server)
        .await;
    let client = client(&server);
    assert_eq!(client.create_one_to_one("bob").await.unwrap().token, "dm1");
    assert_eq!(client.create_group("Team").await.unwrap().token, "grp1");
    client
        .add_participant("grp1", "devs", "groups")
        .await
        .unwrap();
}

#[tokio::test]
async fn unknown_invitee_is_not_found() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/ocs/v2.php/apps/spreed/api/v4/room"))
        .respond_with(ResponseTemplate::new(404).set_body_json(ocs_error(404, "")))
        .mount(&server)
        .await;
    let error = client(&server)
        .create_one_to_one("nobody")
        .await
        .unwrap_err();
    assert!(matches!(error, ApiError::NotFound), "{error:?}");
}

#[tokio::test]
async fn people_search_asks_for_users_and_optionally_groups() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/core/autocomplete/get"))
        .and(query_param("search", "bo"))
        .and(query_param("limit", "20"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!([
            {"id": "bob", "label": "Bob Test", "icon": "icon-user", "source": "users",
             "status": "", "subline": "", "shareWithDisplayNameUnique": "bob@example.com"},
            {"id": "board", "label": "Board", "icon": "icon-group", "source": "groups"}
        ]))))
        .mount(&server)
        .await;
    let people = client(&server).search_people("bo", true, 20).await.unwrap();
    assert_eq!(people.len(), 2);
    assert_eq!(people[0].source, "users");
    assert_eq!(
        people[0].share_with_display_name_unique.as_deref(),
        Some("bob@example.com")
    );
    assert_eq!(people[1].share_with_display_name_unique, None);
    let requests = server.received_requests().await.unwrap();
    let query = requests[0]
        .url
        .query()
        .unwrap_or_default()
        .replace("%5B%5D", "[]");
    assert!(
        query.contains("shareTypes[]=0") && query.contains("shareTypes[]=1"),
        "{query}"
    );
}

#[tokio::test]
async fn reactions_edits_deletions_and_unread_use_the_documented_requests() {
    let server = MockServer::start().await;
    let reaction = "/ocs/v2.php/apps/spreed/api/v1/reaction/abc123/42";
    Mock::given(method("POST"))
        .and(path(reaction))
        .and(body_json(json!({"reaction": "👍"})))
        .respond_with(ResponseTemplate::new(201).set_body_json(ocs(json!({"👍": []}))))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(reaction))
        .and(query_param("reaction", "👍"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!({}))))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/ocs/v2.php/apps/spreed/api/v1/chat/abc123/42"))
        .and(body_json(json!({"message": "neu"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(message(43, ""))))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/ocs/v2.php/apps/spreed/api/v1/chat/abc123/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(message(44, ""))))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/ocs/v2.php/apps/spreed/api/v1/chat/abc123/read"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(ocs(room("abc123", message(42, "x")))),
        )
        .expect(1)
        .mount(&server)
        .await;
    let client = client(&server);
    client.add_reaction("abc123", 42, "👍").await.unwrap();
    client.remove_reaction("abc123", 42, "👍").await.unwrap();
    client.edit_message("abc123", 42, "neu").await.unwrap();
    client.delete_message("abc123", 42).await.unwrap();
    assert_eq!(client.mark_unread("abc123").await.unwrap().token, "abc123");
}

#[tokio::test]
async fn mention_suggestions_use_the_documented_request() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/apps/spreed/api/v1/chat/abc123/mentions"))
        .and(query_param("search", "bo"))
        .and(query_param("limit", "8"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!([
            {"id": "bob", "label": "Bob Test", "source": "users", "mentionId": "bob"},
            {"id": "all", "label": "Team", "source": "calls", "details": "All 2 participants"}
        ]))))
        .expect(1)
        .mount(&server)
        .await;
    let found = client(&server)
        .mention_suggestions("abc123", "bo", 8)
        .await
        .unwrap();
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].mention_id.as_deref(), Some("bob"));
    assert_eq!(found[1].mention_id, None);
    assert_eq!(found[1].details.as_deref(), Some("All 2 participants"));
}

#[tokio::test]
async fn oversized_previews_are_refused() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/index.php/core/preview"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; MAX_PREVIEW_BYTES + 1]))
        .mount(&server)
        .await;
    let error = client(&server).file_preview("1", 64).await.unwrap_err();
    assert!(matches!(error, talk_api::ApiError::Decode(_)), "{error:?}");
}

#[tokio::test]
async fn message_search_reads_hits_and_stops_on_an_empty_page() {
    let server = MockServer::start().await;
    let entry = |id: &str| {
        serde_json::json!({
            "title": "Alice in Team",
            "subline": "Hallo Bob",
            "attributes": {"conversation": "abc", "messageId": id, "actorId": "alice", "timestamp": "1700000000"}
        })
    };
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/search/providers/talk-message/search"))
        .and(query_param("term", "hallo"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ocs": {"meta": {"status": "ok", "statuscode": 200}, "data": {
                "name": "Messages", "isPaginated": true, "cursor": 2,
                "entries": [entry("5"), entry("7"), {"title": "kaputt", "subline": "", "attributes": {}}]
            }}
        })))
        .mount(&server)
        .await;
    let page = client(&server)
        .search_messages("hallo", None, 3)
        .await
        .unwrap();
    assert_eq!(page.hits.len(), 2);
    assert_eq!(page.hits[0].token, "abc");
    assert_eq!(page.hits[1].message_id, 7);
    assert_eq!(page.hits[0].timestamp, 1_700_000_000);
    assert_eq!(page.cursor.as_deref(), Some("2"));
    // A short page still has a cursor: the server may have dropped entries.
    let page = client(&server)
        .search_messages("hallo", None, 10)
        .await
        .unwrap();
    assert_eq!(page.cursor.as_deref(), Some("2"));
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/search/providers/talk-message/search"))
        .and(query_param("term", "leer"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ocs": {"meta": {"status": "ok", "statuscode": 200}, "data": {
                "name": "Messages", "isPaginated": true, "cursor": 9, "entries": []
            }}
        })))
        .mount(&server)
        .await;
    let page = client(&server)
        .search_messages("leer", None, 10)
        .await
        .unwrap();
    assert_eq!(page.cursor, None);
}

#[tokio::test]
async fn user_status_and_notification_level() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ocs/v2.php/apps/user_status/api/v1/user_status"))
        .respond_with(
            ResponseTemplate::new(404)
                .set_body_json(ocs_error(404, "No status for the current user")),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(
            "/ocs/v2.php/apps/user_status/api/v1/user_status/status",
        ))
        .and(body_json(json!({"statusType": "dnd"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!({
            "userId": "alice", "message": null, "icon": null, "status": "dnd",
            "clearAt": null, "statusIsUserDefined": true
        }))))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/ocs/v2.php/apps/spreed/api/v4/room/abc123/notify"))
        .and(body_json(json!({"level": 3})))
        .respond_with(ResponseTemplate::new(200).set_body_json(ocs(json!([]))))
        .expect(1)
        .mount(&server)
        .await;
    let client = client(&server);
    assert_eq!(client.user_status().await.unwrap(), None);
    assert_eq!(client.set_user_status("dnd").await.unwrap().status, "dnd");
    client.set_notification_level("abc123", 3).await.unwrap();
}
