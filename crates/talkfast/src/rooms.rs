use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use talk_core::{NotificationLevel, Presence, RoomKind, RoomSummary};

use crate::i18n::{gettext, ngettext_f};

// Conversation list in the sidebar. Updates replace only changed rows and keep
// selection and keyboard focus on the same conversation.
pub struct RoomList {
    pub page: adw::NavigationPage,
    pub title: adw::WindowTitle,
    list: gtk::ListView,
    store: gio::ListStore,
    selection: gtk::SingleSelection,
    current: RefCell<Vec<RoomSummary>>,
    active: RefCell<Option<String>>,
    // Focus requested before the first room list arrived.
    focus_pending: std::cell::Cell<bool>,
    pending_open: RefCell<Option<String>>,
}

// Marks a row with its room token, so focus can follow the room across updates.
const ROW_PREFIX: &str = "room:";

// Previews are shown on one line; message text may contain line breaks and markdown.
const PREVIEW_CHARS: usize = 120;

fn one_line(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match joined.char_indices().nth(PREVIEW_CHARS) {
        Some((cut, _)) => format!("{}…", &joined[..cut]),
        None => joined,
    }
}

fn summary(object: &glib::Object) -> std::cell::Ref<'_, RoomSummary> {
    object
        .downcast_ref::<glib::BoxedAnyObject>()
        .expect("room item")
        .borrow::<RoomSummary>()
}

pub fn accessible_label(room: &RoomSummary) -> String {
    let mut parts = vec![room.name.clone()];
    if room.unread > 0 {
        let count = room.unread.to_string();
        parts.push(ngettext_f(
            "{count} unread message",
            "{count} unread messages",
            u32::try_from(room.unread).unwrap_or(u32::MAX),
            &[("count", &count)],
        ));
    }
    if room.mentioned {
        parts.push(gettext("you were mentioned"));
    }
    if let Some(presence) = room.presence {
        parts.push(presence_label(presence));
    }
    if room.notification_level == NotificationLevel::Never {
        parts.push(gettext("notifications off"));
    }
    if let Some(preview) = &room.preview {
        parts.push(one_line(preview));
    }
    parts.join(", ")
}

