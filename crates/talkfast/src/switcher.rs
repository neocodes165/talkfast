// Ctrl+K: jump to a conversation by typing part of its name. Matching is local, over
// the room list the app already has.
use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use talk_core::RoomSummary;

use crate::i18n::{gettext, ngettext_f};
use crate::rooms::accessible_label;

const MAX_RESULTS: usize = 50;

pub struct Switcher {
    pub dialog: adw::Dialog,
    search: gtk::SearchEntry,
    results: gtk::ListBox,
    status: gtk::Label,
    rooms: RefCell<Vec<RoomSummary>>,
    // Opened by the window once the dialog has closed, so focus lands in that chat.
    chosen: RefCell<Option<String>>,
    // In the order of the rows in `results`.
    shown: RefCell<Vec<String>>,
}

impl Switcher {
    pub fn new(rooms: Vec<RoomSummary>) -> Rc<Self> {
        let search = gtk::SearchEntry::builder()
            .placeholder_text(gettext("Conversation name"))
            .build();
        search.update_property(&[gtk::accessible::Property::Label(&gettext(
            "Go to conversation",
        ))]);
        let results = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Browse)
            .css_classes(["boxed-list"])
            .build();
        results.update_property(&[gtk::accessible::Property::Label(&gettext("Conversations"))]);
        let status = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label"])
            .build();
        let hint = gtk::Label::builder()
            .label(gettext(
                "Enter opens the first conversation, Down moves into the list.",
            ))
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label", "caption"])
            .build();
        search.update_relation(&[gtk::accessible::Relation::DescribedBy(&[
            hint.upcast_ref(),
            status.upcast_ref(),
        ])]);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(360)
            .child(&results)
            .build();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(12)
            .margin_bottom(18)
            .margin_start(18)
            .margin_end(18)
            .build();
        content.append(&search);
        content.append(&hint);
        content.append(&status);
        content.append(&scroller);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&content));
        let dialog = adw::Dialog::builder()
            .title(gettext("Go to Conversation"))
            .content_width(420)
            .child(&toolbar)
            .focus_widget(&search)
            .build();

        let switcher = Rc::new(Self {
            dialog,
            search,
            results,
            status,
            rooms: RefCell::new(rooms),
            chosen: RefCell::new(None),
            shown: RefCell::new(Vec::new()),
        });

        let weak = Rc::downgrade(&switcher);
        switcher.search.connect_search_changed(move |_| {
            if let Some(switcher) = weak.upgrade() {
                switcher.refresh();
            }
        });
        let weak = Rc::downgrade(&switcher);
        switcher.search.connect_activate(move |_| {
            if let Some(switcher) = weak.upgrade() {
                let first = switcher.shown.borrow().first().cloned();
                switcher.choose(first);
            }
        });
        // The entry handles Escape itself (stop-search), so the dialog would not see it.
        let weak = Rc::downgrade(&switcher);
        switcher.search.connect_stop_search(move |_| {
            if let Some(switcher) = weak.upgrade() {
                switcher.dialog.close();
            }
        });
        let weak = Rc::downgrade(&switcher);
        switcher.search.connect_next_match(move |_| {
            if let Some(switcher) = weak.upgrade() {
                switcher.focus_results();
            }
        });
        // SearchEntry maps Down only with a modifier to next-match; plain Down also
        // moves into the list.
        let keys = gtk::EventControllerKey::new();
        // Capture: the entry's text field would otherwise see Down first.
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&switcher);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Down
                && let Some(switcher) = weak.upgrade()
                && switcher.focus_results()
            {
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
        });
        switcher.search.add_controller(keys);
        let weak = Rc::downgrade(&switcher);
        switcher.results.connect_row_activated(move |_, row| {
            if let Some(switcher) = weak.upgrade() {
                let token = switcher.shown.borrow().get(row.index() as usize).cloned();
                switcher.choose(token);
            }
        });
        switcher.refresh();
        switcher
    }

    fn choose(&self, token: Option<String>) {
        if let Some(token) = token {
            *self.chosen.borrow_mut() = Some(token);
            self.dialog.close();
        }
    }

    pub fn take_chosen(&self) -> Option<String> {
        self.chosen.borrow_mut().take()
    }

    // Room list updates while the dialog is open: new rooms, counts, removed rooms.
    pub fn set_rooms(&self, rooms: Vec<RoomSummary>) {
        if *self.rooms.borrow() == rooms {
            return;
        }
        // Rows are rebuilt; keyboard focus follows the same conversation.
        let focused = self
            .results
            .focus_child()
            .and_downcast::<gtk::ListBoxRow>()
            .and_then(|row| self.shown.borrow().get(row.index() as usize).cloned());
        *self.rooms.borrow_mut() = rooms;
        self.refresh_list();
        if let Some(token) = focused {
            let position = self.shown.borrow().iter().position(|t| *t == token);
            match position.and_then(|p| self.results.row_at_index(p as i32)) {
                Some(row) => {
                    self.results.select_row(Some(&row));
                    row.grab_focus();
                }
                None => {
                    self.search.grab_focus();
                }
            }
        }
    }

    fn focus_results(&self) -> bool {
        match self.results.row_at_index(0) {
            Some(row) => {
                self.results.select_row(Some(&row));
                row.grab_focus()
            }
            None => false,
        }
    }

    fn refresh(&self) {
        let text = self.refresh_list();
        if !self.search.text().is_empty() {
            self.search
                .announce(&text, gtk::AccessibleAnnouncementPriority::Medium);
        }
    }

    // Rebuilds the rows; returns the status text.
    fn refresh_list(&self) -> String {
        let query = self.search.text();
        let rooms = self.rooms.borrow();
        let matches = matching(&rooms, query.as_str());
        while let Some(row) = self.results.row_at_index(0) {
            self.results.remove(&row);
        }
        let mut shown = self.shown.borrow_mut();
        shown.clear();
        for room in matches.iter().take(MAX_RESULTS) {
            let row = adw::ActionRow::builder()
                .title(&room.name)
                .use_markup(false)
                .activatable(true)
                .build();
            if room.unread > 0 {
                let badge = gtk::Label::builder()
                    .label(room.unread.to_string())
                    .css_classes(["accent", "caption-heading"])
                    .valign(gtk::Align::Center)
                    .build();
                row.add_suffix(&badge);
            }
            row.upcast_ref::<gtk::Widget>()
                .update_property(&[gtk::accessible::Property::Label(&accessible_label(room))]);
            self.results.append(&row);
            shown.push(room.token.clone());
        }
        let count = matches.len();
        let text = if count == 0 {
            gettext("No conversation matches.")
        } else {
            ngettext_f(
                "{count} conversation",
                "{count} conversations",
                u32::try_from(count).unwrap_or(u32::MAX),
                &[("count", &count.to_string())],
            )
        };
        self.status.set_label(&text);
        text
    }
}

