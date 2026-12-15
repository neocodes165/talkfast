mod chat;
mod i18n;
mod login;
mod rooms;
mod text;
mod window;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use talk_core::{Core, CoreConfig};

use crate::i18n::gettext;
use crate::window::Window;

// Placeholder until the project's reverse-DNS ID is chosen. Changing it later moves
// the D-Bus name and desktop file; stored logins are not affected.
const APP_ID: &str = "org.example.TalkFast";

fn main() -> glib::ExitCode {
    i18n::init();
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.set_accels_for_action("app.quit", &["<Control>q"]);
    app.set_accels_for_action("win.previous-room", &["<Alt>Up"]);
    app.set_accels_for_action("win.next-room", &["<Alt>Down"]);

    let quit = gtk::gio::SimpleAction::new("quit", None);
    let app_for_quit = app.downgrade();
    quit.connect_activate(move |_, _| {
        if let Some(app) = app_for_quit.upgrade() {
            app.quit();
        }
    });
    app.add_action(&quit);

    // The core lives as long as the application; dropping it on shutdown stops the
    // sync and closes the cache cleanly.
    let core: Rc<RefCell<Option<Core>>> = Rc::default();
    let core_for_shutdown = core.clone();
    app.connect_shutdown(move |_| {
        core_for_shutdown.borrow_mut().take();
    });
    app.connect_activate(move |app| activate(app, &core));
    app.run()
}

fn activate(app: &adw::Application, core: &Rc<RefCell<Option<Core>>>) {
    if let Some(window) = app.active_window() {
        window.present();
        return;
    }
    let (sender, receiver) = async_channel::unbounded();
    let core_for_dispatch = Rc::downgrade(core);
    let window = Window::new(
        app,
        Rc::new(move |command| {
            if let Some(core) = core_for_dispatch.upgrade()
                && let Some(core) = core.borrow().as_ref()
            {
                core.send(command);
            }
        }),
    );
    window.window.present();

    let Some(config) = CoreConfig::from_environment() else {
        window.handle(talk_core::Event::Error {
            message: gettext("The data folder could not be determined (HOME is not set)."),
        });
        return;
    };
    let started = Core::start(config, talk_auth::KeyringStore::open(), move |event| {
        let _ui_closed = sender.try_send(event);
    });
    match started {
        Ok(started) => *core.borrow_mut() = Some(started),
        Err(error) => {
            window.handle(talk_core::Event::Error {
                message: error.to_string(),
            });
            return;
        }
    }
    glib::spawn_future_local(async move {
        while let Ok(event) = receiver.recv().await {
            window.handle(event);
        }
    });
}