impl RoomList {
    pub fn new(on_open: impl Fn(&RoomSummary) + 'static, menu: &gio::MenuModel) -> Rc<Self> {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::SingleSelection::builder()
            .model(&store)
            .autoselect(false)
            .can_unselect(true)
            .build();

        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
            let name = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            let preview = gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["dim-label", "caption"])
                .build();
            let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
            text.set_hexpand(true);
            text.append(&name);
            text.append(&preview);
            let muted = gtk::Image::builder()
                .icon_name("notifications-disabled-symbolic")
                .tooltip_text(gettext("Notifications off"))
                .build();
            let mention = gtk::Label::builder()
                .label("@")
                .css_classes(["accent", "heading"])
                .build();
            let badge = gtk::Label::builder()
                .css_classes(["accent", "caption-heading"])
                .valign(gtk::Align::Center)
                .build();
            let row = gtk::Box::builder()
                .spacing(8)
                .margin_top(6)
                .margin_bottom(6)
                .margin_start(6)
                .margin_end(6)
                .build();
            row.append(&text);
            row.append(&muted);
            row.append(&mention);
            row.append(&badge);
            item.set_child(Some(&row));
        });
        factory.connect_bind(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
            let object = item.item().expect("bound item");
            let room = summary(&object);
            let row = item.child().and_downcast::<gtk::Box>().expect("row");
            let text = row.first_child().and_downcast::<gtk::Box>().expect("text");
            let name = text
                .first_child()
                .and_downcast::<gtk::Label>()
                .expect("name");
            let preview = name
                .next_sibling()
                .and_downcast::<gtk::Label>()
                .expect("preview");
            let muted = text
                .next_sibling()
                .and_downcast::<gtk::Image>()
                .expect("muted");
            let mention = muted
                .next_sibling()
                .and_downcast::<gtk::Label>()
                .expect("mention");
            let badge = mention
                .next_sibling()
                .and_downcast::<gtk::Label>()
                .expect("badge");
            name.set_label(&room.name);
            // Unread rooms are bold and carry a count, never colour alone.
            if room.unread > 0 {
                name.add_css_class("heading");
            } else {
                name.remove_css_class("heading");
            }
            let second_line = match (room.presence, room.preview.as_deref()) {
                (Some(presence), Some(text)) => {
                    format!("{} · {}", presence_label(presence), one_line(text))
                }
                (Some(presence), None) => presence_label(presence),
                (None, text) => one_line(text.unwrap_or_default()),
            };
            preview.set_visible(!second_line.is_empty());
            preview.set_label(&second_line);
            muted.set_visible(room.notification_level == NotificationLevel::Never);
            mention.set_visible(room.mentioned);
            badge.set_label(&room.unread.to_string());
            badge.set_visible(room.unread > 0);
            item.set_accessible_label(&accessible_label(&room));
            row.set_widget_name(&format!("{ROW_PREFIX}{}", room.token));
        });

        let list = gtk::ListView::builder()
            .model(&selection)
            .factory(&factory)
            .single_click_activate(true)
            .css_classes(["navigation-sidebar"])
            .build();
        list.update_property(&[gtk::accessible::Property::Label(&gettext("Conversations"))]);

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build();
        let title = adw::WindowTitle::new(&gettext("Conversations"), "");
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(menu)
            .tooltip_text(gettext("Main menu"))
            .primary(true)
            .build();
        let new_chat = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .action_name("win.new-chat")
            .tooltip_text(gettext("New Chat (Ctrl+N)"))
            .build();
        new_chat.update_property(&[gtk::accessible::Property::Label(&gettext("New Chat"))]);
        let header = adw::HeaderBar::builder().title_widget(&title).build();
        header.pack_start(&new_chat);
        header.pack_end(&menu_button);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&scroller));
        let page = adw::NavigationPage::builder()
            .title(gettext("Conversations"))
            .child(&toolbar)
            .build();

        let rooms = Rc::new(Self {
            page,
            title,
            list,
            store,
            selection,
            current: RefCell::new(Vec::new()),
            active: RefCell::new(None),
            focus_pending: std::cell::Cell::new(false),
            pending_open: RefCell::new(None),
        });
        let weak = Rc::downgrade(&rooms);
        rooms.list.connect_activate(move |_, position| {
            let Some(rooms) = weak.upgrade() else { return };
            let Some(object) = rooms.store.item(position) else {
                return;
            };
            let room = summary(&object).clone();
            rooms.selection.set_selected(position);
            *rooms.active.borrow_mut() = Some(room.token.clone());
            on_open(&room);
        });
        rooms
    }

    pub fn update(&self, rooms: Vec<RoomSummary>) {
        if *self.current.borrow() == rooms {
            return;
        }
        let focused = self.focused_token();
        // Only the changed range is replaced; untouched rows keep their widgets.
        let (start, removed, added) = {
            let old = self.current.borrow();
            let prefix = old.iter().zip(&rooms).take_while(|(a, b)| a == b).count();
            let suffix = old[prefix..]
                .iter()
                .rev()
                .zip(rooms[prefix..].iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            (
                prefix,
                old.len() - prefix - suffix,
                rooms.len() - prefix - suffix,
            )
        };
        let objects: Vec<glib::BoxedAnyObject> = rooms[start..start + added]
            .iter()
            .cloned()
            .map(glib::BoxedAnyObject::new)
            .collect();
        self.store.splice(start as u32, removed as u32, &objects);
        *self.current.borrow_mut() = rooms;
        self.restore_selection();
        if let Some(token) = focused
            && let Some(position) = self.current.borrow().iter().position(|r| r.token == token)
            && self.focused_token().as_deref() != Some(token.as_str())
        {
            self.list
                .scroll_to(position as u32, gtk::ListScrollFlags::FOCUS, None);
        }
        if self.focus_pending.get() && self.store.n_items() > 0 {
            self.focus();
        }
        let pending = self.pending_open.borrow().clone();
        if let Some(token) = pending {
            self.open(&token);
        }
    }

    fn focused_token(&self) -> Option<String> {
        let mut widget = self.list.root()?.focus()?;
        let list = self.list.upcast_ref::<gtk::Widget>();
        while &widget != list {
            for candidate in [Some(widget.clone()), widget.first_child()]
                .into_iter()
                .flatten()
            {
                if let Some(token) = candidate.widget_name().strip_prefix(ROW_PREFIX) {
                    return Some(token.to_owned());
                }
            }
            widget = widget.parent()?;
        }
        None
    }

    fn restore_selection(&self) {
        let active = self.active.borrow();
        let position = active
            .as_ref()
            .and_then(|token| self.current.borrow().iter().position(|r| &r.token == token));
        match position {
            Some(position) => self.selection.set_selected(position as u32),
            None => self.selection.set_selected(gtk::INVALID_LIST_POSITION),
        }
    }

    pub fn rooms(&self) -> Vec<RoomSummary> {
        self.current.borrow().clone()
    }

    pub fn clear(&self) {
        *self.active.borrow_mut() = None;
        self.pending_open.borrow_mut().take();
        self.update(Vec::new());
    }

    // Opens a conversation by token, e.g. from a desktop notification. A room the
    // list does not know yet (new invitation) opens once a room sync brings it.
    pub fn open(&self, token: &str) {
        let position = self.current.borrow().iter().position(|r| r.token == token);
        match position {
            Some(position) => {
                self.pending_open.borrow_mut().take();
                self.list
                    .scroll_to(position as u32, gtk::ListScrollFlags::FOCUS, None);
                self.list
                    .emit_by_name::<()>("activate", &[&(position as u32)]);
            }
            None => *self.pending_open.borrow_mut() = Some(token.to_owned()),
        }
    }

    // The conversation was closed (e.g. marked as unread); focus goes to its row in
    // the list, which stays unselected.
    pub fn deselect(&self, token: &str) {
        *self.active.borrow_mut() = None;
        self.selection.set_selected(gtk::INVALID_LIST_POSITION);
        let position = self.current.borrow().iter().position(|r| r.token == token);
        match position {
            Some(position) => {
                self.list
                    .scroll_to(position as u32, gtk::ListScrollFlags::FOCUS, None);
            }
            None => self.focus(),
        }
    }

    // Alt+Up/Down: opens the previous or next conversation.
    pub fn activate_relative(&self, delta: i32) {
        let count = self.store.n_items() as i32;
        if count == 0 {
            return;
        }
        let current = self.selection.selected();
        let next = if current == gtk::INVALID_LIST_POSITION {
            0
        } else {
            (current as i32 + delta).clamp(0, count - 1)
        };
        self.list
            .scroll_to(next as u32, gtk::ListScrollFlags::FOCUS, None);
        self.list.emit_by_name::<()>("activate", &[&(next as u32)]);
    }

    // Next room with unread messages in this direction, without wrapping around.
    pub fn activate_unread(&self, delta: i32) {
        let target = {
            let rooms = self.current.borrow();
            let selected = self.selection.selected();
            let start = if selected == gtk::INVALID_LIST_POSITION {
                if delta > 0 { -1 } else { rooms.len() as i32 }
            } else {
                selected as i32
            };
            let mut position = start + delta;
            let mut found = None;
            while position >= 0 && (position as usize) < rooms.len() {
                let room = &rooms[position as usize];
                if room.unread > 0 || room.mentioned {
                    found = Some(position as u32);
                    break;
                }
                position += delta;
            }
            found
        };
        if let Some(next) = target {
            self.list.scroll_to(next, gtk::ListScrollFlags::FOCUS, None);
            self.list.emit_by_name::<()>("activate", &[&next]);
        }
    }

    pub fn contains_focus(&self) -> bool {
        self.list
            .root()
            .and_then(|root| root.focus())
            .is_some_and(|focus| focus.is_ancestor(&self.list))
    }

    pub fn focus(&self) {
        self.focus_pending.set(self.store.n_items() == 0);
        let selected = self.selection.selected();
        let position = if selected == gtk::INVALID_LIST_POSITION {
            0
        } else {
            selected
        };
        if self.store.n_items() > 0 {
            self.list
                .scroll_to(position, gtk::ListScrollFlags::FOCUS, None);
        }
    }
}

