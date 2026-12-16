use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::{Rc, Weak};

use adw::prelude::{AdwDialogExt, AlertDialogExt};
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use talk_core::{SpanStyle, TextSpan};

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
    spans: Vec<TextSpan>,
    layout: RefCell<Option<CachedLayout>>,
}

impl LaidOutText {
    pub fn new(text: String, spans: Vec<TextSpan>) -> Rc<Self> {
        Rc::new(Self {
            text,
            spans,
            layout: RefCell::new(None),
        })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    // Link under a point of the last drawn layout, in widget coordinates.
    fn link_at(&self, x: f64, y: f64) -> Option<String> {
        let slot = self.layout.borrow();
        let layout = &slot.as_ref()?.layout;
        let scale = f64::from(pango::SCALE);
        let (inside, index, _) = layout.xy_to_index((x * scale) as i32, (y * scale) as i32);
        let index = usize::try_from(index).ok()?;
        if !inside {
            return None;
        }
        self.spans.iter().find_map(|span| match &span.style {
            SpanStyle::Link(url) if (span.start..span.end).contains(&index) => Some(url.clone()),
            _ => None,
        })
    }

    // A link whose text looks like an address other than its target ([bank.example](evil)).
    fn disguised(&self, url: &str) -> bool {
        self.spans.iter().any(|span| match &span.style {
            SpanStyle::Link(target) if target == url => {
                let label = self.text[span.start..span.end].trim();
                let looks_like_address = label.contains("://")
                    || (label.contains('.') && !label.contains(char::is_whitespace));
                looks_like_address && label != url
            }
            _ => false,
        })
    }
}

// Links are underlined and mentions bold, so neither depends on color alone.
fn attributes(spans: &[TextSpan]) -> pango::AttrList {
    let list = pango::AttrList::new();
    for span in spans {
        let mut attribute: pango::Attribute = match span.style {
            SpanStyle::Bold | SpanStyle::Mention => {
                pango::AttrInt::new_weight(pango::Weight::Bold).into()
            }
            SpanStyle::Italic => pango::AttrInt::new_style(pango::Style::Italic).into(),
            SpanStyle::Code => pango::AttrString::new_family("monospace").into(),
            SpanStyle::Strike => pango::AttrInt::new_strikethrough(true).into(),
            SpanStyle::Link(_) => pango::AttrInt::new_underline(pango::Underline::Single).into(),
        };
        attribute.set_start_index(span.start as u32);
        attribute.set_end_index(span.end as u32);
        list.insert(attribute);
    }
    list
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
            if !text.spans.is_empty() {
                layout.set_attributes(Some(&attributes(&text.spans)));
            }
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

    impl ObjectImpl for WrappedText {
        // Mouse users click links in the text; keyboard and screen reader users open
        // them from the message menu.
        fn constructed(&self) {
            self.parent_constructed();
            let widget = self.obj();
            let click = gtk::GestureClick::new();
            click.set_button(gtk::gdk::BUTTON_PRIMARY);
            click.connect_released(|gesture, presses, x, y| {
                let Some(widget) = gesture.widget().and_downcast::<super::WrappedText>() else {
                    return;
                };
                if presses == 1
                    && let Some(url) = widget.link_at(x, y)
                {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    let disguised = widget
                        .imp()
                        .text
                        .borrow()
                        .as_ref()
                        .is_some_and(|text| text.disguised(&url));
                    if disguised {
                        confirm_open(&widget, url);
                    } else {
                        crate::login::open_uri(&widget, &url);
                    }
                }
            });
            widget.add_controller(click);
            let motion = gtk::EventControllerMotion::new();
            // The tooltip shows the real target: a link text may look like another address.
            motion.connect_motion(|motion, x, y| {
                if let Some(widget) = motion.widget() {
                    let link = widget
                        .downcast_ref::<super::WrappedText>()
                        .and_then(|w| w.link_at(x, y));
                    widget.set_cursor_from_name(link.is_some().then_some("pointer"));
                    widget.set_tooltip_text(link.as_deref());
                }
            });
            motion.connect_leave(|motion| {
                if let Some(widget) = motion.widget() {
                    widget.set_cursor_from_name(None);
                    widget.set_tooltip_text(None);
                }
            });
            widget.add_controller(motion);
        }
    }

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

// Shows the real target before opening a link whose text names another address.
fn confirm_open(widget: &WrappedText, url: String) {
    let dialog = adw::AlertDialog::new(
        Some(&crate::i18n::gettext("Open link?")),
        Some(&crate::i18n::gettext_f(
            "The link text shows a different address. The link leads to:\n{url}",
            &[("url", &url)],
        )),
    );
    dialog.set_body_use_markup(false);
    dialog.add_response("cancel", &crate::i18n::gettext("Cancel"));
    dialog.add_response("open", &crate::i18n::gettext("Open"));
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let anchor = widget.clone();
    dialog.connect_response(None, move |_, response| {
        if response == "open" {
            crate::login::open_uri(&anchor, &url);
        }
    });
    dialog.present(Some(widget));
}

impl WrappedText {
    fn link_at(&self, x: f64, y: f64) -> Option<String> {
        self.imp().text.borrow().as_ref()?.link_at(x, y)
    }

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
