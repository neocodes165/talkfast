use std::path::PathBuf;

use serde_json::json;
use talk_api::{Message, Room};
use talk_store::{DatabaseKey, Db, HistoryWindow, OutboxState, Store, StoreError};

fn room(token: &str, last_activity: i64) -> Room {
    serde_json::from_value(json!({
        "id": 1, "token": token, "type": 2, "name": token, "displayName": format!("Raum {token}"),
        "lastActivity": last_activity, "unreadMessages": 3, "lastReadMessage": 5,
        "lastMessage": [], "status": null, "statusMessage": null
    }))
    .unwrap()
}

fn message(token: &str, id: i64, text: &str, reference_id: &str) -> Message {
    serde_json::from_value(json!({
        "id": id, "token": token, "actorType": "users", "actorId": "alice",
        "actorDisplayName": "Alice", "timestamp": 1_700_000_000 + id, "systemMessage": "",
        "messageType": "comment", "referenceId": reference_id, "message": text,
        "messageParameters": {"mention-user1": {"type": "user", "id": "bob", "name": "Bob"}},
        "reactions": {"👍": 2}, "reactionsSelf": ["👍"], "lastEditTimestamp": null,
        "parent": {"id": 1, "deleted": true}
    }))
    .unwrap()
}

fn db_path(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join("cache.db")
}

#[test]
fn cache_is_encrypted_and_needs_the_right_key() {
    let dir = tempfile::tempdir().unwrap();
    let key = DatabaseKey::generate().unwrap();
    {
        let db = Db::open(&db_path(&dir), &key).unwrap();
        db.upsert_rooms(&[room("abc", 10)]).unwrap();
        db.store_messages("abc", &[message("abc", 7, "Geheimer Text", "")])
            .unwrap();
        assert_eq!(db.schema_version().unwrap(), 2);
    }
    let mut raw = std::fs::read(db_path(&dir)).unwrap();
    if let Ok(wal) = std::fs::read(dir.path().join("cache.db-wal")) {
        raw.extend(wal);
    }
    assert!(!raw.starts_with(b"SQLite format 3"));
    assert!(!raw.windows(13).any(|w| w == b"Geheimer Text"));

    let wrong = DatabaseKey::generate().unwrap();
    assert!(matches!(
        Db::open(&db_path(&dir), &wrong),
        Err(StoreError::WrongKey)
    ));
    let db = Db::open(&db_path(&dir), &key).unwrap();
    assert_eq!(
        db.messages("abc", None, 10).unwrap()[0].message,
        "Geheimer Text"
    );
}

#[test]
fn key_hex_round_trip() {
    let key = DatabaseKey::generate().unwrap();
    assert_eq!(DatabaseKey::from_hex(&key.to_hex()), Some(key.clone()));
    assert_eq!(DatabaseKey::from_hex("zz"), None);
    assert!(!format!("{key:?}").contains(key.to_hex().as_str()));
}

#[test]
fn rooms_round_trip_and_full_list_removes_left_rooms() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&db_path(&dir), &DatabaseKey::generate().unwrap()).unwrap();
    db.upsert_rooms(&[room("old", 10), room("new", 20), room("left", 15)])
        .unwrap();
    db.store_messages("left", &[message("left", 1, "weg", "")])
        .unwrap();

    let tokens: Vec<String> = db
        .rooms()
        .unwrap()
        .into_iter()
        .map(|r| r.room.token)
        .collect();
    assert_eq!(tokens, ["new", "left", "old"]);

    db.replace_rooms(&[room("old", 30), room("new", 20)])
        .unwrap();
    let rooms = db.rooms().unwrap();
    assert_eq!(rooms.len(), 2);
    assert_eq!(rooms[0].room.token, "old");
    assert_eq!(rooms[0].room.display_name, "Raum old");
    assert_eq!(rooms[0].room.room_type, talk_api::RoomType::Group);
    assert!(db.messages("left", None, 10).unwrap().is_empty());

    // A room with an unsent message survives until the message is discarded.
    db.upsert_rooms(&[room("queued", 5)]).unwrap();
    let entry = db.enqueue("queued", "noch offen", None, false).unwrap();
    db.replace_rooms(&[room("old", 30), room("new", 20)])
        .unwrap();
    assert!(db.room("queued").unwrap().is_some());
    db.remove_from_outbox(entry.local_id).unwrap();
    db.replace_rooms(&[room("old", 30), room("new", 20)])
        .unwrap();
    assert!(db.room("queued").unwrap().is_none());
}

