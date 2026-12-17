use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use talk_core::{Command, MentionView, MessageView, PendingMessage, ServerFeatures, SpanStyle};

use crate::attachments::{self, Previews};
use crate::i18n::{gettext, gettext_f, ngettext_f};
use crate::mentions::MentionPopup;
use crate::text::{LaidOutText, WrappedText, invalidate_layouts};
use crate::window::Dispatch;

// At most one screen reader announcement of new messages in this interval; further
// messages are summarised in the next one.
const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(3);
// Server limits for own messages (spreed docs/chat.md): editing up to 24 hours,
// deleting up to 6 hours unless the server reports `delete-messages-unlimited`.
const EDIT_WINDOW_SECS: i64 = 24 * 60 * 60;
const DELETE_WINDOW_SECS: i64 = 6 * 60 * 60;

struct ChatItem {
    view: MessageView,
    header: String,
    reply: Option<String>,
    body: Rc<LaidOutText>,
    footer: Option<String>,
    accessible: String,
}

fn format_time(timestamp: i64) -> String {
    let Ok(time) = glib::DateTime::from_unix_local(timestamp) else {
        return String::new();
    };
    let today = glib::DateTime::now_local()
        .map(|now| now.ymd() == time.ymd())
        .unwrap_or(false);
    let format = if today { "%H:%M" } else { "%x %H:%M" };
    time.format(format)
        .map(|s| s.to_string())
        .unwrap_or_default()
}

