use std::sync::atomic::{AtomicUsize, Ordering};

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::model::{self, Message, MessageModel};

pub struct ChatWindow {
    pub window: adw::ApplicationWindow,
    pub messages: MessageModel,
    pub message_list: gtk::ListView,
    pub message_scroller: gtk::ScrolledWindow,
}

const ROOM_COUNT: u32 = 200;

// Row widgets created and binds performed in the message list; reported by the
// measurement modes to show how much work the list does beyond the visible rows.
pub static MESSAGE_ROWS_CREATED: AtomicUsize = AtomicUsize::new(0);
pub static MESSAGE_ROWS_BOUND: AtomicUsize = AtomicUsize::new(0);

pub fn build(app: &adw::Application, messages: Vec<Message>) -> ChatWindow {
    let messages = MessageModel::new(messages);

    let (sidebar_page, room_list) = build_sidebar();
    let (content_page, message_list, message_scroller) = build_chat(&messages);

    let split = adw::NavigationSplitView::builder()
        .sidebar(&sidebar_page)
        .content(&content_page)
        .min_sidebar_width(260.0)
        .build();

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("TalkFast Spike")
        .default_width(1000)
        .default_height(720)
        .width_request(360)
        .height_request(294)
        .content(&split)
        .build();

    let narrow = adw::Breakpoint::new(
        adw::BreakpointCondition::parse("max-width: 600sp").expect("valid breakpoint condition"),
    );
    narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(narrow);

    let selection = room_list
        .model()
        .and_downcast::<gtk::SingleSelection>()
        .expect("room list uses SingleSelection");
    let split_weak = split.downgrade();
    let content_weak = content_page.downgrade();
    room_list.connect_activate(move |_, position| {
        let (Some(split), Some(content)) = (split_weak.upgrade(), content_weak.upgrade()) else {
            return;
        };
        selection.set_selected(position);
        content.set_title(&room_name(position));
        split.set_show_content(true);
    });

    scroll_to_end(&message_list, &messages);

    ChatWindow {
        window,
        messages,
        message_list,
        message_scroller,
    }
}

fn room_name(position: u32) -> String {
    format!("Raum {}", position + 1)
}

fn unread_count(position: u32) -> u32 {
    if position.is_multiple_of(3) {
        position % 7
    } else {
        0
    }
}

fn build_sidebar() -> (adw::NavigationPage, gtk::ListView) {
    let names: Vec<String> = (0..ROOM_COUNT).map(room_name).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let selection = gtk::SingleSelection::new(Some(gtk::StringList::new(&names)));

    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        let row = gtk::Box::builder()
            .spacing(8)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(12)
            .margin_end(12)
            .build();
        let name = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let badge = gtk::Label::builder()
            .css_classes(["caption-heading"])
            .build();
        row.append(&name);
        row.append(&badge);
        item.set_child(Some(&row));
    });
    factory.connect_bind(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        let position = item.position();
        let row = item.child().and_downcast::<gtk::Box>().expect("row box");
        let name = row
            .first_child()
            .and_downcast::<gtk::Label>()
            .expect("name label");
        let badge = name
            .next_sibling()
            .and_downcast::<gtk::Label>()
            .expect("badge label");
        let title = room_name(position);
        let unread = unread_count(position);
        name.set_label(&title);
        // The badge shows a number; the accessible label spells it out so it is not
        // conveyed by colour or position alone.
        badge.set_label(&if unread > 0 {
            unread.to_string()
        } else {
            String::new()
        });
        badge.set_visible(unread > 0);
        let spoken = if unread > 0 {
            format!("{title}, {unread} ungelesen")
        } else {
            title
        };
        item.set_accessible_label(&spoken);
    });

    let list = gtk::ListView::builder()
        .model(&selection)
        .factory(&factory)
        .single_click_activate(true)
        .css_classes(["navigation-sidebar"])
        .build();
    list.update_property(&[gtk::accessible::Property::Label("Unterhaltungen")]);

    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&list)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&scroller));

    let page = adw::NavigationPage::builder()
        .title("Unterhaltungen")
        .child(&toolbar)
        .build();
    (page, list)
}

