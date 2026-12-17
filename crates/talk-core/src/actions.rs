// Changes to existing messages and the read marker. Reactions, edits and deletions
// come back as system messages through the long poll of the open chat, which updates
// the timeline; only failures are reported here.
use std::sync::Arc;

use talk_api::ApiError;
use tokio::sync::mpsc;

use crate::context::Ctx;
use crate::messages::{Event, MentionView, SearchHitView, SearchResults};
use crate::sync::rooms;
use crate::view::{NotificationLevel, Presence, mention_markup};

// Changes are sent one after another: two clicks on the same reaction, or a read
// marker followed by "mark as unread", must reach the server in the order given.
pub(crate) enum Action {
    SetReaction {
        token: String,
        message_id: i64,
        emoji: String,
        add: bool,
    },
    Edit {
        token: String,
        message_id: i64,
        text: String,
    },
    Delete {
        token: String,
        message_id: i64,
    },
    MarkRead {
        token: String,
        message_id: i64,
    },
    MarkUnread {
        token: String,
    },
    SetNotificationLevel {
        token: String,
        level: NotificationLevel,
    },
    // Status requests run in order: the last answer is the server's current state.
    LoadOwnStatus,
    SetStatus(Presence),
}

pub(crate) async fn run(ctx: Arc<Ctx>, mut actions: mpsc::UnboundedReceiver<Action>) {
    while let Some(action) = actions.recv().await {
        match action {
            Action::SetReaction {
                token,
                message_id,
                emoji,
                add,
            } => set_reaction(&ctx, &token, message_id, &emoji, add).await,
            Action::Edit {
                token,
                message_id,
                text,
            } => edit(&ctx, &token, message_id, &text).await,
            Action::Delete { token, message_id } => {
                if let Err(error) = ctx.client.delete_message(&token, message_id).await {
                    fail(&ctx, "Die Nachricht konnte nicht gelöscht werden", error);
                }
            }
            // Failures are retried by the room sync, which pushes local markers.
            Action::MarkRead { token, message_id } => {
                if ctx.client.mark_read(&token, message_id).await.is_err() {
                    ctx.refresh_rooms.notify_one();
                }
            }
            Action::MarkUnread { token } => mark_unread(&ctx, token).await,
            Action::SetNotificationLevel { token, level } => {
                set_notification_level(&ctx, token, level).await;
            }
            Action::LoadOwnStatus => own_status(&ctx).await,
            Action::SetStatus(presence) => set_status(&ctx, presence).await,
        }
    }
}

async fn set_reaction(ctx: &Ctx, token: &str, message_id: i64, emoji: &str, add: bool) {
    let result = if add {
        ctx.client.add_reaction(token, message_id, emoji).await
    } else {
        ctx.client.remove_reaction(token, message_id, emoji).await
    };
    if let Err(error) = result {
        fail(ctx, "Die Reaktion konnte nicht gespeichert werden", error);
    }
}

async fn edit(ctx: &Ctx, token: &str, message_id: i64, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        ctx.emit(Event::Error {
            message: "Eine Nachricht kann nicht leer sein. Zum Entfernen „Löschen“ verwenden."
                .to_owned(),
        });
        return;
    }
    if let Err(error) = ctx.client.edit_message(token, message_id, text).await {
        fail(ctx, "Die Nachricht konnte nicht bearbeitet werden", error);
    }
}

async fn mark_unread(ctx: &Ctx, token: String) {
    // Before the request: a room sync in between must not push the old marker again.
    let room = token.clone();
    if let Err(error) = ctx
        .store
        .write(move |db| db.reset_local_read_marker(&room))
        .await
    {
        ctx.emit(Event::Error {
            message: error.to_string(),
        });
        return;
    }
    let room = match ctx.client.mark_unread(&token).await {
        Ok(room) => room,
        Err(error) => {
            fail(
                ctx,
                "Die Unterhaltung konnte nicht als ungelesen markiert werden",
                error,
            );
            return;
        }
    };
    if let Err(error) = ctx.store.write(move |db| db.upsert_rooms(&[room])).await {
        ctx.emit(Event::Error {
            message: error.to_string(),
        });
    }
    rooms::emit_rooms(ctx).await;
}

async fn set_notification_level(ctx: &Ctx, token: String, level: NotificationLevel) {
    if let Err(error) = ctx
        .client
        .set_notification_level(&token, level.as_api())
        .await
    {
        fail(
            ctx,
            "Die Benachrichtigungen konnten nicht umgestellt werden",
            error,
        );
        return;
    }
    let room = match ctx.client.room(&token).await {
        Ok(room) => room,
        // Saved on the server; the next room sync shows it.
        Err(error) => {
            tracing::debug!(%error, "Raum nach Umstellung nicht abrufbar");
            return;
        }
    };
    if let Err(error) = ctx.store.write(move |db| db.upsert_rooms(&[room])).await {
        ctx.emit(Event::Error {
            message: error.to_string(),
        });
    }
    rooms::emit_rooms(ctx).await;
}

