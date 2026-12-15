use std::sync::Arc;

use talk_api::{ApiError, Fetch, Message, Parent};
use talk_store::{HistoryWindow, Result as StoreResult, StoreError};

use crate::backoff::Backoff;
use crate::context::{Ctx, Flow};
use crate::messages::{ConnectionState, Event};
use crate::view::{is_update_notice, message_view, pending, timeline};

// Messages per request and per cached page.
const PAGE: u32 = 100;
// A longer gap is not filled message by message: the room's cache is dropped and
// reloaded from the newest page (value from the Wolkenfunk client, PLAN.md).
const GAP_LIMIT: usize = 500;

pub(crate) async fn emit_outbox(ctx: &Ctx, token: &str) {
    let room = token.to_owned();
    match ctx.store.read(move |db| db.outbox(Some(&room))).await {
        Ok(entries) => ctx.emit(Event::Outbox {
            token: token.to_owned(),
            pending: pending(&entries),
        }),
        Err(error) => ctx.emit(Event::Error {
            message: error.to_string(),
        }),
    }
}

async fn emit_cached(ctx: &Ctx, token: &str) -> StoreResult<Option<HistoryWindow>> {
    let room = token.to_owned();
    let (messages, window) = ctx
        .store
        .read(move |db| Ok((db.messages(&room, None, PAGE)?, db.history_window(&room)?)))
        .await?;
    ctx.emit(Event::TimelineReset {
        token: token.to_owned(),
        messages: timeline(&messages, &ctx.own_id()),
        complete: window
            .is_some_and(|w| w.complete && messages.first().is_none_or(|m| m.id <= w.oldest_id)),
    });
    Ok(window)
}

// Stores new messages and their updated parents (edits, deletions, reactions) and
// extends the room's history window.
async fn apply_new(ctx: &Ctx, token: &str, messages: Vec<Message>) -> StoreResult<i64> {
    let room = token.to_owned();
    let (newest, parents, stored) = ctx
        .store
        .write(move |db| {
            let window = db.history_window(&room)?;
            let oldest_known = window.map_or(i64::MAX, |w| w.oldest_id);
            let parents: Vec<Message> = messages
                .iter()
                .filter(|m| is_update_notice(m))
                .filter_map(|m| match &m.parent {
                    // Parents before the window would create a gap in the cache.
                    Some(Parent::Message(parent)) if parent.id >= oldest_known => {
                        Some((**parent).clone())
                    }
                    _ => None,
                })
                .collect();
            db.store_messages(&room, &messages)?;
            db.store_messages(&room, &parents)?;
            let ids = messages.iter().map(|m| m.id);
            let merged = match (window, ids.clone().min(), ids.max()) {
                (Some(w), _, Some(max)) => HistoryWindow {
                    newest_id: w.newest_id.max(max),
                    ..w
                },
                (None, Some(min), Some(max)) => HistoryWindow {
                    oldest_id: min,
                    newest_id: max,
                    complete: false,
                },
                (window, _, _) => window.unwrap_or(HistoryWindow {
                    oldest_id: 0,
                    newest_id: 0,
                    complete: false,
                }),
            };
            db.set_history_window(&room, merged)?;
            Ok((merged.newest_id, parents, messages))
        })
        .await?;
    let own_id = ctx.own_id();
    let appended = timeline(&stored, &own_id);
    if !appended.is_empty() {
        ctx.emit(Event::TimelineAppended {
            token: token.to_owned(),
            messages: appended,
        });
    }
    if !parents.is_empty() {
        ctx.emit(Event::TimelineUpdated {
            token: token.to_owned(),
            messages: parents.iter().map(|m| message_view(m, &own_id)).collect(),
        });
    }
    ctx.refresh_rooms.notify_one();
    Ok(newest)
}

enum SyncError {
    Api(ApiError),
    Store(StoreError),
}

