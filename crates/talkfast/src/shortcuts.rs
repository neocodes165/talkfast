use adw::prelude::*;

use crate::i18n::gettext;

// Every entry is a real binding: from main.rs (accelerators) or the key handlers in
// chat.rs and mentions.rs. Keep both in step.
// What a shortcut does, and its accelerators in GTK notation.
type Entry = (String, &'static [&'static str]);

fn groups() -> Vec<(String, Vec<Entry>)> {
    vec![
        (
            gettext("General"),
            vec![
                (gettext("Go to conversation"), &["<Control>k"]),
                (gettext("Search messages"), &["<Control>f"]),
                (gettext("New chat"), &["<Control>n"]),
                (gettext("Preferences"), &["<Control>comma"]),
                (gettext("Keyboard shortcuts"), &["<Control>question"]),
                (gettext("Close window"), &["<Control>w"]),
                (gettext("Quit"), &["<Control>q"]),
            ],
        ),
        (
            gettext("Navigation"),
            vec![
                (
                    gettext("Previous or next conversation"),
                    &["<Alt>Up", "<Alt>Down"],
                ),
                (
                    gettext("Previous or next unread conversation"),
                    &["<Alt><Shift>Up", "<Alt><Shift>Down"],
                ),
                (
                    gettext("Next or previous area: list, messages, composer"),
                    &["F6", "<Shift>F6"],
                ),
                (
                    gettext("Back to the conversation list from the composer"),
                    &["Escape"],
                ),
            ],
        ),
        (
            gettext("Writing"),
            vec![
                (gettext("Send"), &["Return"]),
                (gettext("New line"), &["<Shift>Return"]),
                (gettext("Edit your last message (empty composer)"), &["Up"]),
                (gettext("Reply to the focused message"), &["<Control>r"]),
                (gettext("Cancel reply or edit"), &["Escape"]),
                (gettext("Pick a mention suggestion"), &["Tab", "Return"]),
            ],
        ),
    ]
}

// Readable, localized key names ("Ctrl+K"), as text so screen readers announce them.
fn keys_label(accels: &[&str]) -> String {
    accels
        .iter()
        .filter_map(|accel| {
            let (key, mods) = gtk::accelerator_parse(*accel)?;
            Some(gtk::accelerator_get_label(key, mods).to_string())
        })
        .collect::<Vec<_>>()
        .join(" / ")
}

pub fn show(parent: &impl IsA<gtk::Widget>) {
    let page = adw::PreferencesPage::new();
    for (title, entries) in groups() {
        let group = adw::PreferencesGroup::builder().title(title).build();
        for (action, accels) in entries {
            let keys = gtk::Label::builder()
                .label(keys_label(accels))
                .css_classes(["dim-label"])
                .build();
            let row = adw::ActionRow::builder().title(action).build();
            row.add_suffix(&keys);
            group.add(&row);
        }
        page.add(&group);
    }
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&page));
    let dialog = adw::Dialog::builder()
        .title(gettext("Keyboard Shortcuts"))
        .content_width(520)
        .content_height(640)
        .child(&toolbar)
        .build();
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    // accelerator_parse needs an initialized GTK (a display); key names and modifier
    // spelling are checked here without one.
    #[test]
    fn every_accelerator_names_a_key() {
        for (_, entries) in groups() {
            for (action, accels) in entries {
                for accel in accels {
                    let mut rest = *accel;
                    while let Some(after) = rest.strip_prefix('<') {
                        let (modifier, tail) = after.split_once('>').expect("closed modifier");
                        assert!(
                            ["Control", "Shift", "Alt"].contains(&modifier),
                            "{action}: {accel}"
                        );
                        rest = tail;
                    }
                    assert!(
                        gtk::gdk::Key::from_name(rest).is_some(),
                        "{action}: {accel}"
                    );
                }
            }
        }
    }
}
