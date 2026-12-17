use std::collections::HashSet;
use std::sync::Arc;

use talk_api::{ApiError, Fetch, Message, OutgoingMessage, tr};
use talk_store::OutboxState;

use crate::backoff::Backoff;
use crate::context::Ctx;
use crate::messages::Event;
use crate::sync::chat::emit_outbox;
use crate::view::timeline;

// Sends queued messages one by one, in order. Entries a crash left in "sending" are
// sent again with their reference id; the server does not deduplicate them, so in
// that rare case the message can appear twice.
pub(crate) async fn run(ctx: Arc<Ctx>) {
    let reset = ctx
        .store
        .write(|db| {
            for entry in db.outbox(None)? {
                if entry.state == OutboxState::Sending {
                    db.set_outbox_state(entry.local_id, OutboxState::Pending)?;
                }
            }
            Ok(())
        })
        .await;
    if let Err(error) = reset {
        ctx.emit(Event::Error {
            message: error.text(),
        });
    }
    let mut backoff = Backoff::new(ctx.intervals.backoff_min, ctx.intervals.backoff_max);
    // Entries the server accepted but the cache failed to remove; never sent twice
    // while the app runs. Keyed by reference id: the cache reuses local ids.
    let mut sent = HashSet::new();
    loop {
        match send_pending(&ctx, &mut sent).await {
            Some(Retry) => {
                tokio::select! {
                    () = tokio::time::sleep(backoff.next()) => {}
                    () = ctx.outbox_wake.notified() => {}
                }
            }
            None => {
                backoff.reset();
                ctx.outbox_wake.notified().await;
            }
        }
    }
}

// Something failed; the caller waits with backoff before the next pass.
struct Retry;

// None when the queue is empty or only holds failed entries.
async fn send_pending(ctx: &Ctx, sent: &mut HashSet<String>) -> Option<Retry> {
    let entries = match ctx.store.read(|db| db.outbox(None)).await {
        Ok(entries) => entries,
        Err(error) => {
            ctx.emit(Event::Error {
                message: error.text(),
            });
            return Some(Retry);
        }
    };
    let mut retained = HashSet::new();
    for entry in entries.iter().filter(|e| sent.contains(&e.reference_id)) {
        if remove(ctx, entry.local_id).await.is_err() {
            retained.insert(entry.reference_id.clone());
        }
    }
    *sent = retained;
    let pending: Vec<_> = entries
        .into_iter()
        .filter(|e| e.state == OutboxState::Pending && !sent.contains(&e.reference_id))
        .collect();
    // Rooms whose endpoint answered 401 in this pass. Later entries of such a room wait,
    // so its messages keep their order; other rooms are still sent.
    let mut blocked = HashSet::new();
    for entry in pending {
        if blocked.contains(&entry.room_token) {
            continue;
        }
        let token = entry.room_token.clone();
        let local_id = entry.local_id;
        let reference_id = entry.reference_id.clone();
        if set_state(ctx, local_id, OutboxState::Sending)
            .await
            .is_err()
        {
            return Some(Retry);
        }
        emit_outbox(ctx, &token).await;
        let result = match delivered_earlier(ctx, &token, &entry.reference_id, entry.attempts).await
        {
            Ok(Some(message)) => Ok(Some(message)),
            Ok(None) => {
                let outgoing = OutgoingMessage {
                    message: entry.message,
                    reply_to: entry.reply_to,
                    reference_id: entry.reference_id,
                    silent: entry.silent,
                };
                ctx.client.send_message(&token, &outgoing).await
            }
            Err(error) => Err(error),
        };
        match result {
            Ok(Some(message)) => {
                // Stored without extending the history window: messages between the
                // window and this one are still unknown and arrive with the next poll.
                let room = token.clone();
                let stored = vec![message];
                let echo = stored.clone();
                // Removed explicitly as well: the entry must not be sent twice even if the
                // server echoes another reference id.
                let written = ctx
                    .store
                    .write(move |db| {
                        db.store_messages(&room, &stored)?;
                        db.remove_from_outbox(local_id)
                    })
                    .await;
                if let Err(error) = &written {
                    ctx.emit(Event::Error {
                        message: error.text(),
                    });
                    if remove(ctx, local_id).await.is_err() {
                        sent.insert(reference_id.clone());
                    }
                } else if ctx.is_active(&token) {
                    ctx.emit(Event::TimelineAppended {
                        token: token.clone(),
                        messages: timeline(&echo, &ctx.own_id()),
                    });
                }
                ctx.refresh_rooms.notify_one();
            }
            Ok(None) => {
                if remove(ctx, local_id).await.is_err() {
                    sent.insert(reference_id.clone());
                }
            }
            Err(error) if error.is_transient() => {
                let _error_reported = set_state(ctx, local_id, OutboxState::Pending).await;
                emit_outbox(ctx, &token).await;
                ctx.handle_error(error);
                return Some(Retry);
            }
            Err(ApiError::Unauthorized) => {
                let _error_reported = set_state(ctx, local_id, OutboxState::Pending).await;
                ctx.handle_error(ApiError::Unauthorized);
                blocked.insert(token.clone());
            }
            Err(error) => {
                let _error_reported = set_state(ctx, local_id, OutboxState::Failed).await;
                ctx.emit(Event::Error {
                    message: tr("The message could not be sent: {error}")
                        .arg("error", error.text()),
                });
            }
        }
        emit_outbox(ctx, &token).await;
    }
    (!blocked.is_empty()).then_some(Retry)
}

// A failed attempt may still have reached the server (timeout after the request was
// sent). Talk does not deduplicate by reference id, so before repeating a send the
// newest messages are searched for it. Requests arriving at the same moment remain a
// gap.
const DELIVERY_CHECK_LIMIT: u32 = 100;

async fn delivered_earlier(
    ctx: &Ctx,
    token: &str,
    reference_id: &str,
    attempts: i64,
) -> Result<Option<Message>, ApiError> {
    if attempts == 0 {
        return Ok(None);
    }
    match ctx
        .client
        .chat_history(token, None, DELIVERY_CHECK_LIMIT)
        .await?
    {
        Fetch::Data(page) => Ok(page
            .messages
            .into_iter()
            .find(|m| m.reference_id == reference_id)),
        Fetch::NotModified => Ok(None),
    }
}

async fn remove(ctx: &Ctx, local_id: i64) -> Result<(), ()> {
    ctx.store
        .write(move |db| db.remove_from_outbox(local_id))
        .await
        .map_err(|error| {
            ctx.emit(Event::Error {
                message: error.text(),
            });
        })
}

async fn set_state(ctx: &Ctx, local_id: i64, state: OutboxState) -> Result<(), ()> {
    ctx.store
        .write(move |db| db.set_outbox_state(local_id, state))
        .await
        .map_err(|error| {
            ctx.emit(Event::Error {
                message: error.text(),
            });
        })
}
