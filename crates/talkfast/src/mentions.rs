// Mention autocomplete for the composer: typing `@` plus a few letters shows server
// suggestions above the text field. Focus stays in the text field; Up/Down choose,
// Enter or Tab insert, Escape closes. Changes are announced to screen readers.
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use talk_core::MentionView;

use crate::i18n::{gettext_f, ngettext_f};

// Waits for a pause in typing before asking the server.
const SEARCH_DELAY: Duration = Duration::from_millis(200);
// Longer words after `@` are no mention being typed.
const MAX_QUERY_CHARS: usize = 40;

// The `@word` before the cursor: char offset of the `@` and the word after it.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Query {
    start: i32,
    text: String,
}

pub struct MentionPopup {
    input: gtk::TextView,
    popover: gtk::Popover,
    scroller: gtk::ScrolledWindow,
    list: gtk::ListBox,
    search: Box<dyn Fn(String)>,
    query: RefCell<Option<Query>>,
    // `@` position the user closed with Escape; stays closed until a new `@`.
    dismissed: Cell<Option<i32>>,
    suggestions: RefCell<Vec<MentionView>>,
    pending: RefCell<Option<glib::SourceId>>,
    // `@` position whose suggestions were announced; one announcement per mention.
    announced: Cell<Option<i32>>,
}

impl MentionPopup {
    pub fn new(input: &gtk::TextView, search: impl Fn(String) + 'static) -> Rc<Self> {
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .css_classes(["navigation-sidebar"])
            .build();
        list.update_property(&[gtk::accessible::Property::Label(&crate::i18n::gettext(
            "Mention suggestions",
        ))]);
        let scroller = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(280)
            .min_content_width(240)
            .build();
        // Not autohide: the popover must not take focus away from the text field.
        let popover = gtk::Popover::builder()
            .child(&scroller)
            .autohide(false)
            .has_arrow(false)
            .can_focus(false)
            .position(gtk::PositionType::Top)
            .build();
        popover.set_parent(input);
        let popup = Rc::new(Self {
            input: input.clone(),
            popover,
            scroller,
            list,
            search: Box::new(search),
            query: RefCell::new(None),
            dismissed: Cell::new(None),
            suggestions: RefCell::new(Vec::new()),
            pending: RefCell::new(None),
            announced: Cell::new(None),
        });
        let weak = Rc::downgrade(&popup);
        popup.list.connect_row_activated(move |_, row| {
            if let Some(popup) = weak.upgrade() {
                popup.insert(row.index());
            }
        });
        let buffer = input.buffer();
        let weak = Rc::downgrade(&popup);
        buffer.connect_changed(move |_| {
            if let Some(popup) = weak.upgrade() {
                popup.update();
            }
        });
        let weak = Rc::downgrade(&popup);
        buffer.connect_mark_set(move |buffer, _, mark| {
            if mark == &buffer.get_insert()
                && let Some(popup) = weak.upgrade()
            {
                popup.update();
            }
        });
        popup
    }

    pub fn is_open(&self) -> bool {
        self.popover.is_visible()
    }

    // Answer of the server for `query`; answers to older queries are dropped.
    pub fn show(&self, query: &str, suggestions: Vec<MentionView>) {
        let current = self.query.borrow().as_ref().map(|q| q.text.clone());
        if current.as_deref() != Some(query) {
            return;
        }
        while let Some(row) = self.list.row_at_index(0) {
            self.list.remove(&row);
        }
        for suggestion in &suggestions {
            self.list.append(&suggestion_row(suggestion));
        }
        let count = suggestions.len() as u32;
        // A word typed out in full picks its own entry, not the first one.
        let exact = suggestions
            .iter()
            .position(|s| s.id.eq_ignore_ascii_case(query))
            .unwrap_or(0);
        *self.suggestions.borrow_mut() = suggestions;
        if count == 0 {
            self.popover.popdown();
            return;
        }
        self.list
            .select_row(self.list.row_at_index(exact as i32).as_ref());
        self.place();
        self.popover.popup();
        let start = self.query.borrow().as_ref().map(|q| q.start);
        if self.announced.replace(start) != start {
            self.announce(&ngettext_f(
                "{count} suggestion. Up and Down choose, Enter inserts.",
                "{count} suggestions. Up and Down choose, Enter inserts.",
                count,
                &[("count", &count.to_string())],
            ));
        }
    }

