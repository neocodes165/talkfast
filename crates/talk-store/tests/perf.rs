// Timing of the cold-start path against the synthetic size from PLAN.md, section 7:
// cargo test -p talk-store --release --test perf -- --ignored --nocapture

use std::time::Instant;

use serde_json::json;
use talk_api::{Message, Room};
use talk_store::{DatabaseKey, Db, Store};

const ROOMS: i64 = 200;
const MESSAGES: i64 = 50_000;

fn room(i: i64) -> Room {
    serde_json::from_value(json!({
        "id": i, "token": format!("room{i}"), "type": 2, "name": "n",
        "displayName": format!("Raum {i}"), "lastActivity": i, "lastMessage": [],
        "status": null, "statusMessage": null
    }))
    .unwrap()
}

fn message(token: &str, id: i64) -> Message {
    serde_json::from_value(json!({
        "id": id, "token": token, "actorType": "users", "actorId": "alice",
        "actorDisplayName": "Alice", "timestamp": id, "messageType": "comment",
        "message": "Eine typische Chatnachricht mit etwas Text und einem Emoji 👋",
        "messageParameters": [], "lastEditTimestamp": null
    }))
    .unwrap()
}

#[tokio::test]
#[ignore = "measurement, see the header comment"]
async fn cold_start_path_timing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cache.db");
    let key = DatabaseKey::generate().unwrap();

    let store = Store::open(&path, &key).await.unwrap();
    let rooms: Vec<Room> = (0..ROOMS).map(room).collect();
    store
        .write(move |db| db.upsert_rooms(&rooms))
        .await
        .unwrap();
    let fill = Instant::now();
    for chunk in 0..MESSAGES / 1000 {
        let batch: Vec<Message> = (chunk * 1000..(chunk + 1) * 1000)
            .map(|id| message("room0", id + 1))
            .collect();
        store
            .write(move |db| db.store_messages("room0", &batch))
            .await
            .unwrap();
    }
    eprintln!("write_50k_messages_ms={}", fill.elapsed().as_millis());
    drop(store);
    let size = std::fs::metadata(&path).unwrap().len();
    eprintln!("db_size_kb={}", size / 1024);

    let start = Instant::now();
    let db = Db::open(&path, &key).unwrap();
    let opened = start.elapsed();
    let rooms = db.rooms().unwrap();
    let listed = start.elapsed();
    let page = db.messages("room0", None, 50).unwrap();
    let paged = start.elapsed();
    let older = db.messages("room0", Some(25_000), 50).unwrap();
    let total = start.elapsed();
    assert_eq!(rooms.len(), ROOMS as usize);
    assert_eq!(page.len(), 50);
    assert_eq!(older.len(), 50);
    eprintln!(
        "open_ms={:.2} rooms_ms={:.2} newest_page_ms={:.2} older_page_ms={:.2}",
        opened.as_secs_f64() * 1e3,
        (listed - opened).as_secs_f64() * 1e3,
        (paged - listed).as_secs_f64() * 1e3,
        (total - paged).as_secs_f64() * 1e3,
    );
}
