use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use talk_core::{Command, ConnectionState, Event, NotificationLevel, Presence, ServerFeatures};

use crate::chat::{self, ChatView};
use crate::i18n::{core_text, gettext, gettext_f};
use crate::login::LoginPage;
use crate::metrics::{self, Mode};
use crate::new_chat::NewChatDialog;
use crate::notify::Notifier;
use crate::rooms::{RoomList, unread_subtitle};
use crate::search::SearchDialog;
use crate::settings;
use crate::switcher::Switcher;
use crate::tray::Unread;

pub type Dispatch = Rc<dyn Fn(Command)>;

type UnreadListener = Box<dyn Fn(Unread)>;

pub struct Window {
    pub window: adw::ApplicationWindow,
    stack: gtk::Stack,
    toasts: adw::ToastOverlay,
    banner: adw::Banner,
    split: adw::NavigationSplitView,
    keyring: adw::StatusPage,
    login: Rc<LoginPage>,
    rooms: Rc<RoomList>,
    chat: Rc<ChatView>,
    notifier: Rc<Notifier>,
    dispatch: Dispatch,
    new_chat: RefCell<Option<Rc<NewChatDialog>>>,
    switcher: RefCell<Option<Rc<Switcher>>>,
    search: RefCell<Option<Rc<SearchDialog>>>,
    // From the ServerFeatures event; defaults until the server answers.
    features: Cell<ServerFeatures>,
    mark_unread: gio::SimpleAction,
    // State: the own status as the server reports it (`online`, `away`, ...).
    status: gio::SimpleAction,
    // State: the open conversation's level (`default`, `always`, `mentions`, `never`).
    notification_level: gio::SimpleAction,
    // Measurement mode: the startup frame was already reported.
    measured: std::cell::Cell<bool>,
    unread_listener: RefCell<Option<UnreadListener>>,
    // A tray host shows the icon; until it reports, closing quits.
    tray_available: Cell<bool>,
}