async fn own_status(ctx: &Ctx) {
    match ctx.client.user_status().await {
        Ok(status) => ctx.emit(Event::OwnStatus(
            status.and_then(|s| Presence::from_api(&s.status)),
        )),
        Err(error) => {
            tracing::debug!(%error, "Eigener Status nicht abrufbar");
            if matches!(error, ApiError::Unauthorized) {
                ctx.handle_error(ApiError::Unauthorized);
            }
            ctx.emit(Event::OwnStatus(None));
        }
    }
}

async fn set_status(ctx: &Ctx, presence: Presence) {
    match ctx.client.set_user_status(presence.as_api()).await {
        Ok(status) => ctx.emit(Event::OwnStatus(Presence::from_api(&status.status))),
        Err(error) => {
            fail(ctx, "Der Status konnte nicht gesetzt werden", error);
            // The UI shows what the server has, not the failed choice.
            own_status(ctx).await;
        }
    }
}

fn fail(ctx: &Ctx, what: &str, error: ApiError) {
    let message = format!("{what}: {error}");
    if matches!(error, ApiError::Unauthorized) {
        ctx.handle_error(ApiError::Unauthorized);
    }
    ctx.emit(Event::Error { message });
}

// Short list for the popup under the composer; typing more narrows it down.
const MENTION_LIMIT: u32 = 8;
// Hits per page of the message search.
const SEARCH_PAGE: u32 = 25;

pub(crate) async fn search_messages(ctx: Arc<Ctx>, query: String, cursor: Option<String>) {
    let result = match ctx
        .client
        .search_messages(&query, cursor.as_deref(), SEARCH_PAGE)
        .await
    {
        Ok(page) => Ok(SearchResults {
            hits: page
                .hits
                .into_iter()
                .map(|hit| SearchHitView {
                    token: hit.token,
                    message_id: hit.message_id,
                    title: hit.title,
                    text: hit.text,
                    timestamp: hit.timestamp,
                })
                .collect(),
            next_cursor: page.cursor,
        }),
        Err(error) => {
            tracing::warn!(%error, "Nachrichtensuche fehlgeschlagen");
            if matches!(error, ApiError::Unauthorized) {
                ctx.handle_error(ApiError::Unauthorized);
            }
            Err(error.to_string())
        }
    };
    ctx.emit(Event::MessagesFound {
        query,
        cursor,
        result,
    });
}

pub(crate) async fn search_mentions(ctx: Arc<Ctx>, token: String, query: String) {
    let suggestions = match ctx
        .client
        .mention_suggestions(&token, &query, MENTION_LIMIT)
        .await
    {
        Ok(found) => found
            .into_iter()
            .filter_map(|entry| {
                let id = entry.mention_id.as_deref().unwrap_or(&entry.id);
                Some(MentionView {
                    markup: mention_markup(id)?,
                    id: id.to_owned(),
                    label: entry.label,
                    detail: entry.details,
                })
            })
            .collect(),
        Err(error) => {
            tracing::warn!(%error, "Erwähnungsvorschläge nicht abrufbar");
            if matches!(error, ApiError::Unauthorized) {
                ctx.handle_error(ApiError::Unauthorized);
            }
            Vec::new()
        }
    };
    ctx.emit(Event::MentionsFound {
        token,
        query,
        suggestions,
    });
}

// Bytes of previews kept in the encrypted cache. [Assumption: enough for a few hundred
// chat images, not taken from a source.]
const PREVIEW_BUDGET: i64 = 50 * 1024 * 1024;

pub(crate) async fn load_preview(ctx: Arc<Ctx>, file_id: String, etag: String, size: u32) {
    let now = unix_now();
    let key = (file_id.clone(), etag.clone());
    let cached = ctx
        .store
        .write(move |db| db.preview(&key.0, size, &key.1, now))
        .await;
    let data = match cached {
        Ok(Some(data)) => data,
        Ok(None) | Err(_) => {
            if let Err(error) = &cached {
                tracing::warn!(%error, "Vorschau-Cache nicht lesbar");
            }
            match ctx.client.file_preview(&file_id, size).await {
                Ok(data) => {
                    let (id, tag, copy) = (file_id.clone(), etag.clone(), data.clone());
                    let stored = ctx
                        .store
                        .write(move |db| {
                            db.store_preview(&id, size, &tag, &copy, now, PREVIEW_BUDGET)
                        })
                        .await;
                    if let Err(error) = stored {
                        tracing::warn!(%error, "Vorschau nicht gespeichert");
                    }
                    data
                }
                Err(error) => {
                    tracing::warn!(%error, "Vorschau nicht abrufbar");
                    if matches!(error, ApiError::Unauthorized) {
                        ctx.handle_error(ApiError::Unauthorized);
                    }
                    ctx.emit(Event::PreviewFailed { file_id, etag });
                    return;
                }
            }
        }
    };
    ctx.emit(Event::PreviewLoaded {
        file_id,
        etag,
        size,
        data: Arc::new(data),
    });
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}
