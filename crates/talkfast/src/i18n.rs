use gettextrs::{bind_textdomain_codeset, bindtextdomain, textdomain};

const DOMAIN: &str = "talkfast";

// English source strings, translated through gettext (po/<lang>.po). The locale itself
// is set by GTK during startup, before the first string is looked up.
pub fn init() {
    let initialized = bindtextdomain(DOMAIN, env!("TALKFAST_LOCALEDIR"))
        .and_then(|_| bind_textdomain_codeset(DOMAIN, "UTF-8"))
        .and_then(|_| textdomain(DOMAIN));
    if let Err(error) = initialized {
        eprintln!("Übersetzungen konnten nicht geladen werden: {error}");
    }
}

pub use gettextrs::{gettext, ngettext};

// gettext with {name} placeholders, so translators can reorder them.
pub fn gettext_f(msgid: &str, args: &[(&str, &str)]) -> String {
    let mut text = gettext(msgid);
    for (name, value) in args {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

pub fn ngettext_f(singular: &str, plural: &str, n: u32, args: &[(&str, &str)]) -> String {
    let mut text = ngettext(singular, plural, n);
    for (name, value) in args {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}
