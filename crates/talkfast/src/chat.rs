use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use talk_core::{Command, MessageView, PendingMessage};

use crate::i18n::{gettext, gettext_f, ngettext_f};
use crate::text::{LaidOutText, WrappedText, invalidate_layouts};
use crate::window::Dispatch;

// At most one screen reader announcement of new messages in this interval; further
// messages are summarised in the next one.
const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(3);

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
        let mut footer = Vec::new();
        if view.edited && !view.deleted {
            footer.push(gettext("edited"));
        }
        if !view.reactions.is_empty() {
            footer.push(
                view.reactions
                    .iter()
                    .map(|r| format!("{} {}", r.emoji, r.count))
                    .collect::<Vec<_>>()
                    .join("  "),
            );
        }
        let footer = (!footer.is_empty()).then(|| footer.join(" · "));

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
        if view.edited && !view.deleted {
            spoken.push(gettext("edited"));
        }
        Rc::new(Self {
            header,
            reply,
            body: LaidOutText::new(body),
            footer,
            accessible: spoken.join(". "),
            view,
        })
    }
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
    input: gtk::TextView,
    dispatch: Dispatch,
    token: RefCell<Option<String>>,
    reply_to: Cell<Option<i64>>,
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
}

impl ChatView {
    pub fn new(dispatch: Dispatch) -> Rc<Self> {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let list = gtk::ListView::builder()
            .model(&gtk::NoSelection::new(Some(store.clone())))
            .factory(&row_factory())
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
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::builder().title_widget(&title).build());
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
            input,
            dispatch,
            token: RefCell::new(None),
            reply_to: Cell::new(None),
            complete: Cell::new(false),
            loading_older: Cell::new(false),
            last_marked: Cell::new(0),
            announced_at: Cell::new(None),
            unannounced: Cell::new(0),
            last_fresh: RefCell::new(None),
            flush_scheduled: Cell::new(false),
            stick_to_bottom: Cell::new(true),
            last_scroll: Cell::new(0.0),
        });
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
            match key {
                gdk::Key::Return | gdk::Key::KP_Enter
                    if !state.contains(gdk::ModifierType::SHIFT_MASK) =>
                {
                    chat.submit();
                    glib::Propagation::Stop
                }
                gdk::Key::Escape if chat.reply_to.get().is_some() => {
                    chat.set_reply(None);
                    glib::Propagation::Stop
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

    pub fn token(&self) -> Option<String> {
        self.token.borrow().clone()
    }

    pub fn open(&self, token: &str, name: &str, subtitle: &str) {
        *self.token.borrow_mut() = Some(token.to_owned());
        self.store.remove_all();
        self.set_pending(&[]);
        self.set_reply(None);
        self.complete.set(false);
        self.loading_older.set(false);
        self.last_marked.set(0);
        self.unannounced.set(0);
        self.last_fresh.borrow_mut().take();
        self.set_title(name, subtitle);
        self.stack.set_visible_child_name("chat");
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
        self.store.remove_all();
        self.set_pending(&[]);
        self.stack.set_visible_child_name("empty");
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
    }

    pub fn append(self: &Rc<Self>, token: &str, messages: Vec<MessageView>) {
        if !self.is_current(token) {
            return;
        }
        let was_at_bottom = self.stick_to_bottom.get() || self.at_bottom();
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
        if was_at_bottom || own {
            self.scroll_to_end();
        }
        self.announce(&fresh);
        self.mark_read_if_visible();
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
        self.store.splice(0, 0, &objects);
        self.complete.set(complete);
        self.loading_older.set(false);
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

    fn set_reply(&self, target: Option<&ChatItem>) {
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

    fn submit(&self) {
        let Some(token) = self.token() else { return };
        let buffer = self.input.buffer();
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
        if text.trim().is_empty() {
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

    fn scrolled(&self, adjustment: &gtk::Adjustment) {
        // Scrolling up releases the bottom anchor; reaching the bottom sets it again.
        let value = adjustment.value();
        if self.at_bottom() {
            self.stick_to_bottom.set(true);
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

fn row_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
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
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        top.append(&header);
        top.append(&reply_button);
        let reply = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["dim-label", "caption"])
            .build();
        let body = WrappedText::default();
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
        row.append(&footer);
        item.set_child(Some(&row));
    });
    factory.connect_bind(|_, list_item| {
        let list_item = list_item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        let chat = item(&list_item.item().expect("bound item"));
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
        let reply = top
            .next_sibling()
            .and_downcast::<gtk::Label>()
            .expect("reply label");
        let body = reply
            .next_sibling()
            .and_downcast::<WrappedText>()
            .expect("body");
        let footer = body
            .next_sibling()
            .and_downcast::<gtk::Label>()
            .expect("footer");

        if header.label().as_str() != chat.header {
            header.set_label(&chat.header);
        }
        let replyable = !chat.view.system && !chat.view.deleted;
        reply_button.set_visible(replyable);
        reply_button.set_action_target_value(Some(&chat.view.id.to_variant()));
        let reply_text = gettext_f("Reply to {author}", &[("author", &chat.view.author)]);
        reply_button.update_property(&[gtk::accessible::Property::Label(&reply_text)]);
        reply.set_label(chat.reply.as_deref().unwrap_or_default());
        reply.set_visible(chat.reply.is_some());
        body.set_text(&chat.body);
        if chat.view.system || chat.view.deleted {
            row.add_css_class("dim-label");
        } else {
            row.remove_css_class("dim-label");
        }
        footer.set_label(chat.footer.as_deref().unwrap_or_default());
        footer.set_visible(chat.footer.is_some());
        list_item.set_accessible_label(&chat.accessible);
    });
    factory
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

// "chat.reply" action, targeted by the reply button of each message row.
pub fn install_actions(chat: &Rc<ChatView>, widget: &impl IsA<gtk::Widget>) {
    let group = gio::SimpleActionGroup::new();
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