impl ChatItem {
    fn new(view: MessageView) -> Rc<Self> {
        let time = format_time(view.timestamp);
        let header = if view.system {
            time.clone()
        } else {
            format!("{} · {time}", view.author)
        };
        let reply = view.reply_to.as_ref().map(|parent| {
            if parent.deleted {
                gettext("Reply to a deleted message")
            } else {
                gettext_f(
                    "Reply to {author}: {text}",
                    &[("author", &parent.author), ("text", &parent.text)],
                )
            }
        });
        let body = if view.deleted {
            gettext("Message deleted")
        } else {
            view.text.clone()
        };
        // Reactions have their own buttons below the text.
        let footer = (view.edited && !view.deleted).then(|| gettext("edited"));

        let mut spoken = vec![if view.system {
            body.clone()
        } else {
            gettext_f(
                "{author} at {time}: {text}",
                &[("author", &view.author), ("time", &time), ("text", &body)],
            )
        }];
        spoken.extend(reply.clone());
        if !view.reactions.is_empty() {
            spoken.push(
                view.reactions
                    .iter()
                    .map(|r| {
                        let count = r.count.to_string();
                        ngettext_f(
                            "{emoji} from {count} person",
                            "{emoji} from {count} people",
                            u32::try_from(r.count).unwrap_or(u32::MAX),
                            &[("emoji", &r.emoji), ("count", &count)],
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
        if !view.deleted {
            spoken.extend(view.attachments.iter().map(|attachment| {
                gettext_f(
                    "Attachment: {file}",
                    &[("file", &attachments::describe(attachment))],
                )
            }));
        }
        if view.edited && !view.deleted {
            spoken.push(gettext("edited"));
        }
        let links = if view.deleted { 0 } else { links(&view).len() };
        if links > 0 {
            spoken.push(ngettext_f(
                "{count} link, open it from the message menu",
                "{count} links, open them from the message menu",
                links as u32,
                &[("count", &links.to_string())],
            ));
        }
        let spans = if view.deleted {
            Vec::new()
        } else {
            view.spans.clone()
        };
        Rc::new(Self {
            header,
            reply,
            body: LaidOutText::new(body, spans),
            footer,
            accessible: spoken.join(". "),
            view,
        })
    }
}

// Distinct link targets in order of appearance.
fn links(view: &MessageView) -> Vec<&str> {
    let mut found: Vec<&str> = Vec::new();
    for span in &view.spans {
        if let SpanStyle::Link(url) = &span.style
            && !found.contains(&url.as_str())
        {
            found.push(url);
        }
    }
    found
}

fn item(object: &glib::Object) -> Rc<ChatItem> {
    object
        .downcast_ref::<glib::BoxedAnyObject>()
        .expect("chat item")
        .borrow::<Rc<ChatItem>>()
        .clone()
}

fn boxed(view: MessageView) -> glib::BoxedAnyObject {
    glib::BoxedAnyObject::new(ChatItem::new(view))
}

pub struct ChatView {
    pub page: adw::NavigationPage,
    title: adw::WindowTitle,
    stack: gtk::Stack,
    list: gtk::ListView,
    store: gio::ListStore,
    scroller: gtk::ScrolledWindow,
    pending: gtk::ListBox,
    reply_bar: gtk::Box,
    reply_label: gtk::Label,
    cancel_reply: gtk::Button,
    menu_button: gtk::MenuButton,
    input: gtk::TextView,
    mentions: OnceCell<Rc<MentionPopup>>,
    dispatch: Dispatch,
    token: RefCell<Option<String>>,
    reply_to: Cell<Option<i64>>,
    // Message being edited in the composer; excludes reply_to.
    editing: Cell<Option<i64>>,
    features: Cell<ServerFeatures>,
    complete: Cell<bool>,
    loading_older: Cell<bool>,
    last_marked: Cell<i64>,
    announced_at: Cell<Option<Instant>>,
    unannounced: Cell<u32>,
    last_fresh: RefCell<Option<(String, String)>>,
    flush_scheduled: Cell<bool>,
    // Keeps the newest message in view while rows are still being measured or added.
    stick_to_bottom: Cell<bool>,
    last_scroll: Cell<f64>,
    previews: Previews,
    // Message to scroll to once it is loaded (search hit), and older pages asked for it.
    jump_target: Cell<Option<i64>>,
    jump_pages: Cell<u32>,
    // Counts jumps, so the give-up timer of an older jump does nothing.
    jump_serial: Cell<u32>,
    // After a jump, new messages do not scroll to the end until the user reaches the
    // bottom again.
    jump_hold: Cell<bool>,
    jump_scrolled: Rc<Cell<bool>>,
    notice: RefCell<Option<Notice>>,
}

type Notice = Box<dyn Fn(&str)>;

// Older pages loaded to reach a search hit before giving up.
const MAX_JUMP_PAGES: u32 = 20;
// A hit newer than the cache arrives with the first sync; after this it counts as gone.
const JUMP_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

impl ChatView {
    pub fn new(dispatch: Dispatch) -> Rc<Self> {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let list = gtk::ListView::builder()
            .model(&gtk::NoSelection::new(Some(store.clone())))
            .build();
        list.update_property(&[
            gtk::accessible::Property::Label(&gettext("Messages")),
            gtk::accessible::Property::Description(&gettext(
                "Press Enter on a message to reply to it.",
            )),
        ]);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build();

        let pending = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .margin_start(12)
            .margin_end(12)
            .margin_top(6)
            .visible(false)
            .build();
        pending.update_property(&[gtk::accessible::Property::Label(&gettext(
            "Messages not yet sent",
        ))]);

        let reply_label = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let cancel_reply = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(gettext("Cancel reply"))
            .css_classes(["flat", "circular"])
            .build();
        let reply_bar = gtk::Box::builder()
            .spacing(6)
            .margin_start(12)
            .margin_end(12)
            .margin_top(6)
            .visible(false)
            .build();
        reply_bar.append(&reply_label);
        reply_bar.append(&cancel_reply);

        let (composer, input, send_button) = composer();

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&scroller);
        content.append(&pending);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        content.append(&reply_bar);
        content.append(&composer);

        let empty = adw::StatusPage::builder()
            .title(gettext("No conversation selected"))
            .description(gettext("Choose a conversation from the list."))
            .build();
        let stack = gtk::Stack::new();
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&content, Some("chat"));

        let title = adw::WindowTitle::new("", "");
        let chat_menu = gio::Menu::new();
        chat_menu.append(Some(&gettext("Mark as unread")), Some("win.mark-unread"));
        let levels = gio::Menu::new();
        for (label, target) in [
            (gettext("All messages"), "always"),
            (gettext("Mentions only"), "mentions"),
            (gettext("Off"), "never"),
        ] {
            levels.append(
                Some(&label),
                Some(&format!("win.notification-level::{target}")),
            );
        }
        chat_menu.append_submenu(Some(&gettext("Notifications")), &levels);
        let menu_button = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .menu_model(&chat_menu)
            .tooltip_text(gettext("Conversation menu"))
            .visible(false)
            .build();
        let header = adw::HeaderBar::builder().title_widget(&title).build();
        header.pack_end(&menu_button);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&stack));
        let page = adw::NavigationPage::builder()
            .title(gettext("Conversation"))
            .child(&toolbar)
            .build();

        let chat = Rc::new(Self {
            page,
            title,
            stack,
            list,
            store,
            scroller,
            pending,
            reply_bar,
            reply_label,
            cancel_reply: cancel_reply.clone(),
            menu_button,
            input,
            mentions: OnceCell::new(),
            dispatch,
            token: RefCell::new(None),
            reply_to: Cell::new(None),
            editing: Cell::new(None),
            features: Cell::new(ServerFeatures::default()),
            complete: Cell::new(false),
            loading_older: Cell::new(false),
            last_marked: Cell::new(0),
            announced_at: Cell::new(None),
            unannounced: Cell::new(0),
            last_fresh: RefCell::new(None),
            flush_scheduled: Cell::new(false),
            stick_to_bottom: Cell::new(true),
            last_scroll: Cell::new(0.0),
            previews: Previews::default(),
            jump_target: Cell::new(None),
            jump_pages: Cell::new(0),
            jump_serial: Cell::new(0),
            jump_hold: Cell::new(false),
            jump_scrolled: Rc::default(),
            notice: RefCell::new(None),
        });
        chat.list
            .set_factory(Some(&row_factory(Rc::downgrade(&chat))));
        let weak = Rc::downgrade(&chat);
        let mentions = MentionPopup::new(&chat.input, move |query| {
            if let Some(chat) = weak.upgrade()
                && let Some(token) = chat.token()
            {
                (chat.dispatch)(Command::SearchMentions { token, query });
            }
        });
        let _first_set = chat.mentions.set(mentions);
        chat.connect_signals(&send_button, &cancel_reply);
        chat
    }

    fn connect_signals(self: &Rc<Self>, send_button: &gtk::Button, cancel_reply: &gtk::Button) {
        let weak = Rc::downgrade(self);
        send_button.connect_clicked(move |_| {
            if let Some(chat) = weak.upgrade() {
                chat.submit();
            }
        });

        // Enter sends, Shift+Enter inserts a newline, Escape cancels a reply. The
        // TextView's input method handling runs first, so Enter during IME
        // composition is not intercepted.
        let weak = Rc::downgrade(self);
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(chat) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if chat.mentions().is_some_and(|m| m.handle_key(key, state)) {
                return glib::Propagation::Stop;
            }
            match key {
                gdk::Key::Return | gdk::Key::KP_Enter
                    if !state.contains(gdk::ModifierType::SHIFT_MASK) =>
                {
                    chat.submit();
                    glib::Propagation::Stop
                }
                gdk::Key::Escape
                    if chat.reply_to.get().is_some() || chat.editing.get().is_some() =>
                {
                    chat.set_reply(None);
                    glib::Propagation::Stop
                }
                gdk::Key::Escape => {
                    let _no_window = chat.input.activate_action("win.focus-rooms", None);
                    glib::Propagation::Stop
                }
                // Up in an empty composer edits the last own message.
                gdk::Key::Up if chat.composer_text().is_empty() => {
                    if chat.edit_last_own() {
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.input.add_controller(keys);

        let weak = Rc::downgrade(self);
        cancel_reply.connect_clicked(move |_| {
            if let Some(chat) = weak.upgrade() {
                chat.set_reply(None);
                chat.input.grab_focus();
            }
        });

        let weak = Rc::downgrade(self);
        self.list.connect_activate(move |_, position| {
            let Some(chat) = weak.upgrade() else { return };
            if let Some(object) = chat.store.item(position) {
                let item = item(&object);
                if !item.view.system && !item.view.deleted {
                    chat.set_reply(Some(&item));
                    chat.input.grab_focus();
                }
            }
        });

        let weak = Rc::downgrade(self);
        self.scroller
            .vadjustment()
            .connect_value_changed(move |adjustment| {
                if let Some(chat) = weak.upgrade() {
                    chat.scrolled(adjustment);
                }
            });
        let weak = Rc::downgrade(self);
        let follow = move |adjustment: &gtk::Adjustment| {
            if let Some(chat) = weak.upgrade()
                && chat.stick_to_bottom.get()
            {
                adjustment.set_value(adjustment.upper() - adjustment.page_size());
            }
        };
        let adjustment = self.scroller.vadjustment();
        adjustment.connect_upper_notify(follow.clone());
        adjustment.connect_page_size_notify(follow);

        // Cached layouts depend on font and text scaling settings.
        if let Some(settings) = gtk::Settings::default() {
            for property in ["gtk-font-name", "gtk-xft-dpi"] {
                let list = self.list.downgrade();
                settings.connect_notify_local(Some(property), move |_, _| {
                    invalidate_layouts();
                    if let Some(list) = list.upgrade() {
                        list.queue_resize();
                    }
                });
            }
        }
    }

    // Measurement mode only (metrics.rs).
    pub fn autoscroll(&self, duration: std::time::Duration, on_done: impl Fn() + 'static) {
        crate::metrics::autoscroll(&self.list, &self.scroller, duration, on_done);
    }

    pub fn message_count(&self) -> u32 {
        self.store.n_items()
    }

    // Focuses the newest message, so arrow keys move through the history.
    pub fn focus_timeline(&self) {
        let count = self.store.n_items();
        if count == 0 {
            self.input.grab_focus();
        } else {
            self.list
                .scroll_to(count - 1, gtk::ListScrollFlags::FOCUS, None);
        }
    }

    pub fn focus_composer(&self) {
        self.input.grab_focus();
    }

    pub fn timeline_has_focus(&self) -> bool {
        self.focus_widget()
            .is_some_and(|focus| focus.is_ancestor(&self.list))
    }

    fn focus_widget(&self) -> Option<gtk::Widget> {
        self.list.root()?.focus()
    }

    // Ctrl+R: reply to the message whose row (or a button in it) has the focus.
    pub fn reply_to_focused(&self) -> bool {
        let Some(mut widget) = self.focus_widget() else {
            return false;
        };
        let list = self.list.upcast_ref::<gtk::Widget>();
        loop {
            if &widget == list {
                return false;
            }
            for candidate in [Some(widget.clone()), widget.first_child()]
                .into_iter()
                .flatten()
            {
                if let Some(id) = candidate
                    .widget_name()
                    .strip_prefix(MESSAGE_PREFIX)
                    .and_then(|id| id.parse::<i64>().ok())
                {
                    return self
                        .list
                        .activate_action("chat.reply", Some(&id.to_variant()))
                        .is_ok();
                }
            }
            let Some(parent) = widget.parent() else {
                return false;
            };
            widget = parent;
        }
    }

    pub fn token(&self) -> Option<String> {
        self.token.borrow().clone()
    }

    fn mentions(&self) -> Option<&Rc<MentionPopup>> {
        self.mentions.get()
    }

    fn preview_for(&self, attachment: &talk_core::Attachment) -> Option<gdk::Texture> {
        if let Some(texture) = self.previews.get(attachment) {
            return Some(texture);
        }
        if self.previews.should_request(attachment) {
            (self.dispatch)(Command::LoadPreview {
                file_id: attachment.file_id.clone(),
                etag: attachment.etag.clone(),
                size: attachments::request_size(&self.list),
            });
        }
        None
    }

    pub fn preview_failed(&self, file_id: &str, etag: &str) {
        self.previews.failed(file_id, etag);
    }

    pub fn forget_previews(&self) {
        self.previews.clear();
    }

    // Rebinds the rows that show this file.
    pub fn preview_loaded(&self, file_id: &str, etag: &str, data: &[u8]) {
        if !self.previews.insert(file_id, etag, data) {
            return;
        }
        for position in 0..self.store.n_items() {
            let Some(object) = self.store.item(position) else {
                continue;
            };
            if item(&object)
                .view
                .attachments
                .iter()
                .any(|a| a.file_id == file_id)
            {
                self.store.items_changed(position, 1, 1);
            }
        }
    }

    pub fn show_mentions(&self, token: &str, query: &str, suggestions: Vec<MentionView>) {
        if self.token.borrow().as_deref() == Some(token)
            && let Some(mentions) = self.mentions()
        {
            mentions.show(query, suggestions);
        }
    }

    pub fn open(&self, token: &str, name: &str, subtitle: &str) {
        *self.token.borrow_mut() = Some(token.to_owned());
        if let Some(mentions) = self.mentions() {
            mentions.close();
        }
        self.store.remove_all();
        self.set_pending(&[]);
        self.set_reply(None);
        self.complete.set(false);
        self.loading_older.set(false);
        self.jump_target.set(None);
        self.jump_hold.set(false);
        self.last_marked.set(0);
        self.unannounced.set(0);
        self.last_fresh.borrow_mut().take();
        self.set_title(name, subtitle);
        self.stack.set_visible_child_name("chat");
        self.menu_button.set_visible(true);
        (self.dispatch)(Command::OpenRoom {
            token: token.to_owned(),
        });
        self.input.grab_focus();
    }

    pub fn set_title(&self, name: &str, subtitle: &str) {
        self.title.set_title(name);
        self.title.set_subtitle(subtitle);
        // The page title is what the back button and screen readers announce.
        if name.is_empty() {
            self.page.set_title(&gettext("Conversation"));
        } else {
            self.page.set_title(name);
        }
    }

    pub fn close(&self) {
        *self.token.borrow_mut() = None;
        if let Some(mentions) = self.mentions() {
            mentions.close();
        }
        self.store.remove_all();
        self.set_pending(&[]);
        self.stack.set_visible_child_name("empty");
        self.menu_button.set_visible(false);
        self.set_reply(None);
        self.set_title("", "");
        (self.dispatch)(Command::CloseRoom);
    }

    fn is_current(&self, token: &str) -> bool {
        self.token.borrow().as_deref() == Some(token)
    }

    fn at_bottom(&self) -> bool {
        let adjustment = self.scroller.vadjustment();
        adjustment.value() + adjustment.page_size() >= adjustment.upper() - 2.0
    }

    fn scroll_to_end(&self) {
        self.stick_to_bottom.set(true);
        let list = self.list.downgrade();
        let store = self.store.clone();
        glib::idle_add_local_once(move || {
            let count = store.n_items();
            if let Some(list) = list.upgrade()
                && count > 0
            {
                list.scroll_to(count - 1, gtk::ListScrollFlags::NONE, None);
            }
        });
    }

    fn position_of(&self, id: i64) -> Result<u32, u32> {
        // Messages are sorted by id; binary search over the model.
        let (mut low, mut high) = (0, self.store.n_items());
        while low < high {
            let mid = (low + high) / 2;
            let current = item(&self.store.item(mid).expect("item in range")).view.id;
            match current.cmp(&id) {
                std::cmp::Ordering::Equal => return Ok(mid),
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid,
            }
        }
        Err(low)
    }

    pub fn reset(&self, token: &str, messages: Vec<MessageView>, complete: bool) {
        if !self.is_current(token) {
            return;
        }
        let objects: Vec<_> = messages.into_iter().map(boxed).collect();
        self.store.splice(0, self.store.n_items(), &objects);
        self.complete.set(complete);
        self.loading_older.set(false);
        self.scroll_to_end();
        self.mark_read_if_visible();
        self.try_jump();
    }

    pub fn on_notice(&self, notice: impl Fn(&str) + 'static) {
        *self.notice.borrow_mut() = Some(Box::new(notice));
    }

    fn notify(&self, text: &str) {
        if let Some(notice) = self.notice.borrow().as_ref() {
            notice(text);
        }
    }

    // Scrolls to a message of the open conversation, loading older pages until it is
    // there. Gaps are not possible: pages are loaded in order.
    pub fn jump_to(self: &Rc<Self>, message_id: i64) {
        let serial = self.jump_serial.get().wrapping_add(1);
        self.jump_serial.set(serial);
        self.jump_target.set(Some(message_id));
        self.jump_pages.set(0);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(JUMP_WAIT, move || {
            if let Some(chat) = weak.upgrade()
                && chat.jump_serial.get() == serial
                && chat.jump_target.get().is_some()
            {
                chat.jump_target.set(None);
                chat.notify(&gettext("The message is no longer in this conversation."));
            }
        });
        self.try_jump();
    }

    fn try_jump(&self) {
        let Some(target) = self.jump_target.get() else {
            return;
        };
        let bounds = self.store.item(0).zip(
            self.store
                .n_items()
                .checked_sub(1)
                .and_then(|last| self.store.item(last)),
        );
        // Not loaded yet, or the hit is newer than the cache: the sync brings it and
        // append() tries again; the give-up timer covers the rest.
        let Some((first, last)) = bounds.map(|(f, l)| (item(&f).view.id, item(&l).view.id)) else {
            return;
        };
        if target > last {
            return;
        }
        if self.position_of(target).is_ok() {
            self.jump_target.set(None);
            self.stick_to_bottom.set(false);
            self.jump_hold.set(true);
            self.jump_scrolled.set(false);
            let list = self.list.downgrade();
            let store = self.store.clone();
            let scrolled = self.jump_scrolled.clone();
            // After the pending scroll to the end, which reset() queued; the position is
            // looked up again because rows may have been added meanwhile.
            glib::idle_add_local_once(move || {
                let Some(list) = list.upgrade() else { return };
                let position = (0..store.n_items())
                    .find(|&p| store.item(p).is_some_and(|o| item(&o).view.id == target));
                if let Some(position) = position {
                    list.scroll_to(position, gtk::ListScrollFlags::FOCUS, None);
                }
                scrolled.set(true);
            });
            return;
        }
        if target > first || self.complete.get() {
            // Inside the loaded range but missing: deleted, or not visible to this user.
            self.jump_target.set(None);
            self.notify(&gettext("The message is no longer in this conversation."));
        } else if self.jump_pages.get() >= MAX_JUMP_PAGES {
            self.jump_target.set(None);
            self.notify(&gettext(
                "The message is too far back. Scroll up to load older messages.",
            ));
        } else if !self.loading_older.get()
            && let Some(token) = self.token()
        {
            self.jump_pages.set(self.jump_pages.get() + 1);
            self.loading_older.set(true);
            (self.dispatch)(Command::LoadOlder {
                token,
                before: first,
            });
        }
    }

    pub fn append(self: &Rc<Self>, token: &str, messages: Vec<MessageView>) {
        if !self.is_current(token) {
            return;
        }
        let was_at_bottom =
            !self.jump_hold.get() && (self.stick_to_bottom.get() || self.at_bottom());
        let mut own = false;
        let mut fresh = Vec::new();
        for view in messages {
            own |= view.own;
            match self.position_of(view.id) {
                Ok(position) => self.store.splice(position, 1, &[boxed(view)]),
                Err(position) => {
                    if !view.own && !view.system {
                        fresh.push(view.clone());
                    }
                    self.store.insert(position, &boxed(view));
                }
            }
        }
        if own {
            self.jump_hold.set(false);
        }
        if was_at_bottom || own {
            self.scroll_to_end();
        }
        self.announce(&fresh);
        self.mark_read_if_visible();
        self.try_jump();
    }

    pub fn update(&self, token: &str, messages: Vec<MessageView>) {
        if !self.is_current(token) {
            return;
        }
        for view in messages {
            if let Ok(position) = self.position_of(view.id) {
                self.store.splice(position, 1, &[boxed(view)]);
            }
        }
    }

    pub fn prepend(&self, token: &str, messages: Vec<MessageView>, complete: bool) {
        if !self.is_current(token) {
            return;
        }
        let first = self
            .store
            .item(0)
            .map(|o| item(&o).view.id)
            .unwrap_or(i64::MAX);
        let objects: Vec<_> = messages
            .into_iter()
            .filter(|m| m.id < first)
            .map(boxed)
            .collect();
        let added = objects.len();
        self.store.splice(0, 0, &objects);
        self.complete.set(complete);
        self.loading_older.set(false);
        // An empty, incomplete page is how a failed load is answered.
        if added == 0 && !complete && self.jump_target.take().is_some() {
            self.notify(&gettext(
                "Older messages could not be loaded, so the message was not found.",
            ));
        }
        self.try_jump();
    }

    pub fn set_pending(&self, pending: &[PendingMessage]) {
        while let Some(row) = self.pending.first_child() {
            self.pending.remove(&row);
        }
        for message in pending {
            self.pending.append(&self.pending_row(message));
        }
        self.pending.set_visible(!pending.is_empty());
    }

    fn pending_row(&self, message: &PendingMessage) -> gtk::Widget {
        let status = if message.failed {
            gettext("Not sent")
        } else {
            gettext("Sending…")
        };
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&message.text))
            .subtitle(&status)
            .title_lines(2)
            .build();
        if message.failed {
            row.add_css_class("error");
            let retry = gtk::Button::builder()
                .label(gettext("Retry"))
                .valign(gtk::Align::Center)
                .build();
            let discard = gtk::Button::builder()
                .label(gettext("Discard"))
                .valign(gtk::Align::Center)
                .css_classes(["destructive-action"])
                .build();
            let local_id = message.local_id;
            let dispatch = self.dispatch.clone();
            retry.connect_clicked(move |_| dispatch(Command::RetrySend { local_id }));
            let dispatch = self.dispatch.clone();
            discard.connect_clicked(move |_| dispatch(Command::DiscardPending { local_id }));
            row.add_suffix(&retry);
            row.add_suffix(&discard);
        }
        row.upcast()
    }

    // Also ends editing: the bar shows either a reply or an edit.
    fn set_reply(&self, target: Option<&ChatItem>) {
        if self.editing.take().is_some() {
            self.input.buffer().set_text("");
        }
        self.cancel_reply
            .set_tooltip_text(Some(&gettext("Cancel reply")));
        self.reply_to.set(target.map(|t| t.view.id));
        match target {
            Some(target) => {
                let text = gettext_f(
                    "Replying to {author}: {text}",
                    &[
                        ("author", &target.view.author),
                        ("text", target.body.text()),
                    ],
                );
                self.reply_label.set_label(&text);
                self.reply_bar.set_visible(true);
                self.input
                    .announce(&text, gtk::AccessibleAnnouncementPriority::Medium);
            }
            None => {
                self.reply_bar.set_visible(false);
            }
        }
    }

    fn composer_text(&self) -> String {
        let buffer = self.input.buffer();
        buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), false)
            .to_string()
    }

