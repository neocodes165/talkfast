use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use talk_core::{Command, NewChat, PersonView};

use crate::i18n::{gettext, gettext_f, ngettext_f};
use crate::window::Dispatch;

// Waits for a pause in typing before asking the server.
const SEARCH_DELAY: Duration = Duration::from_millis(250);

pub struct NewChatDialog {
    pub dialog: adw::Dialog,
    direct: gtk::CheckButton,
    group: gtk::CheckButton,
    groups_unavailable: gtk::Label,
    name: adw::EntryRow,
    name_group: gtk::ListBox,
    search: gtk::SearchEntry,
    results: gtk::ListBox,
    results_status: gtk::Label,
    members_box: gtk::Box,
    members_list: gtk::ListBox,
    error: gtk::Label,
    create: gtk::Button,
    spinner: gtk::Spinner,
    members: RefCell<Vec<PersonView>>,
    // In the order of the rows in `results`.
    found: RefCell<Vec<PersonView>>,
    // The search the next PeopleFound must answer; older answers are dropped.
    query: RefCell<String>,
    pending_search: RefCell<Option<glib::SourceId>>,
    busy: Cell<bool>,
    dispatch: Dispatch,
}

impl NewChatDialog {
    pub fn new(dispatch: Dispatch, can_create_groups: bool) -> Rc<Self> {
        let direct = gtk::CheckButton::builder()
            .label(gettext("_Direct message"))
            .use_underline(true)
            .active(true)
            .build();
        let group = gtk::CheckButton::builder()
            .label(gettext("_Group conversation"))
            .use_underline(true)
            .group(&direct)
            .sensitive(can_create_groups)
            .build();
        let kind = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(12)
            .build();
        kind.append(&direct);
        kind.append(&group);
        kind.update_property(&[gtk::accessible::Property::Label(&gettext(
            "Kind of conversation",
        ))]);
        kind.set_accessible_role(gtk::AccessibleRole::RadioGroup);
        let groups_unavailable = gtk::Label::builder()
            .label(gettext(
                "Your server only allows you to start direct messages.",
            ))
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dim-label"])
            .visible(!can_create_groups)
            .build();
        group.update_relation(&[gtk::accessible::Relation::DescribedBy(&[
            groups_unavailable.upcast_ref(),
        ])]);

        let name = adw::EntryRow::builder()
            .title(gettext("Group name"))
            .build();
        name.upcast_ref::<gtk::Widget>()
            .update_property(&[gtk::accessible::Property::Required(true)]);
        let name_group = boxed_list();
        name_group.append(&name);
        name_group.set_visible(false);

        let search_label = gtk::Label::builder()
            .label(gettext("_Search people"))
            .use_underline(true)
            .xalign(0.0)
            .css_classes(["heading"])
            .build();
        let search = gtk::SearchEntry::builder()
            .placeholder_text(gettext("Name or email address"))
            .build();
        search_label.set_mnemonic_widget(Some(&search));
        search.update_relation(&[gtk::accessible::Relation::LabelledBy(&[
            search_label.upcast_ref()
        ])]);
        let results = boxed_list();
        results.update_property(&[gtk::accessible::Property::Label(&gettext("Search results"))]);
        results.set_visible(false);
        let results_status = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dim-label"])
            .label(gettext("Type a name to search."))
            .build();

        let members_label = gtk::Label::builder()
            .label(gettext("Members"))
            .xalign(0.0)
            .css_classes(["heading"])
            .build();
        let members_list = boxed_list();
        members_list.update_relation(&[gtk::accessible::Relation::LabelledBy(&[
            members_label.upcast_ref()
        ])]);
        let members_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .visible(false)
            .build();
        members_box.append(&members_label);
        members_box.append(&members_list);

        let error = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .css_classes(["error"])
            .visible(false)
            .build();

        name.upcast_ref::<gtk::Widget>().update_relation(&[
            gtk::accessible::Relation::DescribedBy(&[error.upcast_ref()]),
        ]);
        search.update_relation(&[gtk::accessible::Relation::DescribedBy(&[
            results_status.upcast_ref(),
            error.upcast_ref(),
        ])]);

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(12)
            .margin_bottom(18)
            .margin_start(18)
            .margin_end(18)
            .build();
        content.append(&kind);
        content.append(&groups_unavailable);
        content.append(&name_group);
        content.append(&members_box);
        content.append(&search_label);
        content.append(&search);
        content.append(&results_status);
        content.append(&results);
        content.append(&error);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&content)
            .build();