pub fn kind_label(kind: RoomKind) -> String {
    match kind {
        RoomKind::OneToOne => gettext("Direct conversation"),
        RoomKind::Group => gettext("Group conversation"),
        RoomKind::Public => gettext("Public conversation"),
        RoomKind::NoteToSelf => gettext("Note to self"),
        RoomKind::Other => String::new(),
    }
}

pub fn presence_label(presence: Presence) -> String {
    match presence {
        Presence::Online => gettext("Online"),
        Presence::Away => gettext("Away"),
        Presence::Busy => gettext("Busy"),
        Presence::DoNotDisturb => gettext("Do not disturb"),
        Presence::Invisible => gettext("Invisible"),
        Presence::Offline => gettext("Offline"),
    }
}

pub fn unread_subtitle(room: &RoomSummary) -> String {
    let mut parts = vec![kind_label(room.kind)];
    if room.read_only {
        parts.push(gettext("read only"));
    }
    if let Some(presence) = room.presence {
        parts.push(presence_label(presence));
    }
    if let Some(message) = &room.status_message {
        parts.push(one_line(message));
    }
    parts.retain(|p| !p.is_empty());
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::one_line;

    #[test]
    fn previews_are_single_line_and_short() {
        assert_eq!(one_line("## Neu\n- eins\n\n- zwei"), "## Neu - eins - zwei");
        let long = "ä".repeat(200);
        let cut = one_line(&long);
        assert_eq!(cut.chars().count(), 121);
        assert!(cut.ends_with('…'));
    }
}
