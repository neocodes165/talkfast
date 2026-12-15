use std::collections::HashSet;
use std::sync::Arc;

use talk_api::{ApiError, OutgoingMessage};
use talk_store::OutboxState;

use crate::backoff::Backoff;
use crate::context::{Ctx, Flow};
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
            message: error.to_string(),
        });
    }
    let mut backoff = Backoff::new(ctx.intervals.backoff_min, ctx.intervals.backoff_max);
    // Entries the server accepted but the cache failed to remove; never sent twice
    // while the app runs.
    let mut sent = HashSet::new();
    loop {
        match send_pending(&ctx, &mut sent).await {
            Some(Flow::Stop) => return,
            Some(Flow::Retry) => {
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

// None when the queue is empty or only holds failed entries.
async fn send_pending(ctx: &Ctx, sent: &mut HashSet<i64>) -> Option<Flow> {
    let entries = match ctx.store.read(|db| db.outbox(None)).await {
        Ok(entries) => entries,
        Err(error) => {
            ctx.emit(Event::Error {
                message: error.to_string(),
            });
            return Some(Flow::Retry);
        }
    };
    let pending: Vec<_> = entries
        .into_iter()
        .filter(|e| e.state == OutboxState::Pending && !sent.contains(&e.local_id))
        .collect();
    for entry in pending {
        let token = entry.room_token.clone();
        let local_id = entry.local_id;
        if set_state(ctx, local_id, OutboxState::Sending)
            .await
            .is_err()
        {
            return Some(Flow::Retry);
        }
        emit_outbox(ctx, &token).await;
        let outgoing = OutgoingMessage {
            message: entry.message,
            reply_to: entry.reply_to,
            reference_id: entry.reference_id,
            silent: entry.silent,
        };
        match ctx.client.send_message(&token, &outgoing).await {
            Ok(Some(message)) => {
                sent.insert(local_id);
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
                        message: error.to_string(),
                    });
                    let _failure_reported = remove(ctx, local_id).await;
                } else if ctx.is_active(&token) {
                    ctx.emit(Event::TimelineAppended {
                        token: token.clone(),
                        messages: timeline(&echo, &ctx.own_id()),
                    });
                }
                ctx.refresh_rooms.notify_one();
            }
            Ok(None) => {
                sent.insert(local_id);
                let _failure_reported = remove(ctx, local_id).await;
            }
            Err(error) if error.is_transient() => {
                let _error_reported = set_state(ctx, local_id, OutboxState::Pending).await;
                emit_outbox(ctx, &token).await;
                return Some(ctx.handle_error(error));
            }
            Err(ApiError::Unauthorized) => {
                let _error_reported = set_state(ctx, local_id, OutboxState::Pending).await;
                return Some(ctx.handle_error(ApiError::Unauthorized));
            }
            Err(error) => {
                let _error_reported = set_state(ctx, local_id, OutboxState::Failed).await;
                ctx.emit(Event::Error {
                    message: format!("Nachricht konnte nicht gesendet werden: {error}"),
                });
            }
        }
        emit_outbox(ctx, &token).await;
    }
    None
}

async fn remove(ctx: &Ctx, local_id: i64) -> Result<(), ()> {
    ctx.store
        .write(move |db| db.remove_from_outbox(local_id))
        .await
        .map_err(|error| {
            ctx.emit(Event::Error {
                message: error.to_string(),
            });
        })
}

async fn set_state(ctx: &Ctx, local_id: i64, state: OutboxState) -> Result<(), ()> {
    ctx.store
        .write(move |db| db.set_outbox_state(local_id, state))
        .await
        .map_err(|error| {
            ctx.emit(Event::Error {
                message: error.to_string(),
            });
        })
}