#[test]
fn local_read_marker_never_goes_back() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&db_path(&dir), &DatabaseKey::generate().unwrap()).unwrap();
    db.upsert_rooms(&[room("abc", 10)]).unwrap();
    db.mark_read_locally("abc", 9).unwrap();
    db.mark_read_locally("abc", 4).unwrap();
    let cached = db.room("abc").unwrap().unwrap();
    assert_eq!(cached.local_read_marker, 9);
    assert_eq!(cached.read_marker(), 9);
}

#[test]
fn messages_page_backwards_and_updates_replace() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&db_path(&dir), &DatabaseKey::generate().unwrap()).unwrap();
    db.upsert_rooms(&[room("abc", 10)]).unwrap();
    let batch: Vec<Message> = (1..=10).map(|id| message("abc", id, "x", "")).collect();
    db.store_messages("abc", &batch).unwrap();

    let ids = |m: Vec<Message>| m.into_iter().map(|m| m.id).collect::<Vec<_>>();
    assert_eq!(ids(db.messages("abc", None, 3).unwrap()), [8, 9, 10]);
    assert_eq!(ids(db.messages("abc", Some(8), 3).unwrap()), [5, 6, 7]);
    assert_eq!(ids(db.messages_after("abc", 8, 5).unwrap()), [9, 10]);

    db.store_messages("abc", &[message("abc", 9, "bearbeitet", "")])
        .unwrap();
    let page = db.messages("abc", None, 2).unwrap();
    assert_eq!(page[0].message, "bearbeitet");
    assert_eq!(page[0].reactions["👍"], 2);
    assert_eq!(page[0].message_parameters["mention-user1"].id, "bob");

    db.set_history_window(
        "abc",
        HistoryWindow {
            oldest_id: 1,
            newest_id: 10,
            complete: true,
        },
    )
    .unwrap();
    assert!(db.history_window("abc").unwrap().unwrap().complete);
    db.forget_history("abc").unwrap();
    assert!(db.history_window("abc").unwrap().is_none());
    assert!(db.messages("abc", None, 10).unwrap().is_empty());
}

#[test]
fn outbox_entry_disappears_when_server_echoes_reference_id() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&db_path(&dir), &DatabaseKey::generate().unwrap()).unwrap();
    db.upsert_rooms(&[room("abc", 10)]).unwrap();
    let first = db.enqueue("abc", "Hallo", Some(3), false).unwrap();
    let second = db.enqueue("abc", "Noch da?", None, true).unwrap();
    assert_eq!(first.reference_id.len(), 64);
    assert_ne!(first.reference_id, second.reference_id);

    db.set_outbox_state(first.local_id, OutboxState::Sending)
        .unwrap();
    db.set_outbox_state(first.local_id, OutboxState::Failed)
        .unwrap();
    let entries = db.outbox(Some("abc")).unwrap();
    assert_eq!(entries[0].state, OutboxState::Failed);
    assert_eq!(entries[0].attempts, 1);
    assert_eq!(entries[1].message, "Noch da?");
    assert!(entries[1].silent);

    db.store_messages("abc", &[message("abc", 11, "Hallo", &first.reference_id)])
        .unwrap();
    let remaining = db.outbox(None).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].local_id, second.local_id);
}

#[test]
fn newer_schema_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let key = DatabaseKey::generate().unwrap();
    drop(Db::open(&db_path(&dir), &key).unwrap());
    // Simulates a cache written by a later release.
    let conn = rusqlite::Connection::open(db_path(&dir)).unwrap();
    conn.pragma_update(None, "key", format!("x'{}'", key.to_hex().as_str()))
        .unwrap();
    conn.pragma_update(None, "user_version", 99).unwrap();
    drop(conn);

    assert!(matches!(
        Db::open(&db_path(&dir), &key),
        Err(StoreError::SchemaTooNew { found: 99 })
    ));
}