    pub fn close(&self) {
        if let Some(source) = self.pending.borrow_mut().take() {
            source.remove();
        }
        self.query.borrow_mut().take();
        self.announced.set(None);
        self.popover.popdown();
    }

    // For text the program puts into the composer (e.g. a message to edit): a mention
    // at its end is complete and must not open the popup.
    pub fn ignore_current(&self) {
        self.close();
        self.dismissed
            .set(current_query(&self.input.buffer()).map(|q| q.start));
    }

    // Keys while the popup is open; true when the key was used.
    pub fn handle_key(&self, key: gtk::gdk::Key, state: gtk::gdk::ModifierType) -> bool {
        if !self.is_open() {
            return false;
        }
        use gtk::gdk::{Key, ModifierType};
        let modified = state.intersects(
            ModifierType::SHIFT_MASK | ModifierType::CONTROL_MASK | ModifierType::ALT_MASK,
        );
        match key {
            _ if modified => false,
            Key::Down | Key::Up => {
                let count = self.suggestions.borrow().len() as i32;
                let current = self.list.selected_row().map_or(-1, |row| row.index());
                let next = if key == Key::Down {
                    (current + 1).rem_euclid(count)
                } else {
                    (current - 1).rem_euclid(count)
                };
                if let Some(row) = self.list.row_at_index(next) {
                    self.list.select_row(Some(&row));
                    self.scroll_to(&row);
                }
                if let Some(suggestion) = self.suggestions.borrow().get(next as usize) {
                    self.announce(&suggestion_label(suggestion));
                }
                true
            }
            Key::Return | Key::KP_Enter | Key::Tab => {
                let index = self.list.selected_row().map_or(0, |row| row.index());
                self.insert(index);
                true
            }
            Key::Escape => {
                self.dismissed
                    .set(self.query.borrow().as_ref().map(|q| q.start));
                self.close();
                true
            }
            _ => false,
        }
    }

    fn update(self: &Rc<Self>) {
        let query = current_query(&self.input.buffer());
        if query.as_ref().map(|q| q.start) != self.dismissed.get() {
            self.dismissed.set(None);
        }
        let Some(query) = query.filter(|q| Some(q.start) != self.dismissed.get()) else {
            self.close();
            return;
        };
        if self.query.borrow().as_ref() == Some(&query) {
            return;
        }
        *self.query.borrow_mut() = Some(query.clone());
        if let Some(source) = self.pending.borrow_mut().take() {
            source.remove();
        }
        // The shown entries belong to the old word: Enter must not insert one of them.
        self.popover.popdown();
        let text = query.text;
        let pending = glib::timeout_add_local_once(SEARCH_DELAY, {
            let popup = Rc::downgrade(self);
            move || {
                if let Some(popup) = popup.upgrade() {
                    popup.pending.borrow_mut().take();
                    (popup.search)(text);
                }
            }
        });
        *self.pending.borrow_mut() = Some(pending);
    }

    fn insert(&self, index: i32) {
        let Some(suggestion) = self.suggestions.borrow().get(index as usize).cloned() else {
            return;
        };
        let Some(query) = self.query.borrow_mut().take() else {
            return;
        };
        let buffer = self.input.buffer();
        let mut start = buffer.iter_at_offset(query.start);
        // The rest of the word after the cursor belongs to the mention being replaced.
        let mut end = buffer.iter_at_mark(&buffer.get_insert());
        while !end.ends_line() && !end.char().is_whitespace() {
            end.forward_char();
        }
        buffer.begin_user_action();
        buffer.delete(&mut start, &mut end);
        buffer.insert(&mut start, &format!("{} ", suggestion.markup));
        buffer.end_user_action();
        self.close();
        self.announce(&gettext_f(
            "{name} mentioned",
            &[("name", &suggestion.label)],
        ));
    }