    fn submit(&self) {
        let Some(token) = self.token() else { return };
        let buffer = self.input.buffer();
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
        if text.trim().is_empty() {
            return;
        }
        if let Some(message_id) = self.editing.take() {
            (self.dispatch)(Command::EditMessage {
                token,
                message_id,
                text: text.to_string(),
            });
            buffer.set_text("");
            self.set_reply(None);
            return;
        }
        (self.dispatch)(Command::Send {
            token,
            text: text.to_string(),
            reply_to: self.reply_to.get(),
        });
        buffer.set_text("");
        self.set_reply(None);
        self.scroll_to_end();
    }

    pub fn set_features(&self, features: ServerFeatures) {
        self.features.set(features);
    }

    fn find(&self, id: i64) -> Option<Rc<ChatItem>> {
        let position = self.position_of(id).ok()?;
        self.store.item(position).map(|object| item(&object))
    }

    fn can_edit(&self, view: &MessageView) -> bool {
        view.own
            && view.edit_text.is_some()
            && !view.system
            && !view.deleted
            && self.features.get().edit_messages
            && age_secs(view.timestamp) < EDIT_WINDOW_SECS
    }

    fn can_delete(&self, view: &MessageView) -> bool {
        view.own
            && !view.system
            && !view.deleted
            && (self.features.get().delete_messages_unlimited
                || age_secs(view.timestamp) < DELETE_WINDOW_SECS)
    }

