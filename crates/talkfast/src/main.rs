mod attachments;
mod chat;
mod i18n;
mod login;
mod mentions;
mod metrics;
mod new_chat;
mod notify;
mod rooms;
mod search;
mod settings;
mod shortcuts;
mod switcher;
mod text;
mod tray;
mod window;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use talk_core::{Core, CoreConfig};

use crate::i18n::gettext;
use crate::tray::{Tray, TrayAction};
use crate::window::Window;

// Changing it moves the D-Bus name, desktop file and notifications; stored logins and
// the cache are keyed by "talkfast" and are not affected.
pub const APP_ID: &str = "com.nbarby.TalkFast";
// Autostart starts the app with this flag: no window until the user asks for it.
const BACKGROUND_FLAG: &str = "--background";

fn main() -> glib::ExitCode {
    metrics::init();
    init_logging();
    i18n::init();
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.set_accels_for_action("app.quit", &["<Control>q"]);
    app.set_accels_for_action("win.previous-room", &["<Alt>Up"]);
    app.set_accels_for_action("win.next-room", &["<Alt>Down"]);
    app.set_accels_for_action("win.new-chat", &["<Control>n"]);
    app.set_accels_for_action("win.go-to", &["<Control>k"]);
    app.set_accels_for_action("win.search", &["<Control>f"]);
    app.set_accels_for_action("window.close", &["<Control>w"]);
    app.set_accels_for_action("win.preferences", &["<Control>comma"]);
    app.set_accels_for_action("win.previous-unread", &["<Alt><Shift>Up"]);
    app.set_accels_for_action("win.next-unread", &["<Alt><Shift>Down"]);
    app.set_accels_for_action("win.next-pane", &["F6"]);
    app.set_accels_for_action("win.previous-pane", &["<Shift>F6"]);
    app.set_accels_for_action("win.reply-focused", &["<Control>r"]);
    app.set_accels_for_action("win.shortcuts", &["<Control>question"]);

    let quit = gtk::gio::SimpleAction::new("quit", None);
    let app_for_quit = app.downgrade();
    quit.connect_activate(move |_, _| {
        if let Some(app) = app_for_quit.upgrade() {
            app.quit();
        }
    });
    app.add_action(&quit);

    // GApplication would refuse the unknown option, so it is taken out here.
    let mut args: Vec<String> = std::env::args().collect();
    let background = args.iter().any(|a| a == BACKGROUND_FLAG);
    args.retain(|a| a != BACKGROUND_FLAG);
    let state: Rc<State> = Rc::default();
    state.start_hidden.set(background);
    // Target of desktop notifications. Registered before run(): a click can start the
    // app through D-Bus without an "activate" signal.
    let open_room = gtk::gio::SimpleAction::new("open-room", Some(glib::VariantTy::STRING));
    let app_for_room = app.downgrade();
    let state_for_room = state.clone();
    open_room.connect_activate(move |_, parameter| {
        let (Some(app), Some(token)) = (
            app_for_room.upgrade(),
            parameter.and_then(String::from_variant),
        ) else {
            return;
        };
        activate(&app, &state_for_room).open_room(&token);
    });
    app.add_action(&open_room);

    // The core lives as long as the application; dropping it on shutdown stops the
    // sync and closes the cache cleanly.
    let state_for_shutdown = state.clone();
    app.connect_shutdown(move |_| {
        state_for_shutdown.core.borrow_mut().take();
        state_for_shutdown.tray.borrow_mut().take();
    });
    app.connect_activate(move |app| {
        activate(app, &state);
    });
    app.run_with_args(&args)
}

// Logs go to stderr; started from the menu or through D-Bus, systemd puts them into the
// journal (journalctl --user -e). TALKFAST_LOG=debug also logs successful requests.
fn init_logging() {
    use std::io::IsTerminal;
    let level = match std::env::var("TALKFAST_LOG").as_deref() {
        Ok("debug") => tracing::Level::DEBUG,
        Ok("error") => tracing::Level::ERROR,
        Ok("warn") => tracing::Level::WARN,
        _ => tracing::Level::INFO,
    };
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .with_target(false)
        .init();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "TalkFast started");
}

#[derive(Default)]
struct State {
    core: RefCell<Option<Core>>,
    window: RefCell<Option<Rc<Window>>>,
    tray: RefCell<Option<Rc<Tray>>>,
    start_hidden: std::cell::Cell<bool>,
}

fn activate(app: &adw::Application, state: &Rc<State>) -> Rc<Window> {
    if let Some(window) = state.window.borrow().clone() {
        window.window.present();
        return window;
    }
    let (sender, receiver) = async_channel::unbounded();
    let state_for_dispatch = Rc::downgrade(state);
    let window = Window::new(
        app,
        Rc::new(move |command| {
            if let Some(state) = state_for_dispatch.upgrade()
                && let Some(core) = state.core.borrow().as_ref()
            {
                core.send(command);
            }
        }),
    );
    *state.window.borrow_mut() = Some(window.clone());
    if !state.start_hidden.take() {
        window.window.present();
    }
    start_tray(app, &window, state);
    if metrics::mode().is_some() {
        metrics::after_next_frame(&window.window, || metrics::frame("first_frame"));
    }

    let Some(config) = CoreConfig::from_environment() else {
        window.handle(talk_core::Event::Error {
            message: gettext("The data folder could not be determined (HOME is not set).").into(),
        });
        return window;
    };
    let started = Core::start(config, talk_auth::KeyringStore::open(), move |event| {
        let _ui_closed = sender.try_send(event);
    });
    match started {
        Ok(started) => *state.core.borrow_mut() = Some(started),
        Err(error) => {
            window.handle(talk_core::Event::Error {
                message: error.to_string().into(),
            });
            return window;
        }
    }
    let receiving = window.clone();
    glib::spawn_future_local(async move {
        while let Ok(event) = receiver.recv().await {
            receiving.handle(event);
        }
    });
    window
}

fn start_tray(app: &adw::Application, window: &Rc<Window>, state: &Rc<State>) {
    let (sender, actions) = async_channel::unbounded();
    let tray = Rc::new(Tray::start(sender, app.dbus_connection()));
    let for_window = Rc::downgrade(&tray);
    window.on_unread(move |unread| {
        if let Some(tray) = for_window.upgrade() {
            tray.set_unread(unread);
        }
    });
    *state.tray.borrow_mut() = Some(tray);
    let app = app.downgrade();
    let window = Rc::downgrade(window);
    glib::spawn_future_local(async move {
        while let Ok(action) = actions.recv().await {
            let (Some(app), Some(window)) = (app.upgrade(), window.upgrade()) else {
                return;
            };
            match action {
                TrayAction::Available(available) => window.set_tray_available(available),
                TrayAction::Toggle if window.window.is_visible() && window.window.is_active() => {
                    window.window.set_visible(false);
                }
                TrayAction::Toggle | TrayAction::Show => window.window.present(),
                TrayAction::Quit => app.quit(),
            }
        }
    });
}