    // Points the popover at the `@` being completed.
    fn place(&self) {
        let Some(query) = self.query.borrow().clone() else {
            return;
        };
        let buffer = self.input.buffer();
        let location = self
            .input
            .iter_location(&buffer.iter_at_offset(query.start));
        let (x, y) = self.input.buffer_to_window_coords(
            gtk::TextWindowType::Widget,
            location.x(),
            location.y(),
        );
        self.popover
            .set_pointing_to(Some(&gtk::gdk::Rectangle::new(x, y, 1, location.height())));
    }

    // The selection moves without focus, so the list is scrolled by hand.
    fn scroll_to(&self, row: &gtk::ListBoxRow) {
        let Some(bounds) = row.compute_bounds(&self.list) else {
            return;
        };
        let adjustment = self.scroller.vadjustment();
        let (top, bottom) = (bounds.y() as f64, (bounds.y() + bounds.height()) as f64);
        if top < adjustment.value() {
            adjustment.set_value(top);
        } else if bottom > adjustment.value() + adjustment.page_size() {
            adjustment.set_value(bottom - adjustment.page_size());
        }
    }

    fn announce(&self, text: &str) {
        self.input
            .announce(text, gtk::AccessibleAnnouncementPriority::Medium);
    }
}

impl Drop for MentionPopup {
    fn drop(&mut self) {
        self.popover.unparent();
    }
}

// `@` at the start or after whitespace, followed by up to MAX_QUERY_CHARS
// non-whitespace characters up to the cursor.
fn current_query(buffer: &gtk::TextBuffer) -> Option<Query> {
    let cursor = buffer.iter_at_mark(&buffer.get_insert());
    let mut line_start = cursor;
    line_start.set_line_offset(0);
    let before = buffer.text(&line_start, &cursor, false);
    find_query(&before).map(|(at, text)| Query {
        start: line_start.offset() + at,
        text,
    })
}

// Char offset of the `@` within `before` and the word after it.
fn find_query(before: &str) -> Option<(i32, String)> {
    let chars: Vec<char> = before.chars().collect();
    let at = chars.iter().rposition(|c| *c == '@')?;
    let word: String = chars[at + 1..].iter().collect();
    let starts_word = at == 0 || chars[at - 1].is_whitespace();
    // `@"…` is a mention already written in its final form.
    let plain = !word.chars().any(|c| c.is_whitespace() || c == '"');
    (starts_word && plain && word.chars().count() <= MAX_QUERY_CHARS).then_some((at as i32, word))
}

fn suggestion_label(suggestion: &MentionView) -> String {
    match &suggestion.detail {
        Some(detail) => format!("{}, {detail}", suggestion.label),
        None => suggestion.label.clone(),
    }
}

fn suggestion_row(suggestion: &MentionView) -> gtk::ListBoxRow {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
    content.append(
        &gtk::Label::builder()
            .label(&suggestion.label)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build(),
    );
    if let Some(detail) = &suggestion.detail {
        content.append(
            &gtk::Label::builder()
                .label(detail)
                .xalign(0.0)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
    }
    let row = gtk::ListBoxRow::builder()
        .child(&content)
        .can_focus(false)
        .build();
    row.update_property(&[gtk::accessible::Property::Label(&suggestion_label(
        suggestion,
    ))]);
    row
}

#[cfg(test)]
mod tests {
    use super::find_query;

    #[test]
    fn query_needs_an_at_that_starts_a_word() {
        assert_eq!(find_query("Hi @bo"), Some((3, "bo".into())));
        assert_eq!(find_query("@"), Some((0, String::new())));
        assert_eq!(find_query("mail@example"), None);
        assert_eq!(find_query("Hi @bob und"), None);
        assert_eq!(find_query("Grüße @ä"), Some((6, "ä".into())));
        assert_eq!(find_query("Hi @\"bob\""), None);
    }
}