// All words of the query must occur in the name, case-insensitively. Names that start
// with the query come first; otherwise the room list order (latest activity) holds.
fn matching<'a>(rooms: &'a [RoomSummary], query: &str) -> Vec<&'a RoomSummary> {
    let query = query.trim().to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut found: Vec<(bool, &RoomSummary)> = rooms
        .iter()
        .filter_map(|room| {
            let name = room.name.to_lowercase();
            words
                .iter()
                .all(|word| name.contains(word))
                .then(|| (!query.is_empty() && name.starts_with(&query), room))
        })
        .collect();
    // Stable: equal keys keep the list order.
    found.sort_by_key(|(prefix, _)| !prefix);
    found.into_iter().map(|(_, room)| room).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use talk_core::{NotificationLevel, RoomKind};

    fn room(token: &str, name: &str) -> RoomSummary {
        RoomSummary {
            token: token.into(),
            name: name.into(),
            kind: RoomKind::Group,
            unread: 0,
            mentioned: false,
            preview: None,
            read_only: false,
            last_activity: 0,
            favorite: false,
            notification_level: NotificationLevel::Default,
            presence: None,
            status_message: None,
        }
    }

    #[test]
    fn rooms_match_all_words_and_prefixes_come_first() {
        let rooms = [
            room("a", "Team Backend"),
            room("b", "Backend Review"),
            room("c", "Anna Maier"),
        ];
        let tokens = |query| {
            matching(&rooms, query)
                .iter()
                .map(|r| r.token.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(tokens("back"), ["b", "a"]);
        assert_eq!(tokens("BACKEND team"), ["a"]);
        assert_eq!(tokens(""), ["a", "b", "c"]);
        assert!(tokens("xyz").is_empty());
    }
}
