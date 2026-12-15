use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::{Rc, Weak};

use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::model::Message;

// Layouts are kept for the most recently drawn messages only, so memory does not grow
// with how far the user scrolls. Generously above the ~200 rows GtkListView keeps.
const LAYOUT_CACHE_SIZE: usize = 600;

pub struct CachedLayout {
    width: i32,
    height: i32,
    layout: pango::Layout,
}

#[derive(Default)]
pub struct LayoutSlot(RefCell<Option<CachedLayout>>);

thread_local! {
    static RECENT: RefCell<VecDeque<Weak<Message>>> = const { RefCell::new(VecDeque::new()) };
}

fn remember(message: &Rc<Message>) {
    RECENT.with(|recent| {
        let mut recent = recent.borrow_mut();
        recent.push_back(Rc::downgrade(message));
        while recent.len() > LAYOUT_CACHE_SIZE {
            if let Some(evicted) = recent.pop_front().and_then(|weak| weak.upgrade()) {
                evicted.layout.0.borrow_mut().take();
            }
        }
    });
}

// Returns the wrapped layout for `width`, shaping the text only when the message has
// no layout yet or the width changed (window resize).
fn layout_for(widget: &gtk::Widget, message: &Rc<Message>, width: i32) -> (pango::Layout, i32) {
    let mut slot = message.layout.0.borrow_mut();
    if let Some(cached) = slot.as_ref()
        && cached.width == width
    {
        return (cached.layout.clone(), cached.height);
    }
    let was_empty = slot.is_none();
    let layout = match slot.take() {
        Some(cached) => cached.layout,
        None => {
            let layout = widget.create_pango_layout(Some(&message.text));
            layout.set_wrap(pango::WrapMode::WordChar);
            layout
        }
    };
    layout.set_width(width * pango::SCALE);
    let height = layout.pixel_size().1;
    *slot = Some(CachedLayout {
        width,
        height,
        layout: layout.clone(),
    });
    drop(slot);
    if was_empty {
        remember(message);
    }
    (layout, height)
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct WrappedText {
        pub message: RefCell<Option<Rc<Message>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for WrappedText {
        const NAME: &'static str = "SpikeWrappedText";
        type Type = super::WrappedText;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for WrappedText {}

    impl WidgetImpl for WrappedText {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        // Width is whatever the list gives us; reporting the unwrapped text width would
        // force shaping every row just to compute the list's natural width.
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let message = self.message.borrow();
            let Some(message) = message.as_ref() else {
                return (0, 0, -1, -1);
            };
            if orientation == gtk::Orientation::Horizontal || for_size <= 0 {
                return (0, 0, -1, -1);
            }
            let (_, height) = layout_for(self.obj().upcast_ref(), message, for_size);
            (height, height, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let message = self.message.borrow();
            let Some(message) = message.as_ref() else {
                return;
            };
            let widget = self.obj();
            let (layout, _) = layout_for(widget.upcast_ref(), message, widget.width());
            snapshot.append_layout(&layout, &widget.color());
        }
    }
}

glib::wrapper! {
    pub struct WrappedText(ObjectSubclass<imp::WrappedText>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for WrappedText {
    fn default() -> Self {
        glib::Object::builder().property("hexpand", true).build()
    }
}

impl WrappedText {
    pub fn set_message(&self, message: &Rc<Message>) {
        let mut current = self.imp().message.borrow_mut();
        if current.as_ref().is_some_and(|c| Rc::ptr_eq(c, message)) {
            return;
        }
        *current = Some(Rc::clone(message));
        drop(current);
        self.queue_resize();
    }
}
