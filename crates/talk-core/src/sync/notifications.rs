use std::collections::BTreeSet;
use std::sync::Arc;

use talk_api::{ApiError, Fetch, Notification, NotificationsPage};

use crate::backoff::Backoff;
use crate::context::Ctx;
use crate::messages::{Event, NotificationView};

// Highest notification id already handed to the UI; survives restarts.
const SEEN_KEY: &str = "notifications_seen";
const TALK_APP: &str = "spreed";

// Polls the notifications app. New Talk notifications go to the UI once; ones that
// disappeared on the server (read here or elsewhere) are withdrawn.
pub(crate) async fn run(ctx: Arc<Ctx>) {
    let mut backoff = Backoff::new(ctx.intervals.backoff_min, ctx.intervals.backoff_max);
    let mut etag: Option<String> = None;
    let mut seen: Option<i64> = match ctx.store.read(|db| db.meta(SEEN_KEY)).await {
        Ok(value) => value.and_then(|v| v.parse().ok()),
        Err(error) => {
            ctx.report_once(error.to_string());
            None
        }
    };
    let mut current: BTreeSet<i64> = BTreeSet::new();
    loop {
        let wait = match ctx.client.notifications(etag.as_deref()).await {
            Ok(Fetch::NotModified) => {
                backoff.reset();
                ctx.notification_interval()
            }
            // Without the notifications app (204, or 404 when it is not installed)
            // the chat works as usual; only the hourly check remains.
            Ok(Fetch::Data(NotificationsPage::Unavailable)) | Err(ApiError::NotFound) => {
                backoff.reset();
                etag = None;
                withdraw_all(&ctx, &mut current);
                ctx.intervals.notifications_unavailable
            }
            Ok(Fetch::Data(NotificationsPage::Items {
                notifications,
                etag: new_etag,
                user_status,
            })) => {
                backoff.reset();
                etag = new_etag;
                let dnd = user_status.as_deref() == Some("dnd");
                apply(&ctx, &notifications, dnd, &mut seen, &mut current).await;
                ctx.notification_interval()
            }
            // Rooms and chat report the connection state; a failing notifications
            // endpoint must not mark a working chat as offline. A 401 starts the login
            // check, which ends the session if the app password is gone.
            Err(ApiError::Unauthorized) => {
                ctx.handle_error(ApiError::Unauthorized);
                backoff.next()
            }
            Err(error) if error.is_transient() => backoff.next(),
            Err(error) => {
                ctx.report_once(error.to_string());
                backoff.next()
            }
        };
        // notify_push wakes the poll early when a notification changed.
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = ctx.notifications_wake.notified() => {}
        }
    }
}

async fn apply(
    ctx: &Ctx,
    notifications: &[Notification],
    dnd: bool,
    seen: &mut Option<i64>,
    current: &mut BTreeSet<i64>,
) {
    let talk: Vec<&Notification> = notifications.iter().filter(|n| n.app == TALK_APP).collect();
    let ids: BTreeSet<i64> = talk.iter().map(|n| n.notification_id).collect();
    // Every Talk notification that disappears is withdrawn, also ones shown by an
    // earlier run of the app; withdrawing an unknown one is harmless.
    let gone: Vec<i64> = current.difference(&ids).copied().collect();
    if !gone.is_empty() {
        ctx.emit(Event::NotificationsWithdrawn(gone));
    }
    current.clone_from(&ids);
    let newest = ids.last().copied();
    // First run on this cache: existing notifications are already reflected in the
    // unread counters and are not shown again.
    let Some(threshold) = *seen else {
        *seen = Some(newest.unwrap_or(0));
        remember(ctx, *seen).await;
        return;
    };
    let fresh: Vec<NotificationView> = talk
        .iter()
        .filter(|n| n.notification_id > threshold && n.should_notify != Some(false))
        .map(|n| view(n))
        .collect();
    if let Some(newest) = newest.filter(|&id| id > threshold) {
        *seen = Some(newest);
        remember(ctx, *seen).await;
    }
    // Do not disturb: kept as seen, but not shown.
    if !fresh.is_empty() && !dnd {
        ctx.emit(Event::Notifications(fresh));
    }
}

fn withdraw_all(ctx: &Ctx, current: &mut BTreeSet<i64>) {
    if !current.is_empty() {
        ctx.emit(Event::NotificationsWithdrawn(
            std::mem::take(current).into_iter().collect(),
        ));
    }
}

async fn remember(ctx: &Ctx, seen: Option<i64>) {
    let value = seen.unwrap_or(0).to_string();
    if let Err(error) = ctx
        .store
        .write(move |db| db.set_meta(SEEN_KEY, &value))
        .await
    {
        ctx.report_once(error.to_string());
    }
}

// Talk notifications reference their room as "<token>" or "<token>/<message id>".
fn view(notification: &Notification) -> NotificationView {
    let token = notification
        .object_id
        .split('/')
        .next()
        .filter(|t| !t.is_empty())
        .map(str::to_owned);
    NotificationView {
        id: notification.notification_id,
        token,
        title: notification.subject.clone(),
        body: notification.message.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notification(object_id: &str) -> Notification {
        serde_json::from_value(serde_json::json!({
            "notification_id": 7, "app": "spreed", "user": "alice",
            "datetime": "2026-12-15T14:20:30+00:00", "object_type": "chat",
            "object_id": object_id, "subject": "Bob sent you a private message",
            "message": "Hallo"
        }))
        .unwrap()
    }

    #[test]
    fn room_token_comes_from_the_object_id() {
        assert_eq!(
            view(&notification("hxaz6qg9/89")).token.as_deref(),
            Some("hxaz6qg9")
        );
        assert_eq!(
            view(&notification("hxaz6qg9")).token.as_deref(),
            Some("hxaz6qg9")
        );
        assert_eq!(view(&notification("")).token, None);
    }
}
