use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::{Rc, Weak};

use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

// Layouts are kept for the most recently drawn texts only, so memory does not grow
// with how far the user scrolls. Generously above the ~200 rows GtkListView keeps.
const LAYOUT_CACHE_SIZE: usize = 600;

struct CachedLayout {
    width: i32,
    generation: u64,
    height: i32,
    layout: pango::Layout,
}

// Text whose wrapped Pango layout is cached between list rebinds; re-measuring a
// wrapped GtkLabel on every rebind made scrolling stutter (see spikes/gtk-chat).
pub struct LaidOutText {
    text: String,
    layout: RefCell<Option<CachedLayout>>,
}

impl LaidOutText {
    pub fn new(text: String) -> Rc<Self> {
        Rc::new(Self {
            text,
            layout: RefCell::new(None),
        })
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

thread_local! {
    static RECENT: RefCell<VecDeque<Weak<LaidOutText>>> = const { RefCell::new(VecDeque::new()) };
    // Bumped when font settings change; layouts of older generations are reshaped.
    static GENERATION: Cell<u64> = const { Cell::new(0) };
}

pub fn invalidate_layouts() {
    GENERATION.with(|g| g.set(g.get() + 1));
}

fn remember(text: &Rc<LaidOutText>) {
    RECENT.with(|recent| {
        let mut recent = recent.borrow_mut();
        recent.push_back(Rc::downgrade(text));
        while recent.len() > LAYOUT_CACHE_SIZE {
            if let Some(evicted) = recent.pop_front().and_then(|weak| weak.upgrade()) {
                evicted.layout.borrow_mut().take();
            }
        }
    });
}

fn layout_for(widget: &gtk::Widget, text: &Rc<LaidOutText>, width: i32) -> (pango::Layout, i32) {
    let generation = GENERATION.with(Cell::get);
    let mut slot = text.layout.borrow_mut();
    if let Some(cached) = slot.as_ref()
        && cached.width == width
        && cached.generation == generation
    {
        return (cached.layout.clone(), cached.height);
    }
    let was_empty = slot.is_none();
    let layout = match slot.take() {
        Some(cached) if cached.generation == generation => cached.layout,
        _ => {
            let layout = widget.create_pango_layout(Some(&text.text));
            layout.set_wrap(pango::WrapMode::WordChar);
            layout
        }
    };
    layout.set_width(width * pango::SCALE);
    let height = layout.pixel_size().1;
    *slot = Some(CachedLayout {
        width,
        generation,
        height,
        layout: layout.clone(),
    });
    drop(slot);
    if was_empty {
        remember(text);
    }
    (layout, height)
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct WrappedText {
        pub text: RefCell<Option<Rc<LaidOutText>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for WrappedText {
        const NAME: &'static str = "TalkFastWrappedText";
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
            let text = self.text.borrow();
            let Some(text) = text.as_ref() else {
                return (0, 0, -1, -1);
            };
            if orientation == gtk::Orientation::Horizontal || for_size <= 0 {
                return (0, 0, -1, -1);
            }
            let (_, height) = layout_for(self.obj().upcast_ref(), text, for_size);
            (height, height, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let text = self.text.borrow();
            let Some(text) = text.as_ref() else {
                return;
            };
            let widget = self.obj();
            let (layout, _) = layout_for(widget.upcast_ref(), text, widget.width());
            snapshot.append_layout(&layout, &widget.color());
        }
    }
}

glib::wrapper! {
    // Screen readers read the message through the row's accessible label; the text
    // itself is not exposed character by character (accepted limitation, PLAN.md).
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
    pub fn set_text(&self, text: &Rc<LaidOutText>) {
        let mut current = self.imp().text.borrow_mut();
        if current.as_ref().is_some_and(|c| Rc::ptr_eq(c, text)) {
            return;
        }
        *current = Some(Rc::clone(text));
        drop(current);
        self.queue_resize();
    }
}