    // Entries depend on the message; built when the menu opens.
    fn message_menu(&self, id: i64) -> Option<gio::Menu> {
        let chat_item = self.find(id)?;
        let view = &chat_item.view;
        let menu = gio::Menu::new();
        let target = id.to_variant();
        let entry = |label: &str, action: &str, target: Option<&glib::Variant>| {
            let entry = gio::MenuItem::new(Some(label), None);
            entry.set_action_and_target_value(Some(action), target);
            menu.append_item(&entry);
        };
        if !view.deleted {
            entry(&gettext("Reply"), "chat.reply", Some(&target));
            if self.features.get().reactions {
                entry(&gettext("Add reaction…"), "row.react", None);
            }
            entry(&gettext("Copy text"), "chat.copy", Some(&target));
            let links = links(view);
            if !links.is_empty() {
                let section = gio::Menu::new();
                for url in links {
                    // Menu labels use mnemonics: a literal underscore is written twice.
                    let shown = shorten(url).replace('_', "__");
                    let label = gettext_f("Open {link}", &[("link", &shown)]);
                    let link = gio::MenuItem::new(Some(&label), None);
                    link.set_action_and_target_value(
                        Some("chat.open-link"),
                        Some(&url.to_variant()),
                    );
                    section.append_item(&link);
                }
                menu.append_section(None, &section);
            }
        }
        if self.can_edit(view) {
            entry(&gettext("Edit"), "chat.edit", Some(&target));
        }
        if self.can_delete(view) {
            entry(&gettext("Delete…"), "chat.delete", Some(&target));
        }
        (menu.n_items() > 0).then_some(menu)
    }

