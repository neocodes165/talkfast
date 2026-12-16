// Starting conversations: people search, one-to-one and group creation.
use std::sync::Arc;

use talk_api::{ApiError, Person};

use crate::context::Ctx;
use crate::messages::{Event, NewChat, PersonView, ServerFeatures};
use crate::sync::rooms;

// Enough for a dialog list; narrower searches find the rest.
const SEARCH_LIMIT: u32 = 20;
const GROUP_NAME_MAX_CHARS: usize = 255;

pub(crate) async fn search(ctx: Arc<Ctx>, query: String, include_groups: bool) {
    let result = ctx
        .client
        .search_people(query.trim(), include_groups, SEARCH_LIMIT)
        .await
        .map(|people| {
            let own_id = ctx.own_id();
            people
                .into_iter()
                // Users can not start a conversation with themselves this way; the
                // note-to-self conversation has its own endpoint.
                .filter(|p| !(p.source == "users" && p.id == own_id))
                .map(person_view)
                .collect()
        })
        .map_err(|error| {
            check_login_on_401(&ctx, &error);
            error.to_string()
        });
    ctx.emit(Event::PeopleFound { query, result });
}

pub(crate) async fn server_features(ctx: Arc<Ctx>) {
    match ctx.client.capabilities().await {
        Ok(capabilities) => {
            let Some(spreed) = capabilities.spreed else {
                return;
            };
            let defaults = ServerFeatures::default();
            ctx.emit(Event::ServerFeatures(ServerFeatures {
                // Unknown on old servers: groups stay allowed, the server decides.
                can_create_groups: spreed
                    .config
                    .conversations
                    .can_create
                    .unwrap_or(defaults.can_create_groups),
                reactions: spreed.has("reactions"),
                edit_messages: spreed.has("edit-messages"),
                delete_messages_unlimited: spreed.has("delete-messages-unlimited"),
                mark_unread: spreed.has("chat-unread"),
            }));
        }
        Err(error) => tracing::debug!(%error, "Capabilities nicht abrufbar"),
    }
}

pub(crate) async fn create(ctx: Arc<Ctx>, chat: NewChat) {
    let created = match &chat {
        NewChat::OneToOne { user_id } => ctx.client.create_one_to_one(user_id).await,
        NewChat::Group { name, .. } => {
            let name = name.trim();
            if name.is_empty() || name.chars().count() > GROUP_NAME_MAX_CHARS {
                ctx.emit(Event::ChatCreationFailed {
                    message: format!(
                        "Der Gruppenname muss 1 bis {GROUP_NAME_MAX_CHARS} Zeichen lang sein."
                    ),
                });
                return;
            }
            ctx.client.create_group(name).await
        }
    };
    let room = match created {
        Ok(room) => room,
        Err(error) => {
            let message = match (&chat, &error) {
                (NewChat::OneToOne { .. }, ApiError::NotFound) => {
                    "Die Person wurde auf dem Server nicht gefunden.".to_owned()
                }
                _ => error.to_string(),
            };
            check_login_on_401(&ctx, &error);
            ctx.emit(Event::ChatCreationFailed { message });
            return;
        }
    };
    let token = room.token.clone();
    let mut not_added = Vec::new();
    if let NewChat::Group { members, .. } = &chat {
        // One request per member: the Talk API adds participants one at a time.
        for member in members {
            match ctx
                .client
                .add_participant(&token, &member.id, &member.source)
                .await
            {
                Ok(()) => {}
                // The login check takes over; the room sync shows the group if the
                // login is still valid.
                Err(ApiError::Unauthorized) => {
                    ctx.handle_error(ApiError::Unauthorized);
                    return;
                }
                Err(error) => {
                    tracing::warn!(%error, source = %member.source, "Teilnehmer nicht hinzugefügt");
                    not_added.push(member.label.clone());
                }
            }
        }
    }
    let stored = ctx.store.write(move |db| db.upsert_rooms(&[room])).await;
    if let Err(error) = stored {
        // The room list sync brings the room in anyway.
        tracing::warn!(%error, "Neue Unterhaltung nicht im Cache gespeichert");
    }
    rooms::emit_rooms(&ctx).await;
    ctx.refresh_rooms.notify_one();
    ctx.emit(Event::ChatCreated { token, not_added });
}

fn person_view(person: Person) -> PersonView {
    PersonView {
        detail: person
            .share_with_display_name_unique
            .filter(|unique| !unique.is_empty() && *unique != person.id),
        id: person.id,
        label: person.label,
        source: person.source,
    }
}

// The dialog shows every error itself; only a 401 also needs the login check.
fn check_login_on_401(ctx: &Ctx, error: &ApiError) {
    if matches!(error, ApiError::Unauthorized) {
        ctx.handle_error(ApiError::Unauthorized);
    }
}
