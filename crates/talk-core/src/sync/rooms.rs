use std::collections::HashMap;
use std::sync::Arc;

use talk_api::RoomList;
use tokio::time::Instant;

use crate::backoff::Backoff;
use crate::context::{Ctx, Flow};
use crate::messages::{ConnectionState, Event};
use crate::view::room_summary;

pub(crate) async fn emit_rooms(ctx: &Ctx) {
    match ctx.store.read(|db| db.rooms()).await {
        Ok(rooms) => ctx.emit(Event::Rooms(rooms.iter().map(room_summary).collect())),
        Err(error) => ctx.emit(Event::Error {
            message: error.to_string(),
        }),
    }
}

// Keeps the room list current: deltas via modifiedSince, regular full fetches because
// deltas do not report rooms the user left.
pub(crate) async fn run(ctx: Arc<Ctx>) {
    let mut backoff = Backoff::new(ctx.intervals.backoff_min, ctx.intervals.backoff_max);
    let mut modified_before: Option<i64> = ctx
        .store
        .read(|db| db.meta("modified_before"))
        .await
        .ok()
        .flatten()
        .and_then(|v| v.parse().ok());
    let mut last_full: Option<Instant> = None;
    let mut pushed: HashMap<String, i64> = HashMap::new();
    loop {
        let full = modified_before.is_none()
            || last_full.is_none_or(|at| at.elapsed() >= ctx.intervals.room_full);
        let since = if full { None } else { modified_before };
        let wait = match ctx.client.rooms(since).await {
            Ok(list) => {
                if full {
                    last_full = Some(Instant::now());
                }
                modified_before = list.modified_before.or(modified_before);
                apply(&ctx, list, full).await;
                ctx.set_connection(ConnectionState::Online);
                push_read_markers(&ctx, &mut pushed).await;
                backoff.reset();
                ctx.intervals.room_delta
            }
            Err(error) => match ctx.handle_error(error) {
                Flow::Stop => return,
                Flow::Retry => backoff.next(),
            },
        };
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = ctx.refresh_rooms.notified() => {}
        }
    }
}

async fn apply(ctx: &Ctx, list: RoomList, full: bool) {
    if let Some(own) = list
        .rooms
        .iter()
        .find(|r| r.actor_type == "users" && !r.actor_id.is_empty())
    {
        ctx.set_own_id(&own.actor_id);
    }
    let own_id = ctx.own_id();
    let modified_before = list.modified_before;
    let rooms = list.rooms;
    let written = ctx
        .store
        .write(move |db| {
            if full {
                db.replace_rooms(&rooms)?;
            } else {
                db.upsert_rooms(&rooms)?;
            }
            if let Some(value) = modified_before {
                db.set_meta("modified_before", &value.to_string())?;
            }
            db.set_meta("own_id", &own_id)
        })
        .await;
    match written {
        Ok(()) => emit_rooms(ctx).await,
        Err(error) => ctx.emit(Event::Error {
            message: error.to_string(),
        }),
    }
}

// Read markers set while offline reach the server with the next successful sync.
// `pushed` avoids resending a marker until the server reflects it.
async fn push_read_markers(ctx: &Ctx, pushed: &mut HashMap<String, i64>) {
    let Ok(rooms) = ctx.store.read(|db| db.rooms()).await else {
        return;
    };
    for cached in rooms
        .iter()
        .filter(|r| r.local_read_marker > r.room.last_read_message)
    {
        let token = &cached.room.token;
        if pushed.get(token) == Some(&cached.local_read_marker) {
            continue;
        }
        match ctx.client.mark_read(token, cached.local_read_marker).await {
            Ok(()) => {
                pushed.insert(token.clone(), cached.local_read_marker);
            }
            Err(error) => {
                if matches!(ctx.handle_error(error), Flow::Stop) {
                    return;
                }
            }
        }
    }
}
