use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use talk_core::{Command, ConnectionState, Event};

use crate::chat::{self, ChatView};
use crate::i18n::{gettext, gettext_f};
use crate::login::LoginPage;
use crate::notify::Notifier;
use crate::rooms::{RoomList, unread_subtitle};

pub type Dispatch = Rc<dyn Fn(Command)>;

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
}

impl Window {
    pub fn new(app: &adw::Application, dispatch: Dispatch) -> Rc<Self> {
        let menu = gio::Menu::new();
        menu.append(Some(&gettext("Log out")), Some("win.logout"));
        menu.append(Some(&gettext("Quit")), Some("app.quit"));

        let login = LoginPage::new(dispatch.clone());
        let chat = ChatView::new(dispatch.clone());
        let notifier = Rc::new(Notifier::default());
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
                if let Some(window) = weak.upgrade() {
                    window.rooms.activate_relative(delta);
                }
            });
            self.window.add_action(&action);
        }

        // Read markers wait until the window is focused again.
        let weak = Rc::downgrade(self);
        self.window.connect_is_active_notify(move |_| {
            if let Some(window) = weak.upgrade() {
                window.chat.mark_read_if_visible();
            }
        });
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

    fn show_login(&self, reason: Option<&str>) {
        // Notifications of the ended session can no longer be followed.
        self.withdraw_notifications();
        self.chat.close();
        self.rooms.clear();
        self.banner.set_revealed(false);
        self.stack.set_visible_child_name("login");
        self.login.reset(reason);
    }

    pub fn handle(&self, event: Event) {
        match event {
            Event::KeyringUnavailable { message } => {
                self.keyring.set_description(Some(&glib::markup_escape_text(
                    &gettext_f(
                        "TalkFast keeps your login in the system keyring (Secret Service), for example GNOME Keyring or KWallet. Please set one up and unlock it, then restart TalkFast.\n\nDetails: {details}",
                        &[("details", &message)],
                    ),
                )));
                self.stack.set_visible_child_name("keyring");
            }
            Event::LoginRequired { reason } => self.show_login(reason.as_deref()),
            Event::LoginPageReady { url } => self.login.page_ready(url.as_str()),
            Event::LoginFailed { message } => self.login.failed(&message),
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
                self.show_login(None);
                if let Some(warning) = warning {
                    self.toast(&warning);
                }
            }
            Event::CacheReset { reason } => self.toast(&reason),
            Event::Rooms(rooms) => {
                if let Some(token) = self.chat.token()
                    && let Some(room) = rooms.iter().find(|r| r.token == token)
                {
                    self.chat.set_title(&room.name, &unread_subtitle(room));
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
            Event::Error { message } => self.toast(&message),
        }
    }
}