fn build_chat(
    messages: &MessageModel,
) -> (adw::NavigationPage, gtk::ListView, gtk::ScrolledWindow) {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        MESSAGE_ROWS_CREATED.fetch_add(1, Ordering::Relaxed);
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(12)
            .margin_end(12)
            .build();
        let header = gtk::Label::builder()
            .xalign(0.0)
            .css_classes(["caption-heading"])
            .build();
        let body = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .build();
        row.append(&header);
        row.append(&body);
        item.set_child(Some(&row));
    });
    factory.connect_bind(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        MESSAGE_ROWS_BOUND.fetch_add(1, Ordering::Relaxed);
        let message = model::message_from(&item.item().expect("bound item"));
        let row = item.child().and_downcast::<gtk::Box>().expect("row box");
        let header = row
            .first_child()
            .and_downcast::<gtk::Label>()
            .expect("header label");
        let body = header
            .next_sibling()
            .and_downcast::<gtk::Label>()
            .expect("body label");
        let header_text = format!("{} · {}", message.author, message.time);
        if header.label().as_str() != header_text {
            header.set_label(&header_text);
        }
        // GtkListView rebinds rows often while scrolling; re-setting an identical label
        // still forces a costly wrap re-measure, so unchanged text is skipped.
        if body.label().as_str() != message.text {
            body.set_label(&message.text);
        }
        item.set_accessible_label(&message.accessible_label());
    });

    let list = gtk::ListView::builder()
        .model(&gtk::NoSelection::new(Some(messages.clone())))
        .factory(&factory)
        .build();
    list.update_property(&[gtk::accessible::Property::Label("Nachrichtenverlauf")]);

    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&list)
        .build();

    let composer = build_composer(messages, &list);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&scroller);
    content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    content.append(&composer);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&content));

    let page = adw::NavigationPage::builder()
        .title(room_name(0))
        .child(&toolbar)
        .build();
    (page, list, scroller)
}

fn build_composer(messages: &MessageModel, list: &gtk::ListView) -> gtk::Box {
    let label = gtk::Label::builder()
        .label("Nachricht")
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
    let input_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(160)
        .hexpand(true)
        .css_classes(["card"])
        .child(&input)
        .build();
    let send = gtk::Button::builder()
        .label("Senden")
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

    let submit = {
        let messages = messages.clone();
        let list = list.downgrade();
        let input = input.downgrade();
        move || {
            let (Some(list), Some(input)) = (list.upgrade(), input.upgrade()) else {
                return;
            };
            let buffer = input.buffer();
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
            let text = text.trim();
            if text.is_empty() {
                return;
            }
            messages.append(Message {
                author: "Du".to_owned(),
                time: glib::DateTime::now_local()
                    .and_then(|t| t.format("%H:%M"))
                    .map(|s| s.to_string())
                    .unwrap_or_default(),
                text: text.to_owned(),
            });
            buffer.set_text("");
            scroll_to_end(&list, &messages);
        }
    };

    let submit_on_click = submit.clone();
    send.connect_clicked(move |_| submit_on_click());

    // Enter sends, Shift+Enter inserts a newline. The TextView's own input-method
    // handling runs first, so Enter during IME composition is not intercepted.
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, state| {
        let is_enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter);
        if is_enter && !state.contains(gdk::ModifierType::SHIFT_MASK) {
            submit();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    input.add_controller(keys);

    composer
}

pub fn scroll_to_end(list: &gtk::ListView, messages: &MessageModel) {
    let count = messages.n_items();
    if count > 0 {
        list.scroll_to(count - 1, gtk::ListScrollFlags::NONE, None);
    }
}