        let create = gtk::Button::builder()
            .label(gettext("_Create"))
            .use_underline(true)
            .css_classes(["suggested-action"])
            .visible(false)
            .sensitive(false)
            .build();
        let spinner = gtk::Spinner::builder().visible(false).build();
        spinner.update_property(&[gtk::accessible::Property::Label(&gettext(
            "Creating conversation",
        ))]);
        let header = adw::HeaderBar::new();
        header.pack_end(&create);
        header.pack_end(&spinner);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&scroller));

        let dialog = adw::Dialog::builder()
            .title(gettext("New Chat"))
            .content_width(440)
            .content_height(520)
            .child(&toolbar)
            .focus_widget(&search)
            .build();

        let this = Rc::new(Self {
            dialog,
            direct,
            group,
            groups_unavailable,
            name,
            name_group,
            search,
            results,
            results_status,
            members_box,
            members_list,
            error,
            create,
            spinner,
            members: RefCell::new(Vec::new()),
            found: RefCell::new(Vec::new()),
            query: RefCell::new(String::new()),
            pending_search: RefCell::new(None),
            busy: Cell::new(false),
            dispatch,
        });
        this.connect();
        this
    }

    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.group.connect_toggled(move |_| {
            if let Some(this) = weak.upgrade() {
                this.mode_changed();
            }
        });
        let weak = Rc::downgrade(self);
        self.search.connect_search_changed(move |_| {
            if let Some(this) = weak.upgrade() {
                this.schedule_search();
            }
        });
        let weak = Rc::downgrade(self);
        self.name.connect_changed(move |_| {
            if let Some(this) = weak.upgrade() {
                this.update_create();
            }
        });
        let weak = Rc::downgrade(self);
        self.results.connect_row_activated(move |_, row| {
            if let Some(this) = weak.upgrade() {
                this.pick(row.index());
            }
        });
        let weak = Rc::downgrade(self);
        self.create.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.create_group();
            }
        });
        let weak = Rc::downgrade(self);
        self.dialog.connect_closed(move |_| {
            if let Some(this) = weak.upgrade()
                && let Some(source) = this.pending_search.borrow_mut().take()
            {
                source.remove();
            }
        });
    }

    pub fn set_can_create_groups(&self, allowed: bool) {
        self.group.set_sensitive(allowed);
        self.groups_unavailable.set_visible(!allowed);
        if !allowed {
            self.direct.set_active(true);
        }
    }

    fn is_group(&self) -> bool {
        self.group.is_active()
    }

    fn mode_changed(self: &Rc<Self>) {
        let group = self.is_group();
        // Results of the other mode must not be picked; the search below refills them.
        self.show_results(&[]);
        self.name_group.set_visible(group);
        self.members_box
            .set_visible(group && !self.members.borrow().is_empty());
        self.create.set_visible(group);
        self.hide_error();
        self.update_create();
        // Groups can include whole user groups: the results change.
        self.schedule_search();
        if group {
            self.name.grab_focus();
        }
    }

    fn schedule_search(self: &Rc<Self>) {
        if let Some(source) = self.pending_search.borrow_mut().take() {
            source.remove();
        }
        let weak = Rc::downgrade(self);
        let source = glib::timeout_add_local_once(SEARCH_DELAY, move || {
            if let Some(this) = weak.upgrade() {
                this.pending_search.borrow_mut().take();
                this.search_now();
            }
        });
        *self.pending_search.borrow_mut() = Some(source);
    }

    fn search_now(&self) {
        let query = self.search.text().trim().to_owned();
        *self.query.borrow_mut() = query.clone();
        if query.is_empty() {
            self.show_results(&[]);
            self.results_status
                .set_label(&gettext("Type a name to search."));
            return;
        }
        self.results_status.set_label(&gettext("Searching…"));
        (self.dispatch)(Command::SearchPeople {
            query,
            include_groups: self.is_group(),
        });
    }

    pub fn people_found(&self, query: &str, result: Result<Vec<PersonView>, String>) {
        if *self.query.borrow() != query {
            return;
        }
        match result {
            Ok(mut people) => {
                // An answer from before a switch to direct messages may contain groups.
                if !self.is_group() {
                    people.retain(|p| p.source == "users");
                }
                let message = if people.is_empty() {
                    gettext("Nobody found.")
                } else {
                    ngettext_f(
                        "{count} result",
                        "{count} results",
                        people.len() as u32,
                        &[("count", &people.len().to_string())],
                    )
                };
                self.show_results(&people);
                self.results_status.set_label(&message);
                self.results_status
                    .announce(&message, gtk::AccessibleAnnouncementPriority::Medium);
            }
            Err(message) => {
                self.show_results(&[]);
                self.results_status.set_label(&gettext("Search failed."));
                self.show_error(&message);
            }
        }
    }

    fn show_results(&self, people: &[PersonView]) {
        self.results.remove_all();
        for person in people {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&person.label))
                .activatable(true)
                .build();
            let subtitle = match (person.source.as_str(), &person.detail) {
                ("groups", _) => Some(gettext("User group")),
                (_, Some(detail)) => Some(detail.clone()),
                _ => None,
            };
            if let Some(subtitle) = subtitle {
                row.set_subtitle(&glib::markup_escape_text(&subtitle));
            }
            self.results.append(&row);
        }
        *self.found.borrow_mut() = people.to_vec();
        self.results.set_visible(!people.is_empty());
    }

    fn person_at(&self, index: i32) -> Option<PersonView> {
        usize::try_from(index)
            .ok()
            .and_then(|i| self.found.borrow().get(i).cloned())
    }

    fn pick(self: &Rc<Self>, index: i32) {
        let Some(person) = self.person_at(index) else {
            return;
        };
        if self.busy.get() {
            return;
        }
        if !self.is_group() {
            if person.source == "users" {
                self.start(NewChat::OneToOne { user_id: person.id });
            }
            return;
        }
        {
            let mut members = self.members.borrow_mut();
            if members
                .iter()
                .any(|m| m.id == person.id && m.source == person.source)
            {
                return;
            }
            members.push(person.clone());
        }
        self.render_members();
        self.search.set_text("");
        self.search.grab_focus();
        self.search.announce(
            &gettext_f("{name} added", &[("name", &person.label)]),
            gtk::AccessibleAnnouncementPriority::Medium,
        );
    }

    fn render_members(self: &Rc<Self>) {
        self.members_list.remove_all();
        let members = self.members.borrow().clone();
        for (index, member) in members.iter().enumerate() {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&member.label))
                .build();
            let remove = gtk::Button::builder()
                .icon_name("list-remove-symbolic")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .tooltip_text(gettext_f("Remove {name}", &[("name", &member.label)]))
                .build();
            let weak = Rc::downgrade(self);
            let label = member.label.clone();
            remove.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.members.borrow_mut().remove(index);
                    this.render_members();
                    this.search.grab_focus();
                    this.search.announce(
                        &gettext_f("{name} removed", &[("name", &label)]),
                        gtk::AccessibleAnnouncementPriority::Medium,
                    );
                }
            });
            row.add_suffix(&remove);
            self.members_list.append(&row);
        }
        self.members_box
            .set_visible(self.is_group() && !members.is_empty());
    }

    fn update_create(&self) {
        let named = !self.name.text().trim().is_empty();
        self.create.set_sensitive(named && !self.busy.get());
    }

    fn create_group(self: &Rc<Self>) {
        let name = self.name.text().trim().to_owned();
        if name.is_empty() {
            self.show_error(&gettext("Please enter a group name."));
            self.name.grab_focus();
            return;
        }
        let members = self.members.borrow().clone();
        self.start(NewChat::Group { name, members });
    }

    fn start(&self, chat: NewChat) {
        self.hide_error();
        self.set_busy(true);
        (self.dispatch)(Command::CreateChat(chat));
    }

    fn set_busy(&self, busy: bool) {
        self.busy.set(busy);
        self.spinner.set_visible(busy);
        self.spinner.set_spinning(busy);
        self.results.set_sensitive(!busy);
        self.update_create();
    }

    pub fn creation_failed(&self, message: &str) {
        self.set_busy(false);
        self.show_error(message);
    }

    fn show_error(&self, message: &str) {
        self.error.set_label(message);
        self.error.set_visible(true);
        self.error
            .announce(message, gtk::AccessibleAnnouncementPriority::High);
    }

    fn hide_error(&self) {
        self.error.set_visible(false);
    }
}

fn boxed_list() -> gtk::ListBox {
    gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build()
}