impl From<ApiError> for SyncError {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

impl From<StoreError> for SyncError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

fn handle(ctx: &Ctx, error: SyncError) -> Flow {
    match error {
        SyncError::Api(error) => ctx.handle_error(error),
        SyncError::Store(error) => {
            ctx.emit(Event::Error {
                message: error.to_string(),
            });
            Flow::Retry
        }
    }
}

// Loads the newest page from the server into an empty room cache.
async fn load_newest(ctx: &Ctx, token: &str) -> Result<i64, SyncError> {
    let page = ctx.client.chat_history(token, None, PAGE).await?;
    let room = token.to_owned();
    let written = ctx
        .store
        .write(move |db| {
            db.forget_history(&room)?;
            let window = match &page {
                Fetch::Data(page) if !page.messages.is_empty() => {
                    db.store_messages(&room, &page.messages)?;
                    let ids = page.messages.iter().map(|m| m.id);
                    HistoryWindow {
                        oldest_id: ids.clone().min().unwrap_or(0),
                        newest_id: ids.max().unwrap_or(0),
                        complete: false,
                    }
                }
                _ => HistoryWindow {
                    oldest_id: 0,
                    newest_id: 0,
                    complete: true,
                },
            };
            db.set_history_window(&room, window)?;
            Ok(window.newest_id)
        })
        .await;
    let newest = written?;
    emit_cached(ctx, token).await?;
    Ok(newest)
}

fn report<T>(ctx: &Ctx, result: StoreResult<T>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            ctx.emit(Event::Error {
                message: error.to_string(),
            });
            None
        }
    }
}

// Brings the cache up to date after it was offline: fetches everything newer than
// the window, or reloads when the gap is too long.
async fn catch_up(ctx: &Ctx, token: &str, window: Option<HistoryWindow>) -> Result<i64, SyncError> {
    let Some(window) = window.filter(|w| w.newest_id > 0) else {
        return load_newest(ctx, token).await;
    };
    let mut after = window.newest_id;
    let mut fetched = 0;
    loop {
        match ctx.client.chat_poll(token, after, 0).await? {
            Fetch::Data(page) if !page.messages.is_empty() => {
                fetched += page.messages.len();
                if fetched > GAP_LIMIT {
                    return load_newest(ctx, token).await;
                }
                let full_page = page.messages.len() >= PAGE as usize;
                after = apply_new(ctx, token, page.messages).await?;
                if !full_page {
                    return Ok(after);
                }
            }
            _ => return Ok(after),
        }
    }
}

// The room no longer exists for this user (removed, deleted). The next full room
// sync drops it from the list.
fn room_gone(ctx: &Ctx, error: &ApiError) -> bool {
    let gone = matches!(
        error,
        ApiError::NotFound | ApiError::Status { status: 403, .. }
    );
    if gone {
        ctx.emit(Event::Error {
            message: "Diese Unterhaltung ist nicht mehr verfügbar".to_owned(),
        });
        ctx.refresh_rooms.notify_one();
    }
    gone
}

// Rooms opened before the room list synced (fresh cache) are fetched first: cached
// messages reference their room.
async fn ensure_room(ctx: &Ctx, token: &str) -> Result<(), SyncError> {
    let room = token.to_owned();
    if ctx.store.read(move |db| db.room(&room)).await?.is_some() {
        return Ok(());
    }
    let fetched = ctx.client.room(token).await?;
    ctx.store
        .write(move |db| db.upsert_rooms(&[fetched]))
        .await?;
    Ok(())
}

