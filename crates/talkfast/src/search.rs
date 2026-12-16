// Ctrl+F: searches messages in all conversations through the server, which covers the
// whole history and not only what this computer has cached.
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use talk_core::{Command, SearchHitView, SearchResults};

use crate::i18n::{gettext, gettext_f, ngettext_f};
use crate::window::Dispatch;

// Waits for a pause in typing before asking the server.
const SEARCH_DELAY: Duration = Duration::from_millis(300);
// Shorter terms match too much to be useful.
const MIN_QUERY_CHARS: usize = 2;

pub struct SearchDialog {
    pub dialog: adw::Dialog,
    search: gtk::SearchEntry,
    results: gtk::ListBox,
    status: gtk::Label,
    more: gtk::Button,
    dispatch: Dispatch,
    // The request the next answer must match; older answers are dropped.
    request: RefCell<Option<(String, Option<String>)>>,
    next_cursor: RefCell<Option<String>>,
    pending: RefCell<Option<glib::SourceId>>,
    // In the order of the rows in `results`.
    hits: RefCell<Vec<SearchHitView>>,
    chosen: RefCell<Option<SearchHitView>>,
}

impl SearchDialog {
    pub fn new(dispatch: Dispatch) -> Rc<Self> {
        let search = gtk::SearchEntry::builder()
            .placeholder_text(gettext("Search text"))
            .build();
        search.update_property(&[gtk::accessible::Property::Label(&gettext(
            "Search messages",
        ))]);
        let status = gtk::Label::builder()
            .label(gettext("Searches all conversations on the server."))
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label"])
            .build();
        search.update_relation(&[gtk::accessible::Relation::DescribedBy(&[
            status.upcast_ref()
        ])]);
        let results = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Browse)
            .css_classes(["boxed-list"])
            .visible(false)
            .build();
        results.update_property(&[gtk::accessible::Property::Label(&gettext("Results"))]);
        let more = gtk::Button::builder()
            .label(gettext("_Load more results"))
            .use_underline(true)
            .halign(gtk::Align::Center)
            .visible(false)
            .build();
        let list_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .build();
        list_box.append(&results);
        list_box.append(&more);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(420)
            .child(&list_box)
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
        content.append(&status);
        content.append(&scroller);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&content));
        let dialog = adw::Dialog::builder()
            .title(gettext("Search Messages"))
            .content_width(520)
            .child(&toolbar)
            .focus_widget(&search)
            .build();

        let this = Rc::new(Self {
            dialog,
            search,
            results,
            status,
            more,
            dispatch,
            request: RefCell::new(None),
            next_cursor: RefCell::new(None),
            pending: RefCell::new(None),
            hits: RefCell::new(Vec::new()),
            chosen: RefCell::new(None),
        });

        let weak = Rc::downgrade(&this);
        this.search.connect_search_changed(move |_| {
            if let Some(this) = weak.upgrade() {
                this.schedule();
            }
        });
        let weak = Rc::downgrade(&this);
        this.search.connect_activate(move |_| {
            if let Some(this) = weak.upgrade() {
                // Enter searches at once, or opens the first hit once results are there.
                let first = this.hits.borrow().first().cloned();
                match first {
                    Some(hit) if this.pending.borrow().is_none() => this.choose(hit),
                    _ => this.run_search(),
                }
            }
        });
        // The entry handles Escape itself (stop-search), so the dialog would not see it.
        let weak = Rc::downgrade(&this);
        this.search.connect_stop_search(move |_| {
            if let Some(this) = weak.upgrade() {
                this.dialog.close();
            }
        });
        let keys = gtk::EventControllerKey::new();
        // Capture: the entry's text field would otherwise see Down first.
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&this);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Down
                && let Some(this) = weak.upgrade()
                && let Some(row) = this.results.row_at_index(0)
            {
                this.results.select_row(Some(&row));
                row.grab_focus();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        this.search.add_controller(keys);
        let weak = Rc::downgrade(&this);
        this.results.connect_row_activated(move |_, row| {
            if let Some(this) = weak.upgrade() {
                let hit = this.hits.borrow().get(row.index() as usize).cloned();
                if let Some(hit) = hit {
                    this.choose(hit);
                }
            }
        });
        let weak = Rc::downgrade(&this);
        this.more.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                let cursor = this.next_cursor.borrow().clone();
                if cursor.is_some() {
                    this.send(this.query(), cursor);
                }
            }
        });
        let weak = Rc::downgrade(&this);
        this.dialog.connect_closed(move |_| {
            if let Some(this) = weak.upgrade()
                && let Some(source) = this.pending.borrow_mut().take()
            {
                source.remove();
            }
        });
        this
    }

    fn query(&self) -> String {
        self.search.text().trim().to_owned()
    }

    fn schedule(self: &Rc<Self>) {
        if let Some(source) = self.pending.borrow_mut().take() {
            source.remove();
        }
        let weak = Rc::downgrade(self);
        let source = glib::timeout_add_local_once(SEARCH_DELAY, move || {
            if let Some(this) = weak.upgrade() {
                this.pending.borrow_mut().take();
                this.run_search();
            }
        });
        *self.pending.borrow_mut() = Some(source);
    }

    fn run_search(&self) {
        if let Some(source) = self.pending.borrow_mut().take() {
            source.remove();
        }
        let query = self.query();
        if query.chars().count() < MIN_QUERY_CHARS {
            *self.request.borrow_mut() = None;
            self.clear_results();
            self.status
                .set_label(&gettext("Enter at least two characters."));
            return;
        }
        if self
            .request
            .borrow()
            .as_ref()
            .is_some_and(|(q, cursor)| *q == query && cursor.is_none())
        {
            return;
        }
        self.clear_results();
        self.send(query, None);
    }

    fn send(&self, query: String, cursor: Option<String>) {
        *self.request.borrow_mut() = Some((query.clone(), cursor.clone()));
        self.more.set_sensitive(false);
        self.status.set_label(&gettext("Searching…"));
        (self.dispatch)(Command::SearchMessages { query, cursor });
    }

    fn clear_results(&self) {
        while let Some(row) = self.results.row_at_index(0) {
            self.results.remove(&row);
        }
        self.hits.borrow_mut().clear();
        self.next_cursor.borrow_mut().take();
        self.results.set_visible(false);
        self.more.set_visible(false);
    }

    pub fn show_results(
        &self,
        query: &str,
        cursor: Option<&str>,
        result: Result<SearchResults, String>,
    ) {
        let expected = self.request.borrow().clone();
        if expected.as_ref().map(|(q, c)| (q.as_str(), c.as_deref())) != Some((query, cursor)) {
            return;
        }
        self.more.set_sensitive(true);
        let results = match result {
            Ok(results) => results,
            Err(error) => {
                // Enter or "load more" may send the same request again.
                if cursor.is_none() {
                    *self.request.borrow_mut() = None;
                }
                let text = gettext_f("The search failed: {error}", &[("error", &error)]);
                self.status.set_label(&text);
                self.search
                    .announce(&text, gtk::AccessibleAnnouncementPriority::Medium);
                return;
            }
        };
        let first_new = self.hits.borrow().len();
        for hit in results.hits {
            self.results.append(&result_row(&hit));
            self.hits.borrow_mut().push(hit);
        }
        *self.next_cursor.borrow_mut() = results.next_cursor.clone();
        let count = self.hits.borrow().len();
        self.results.set_visible(count > 0);
        self.more.set_visible(results.next_cursor.is_some());
        let text = if count == 0 {
            gettext("No messages found.")
        } else if results.next_cursor.is_some() {
            ngettext_f(
                "{count} message found so far",
                "{count} messages found so far",
                u32::try_from(count).unwrap_or(u32::MAX),
                &[("count", &count.to_string())],
            )
        } else {
            ngettext_f(
                "{count} message found",
                "{count} messages found",
                u32::try_from(count).unwrap_or(u32::MAX),
                &[("count", &count.to_string())],
            )
        };
        self.status.set_label(&text);
        self.search
            .announce(&text, gtk::AccessibleAnnouncementPriority::Medium);
        // "Load more" keeps the keyboard where the new results start.
        if cursor.is_some()
            && let Some(row) = self.results.row_at_index(first_new as i32)
        {
            self.results.select_row(Some(&row));
            row.grab_focus();
        }
    }

    fn choose(&self, hit: SearchHitView) {
        *self.chosen.borrow_mut() = Some(hit);
        self.dialog.close();
    }

    pub fn take_chosen(&self) -> Option<SearchHitView> {
        self.chosen.borrow_mut().take()
    }
}

fn result_row(hit: &SearchHitView) -> adw::ActionRow {
    let when = format_time(hit.timestamp);
    let row = adw::ActionRow::builder()
        .title(&hit.title)
        .subtitle(&hit.text)
        .use_markup(false)
        .subtitle_lines(2)
        .activatable(true)
        .build();
    let time = gtk::Label::builder()
        .label(&when)
        .css_classes(["dim-label", "caption"])
        .valign(gtk::Align::Center)
        .build();
    row.add_suffix(&time);
    row.upcast_ref::<gtk::Widget>()
        .update_property(&[gtk::accessible::Property::Label(&format!(
            "{}, {}, {}",
            hit.title, when, hit.text
        ))]);
    row
}

fn format_time(timestamp: i64) -> String {
    glib::DateTime::from_unix_local(timestamp)
        .and_then(|time| time.format("%x %H:%M"))
        .map(String::from)
        .unwrap_or_default()
}
