use gettextrs::{bind_textdomain_codeset, bindtextdomain, textdomain};

const DOMAIN: &str = "talkfast";

// English source strings, translated through gettext (po/<lang>.po). The locale itself
// is set by GTK during startup, before the first string is looked up.
pub fn init() {
    let initialized = bindtextdomain(DOMAIN, locale_dir())
        .and_then(|_| bind_textdomain_codeset(DOMAIN, "UTF-8"))
        .and_then(|_| textdomain(DOMAIN));
    if let Err(error) = initialized {
        eprintln!("Translations could not be loaded: {error}");
    }
}

// Installed packages keep translations next to the program (<prefix>/bin/talkfast and
// <prefix>/share/locale), so the tarball works wherever it is unpacked or installed.
fn locale_dir() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.parent()?.join("share").join("locale")))
        .filter(|dir| dir.join("de/LC_MESSAGES/talkfast.mo").is_file())
        .unwrap_or_else(|| env!("TALKFAST_LOCALEDIR").into())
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

// Messages from the core carry English templates; they are translated here like the
// UI's own texts.
pub fn core_text(text: &talk_core::Text) -> String {
    text.render(&|template| gettextrs::gettext(template))
}
