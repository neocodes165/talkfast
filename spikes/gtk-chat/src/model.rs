use std::cell::RefCell;
use std::rc::Rc;

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::text::LayoutSlot;

pub struct Message {
    pub author: String,
    pub time: String,
    pub text: String,
    pub layout: LayoutSlot,
}

impl Message {
    pub fn new(author: String, time: String, text: String) -> Self {
        Self {
            author,
            time,
            text,
            layout: LayoutSlot::default(),
        }
    }

    pub fn accessible_label(&self) -> String {
        format!("{}, {}: {}", self.author, self.time, self.text)
    }
}

// The row object is created on demand and only weakly cached: GtkListView rebinds a
// row whenever item() returns a different object for the same position, so the same
// object must come back while a row still holds it.
pub struct Entry {
    message: Rc<Message>,
    object: glib::WeakRef<glib::BoxedAnyObject>,
}

impl Entry {
    fn new(message: Message) -> Self {
        Self {
            message: Rc::new(message),
            object: glib::WeakRef::new(),
        }
    }

    fn object(&self) -> glib::Object {
        if let Some(object) = self.object.upgrade() {
            return object.upcast();
        }
        let object = glib::BoxedAnyObject::new(Rc::clone(&self.message));
        self.object.set(Some(&object));
        object.upcast()
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct MessageModel {
        pub messages: RefCell<Vec<Entry>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageModel {
        const NAME: &'static str = "SpikeMessageModel";
        type Type = super::MessageModel;
        type Interfaces = (gio::ListModel,);
    }

    impl ObjectImpl for MessageModel {}

    impl ListModelImpl for MessageModel {
        fn item_type(&self) -> glib::Type {
            glib::BoxedAnyObject::static_type()
        }

        fn n_items(&self) -> u32 {
            self.messages.borrow().len() as u32
        }

        fn item(&self, position: u32) -> Option<glib::Object> {
            self.messages
                .borrow()
                .get(position as usize)
                .map(Entry::object)
        }
    }
}

glib::wrapper! {
    pub struct MessageModel(ObjectSubclass<imp::MessageModel>)
        @implements gio::ListModel;
}

impl MessageModel {
    pub fn new(messages: Vec<Message>) -> Self {
        let model: Self = glib::Object::new();
        *model.imp().messages.borrow_mut() = messages.into_iter().map(Entry::new).collect();
        model
    }

    pub fn prepend(&self, older: Vec<Message>) {
        let added = older.len() as u32;
        if added == 0 {
            return;
        }
        {
            let mut messages = self.imp().messages.borrow_mut();
            let tail = std::mem::take(&mut *messages);
            messages.extend(older.into_iter().map(Entry::new));
            messages.extend(tail);
        }
        self.items_changed(0, 0, added);
    }

    pub fn append(&self, message: Message) {
        let position = {
            let mut messages = self.imp().messages.borrow_mut();
            messages.push(Entry::new(message));
            messages.len() as u32 - 1
        };
        self.items_changed(position, 0, 1);
    }
}

pub fn message_from(item: &glib::Object) -> Rc<Message> {
    let boxed = item
        .downcast_ref::<glib::BoxedAnyObject>()
        .expect("message model yields BoxedAnyObject");
    Rc::clone(&boxed.borrow::<Rc<Message>>())
}

// Deterministic generator (LCG) so measurements are comparable across runs.
pub struct Generator {
    state: u64,
    snippets: &'static [&'static str],
}

const AUTHORS: &[&str] = &[
    "Anna Schmidt",
    "Ben Okafor",
    "Chen Wei",
    "Dana Levi",
    "Elif Yılmaz",
    "Farid Haddad",
    "Grete Nilsson",
];

const SNIPPETS: &[&str] = &[
    "Kurzes Update: der Build ist grün ✅",
    "Can we move the meeting to 3 pm? 🙏",
    "Ich schaue mir das gleich an 👀",
    "Hier die Zusammenfassung vom Workshop, mit allen offenen Punkten und den nächsten Schritten für das Team.",
    "שלום, מה שלומך? נדבר מחר בבוקר.",
    "مرحبا، هل الملف جاهز للمراجعة؟",
    "Thanks! 🎉🎉🎉",
    "Mixed: Termin am 12.03. — رقم الغرفة ٤٢ — okay?",
    "日本語のテキストも表示できますか？",
    "Lange Nachricht mit sehr langen Wörtern wie Donaudampfschifffahrtsgesellschaftskapitän, die umbrechen müssen.",
    "👍",
    "Zeile eins\nZeile zwei\nZeile drei",
];

// Latin script only: isolates the cost of font fallback (emoji, CJK, RTL) at first paint.
const LATIN_SNIPPETS: &[&str] = &[
    "Kurzes Update: der Build ist gruen.",
    "Can we move the meeting to 3 pm?",
    "Ich schaue mir das gleich an.",
    "Hier die Zusammenfassung vom Workshop, mit allen offenen Punkten und den naechsten Schritten.",
    "Lange Nachricht mit sehr langen Woertern wie Donaudampfschifffahrtsgesellschaftskapitaen.",
    "Zeile eins\nZeile zwei\nZeile drei",
];

impl Generator {
    pub fn new(seed: u64) -> Self {
        Self {
            state: seed,
            snippets: SNIPPETS,
        }
    }

    pub fn latin_only(seed: u64) -> Self {
        Self {
            state: seed,
            snippets: LATIN_SNIPPETS,
        }
    }

    fn next(&mut self) -> u64 {
        self.state = self
            .state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.state >> 33
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[(self.next() as usize) % items.len()]
    }

    pub fn message(&mut self, index: usize) -> Message {
        let author = self.pick(AUTHORS).to_owned();
        let repeats = 1 + (self.next() % 6) as usize;
        let text = (0..repeats)
            .map(|_| self.pick(self.snippets))
            .collect::<Vec<_>>()
            .join(" ");
        let minutes = index % (24 * 60);
        let time = format!("{:02}:{:02}", minutes / 60, minutes % 60);
        Message::new(author, time, text)
    }

    pub fn messages(&mut self, count: usize) -> Vec<Message> {
        (0..count).map(|i| self.message(i)).collect()
    }
}
