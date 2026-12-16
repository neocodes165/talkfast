// App settings that are not tied to an account, in $XDG_CONFIG_HOME/talkfast/settings.ini,
// and the preferences dialog. Nothing here is secret.
use std::path::PathBuf;

use adw::prelude::*;
use gtk::glib;

use crate::i18n::gettext;

const GROUP: &str = "app";
const CLOSE_HINT_SHOWN: &str = "close-hint-shown";

fn settings_path() -> PathBuf {
    glib::user_config_dir()
        .join("talkfast")
        .join("settings.ini")
}

fn load() -> glib::KeyFile {
    let file = glib::KeyFile::new();
    let path = settings_path();
    if path.exists()
        && let Err(error) = file.load_from_file(&path, glib::KeyFileFlags::NONE)
    {
        tracing::warn!(%error, "Einstellungen nicht lesbar, Standardwerte gelten");
    }
    file
}

fn store(file: &glib::KeyFile) {
    let path = settings_path();
    let saved = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .map_err(|e| e.to_string())
        .and_then(|()| file.save_to_file(&path).map_err(|e| e.to_string()));
    if let Err(error) = saved {
        tracing::warn!(%error, "Einstellungen nicht gespeichert");
    }
}

pub fn close_hint_shown() -> bool {
    load().boolean(GROUP, CLOSE_HINT_SHOWN).unwrap_or(false)
}

pub fn set_close_hint_shown() {
    let file = load();
    file.set_boolean(GROUP, CLOSE_HINT_SHOWN, true);
    store(&file);
}

// XDG Autostart: a desktop file in $XDG_CONFIG_HOME/autostart. In a Flatpak this needs
// the Background portal instead (not built yet).
fn autostart_path() -> PathBuf {
    glib::user_config_dir()
        .join("autostart")
        .join(format!("{}.desktop", crate::APP_ID))
}

pub fn autostart_enabled() -> bool {
    autostart_path().exists()
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    let path = autostart_path();
    if !enabled {
        return match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        };
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe
        .to_str()
        .ok_or_else(|| "Programmpfad ist kein gültiges UTF-8".to_owned())?;
    let exec = desktop_quote(exe).ok_or_else(|| "Programmpfad enthält Sonderzeichen".to_owned())?;
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=TalkFast\nExec={exec} --background\n\
         Icon=internet-chat\nX-GNOME-Autostart-enabled=true\nNoDisplay=true\n"
    );
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, entry).map_err(|e| e.to_string())
}

// Exec value of the Desktop Entry spec: the path in double quotes. Characters that need
// escaping there (two escape layers) are refused instead; install paths do not use them.
fn desktop_quote(path: &str) -> Option<String> {
    let plain = !path
        .chars()
        .any(|c| matches!(c, '"' | '`' | '$' | '\\' | '%') || c.is_control());
    plain.then(|| format!("\"{path}\""))
}

pub fn show_preferences(parent: &impl IsA<gtk::Widget>, toast: impl Fn(&str) + 'static) {
    let autostart = adw::SwitchRow::builder()
        .title(gettext("Start at login"))
        .subtitle(gettext(
            "TalkFast starts in the background and shows its tray icon",
        ))
        .active(autostart_enabled())
        .build();
    autostart.connect_active_notify(move |row| {
        if let Err(error) = set_autostart(row.is_active()) {
            tracing::warn!(%error, "Autostart nicht geändert");
            toast(&gettext("Starting at login could not be changed."));
            row.set_active(autostart_enabled());
        }
    });
    let group = adw::PreferencesGroup::builder()
        .title(gettext("General"))
        .build();
    group.add(&autostart);
    let page = adw::PreferencesPage::new();
    page.add(&group);
    let dialog = adw::PreferencesDialog::new();
    dialog.set_title(&gettext("Preferences"));
    dialog.add(&page);
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::desktop_quote;

    #[test]
    fn exec_paths_are_quoted() {
        assert_eq!(
            desktop_quote("/opt/talk fast/talkfast").as_deref(),
            Some("\"/opt/talk fast/talkfast\"")
        );
        assert_eq!(desktop_quote("/a$b"), None);
        assert_eq!(desktop_quote("/a%f"), None);
    }
}