    fn set_reaction(&self, message_id: i64, emoji: &str, add: bool) {
        if let Some(token) = self.token() {
            (self.dispatch)(Command::SetReaction {
                token,
                message_id,
                emoji: emoji.to_owned(),
                add,
            });
        }
    }

    fn copy_text(&self, id: i64) {
        if let Some(chat_item) = self.find(id) {
            self.list.clipboard().set_text(&chat_item.view.copy_text);
            self.list.announce(
                &gettext("Message text copied"),
                gtk::AccessibleAnnouncementPriority::Medium,
            );
        }
    }

    fn start_edit(&self, id: i64) {
        let Some(chat_item) = self.find(id) else {
            return;
        };
        if !self.can_edit(&chat_item.view) {
            return;
        }
        self.set_reply(None);
        self.editing.set(Some(id));
        let text = chat_item.view.edit_text.as_deref().unwrap_or_default();
        self.input.buffer().set_text(text);
        if let Some(mentions) = self.mentions() {
            mentions.ignore_current();
        }
        let text = gettext("Editing message. Enter saves, Escape cancels.");
        self.reply_label.set_label(&text);
        self.cancel_reply
            .set_tooltip_text(Some(&gettext("Cancel editing")));
        self.reply_bar.set_visible(true);
        self.input.grab_focus();
        self.input
            .announce(&text, gtk::AccessibleAnnouncementPriority::Medium);
    }

