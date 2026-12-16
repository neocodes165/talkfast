// Files shared in a chat: an image preview where the server has one, and a button
// that opens the file in the Nextcloud web interface.
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use adw::prelude::*;
use gtk::{gdk, glib};
use talk_core::{Attachment, MessageView};

use crate::i18n::{gettext, gettext_f};

// Box the preview is fitted into, in logical pixels.
const PREVIEW_WIDTH: i32 = 320;
const PREVIEW_HEIGHT: i32 = 240;
// Decoded previews kept in memory; the encrypted cache keeps more on disk.
const MAX_TEXTURES: usize = 150;

#[derive(Default)]
pub struct Previews {
    textures: RefCell<HashMap<String, gdk::Texture>>,
    requested: RefCell<HashSet<String>>,
}

impl Previews {
    // Returns the texture, or None when it still has to be loaded.
    pub fn get(&self, attachment: &Attachment) -> Option<gdk::Texture> {
        self.textures.borrow().get(&key(attachment)).cloned()
    }

    // True the first time a preview is asked for, so it is requested once.
    pub fn should_request(&self, attachment: &Attachment) -> bool {
        self.requested.borrow_mut().insert(key(attachment))
    }

    // A later bind asks again, e.g. after a network outage.
    pub fn failed(&self, file_id: &str, etag: &str) {
        self.requested
            .borrow_mut()
            .remove(&format!("{file_id}:{etag}"));
    }

    pub fn insert(&self, file_id: &str, etag: &str, data: &[u8]) -> bool {
        let texture = match gdk::Texture::from_bytes(&glib::Bytes::from(data)) {
            Ok(texture) => texture,
            Err(error) => {
                tracing::warn!(%error, "Vorschau nicht lesbar");
                return false;
            }
        };
        let mut textures = self.textures.borrow_mut();
        // Simple bound: dropped textures come back from the disk cache when needed.
        if textures.len() >= MAX_TEXTURES {
            textures.clear();
            self.requested.borrow_mut().clear();
        }
        textures.insert(format!("{file_id}:{etag}"), texture);
        true
    }

    pub fn clear(&self) {
        self.textures.borrow_mut().clear();
        self.requested.borrow_mut().clear();
    }
}

fn key(attachment: &Attachment) -> String {
    format!("{}:{}", attachment.file_id, attachment.etag)
}

pub fn wants_preview(attachment: &Attachment) -> bool {
    attachment.has_preview && attachment.mimetype.starts_with("image/")
}

// Edge length asked from the server: the box at the display's scale, at most 2×.
pub fn request_size(widget: &impl IsA<gtk::Widget>) -> u32 {
    (PREVIEW_WIDTH * widget.scale_factor().clamp(1, 2)) as u32
}

// Size of the preview in the row, known before the image is loaded so rows keep their
// height and scrolling does not jump.
fn display_size(attachment: &Attachment) -> (i32, i32) {
    match (attachment.width, attachment.height) {
        (Some(width), Some(height)) if width > 0 && height > 0 => {
            let (width, height) = (f64::from(width), f64::from(height));
            let scale = (f64::from(PREVIEW_WIDTH) / width)
                .min(f64::from(PREVIEW_HEIGHT) / height)
                .min(1.0);
            (
                ((width * scale).round() as i32).max(1),
                ((height * scale).round() as i32).max(1),
            )
        }
        _ => (PREVIEW_WIDTH, PREVIEW_HEIGHT * 3 / 4),
    }
}

pub fn describe(attachment: &Attachment) -> String {
    match attachment.size {
        Some(size) => format!("{}, {}", attachment.name, glib::format_size(size)),
        None => attachment.name.clone(),
    }
}

// Rebuilds the attachment widgets of a row. `preview` gives the loaded texture of an
// attachment and asks for it when missing.
pub fn bind(
    container: &gtk::Box,
    view: &MessageView,
    preview: impl Fn(&Attachment) -> Option<gdk::Texture>,
) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
    let shown = !view.deleted && !view.attachments.is_empty();
    container.set_visible(shown);
    if !shown {
        return;
    }
    for attachment in &view.attachments {
        if wants_preview(attachment) {
            let (width, height) = display_size(attachment);
            let picture = gtk::Picture::builder()
                .content_fit(gtk::ContentFit::Contain)
                .can_shrink(true)
                .width_request(width)
                .height_request(height)
                .halign(gtk::Align::Start)
                .alternative_text(&attachment.name)
                .css_classes(["card"])
                .build();
            picture.set_paintable(preview(attachment).as_ref());
            container.append(&picture);
        }
        container.append(&open_button(attachment));
    }
}

fn open_button(attachment: &Attachment) -> gtk::Button {
    let content = adw::ButtonContent::builder()
        .icon_name("document-open-symbolic")
        .label(describe(attachment))
        .can_shrink(true)
        .build();
    let button = gtk::Button::builder()
        .child(&content)
        .halign(gtk::Align::Start)
        .css_classes(["flat"])
        .build();
    match attachment.link.clone() {
        Some(link) => {
            button.set_tooltip_text(Some(&gettext("Open in Nextcloud")));
            button.update_property(&[gtk::accessible::Property::Label(&gettext_f(
                "Open {file} in Nextcloud",
                &[("file", &describe(attachment))],
            ))]);
            button.connect_clicked(move |button| crate::login::open_uri(button, &link));
        }
        None => button.set_sensitive(false),
    }
    button
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: Option<u32>, height: Option<u32>) -> Attachment {
        Attachment {
            file_id: "1".into(),
            name: "a.png".into(),
            mimetype: "image/png".into(),
            size: None,
            link: None,
            etag: "e".into(),
            has_preview: true,
            width,
            height,
        }
    }

    #[test]
    fn previews_fit_the_box_and_never_grow() {
        assert_eq!(display_size(&image(Some(64), Some(48))), (64, 48));
        assert_eq!(display_size(&image(Some(4000), Some(1000))), (320, 80));
        assert_eq!(display_size(&image(Some(1000), Some(4000))), (60, 240));
        assert_eq!(display_size(&image(None, None)), (320, 180));
    }
}
