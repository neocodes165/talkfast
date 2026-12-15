use std::cell::RefCell;
use std::collections::HashMap;

use adw::prelude::*;
use gtk::gio;
use talk_core::NotificationView;

use crate::i18n::ngettext_f;

// More notifications at once (e.g. after a long time offline) are summarised.
const MAX_SINGLE: usize = 3;
const SUMMARY_ID: &str = "talk-summary";

// Desktop notifications through GApplication: the notification portal inside
// Flatpak, otherwise org.freedesktop.Notifications.
#[derive(Default)]
pub struct Notifier {
    // Shown server notification id -> room token.
    shown: RefCell<HashMap<i64, Option<String>>>,
}

fn desktop_id(id: i64) -> String {
    format!("talk-{id}")
}

impl Notifier {
    pub fn show(&self, app: &gio::Application, items: Vec<NotificationView>) {
        if items.len() > MAX_SINGLE {
            let count = items.len().to_string();
            let notification = gio::Notification::new(&ngettext_f(
                "{count} new notification",
                "{count} new notifications",
                u32::try_from(items.len()).unwrap_or(u32::MAX),
                &[("count", &count)],
            ));
            app.send_notification(Some(SUMMARY_ID), &notification);
        } else {
            for item in &items {
                let notification = gio::Notification::new(&item.title);
                if !item.body.is_empty() {
                    notification.set_body(Some(&item.body));
                }
                if let Some(token) = &item.token {
                    notification.set_default_action_and_target_value(
                        "app.open-room",
                        Some(&token.to_variant()),
                    );
                }
                app.send_notification(Some(&desktop_id(item.id)), &notification);
            }
        }
        let mut shown = self.shown.borrow_mut();
        shown.extend(items.into_iter().map(|item| (item.id, item.token)));
    }

    // Ids from earlier runs of the app are withdrawn too; GIO ignores unknown ones.
    pub fn withdraw(&self, app: &gio::Application, ids: &[i64]) {
        let mut shown = self.shown.borrow_mut();
        for id in ids {
            shown.remove(id);
            app.withdraw_notification(&desktop_id(*id));
        }
        if shown.is_empty() {
            app.withdraw_notification(SUMMARY_ID);
        }
    }

    // The user opened the room; its notifications are dealt with.
    pub fn withdraw_room(&self, app: &gio::Application, token: &str) {
        let ids: Vec<i64> = self
            .shown
            .borrow()
            .iter()
            .filter(|(_, room)| room.as_deref() == Some(token))
            .map(|(id, _)| *id)
            .collect();
        self.withdraw(app, &ids);
    }

    pub fn withdraw_all(&self, app: &gio::Application) {
        let ids: Vec<i64> = self.shown.borrow().keys().copied().collect();
        self.withdraw(app, &ids);
        app.withdraw_notification(SUMMARY_ID);
    }
}