    fn edit_last_own(&self) -> bool {
        let count = self.store.n_items();
        let last_own = (0..count)
            .rev()
            .filter_map(|position| self.store.item(position).map(|object| item(&object)))
            .find(|chat_item| chat_item.view.own && !chat_item.view.system);
        match last_own {
            Some(chat_item) if self.can_edit(&chat_item.view) => {
                self.start_edit(chat_item.view.id);
                true
            }
            _ => false,
        }
    }

    fn confirm_delete(self: &Rc<Self>, id: i64) {
        let Some(chat_item) = self.find(id) else {
            return;
        };
        let dialog = adw::AlertDialog::new(
            Some(&gettext("Delete message?")),
            Some(&gettext(
                "The message is deleted for everyone in the conversation.",
            )),
        );
        dialog.add_response("cancel", &gettext("Cancel"));
        dialog.add_response("delete", &gettext("Delete"));
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let weak = Rc::downgrade(self);
        let message_id = chat_item.view.id;
        dialog.connect_response(None, move |_, response| {
            if response != "delete" {
                return;
            }
            if let Some(chat) = weak.upgrade()
                && let Some(token) = chat.token()
            {
                (chat.dispatch)(Command::DeleteMessage { token, message_id });
            }
        });
        dialog.present(Some(&self.list));
    }

    fn scrolled(&self, adjustment: &gtk::Adjustment) {
        // Scrolling up releases the bottom anchor; reaching the bottom sets it again.
        let value = adjustment.value();
        if self.at_bottom() {
            self.stick_to_bottom.set(true);
            // The user came back down after a jump: follow new messages again.
            if self.jump_scrolled.get() {
                self.jump_hold.set(false);
            }
        } else if value < self.last_scroll.get() - 1.0 {
            self.stick_to_bottom.set(false);
        }
        self.last_scroll.set(value);
        if adjustment.value() < adjustment.page_size()
            && !self.complete.get()
            && !self.loading_older.get()
            && let (Some(token), Some(first)) = (self.token(), self.store.item(0))
        {
            self.loading_older.set(true);
            (self.dispatch)(Command::LoadOlder {
                token,
                before: item(&first).view.id,
            });
        }
        self.mark_read_if_visible();
    }

    // The newest message counts as read once it is on screen in the focused window.
    pub fn mark_read_if_visible(&self) {
        let window_active = self
            .list
            .root()
            .and_downcast::<gtk::Window>()
            .is_some_and(|w| w.is_active());
        if !window_active || !self.at_bottom() || !self.list.is_mapped() {
            return;
        }
        let Some(token) = self.token() else { return };
        let count = self.store.n_items();
        let Some(last) = count.checked_sub(1).and_then(|i| self.store.item(i)) else {
            return;
        };
        let id = item(&last).view.id;
        if id > self.last_marked.get() {
            self.last_marked.set(id);
            (self.dispatch)(Command::MarkRead {
                token,
                message_id: id,
            });
        }
    }

    fn announce(self: &Rc<Self>, fresh: &[MessageView]) {
        let Some(last) = fresh.last() else { return };
        if !self.list.is_mapped() {
            return;
        }
        self.unannounced
            .set(self.unannounced.get() + fresh.len() as u32);
        *self.last_fresh.borrow_mut() = Some((last.author.clone(), last.text.clone()));
        let wait = self
            .announced_at
            .get()
            .map(|at| ANNOUNCE_INTERVAL.saturating_sub(at.elapsed()))
            .unwrap_or_default();
        if wait.is_zero() {
            self.flush_announcement();
        } else if !self.flush_scheduled.replace(true) {
            // Messages within the interval are announced together when it ends.
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(wait, move || {
                if let Some(chat) = weak.upgrade() {
                    chat.flush_announcement();
                }
            });
        }
    }