#[tokio::test]
async fn store_batches_writes_and_isolates_failing_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir), &DatabaseKey::generate().unwrap())
        .await
        .unwrap();
    store
        .write(|db| db.upsert_rooms(&[room("abc", 10)]))
        .await
        .unwrap();

    let mut writes = Vec::new();
    for id in 1..=50 {
        let store = store.clone();
        writes.push(tokio::spawn(async move {
            store
                .write(move |db| db.store_messages("abc", &[message("abc", id, "x", "")]))
                .await
        }));
    }
    // Unknown room: the foreign key fails, only this job is rolled back.
    let failing = store
        .write(|db| db.store_messages("missing", &[message("missing", 1, "x", "")]))
        .await;
    assert!(matches!(failing, Err(StoreError::Sqlite(_))));
    for write in writes {
        write.await.unwrap().unwrap();
    }

    let count = store
        .read(|db| Ok(db.messages("abc", None, 1000)?.len()))
        .await
        .unwrap();
    assert_eq!(count, 50);
    let missing = store
        .read(|db| db.messages("missing", None, 10))
        .await
        .unwrap();
    assert!(missing.is_empty());

    drop(store);
    Store::destroy(&db_path(&dir)).unwrap();
    assert!(!db_path(&dir).exists());
}

#[tokio::test]
async fn store_open_reports_wrong_key() {
    let dir = tempfile::tempdir().unwrap();
    drop(
        Store::open(&db_path(&dir), &DatabaseKey::generate().unwrap())
            .await
            .unwrap(),
    );
    let result = Store::open(&db_path(&dir), &DatabaseKey::generate().unwrap()).await;
    assert!(matches!(result, Err(StoreError::WrongKey)));
}

#[tokio::test]
async fn panicking_job_does_not_take_the_store_down() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir), &DatabaseKey::generate().unwrap())
        .await
        .unwrap();
    let failed: talk_store::Result<()> = store
        .write(|db| {
            db.upsert_rooms(&[room("abc", 10)])?;
            panic!("Testfehler im Job");
        })
        .await;
    assert!(matches!(failed, Err(StoreError::JobPanicked)));
    let read: talk_store::Result<()> = store.read(|_| panic!("test failure while reading")).await;
    assert!(matches!(read, Err(StoreError::JobPanicked)));

    // The panicking job was rolled back; reads and writes keep working.
    assert!(store.read(|db| db.room("abc")).await.unwrap().is_none());
    store
        .write(|db| db.upsert_rooms(&[room("def", 10)]))
        .await
        .unwrap();
    assert!(store.read(|db| db.room("def")).await.unwrap().is_some());
}

#[tokio::test]
async fn close_finishes_queued_writes_and_allows_a_fresh_cache() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_path(&dir);
    let store = Store::open(&path, &DatabaseKey::generate().unwrap())
        .await
        .unwrap();
    let queued = {
        let store = store.clone();
        tokio::spawn(async move { store.write(|db| db.upsert_rooms(&[room("abc", 10)])).await })
    };
    tokio::task::yield_now().await;
    store.close().await;
    queued.await.unwrap().unwrap();
    assert!(matches!(
        store.read(|db| db.rooms()).await,
        Err(StoreError::Closed)
    ));

    Store::destroy(&path).unwrap();
    let key = DatabaseKey::generate().unwrap();
    let fresh = Store::open(&path, &key).await.unwrap();
    fresh
        .write(|db| db.upsert_rooms(&[room("new", 1)]))
        .await
        .unwrap();
    fresh.close().await;
    let reopened = Store::open(&path, &key).await.unwrap();
    let rooms = reopened.read(|db| db.rooms()).await.unwrap();
    assert_eq!(rooms.len(), 1);
}

#[test]
fn previews_are_kept_per_version_and_within_the_budget() {
    let dir = tempfile::tempdir().unwrap();
    let key = DatabaseKey::generate().unwrap();
    let db = Db::open(&db_path(&dir), &key).unwrap();
    db.store_preview("1", 320, "e1", &[1; 100], 10, 250)
        .unwrap();
    assert_eq!(db.preview("1", 320, "e1", 11).unwrap(), Some(vec![1; 100]));
    // Another file version is not served from the old preview.
    assert_eq!(db.preview("1", 320, "e2", 11).unwrap(), None);
    db.store_preview("2", 320, "e", &[2; 100], 12, 250).unwrap();
    // File 1 was used at 11, file 2 stored at 12: file 1 is dropped first.
    db.store_preview("3", 320, "e", &[3; 100], 13, 250).unwrap();
    assert_eq!(db.preview("1", 320, "e1", 14).unwrap(), None);
    assert!(db.preview("2", 320, "e", 14).unwrap().is_some());
    assert!(db.preview("3", 320, "e", 14).unwrap().is_some());
}