// Syncs the open room: cached timeline at once, then catch-up and long-polling
// until the task is aborted.
pub(crate) async fn run(ctx: Arc<Ctx>, token: String) {
    let mut backoff = Backoff::new(ctx.intervals.backoff_min, ctx.intervals.backoff_max);
    while let Err(error) = ensure_room(&ctx, &token).await {
        if let SyncError::Api(api) = &error
            && room_gone(&ctx, api)
        {
            return;
        }
        match handle(&ctx, error) {
            Flow::Stop => return,
            Flow::Retry => tokio::time::sleep(backoff.next()).await,
        }
    }
    backoff.reset();
    emit_outbox(&ctx, &token).await;
    let Some(window) = report(&ctx, emit_cached(&ctx, &token).await) else {
        return;
    };
    let mut after = loop {
        match catch_up(&ctx, &token, window).await {
            Ok(after) => break after,
            Err(SyncError::Api(error)) if room_gone(&ctx, &error) => return,
            Err(error) => match handle(&ctx, error) {
                Flow::Stop => return,
                Flow::Retry => tokio::time::sleep(backoff.next()).await,
            },
        }
    };
    backoff.reset();
    loop {
        match ctx
            .client
            .chat_poll(&token, after, ctx.intervals.poll_timeout_secs)
            .await
        {
            Ok(Fetch::Data(page)) => {
                ctx.set_connection(ConnectionState::Online);
                backoff.reset();
                if let Some(newest) = report(&ctx, apply_new(&ctx, &token, page.messages).await) {
                    after = after.max(newest);
                }
            }
            Ok(Fetch::NotModified) => {
                ctx.set_connection(ConnectionState::Online);
                backoff.reset();
            }
            Err(error) if room_gone(&ctx, &error) => return,
            Err(error) => match ctx.handle_error(error) {
                Flow::Stop => return,
                Flow::Retry => tokio::time::sleep(backoff.next()).await,
            },
        }
    }
}

// Older messages before `before`: from the cache if present, else from the server.
pub(crate) async fn load_older(ctx: Arc<Ctx>, token: String, before: i64) {
    if !load_older_page(&ctx, token.clone(), before).await {
        // Failed requests still answer, so the view can ask again later.
        ctx.emit(Event::TimelinePrepended {
            token,
            messages: Vec::new(),
            complete: false,
        });
    }
}

// True when a TimelinePrepended event was emitted.
async fn load_older_page(ctx: &Arc<Ctx>, token: String, before: i64) -> bool {
    let room = token.clone();
    let Some((cached, window)) = report(
        ctx,
        ctx.store
            .read(move |db| {
                Ok((
                    db.messages(&room, Some(before), PAGE)?,
                    db.history_window(&room)?,
                ))
            })
            .await,
    ) else {
        return false;
    };
    let own_id = ctx.own_id();
    if let Some(first) = cached.first() {
        ctx.emit(Event::TimelinePrepended {
            token,
            complete: window.is_some_and(|w| w.complete && first.id <= w.oldest_id),
            messages: timeline(&cached, &own_id),
        });
        return true;
    }
    let Some(window) = window.filter(|w| !w.complete && w.oldest_id > 0) else {
        ctx.emit(Event::TimelinePrepended {
            token,
            messages: Vec::new(),
            complete: true,
        });
        return true;
    };
    let page = match ctx
        .client
        .chat_history(&token, Some(window.oldest_id), PAGE)
        .await
    {
        Ok(page) => page,
        Err(error) => {
            let _flow = ctx.handle_error(error);
            return false;
        }
    };
    let mut messages = match page {
        Fetch::Data(page) => page.messages,
        Fetch::NotModified => Vec::new(),
    };
    messages.sort_by_key(|m| m.id);
    let room = token.clone();
    let stored = messages.clone();
    let complete = messages.is_empty();
    let fetched_before = window.oldest_id;
    let written = ctx
        .store
        .write(move |db| {
            // The window may have been reset meanwhile (gap reload); this page would
            // then not connect to it and is dropped.
            let Some(current) = db
                .history_window(&room)?
                .filter(|w| w.oldest_id == fetched_before)
            else {
                return Ok(false);
            };
            db.store_messages(&room, &stored)?;
            let oldest = stored
                .first()
                .map_or(current.oldest_id, |m| m.id.min(current.oldest_id));
            db.set_history_window(
                &room,
                HistoryWindow {
                    oldest_id: oldest,
                    complete: complete || current.complete,
                    ..current
                },
            )?;
            Ok(true)
        })
        .await;
    if report(ctx, written) != Some(true) {
        return false;
    }
    ctx.emit(Event::TimelinePrepended {
        token,
        messages: timeline(&messages, &own_id),
        complete,
    });
    true
}