    fn flush_announcement(&self) {
        self.flush_scheduled.set(false);
        let waiting = self.unannounced.replace(0);
        let last = self.last_fresh.borrow_mut().take();
        let (Some((author, text)), true) = (last, waiting > 0) else {
            return;
        };
        let message = if waiting == 1 {
            gettext_f(
                "New message from {author}: {text}",
                &[("author", &author), ("text", &text)],
            )
        } else {
            let count = waiting.to_string();
            ngettext_f(
                "{count} new message",
                "{count} new messages",
                waiting,
                &[("count", &count)],
            )
        };
        self.announced_at.set(Some(Instant::now()));
        self.list
            .announce(&message, gtk::AccessibleAnnouncementPriority::Medium);
    }
}

// Builds rows for the message list. The action menu is created when it opens, the
// emoji chooser when it is first used: both are too costly for every bound row.
fn row_factory(chat: std::rc::Weak<ChatView>) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let weak = chat.clone();
    factory.connect_setup(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        let header = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["caption-heading"])
            .build();
        let reply_button = gtk::Button::builder()
            .icon_name("mail-reply-sender-symbolic")
            .tooltip_text(gettext("Reply"))
            .action_name("chat.reply")
            .css_classes(["flat", "circular"])
            .build();
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text(gettext("More actions"))
            .css_classes(["flat", "circular"])
            .build();
        let chat = weak.clone();
        more.set_create_popup_func(move |button| {
            if let Some(chat) = chat.upgrade() {
                button.set_menu_model(chat.message_menu(message_id(button)).as_ref());
            }
        });
        install_row_actions(&more, weak.clone());
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        top.append(&header);
        top.append(&reply_button);
        top.append(&more);
        let reply = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["dim-label", "caption"])
            .build();
        let body = WrappedText::default();
        let reactions = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .visible(false)
            .build();
        reactions.update_property(&[gtk::accessible::Property::Label(&gettext("Reactions"))]);
        let footer = gtk::Label::builder()
            .xalign(0.0)
            .css_classes(["dim-label", "caption"])
            .build();
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(12)
            .margin_end(12)
            .build();
        row.append(&top);
        row.append(&reply);
        row.append(&body);
        row.append(
            &gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(4)
                .visible(false)
                .build(),
        );
        row.append(&reactions);
        row.append(&footer);
        item.set_child(Some(&row));
    });
    factory.connect_bind(move |_, list_item| {
        let list_item = list_item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        let chat_item = item(&list_item.item().expect("bound item"));
        let row = list_item.child().and_downcast::<gtk::Box>().expect("row");
        let top = row.first_child().and_downcast::<gtk::Box>().expect("top");
        let header = top
            .first_child()
            .and_downcast::<gtk::Label>()
            .expect("header");
        let reply_button = header
            .next_sibling()
            .and_downcast::<gtk::Button>()
            .expect("reply");
        let more = reply_button
            .next_sibling()
            .and_downcast::<gtk::MenuButton>()
            .expect("more");
        let reply = top
            .next_sibling()
            .and_downcast::<gtk::Label>()
            .expect("reply label");
        let body = reply
            .next_sibling()
            .and_downcast::<WrappedText>()
            .expect("body");
        let files = body
            .next_sibling()
            .and_downcast::<gtk::Box>()
            .expect("attachments");
        let reactions = files
            .next_sibling()
            .and_downcast::<gtk::Box>()
            .expect("reactions");
        let footer = reactions
            .next_sibling()
            .and_downcast::<gtk::Label>()
            .expect("footer");

        let view = &chat_item.view;
        if header.label().as_str() != chat_item.header {
            header.set_label(&chat_item.header);
        }
        let replyable = !view.system && !view.deleted;
        reply_button.set_visible(replyable);
        reply_button.set_action_target_value(Some(&view.id.to_variant()));
        let reply_text = gettext_f("Reply to {author}", &[("author", &view.author)]);
        reply_button.update_property(&[gtk::accessible::Property::Label(&reply_text)]);
        // Deleted messages have no actions left: no button that opens nothing.
        more.set_visible(!view.system && !view.deleted);
        // Found by Ctrl+R through the focused row.
        if replyable {
            row.set_widget_name(&format!("{MESSAGE_PREFIX}{}", view.id));
        } else {
            row.set_widget_name("");
        }
        // Read by the popup function and the row actions.
        more.set_widget_name(&view.id.to_string());
        more.update_property(&[gtk::accessible::Property::Label(&gettext_f(
            "More actions for the message from {author}",
            &[("author", &view.author)],
        ))]);
        reply.set_label(chat_item.reply.as_deref().unwrap_or_default());
        reply.set_visible(chat_item.reply.is_some());
        body.set_text(&chat_item.body);
        body.set_visible(view.deleted || !view.text_is_attachments);
        attachments::bind(&files, view, |attachment| {
            chat.upgrade()?.preview_for(attachment)
        });
        if view.system || view.deleted {
            row.add_css_class("dim-label");
        } else {
            row.remove_css_class("dim-label");
        }
        let enabled = chat
            .upgrade()
            .is_some_and(|chat| chat.features.get().reactions);
        bind_reactions(&reactions, view, enabled, chat.clone());
        footer.set_label(chat_item.footer.as_deref().unwrap_or_default());
        footer.set_visible(chat_item.footer.is_some());
        list_item.set_accessible_label(&chat_item.accessible);
    });
    factory
}

const MESSAGE_PREFIX: &str = "message:";

fn message_id(widget: &impl IsA<gtk::Widget>) -> i64 {
    widget.as_ref().widget_name().parse().unwrap_or_default()
}

