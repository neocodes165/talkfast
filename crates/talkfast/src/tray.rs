// Tray icon (StatusNotifierItem, shown by KDE and by GNOME with the AppIndicator
// extension) and the unread count on the launcher icon (Unity LauncherEntry, read by
// KDE's task manager and common docks). Without a tray host the app still runs; the
// window comes back by starting TalkFast again.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use gtk::gio;
use gtk::glib;
use ksni::blocking::TrayMethods;

use crate::i18n::{gettext, ngettext_f};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Toggle,
    Show,
    Quit,
    // Whether a tray host shows the icon; without one, hiding the window would leave
    // the app unreachable.
    Available(bool),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unread {
    pub messages: u32,
    pub mentioned: bool,
}

struct TalkTray {
    unread: Unread,
    actions: async_channel::Sender<TrayAction>,
    online: Arc<AtomicBool>,
}

impl TalkTray {
    fn send(&self, action: TrayAction) {
        // Fails only while the app shuts down.
        let _app_closed = self.actions.try_send(action);
    }
}

impl ksni::Tray for TalkTray {
    fn id(&self) -> String {
        crate::APP_ID.to_owned()
    }

    fn title(&self) -> String {
        "TalkFast".to_owned()
    }

    fn icon_name(&self) -> String {
        "internet-chat".to_owned()
    }

    // Mentions ask for attention; the tooltip states the count in words.
    fn status(&self) -> ksni::Status {
        if self.unread.mentioned {
            ksni::Status::NeedsAttention
        } else {
            ksni::Status::Active
        }
    }

    fn attention_icon_name(&self) -> String {
        "internet-chat".to_owned()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "TalkFast".to_owned(),
            description: describe(self.unread),
            ..Default::default()
        }
    }

    // Called during registration when no host runs yet, and whenever the host goes away
    // (e.g. plasmashell restarts). The service stays up and registers when one appears.
    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        tracing::info!(?reason, "Kein Tray-Host verfügbar");
        self.online.store(false, Ordering::SeqCst);
        self.send(TrayAction::Available(false));
        true
    }

    fn watcher_online(&self) {
        self.online.store(true, Ordering::SeqCst);
        self.send(TrayAction::Available(true));
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(TrayAction::Toggle);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        vec![
            StandardItem {
                label: gettext("Show TalkFast"),
                activate: Box::new(|tray: &mut Self| tray.send(TrayAction::Show)),
                ..Default::default()
            }
            .into(),
            ksni::MenuItem::Separator,
            StandardItem {
                label: gettext("Quit"),
                icon_name: "application-exit".to_owned(),
                activate: Box::new(|tray: &mut Self| tray.send(TrayAction::Quit)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

pub fn describe(unread: Unread) -> String {
    if unread.messages == 0 {
        return gettext("No unread messages");
    }
    let count = unread.messages.to_string();
    if unread.mentioned {
        ngettext_f(
            "{count} unread message, you were mentioned",
            "{count} unread messages, you were mentioned",
            unread.messages,
            &[("count", &count)],
        )
    } else {
        ngettext_f(
            "{count} unread message",
            "{count} unread messages",
            unread.messages,
            &[("count", &count)],
        )
    }
}

pub struct Tray {
    updates: mpsc::Sender<Unread>,
    last: std::cell::Cell<Unread>,
    connection: Option<gio::DBusConnection>,
}

impl Tray {
    // Registration talks to D-Bus and blocks, so it runs on its own thread and never
    // delays the first frame.
    pub fn start(
        actions: async_channel::Sender<TrayAction>,
        connection: Option<gio::DBusConnection>,
    ) -> Self {
        let (updates, received) = mpsc::channel::<Unread>();
        let spawned = std::thread::Builder::new()
            .name("tray".to_owned())
            .spawn(move || {
                let online = Arc::new(AtomicBool::new(true));
                let tray = TalkTray {
                    unread: Unread::default(),
                    actions: actions.clone(),
                    online: online.clone(),
                };
                // Assumed available: when the panel starts after TalkFast (autostart),
                // ksni waits for the watcher instead of failing.
                let handle = match tray.assume_sni_available(true).spawn() {
                    Ok(handle) => handle,
                    Err(error) => {
                        tracing::info!(%error, "Kein Tray verfügbar");
                        let _app_closed = actions.try_send(TrayAction::Available(false));
                        return;
                    }
                };
                let _app_closed =
                    actions.try_send(TrayAction::Available(online.load(Ordering::SeqCst)));
                while let Ok(unread) = received.recv() {
                    handle.update(|tray| tray.unread = unread);
                }
                handle.shutdown().wait();
            });
        if let Err(error) = spawned {
            tracing::warn!(%error, "Tray-Thread nicht gestartet");
        }
        Self {
            updates,
            last: std::cell::Cell::new(Unread::default()),
            connection,
        }
    }

    pub fn set_unread(&self, unread: Unread) {
        if self.last.replace(unread) == unread {
            return;
        }
        // Fails when there is no tray; the launcher count is still updated.
        let _no_tray = self.updates.send(unread);
        self.update_launcher(unread);
    }

    fn update_launcher(&self, unread: Unread) {
        let Some(connection) = &self.connection else {
            return;
        };
        let parameters = launcher_parameters(unread);
        if let Err(error) = connection.emit_signal(
            None,
            "/com/nbarby/TalkFast/LauncherEntry",
            "com.canonical.Unity.LauncherEntry",
            "Update",
            Some(&parameters),
        ) {
            tracing::debug!(%error, "Zähler am Starter nicht gesetzt");
        }
    }
}

// Arguments of com.canonical.Unity.LauncherEntry.Update, signature (sa{sv}).
fn launcher_parameters(unread: Unread) -> glib::Variant {
    let properties = glib::VariantDict::new(None);
    properties.insert("count", i64::from(unread.messages));
    properties.insert("count-visible", unread.messages > 0);
    properties.insert("urgent", unread.mentioned);
    // (sa{sv}): built from parts, a Rust tuple would wrap the dict as a variant.
    glib::Variant::tuple_from_iter([
        glib::variant::ToVariant::to_variant(&format!("application://{}.desktop", crate::APP_ID)),
        properties.end(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_update_has_the_unity_signature() {
        let parameters = launcher_parameters(Unread {
            messages: 3,
            mentioned: true,
        });
        assert_eq!(parameters.type_().as_str(), "(sa{sv})");
    }
}