impl Window {
    pub fn new(app: &adw::Application, dispatch: Dispatch) -> Rc<Self> {
        let menu = gio::Menu::new();
        menu.append(Some(&gettext("New Chat")), Some("win.new-chat"));
        menu.append(Some(&gettext("Go to Conversation")), Some("win.go-to"));
        menu.append(Some(&gettext("Search Messages")), Some("win.search"));
        let statuses = gio::Menu::new();
        for (label, target) in [
            (gettext("Online"), "online"),
            (gettext("Away"), "away"),
            (gettext("Do not disturb"), "dnd"),
            (gettext("Invisible"), "invisible"),
        ] {
            statuses.append(Some(&label), Some(&format!("win.status::{target}")));
        }
        menu.append_submenu(Some(&gettext("Status")), &statuses);
        menu.append(Some(&gettext("Preferences")), Some("win.preferences"));
        menu.append(Some(&gettext("Keyboard Shortcuts")), Some("win.shortcuts"));
        menu.append(Some(&gettext("Log out")), Some("win.logout"));
        menu.append(Some(&gettext("Quit")), Some("app.quit"));

        let login = LoginPage::new(dispatch.clone());
        let chat = ChatView::new(dispatch.clone());
        let notifier = Rc::new(Notifier::default());
        let notification_level = gio::SimpleAction::new_stateful(
            "notification-level",
            Some(glib::VariantTy::STRING),
            &"".to_variant(),
        );
        let level_for_rooms = notification_level.clone();
        let chat_for_rooms = Rc::downgrade(&chat);
        let notifier_for_rooms = Rc::downgrade(&notifier);
        let app_for_rooms = app.downgrade();
        let split = adw::NavigationSplitView::builder()
            .min_sidebar_width(260.0)
            .build();
        let split_for_rooms = split.downgrade();
        let rooms = RoomList::new(
            move |room| {
                if let Some(chat) = chat_for_rooms.upgrade() {
                    chat.open(&room.token, &room.name, &unread_subtitle(room));
                }
                level_for_rooms.set_state(&level_name(room).to_variant());
                if let (Some(notifier), Some(app)) =
                    (notifier_for_rooms.upgrade(), app_for_rooms.upgrade())
                {
                    notifier.withdraw_room(app.upcast_ref(), &room.token);
                }
                if let Some(split) = split_for_rooms.upgrade() {
                    split.set_show_content(true);
                }
            },
            menu.upcast_ref(),
        );
        split.set_sidebar(Some(&rooms.page));
        split.set_content(Some(&chat.page));

        let banner = adw::Banner::new(&gettext(
            "No connection to the server. Saved messages are shown; new messages are sent once the connection is back.",
        ));
        let main = gtk::Box::new(gtk::Orientation::Vertical, 0);
        main.append(&banner);
        main.append(&split);
        split.set_vexpand(true);

        let keyring = adw::StatusPage::builder()
            .icon_name("dialog-password-symbolic")
            .title(gettext("No keyring available"))
            .build();
        let loading = gtk::Spinner::builder().spinning(true).build();

        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .build();
        stack.add_named(&loading, Some("loading"));
        stack.add_named(&keyring, Some("keyring"));
        stack.add_named(&login.root, Some("login"));
        stack.add_named(&main, Some("main"));

        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&stack));

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("TalkFast")
            .default_width(1000)
            .default_height(720)
            .width_request(360)
            .height_request(294)
            .content(&toasts)
            .build();
        let narrow = adw::Breakpoint::new(
            adw::BreakpointCondition::parse("max-width: 600sp").expect("valid condition"),
        );
        narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
        window.add_breakpoint(narrow);
        chat::install_actions(&chat, &window);

        let this = Rc::new(Self {
            window,
            stack,
            toasts,
            banner,
            split,
            keyring,
            login,
            rooms,
            chat,
            notifier,
            dispatch,
            new_chat: RefCell::new(None),
            switcher: RefCell::new(None),
            search: RefCell::new(None),
            features: Cell::new(ServerFeatures::default()),
            mark_unread: gio::SimpleAction::new("mark-unread", None),
            status: gio::SimpleAction::new_stateful(
                "status",
                Some(glib::VariantTy::STRING),
                &"".to_variant(),
            ),
            notification_level,
            measured: std::cell::Cell::new(false),
            unread_listener: RefCell::new(None),
            tray_available: Cell::new(false),
        });
        this.install_actions();
        this
    }

    fn install_actions(self: &Rc<Self>) {
        let logout = gio::SimpleAction::new("logout", None);
        let weak = Rc::downgrade(self);
        logout.connect_activate(move |_, _| {
            if let Some(window) = weak.upgrade() {
                window.confirm_logout();
            }
        });
        self.window.add_action(&logout);

        for (name, delta) in [("previous-room", -1), ("next-room", 1)] {
            let action = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                if let Some(window) = weak.upgrade()
                    && !window.dialog_open()
                {
                    window.rooms.activate_relative(delta);
                }
            });
            self.window.add_action(&action);
        }

        for (name, delta) in [("previous-unread", -1), ("next-unread", 1)] {
            let action = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                if let Some(window) = weak.upgrade()
                    && !window.dialog_open()
                {
                    window.rooms.activate_unread(delta);
                }
            });
            self.window.add_action(&action);
        }
        for (name, forward) in [("next-pane", true), ("previous-pane", false)] {
            let action = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                if let Some(window) = weak.upgrade() {
                    window.cycle_pane(forward);
                }
            });
            self.window.add_action(&action);
        }
        let focus_rooms = gio::SimpleAction::new("focus-rooms", None);
        let weak = Rc::downgrade(self);
        focus_rooms.connect_activate(move |_, _| {
            if let Some(window) = weak.upgrade() {
                window.show_rooms();
            }
        });
        self.window.add_action(&focus_rooms);
        let reply = gio::SimpleAction::new("reply-focused", None);
        let weak = Rc::downgrade(self);
        reply.connect_activate(move |_, _| {
            if let Some(window) = weak.upgrade()
                && !window.dialog_open()
                && !window.chat.reply_to_focused()
            {
                window.toast(&gettext(
                    "Move the focus to a message first, then press Ctrl+R.",
                ));
            }
        });
        self.window.add_action(&reply);
        let shortcuts = gio::SimpleAction::new("shortcuts", None);
        let weak = Rc::downgrade(self);
        shortcuts.connect_activate(move |_, _| {
            if let Some(window) = weak.upgrade()
                && window.window.visible_dialog().is_none()
            {
                crate::shortcuts::show(&window.window);
            }
        });
        self.window.add_action(&shortcuts);

        let new_chat = gio::SimpleAction::new("new-chat", None);
        let weak = Rc::downgrade(self);
        new_chat.connect_activate(move |_, _| {
            if let Some(window) = weak.upgrade() {
                window.open_new_chat();
            }
        });
        self.window.add_action(&new_chat);
        let go_to = gio::SimpleAction::new("go-to", None);
        let weak = Rc::downgrade(self);
        go_to.connect_activate(move |_, _| {
            if let Some(window) = weak.upgrade() {
                window.open_switcher();
            }
        });
        self.window.add_action(&go_to);
        let search = gio::SimpleAction::new("search", None);
        let weak = Rc::downgrade(self);
        search.connect_activate(move |_, _| {
            if let Some(window) = weak.upgrade() {
                window.open_search();
            }
        });
        self.window.add_action(&search);
        let weak = Rc::downgrade(self);
        self.chat.on_notice(move |text| {
            if let Some(window) = weak.upgrade() {
                window.toast(text);
            }
        });

        // The chat closes: while it is visible, the read marker would be set again.
        let weak = Rc::downgrade(self);
        self.mark_unread.connect_activate(move |_, _| {
            if let Some(window) = weak.upgrade()
                && let Some(token) = window.chat.token()
            {
                (window.dispatch)(Command::MarkUnread {
                    token: token.clone(),
                });
                window.chat.close();
                window.rooms.deselect(&token);
                window.split.set_show_content(false);
            }
        });
        self.window.add_action(&self.mark_unread);

        // The state only changes once the server confirms (OwnStatus, Rooms).
        let weak = Rc::downgrade(self);
        self.status.connect_change_state(move |_, value| {
            if let Some(window) = weak.upgrade()
                && let Some(presence) = value.and_then(|v| v.str()).and_then(Presence::from_api)
            {
                (window.dispatch)(Command::SetStatus(presence));
            }
        });
        self.window.add_action(&self.status);

        let weak = Rc::downgrade(self);
        self.notification_level
            .connect_change_state(move |_, value| {
                if let Some(window) = weak.upgrade()
                    && let Some(token) = window.chat.token()
                    && let Some(level) = value.and_then(|v| v.str()).and_then(level_from_name)
                {
                    (window.dispatch)(Command::SetNotificationLevel { token, level });
                }
            });
        self.window.add_action(&self.notification_level);

        let preferences = gio::SimpleAction::new("preferences", None);
        let weak = Rc::downgrade(self);
        preferences.connect_activate(move |_, _| {
            if let Some(window) = weak.upgrade() {
                let toasts = Rc::downgrade(&window);
                settings::show_preferences(&window.window, move |message| {
                    if let Some(window) = toasts.upgrade() {
                        window.toast(message);
                    }
                });
            }
        });
        self.window.add_action(&preferences);

        // With a tray, closing hides the window: the app keeps running and shows
        // notifications; the first time, a dialog explains this. Without one, it quits.
        let weak = Rc::downgrade(self);
        self.window.connect_close_request(move |window| {
            let Some(this) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if !this.tray_available.get() {
                if let Some(app) = window.application() {
                    app.quit();
                }
                return glib::Propagation::Stop;
            }
            if settings::close_hint_shown() {
                window.set_visible(false);
            } else {
                this.explain_background();
            }
            glib::Propagation::Stop
        });

        // Read markers wait until the window is focused again.
        let weak = Rc::downgrade(self);
        self.window.connect_is_active_notify(move |_| {
            if let Some(window) = weak.upgrade() {
                window.chat.mark_read_if_visible();
            }
        });
    }

    // Dialogs open one at a time; this also covers alerts such as the logout question.
    // Shortcuts that move focus or switch conversations must not reach behind a modal
    // dialog: application accelerators still fire while one is shown.
    fn dialog_open(&self) -> bool {
        self.window.visible_dialog().is_some()
    }

    fn show_rooms(&self) {
        self.split.set_show_content(false);
        self.rooms.focus();
    }

    // F6: conversation list → messages → composer, and back with Shift+F6. Without
    // an open conversation only the list is left.
    fn cycle_pane(&self, forward: bool) {
        if self.stack.visible_child_name().as_deref() != Some("main") || self.dialog_open() {
            return;
        }
        if self.chat.token().is_none() {
            self.show_rooms();
            return;
        }
        // 0 list, 1 messages, 2 composer.
        let current = if self.rooms.contains_focus() {
            0
        } else if self.chat.timeline_has_focus() {
            1
        } else {
            2
        };
        let next = if forward {
            (current + 1) % 3
        } else {
            (current + 2) % 3
        };
        if next == 0 {
            self.show_rooms();
        } else {
            self.split.set_show_content(true);
            if next == 1 {
                self.chat.focus_timeline();
            } else {
                self.chat.focus_composer();
            }
        }
    }

    fn can_open_dialog(&self) -> bool {
        self.stack.visible_child_name().as_deref() == Some("main")
            && self.window.visible_dialog().is_none()
    }

    fn open_switcher(self: &Rc<Self>) {
        if !self.can_open_dialog() || self.switcher.borrow().is_some() {
            return;
        }
        let switcher = Switcher::new(self.rooms.rooms());
        let weak = Rc::downgrade(self);
        switcher.dialog.connect_closed(move |_| {
            let Some(window) = weak.upgrade() else { return };
            let closed = window.switcher.borrow_mut().take();
            // Opened after closing: the dialog returns focus first, then the chat takes it.
            if let Some(token) = closed.and_then(|switcher| switcher.take_chosen())
                && window.rooms.rooms().iter().any(|r| r.token == token)
            {
                window.rooms.open(&token);
            }
        });
        switcher.dialog.present(Some(&self.window));
        *self.switcher.borrow_mut() = Some(switcher);
    }

    fn open_search(self: &Rc<Self>) {
        if !self.can_open_dialog() || self.search.borrow().is_some() {
            return;
        }
        let dialog = SearchDialog::new(self.dispatch.clone());
        let weak = Rc::downgrade(self);
        dialog.dialog.connect_closed(move |_| {
            let Some(window) = weak.upgrade() else { return };
            let closed = window.search.borrow_mut().take();
            // Opened after closing, so focus ends on the message and not on the dialog's
            // previous focus.
            if let Some(hit) = closed.and_then(|dialog| dialog.take_chosen()) {
                if window.rooms.rooms().iter().any(|r| r.token == hit.token) {
                    window.rooms.open(&hit.token);
                    window.chat.jump_to(hit.message_id);
                } else {
                    window.toast(&gettext("You are no longer in this conversation."));
                }
            }
        });
        dialog.dialog.present(Some(&self.window));
        *self.search.borrow_mut() = Some(dialog);
    }

    fn close_search(&self) {
        let dialog = self.search.borrow_mut().take();
        if let Some(dialog) = dialog {
            dialog.dialog.force_close();
        }
    }

    fn close_switcher(&self) {
        let switcher = self.switcher.borrow_mut().take();
        if let Some(switcher) = switcher {
            switcher.dialog.force_close();
        }
    }

    fn open_new_chat(self: &Rc<Self>) {
        if !self.can_open_dialog() || self.new_chat.borrow().is_some() {
            return;
        }
        let dialog =
            NewChatDialog::new(self.dispatch.clone(), self.features.get().can_create_groups);
        // Closed by the user: later answers (e.g. a failed creation) go to a toast.
        let weak = Rc::downgrade(self);
        dialog.dialog.connect_closed(move |_| {
            if let Some(window) = weak.upgrade() {
                window.new_chat.borrow_mut().take();
            }
        });
        dialog.dialog.present(Some(&self.window));
        *self.new_chat.borrow_mut() = Some(dialog);
    }

    // The open dialog, without keeping the cell borrowed while it is used.
    fn new_chat_dialog(&self) -> Option<Rc<NewChatDialog>> {
        self.new_chat.borrow().clone()
    }

    fn close_new_chat(&self) {
        // Taken before closing: the closed handler borrows the cell again.
        let dialog = self.new_chat.borrow_mut().take();
        if let Some(dialog) = dialog {
            dialog.dialog.force_close();
        }
    }

    fn confirm_logout(self: &Rc<Self>) {
        let dialog = adw::AlertDialog::new(
            Some(&gettext("Log out?")),
            Some(&gettext(
                "The app password is revoked and the saved messages on this computer are deleted.",
            )),
        );
        dialog.add_response("cancel", &gettext("Cancel"));
        dialog.add_response("logout", &gettext("Log out"));
        dialog.set_response_appearance("logout", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let dispatch = self.dispatch.clone();
        dialog.connect_response(None, move |_, response| {
            if response == "logout" {
                dispatch(Command::Logout);
            }
        });
        dialog.present(Some(&self.window));
    }

    // Measurement modes (metrics.rs); called before the event is applied.
    fn measure(&self, event: &Event) {
        let quit = {
            let app = self.window.application();
            move || {
                if let Some(app) = &app {
                    app.quit();
                }
            }
        };
        match (metrics::mode(), event) {
            // The first non-empty list comes from the cache, before any network request.
            (Some(Mode::Startup), Event::Rooms(rooms))
                if !rooms.is_empty() && !self.measured.replace(true) =>
            {
                metrics::report("rooms", rooms.len());
                metrics::after_next_frame(&self.window, move || {
                    metrics::frame("rooms_frame");
                    quit();
                });
            }
            (Some(_), Event::LoginRequired { .. } | Event::KeyringUnavailable { .. }) => {
                metrics::report("logged_in", false);
                metrics::after_next_frame(&self.window, move || {
                    metrics::frame("login_frame");
                    quit();
                });
            }
            // Startup without a usable cache (no rooms, failed start) ends with the
            // error instead of hanging until the script's timeout.
            (Some(Mode::Startup), Event::Error { message }) if !self.measured.get() => {
                metrics::report("error", message.to_string().replace('\n', " "));
                quit();
            }
            (Some(Mode::Scroll { room, .. }), Event::Rooms(rooms))
                if self.chat.token().is_none() && rooms.iter().any(|r| &r.token == room) =>
            {
                self.rooms.open(room);
            }
            // Later resets (cache reload, reconnect) must not start a second run.
            (
                Some(Mode::Scroll { room, seconds }),
                Event::TimelineReset {
                    token, messages, ..
                },
            ) if token == room && !messages.is_empty() && !self.measured.replace(true) => {
                let chat = self.chat.clone();
                let duration = std::time::Duration::from_secs(*seconds);
                // Lets the first page settle before the measurement starts.
                glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || {
                    let counted = chat.clone();
                    chat.autoscroll(duration, move || {
                        metrics::report("messages_loaded", counted.message_count());
                        quit();
                    });
                });
            }
            _ => {}
        }
    }

    fn toast(&self, message: &str) {
        // Messages come from the server and the core; they are plain text, not markup.
        let toast = adw::Toast::builder()
            .title(message)
            .use_markup(false)
            .timeout(6)
            .build();
        self.toasts.add_toast(toast);
    }

    // Opens a conversation from a desktop notification.
    pub fn open_room(&self, token: &str) {
        self.window.present();
        self.rooms.open(token);
    }

    fn withdraw_notifications(&self) {
        if let Some(app) = self.window.application() {
            self.notifier.withdraw_all(app.upcast_ref());
        }
    }

    // The conversation is on screen: window focused and, in the narrow layout, the
    // chat pane shown instead of the room list.
    fn visible_room(&self) -> Option<String> {
        let chat_shown = !self.split.is_collapsed() || self.split.shows_content();
        (self.window.is_active() && chat_shown)
            .then(|| self.chat.token())
            .flatten()
    }

    pub fn set_tray_available(&self, available: bool) {
        self.tray_available.set(available);
        // A hidden window has no way back without the tray.
        if !available {
            self.reveal();
        }
    }

    // Shows the window if it is hidden (background start or closed to the tray), for
    // states the user has to act on.
    fn reveal(&self) {
        if !self.window.is_visible() {
            self.window.present();
        }
    }

    pub fn on_unread(&self, listener: impl Fn(Unread) + 'static) {
        *self.unread_listener.borrow_mut() = Some(Box::new(listener));
    }

    fn report_unread(&self, unread: Unread) {
        if let Some(listener) = self.unread_listener.borrow().as_ref() {
            listener(unread);
        }
    }

    fn explain_background(&self) {
        let dialog = adw::AlertDialog::new(
            Some(&gettext("TalkFast keeps running")),
            Some(&gettext(
                "Closing the window keeps TalkFast running in the tray, so you still get \
                 notifications. Quit it with Ctrl+Q or from the tray menu.",
            )),
        );
        dialog.add_response("ok", &gettext("Understood"));
        dialog.set_default_response(Some("ok"));
        dialog.set_close_response("ok");
        let window = self.window.downgrade();
        dialog.connect_response(None, move |_, _| {
            settings::set_close_hint_shown();
            if let Some(window) = window.upgrade() {
                window.set_visible(false);
            }
        });
        dialog.present(Some(&self.window));
    }

    fn show_login(&self, reason: Option<&str>) {
        // Notifications of the ended session can no longer be followed.
        self.withdraw_notifications();
        self.close_new_chat();
        self.close_switcher();
        self.close_search();
        self.chat.close();
        // Previews of the old session must not be shown to the next account.
        self.chat.forget_previews();
        self.report_unread(Unread::default());
        self.rooms.clear();
        self.banner.set_revealed(false);
        self.stack.set_visible_child_name("login");
        self.reveal();
        self.login.reset(reason);
    }

    pub fn handle(&self, event: Event) {
        if metrics::mode().is_some() {
            self.measure(&event);
        }
        match event {
            Event::KeyringUnavailable { message } => {
                self.keyring.set_description(Some(&glib::markup_escape_text(
                    &gettext_f(
                        "TalkFast keeps your login in the system keyring (Secret Service), for example GNOME Keyring or KWallet. Please set one up and unlock it, then restart TalkFast.\n\nDetails: {details}",
                        &[("details", &core_text(&message))],
                    ),
                )));
                self.stack.set_visible_child_name("keyring");
                self.reveal();
            }
            Event::LoginRequired { reason } => {
                self.show_login(reason.as_ref().map(core_text).as_deref())
            }
            Event::LoginPageReady { url } => self.login.page_ready(url.as_str()),
            Event::LoginFailed { message } => self.login.failed(&core_text(&message)),
            Event::LoggedIn { account } => {
                self.withdraw_notifications();
                let host = account.server.host_str().unwrap_or_default();
                self.rooms
                    .title
                    .set_subtitle(&format!("{}@{host}", account.login_name));
                self.stack.set_visible_child_name("main");
                self.rooms.focus();
            }
            Event::LoggedOut { warning } => {
                self.status.set_state(&"".to_variant());
                self.show_login(None);
                if let Some(warning) = warning {
                    self.toast(&core_text(&warning));
                }
            }
            Event::CacheReset { reason } => self.toast(&core_text(&reason)),
            Event::Rooms(rooms) => {
                self.report_unread(Unread {
                    messages: rooms
                        .iter()
                        .map(|r| u32::try_from(r.unread).unwrap_or(0))
                        .fold(0, u32::saturating_add),
                    mentioned: rooms.iter().any(|r| r.mentioned),
                });
                if let Some(token) = self.chat.token()
                    && let Some(room) = rooms.iter().find(|r| r.token == token)
                {
                    self.chat.set_title(&room.name, &unread_subtitle(room));
                    self.notification_level
                        .set_state(&level_name(room).to_variant());
                }
                let switcher = self.switcher.borrow().clone();
                if let Some(switcher) = switcher {
                    switcher.set_rooms(rooms.clone());
                }
                self.rooms.update(rooms);
            }
            Event::TimelineReset {
                token,
                messages,
                complete,
            } => self.chat.reset(&token, messages, complete),
            Event::TimelineAppended { token, messages } => self.chat.append(&token, messages),
            Event::TimelinePrepended {
                token,
                messages,
                complete,
            } => self.chat.prepend(&token, messages, complete),
            Event::TimelineUpdated { token, messages } => self.chat.update(&token, messages),
            Event::Outbox { token, pending } => {
                if self.chat.token().as_deref() == Some(token.as_str()) {
                    self.chat.set_pending(&pending);
                }
            }
            Event::Connection(state) => {
                self.banner
                    .set_revealed(matches!(state, ConnectionState::Offline { .. }));
            }
            Event::Notifications(items) => {
                // Nothing to announce for the conversation the user is looking at.
                let visible = self.visible_room();
                let items: Vec<_> = items
                    .into_iter()
                    .filter(|n| visible.is_none() || n.token != visible)
                    .collect();
                if let Some(app) = self.window.application()
                    && !items.is_empty()
                {
                    self.notifier.show(app.upcast_ref(), items);
                }
            }
            Event::NotificationsWithdrawn(ids) => {
                if let Some(app) = self.window.application() {
                    self.notifier.withdraw(app.upcast_ref(), &ids);
                }
            }
            Event::PreviewFailed { file_id, etag } => self.chat.preview_failed(&file_id, &etag),
            Event::PreviewLoaded {
                file_id,
                etag,
                data,
                ..
            } => self.chat.preview_loaded(&file_id, &etag, &data),
            Event::MessagesFound {
                query,
                cursor,
                result,
            } => {
                let dialog = self.search.borrow().clone();
                if let Some(dialog) = dialog {
                    dialog.show_results(
                        &query,
                        cursor.as_deref(),
                        result.map_err(|e| core_text(&e)),
                    );
                }
            }
            Event::MentionsFound {
                token,
                query,
                suggestions,
            } => self.chat.show_mentions(&token, &query, suggestions),
            Event::OwnStatus(presence) => {
                self.status
                    .set_state(&presence.map_or("", Presence::as_api).to_variant());
            }
            Event::ServerFeatures(features) => {
                self.features.set(features);
                self.chat.set_features(features);
                self.mark_unread.set_enabled(features.mark_unread);
                if let Some(dialog) = self.new_chat_dialog() {
                    dialog.set_can_create_groups(features.can_create_groups);
                }
            }
            Event::PeopleFound { query, result } => {
                if let Some(dialog) = self.new_chat_dialog() {
                    dialog.people_found(&query, result.map_err(|e| core_text(&e)));
                }
            }
            Event::ChatCreated { token, not_added } => {
                self.close_new_chat();
                // A login page in between (session ended): nothing to open.
                if self.stack.visible_child_name().as_deref() != Some("main") {
                    return;
                }
                self.open_room(&token);
                if !not_added.is_empty() {
                    self.toast(&gettext_f(
                        "Could not add to the group: {names}",
                        &[("names", &not_added.join(", "))],
                    ));
                }
            }
            Event::ChatCreationFailed { message } => match self.new_chat_dialog() {
                Some(dialog) => dialog.creation_failed(&core_text(&message)),
                None => self.toast(&core_text(&message)),
            },
            Event::Error { message } => self.toast(&core_text(&message)),
        }
    }
}

// The level the menu marks. Default in groups depends on an admin setting the client
// cannot read, so no entry is marked then.
fn level_name(room: &talk_core::RoomSummary) -> &'static str {
    match room.notification_level {
        NotificationLevel::Default if room.kind == talk_core::RoomKind::OneToOne => "always",
        NotificationLevel::Default => "",
        NotificationLevel::Always => "always",
        NotificationLevel::Mentions => "mentions",
        NotificationLevel::Never => "never",
    }
}

fn level_from_name(name: &str) -> Option<NotificationLevel> {
    Some(match name {
        "always" => NotificationLevel::Always,
        "mentions" => NotificationLevel::Mentions,
        "never" => NotificationLevel::Never,
        _ => return None,
    })
}