// One toggle button per reaction; pressed means the user's own reaction.
// The pressed state always shows the server's state: a click only sends the change,
// the row is rebound when the server confirms it.
fn bind_reactions(
    container: &gtk::Box,
    view: &MessageView,
    enabled: bool,
    chat: std::rc::Weak<ChatView>,
) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
    container.set_visible(!view.reactions.is_empty() && !view.deleted);
    if view.deleted {
        return;
    }
    for reaction in &view.reactions {
        let button = gtk::ToggleButton::builder()
            .label(format!("{} {}", reaction.emoji, reaction.count))
            .active(reaction.own)
            .sensitive(enabled)
            .css_classes(["flat", "caption"])
            .build();
        let count = reaction.count.to_string();
        let spoken = if reaction.own {
            ngettext_f(
                "{emoji} from {count} person including you, press to remove yours",
                "{emoji} from {count} people including you, press to remove yours",
                u32::try_from(reaction.count).unwrap_or(u32::MAX),
                &[("emoji", &reaction.emoji), ("count", &count)],
            )
        } else {
            ngettext_f(
                "{emoji} from {count} person, press to add yours",
                "{emoji} from {count} people, press to add yours",
                u32::try_from(reaction.count).unwrap_or(u32::MAX),
                &[("emoji", &reaction.emoji), ("count", &count)],
            )
        };
        button.update_property(&[gtk::accessible::Property::Label(&spoken)]);
        button.set_tooltip_text(Some(&spoken));
        let (id, emoji, own) = (view.id, reaction.emoji.clone(), reaction.own);
        let chat = chat.clone();
        button.connect_clicked(move |button| {
            button.set_active(own);
            if let Some(chat) = chat.upgrade() {
                chat.set_reaction(id, &emoji, !own);
            }
        });
        container.append(&button);
    }
}

// "row.react": the emoji chooser of one row, created on first use.
fn install_row_actions(more: &gtk::MenuButton, chat: std::rc::Weak<ChatView>) {
    let group = gio::SimpleActionGroup::new();
    let react = gio::SimpleAction::new("react", None);
    let anchor = more.downgrade();
    react.connect_activate(move |_, _| {
        let Some(anchor) = anchor.upgrade() else {
            return;
        };
        let chooser = gtk::EmojiChooser::new();
        chooser.set_parent(&anchor);
        let id = message_id(&anchor);
        let chat = chat.clone();
        chooser.connect_emoji_picked(move |_, emoji| {
            if let Some(chat) = chat.upgrade() {
                chat.set_reaction(id, emoji, true);
            }
        });
        chooser.connect_closed(|chooser| {
            // Unparenting inside the closed signal would destroy it mid-emission.
            let chooser = chooser.clone();
            glib::idle_add_local_once(move || chooser.unparent());
        });
        chooser.popup();
    });
    group.add_action(&react);
    more.insert_action_group("row", Some(&group));
}

fn composer() -> (gtk::Box, gtk::TextView, gtk::Button) {
    let label = gtk::Label::builder()
        .label(gettext("Message"))
        .xalign(0.0)
        .css_classes(["caption"])
        .build();
    let input = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .top_margin(6)
        .bottom_margin(6)
        .left_margin(6)
        .right_margin(6)
        .build();
    input.update_relation(&[gtk::accessible::Relation::LabelledBy(&[label.upcast_ref()])]);
    input.update_property(&[gtk::accessible::Property::Description(&gettext(
        "Enter sends, Shift+Enter starts a new line.",
    ))]);
    let input_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(160)
        .hexpand(true)
        .css_classes(["card"])
        .child(&input)
        .build();
    let send = gtk::Button::builder()
        .label(gettext("Send"))
        .valign(gtk::Align::End)
        .css_classes(["suggested-action"])
        .build();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.append(&input_scroller);
    row.append(&send);
    let composer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .margin_top(8)
        .margin_bottom(8)
        .margin_start(12)
        .margin_end(12)
        .build();
    composer.append(&label);
    composer.append(&row);
    (composer, input, send)
}

type MessageAction = fn(&Rc<ChatView>, i64);

fn shorten(url: &str) -> String {
    const MAX: usize = 50;
    let shown = url
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("mailto:");
    if shown.chars().count() <= MAX {
        shown.to_owned()
    } else {
        format!("{}…", shown.chars().take(MAX - 1).collect::<String>())
    }
}

fn age_secs(timestamp: i64) -> i64 {
    glib::real_time() / 1_000_000 - timestamp
}

// "chat.*" actions, targeted with the message id by the buttons and menus of rows.
pub fn install_actions(chat: &Rc<ChatView>, widget: &impl IsA<gtk::Widget>) {
    let group = gio::SimpleActionGroup::new();
    let targeted: [(&str, MessageAction); 3] = [
        ("copy", |chat, id| chat.copy_text(id)),
        ("edit", |chat, id| chat.start_edit(id)),
        ("delete", |chat, id| chat.confirm_delete(id)),
    ];
    for (name, run) in targeted {
        let action = gio::SimpleAction::new(name, Some(glib::VariantTy::INT64));
        let weak = Rc::downgrade(chat);
        action.connect_activate(move |_, parameter| {
            if let (Some(chat), Some(id)) = (weak.upgrade(), parameter.and_then(i64::from_variant))
            {
                run(&chat, id);
            }
        });
        group.add_action(&action);
    }
    let open_link = gio::SimpleAction::new("open-link", Some(glib::VariantTy::STRING));
    let weak = Rc::downgrade(chat);
    open_link.connect_activate(move |_, parameter| {
        if let (Some(chat), Some(url)) = (weak.upgrade(), parameter.and_then(String::from_variant))
        {
            crate::login::open_uri(&chat.list, &url);
        }
    });
    group.add_action(&open_link);
    let reply = gio::SimpleAction::new("reply", Some(glib::VariantTy::INT64));
    let weak = Rc::downgrade(chat);
    reply.connect_activate(move |_, parameter| {
        let (Some(chat), Some(id)) = (weak.upgrade(), parameter.and_then(i64::from_variant)) else {
            return;
        };
        if let Ok(position) = chat.position_of(id) {
            let target = item(&chat.store.item(position).expect("item"));
            chat.set_reply(Some(&target));
            chat.input.grab_focus();
        }
    });
    group.add_action(&reply);
    widget.insert_action_group("chat", Some(&group));
}
