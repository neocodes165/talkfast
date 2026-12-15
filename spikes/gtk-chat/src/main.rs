mod metrics;
mod model;
mod text;
mod ui;

use std::cell::RefCell;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::glib;

use crate::model::{Generator, Message, MessageModel};

// Placeholder ID under the reserved example.org domain; the real app ID is decided
// together with the distribution channel.
const APP_ID: &str = "org.example.TalkFastSpike";

const DEFAULT_MESSAGES: usize = 50_000;
const DEFAULT_INITIAL: usize = 30;
const HISTORY_CHUNK: usize = 2_000;

const USAGE: &str = "Aufruf: spike-gtk-chat [--measure-startup | --autoscroll] [--messages N] \
                     [--initial N] [--latin-only] [--simulate-incoming] [--scroll-speed PX_PER_S] [--scroll-seconds S] [--scroll-down]";

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Interactive,
    MeasureStartup,
    Autoscroll,
}

#[derive(Clone, Copy)]
struct Options {
    mode: Mode,
    messages: usize,
    initial: usize,
    latin_only: bool,
    simulate_incoming: bool,
    scroll_speed: f64,
    scroll_seconds: f64,
    scroll_down: bool,
}

fn parse_count(value: Option<String>, flag: &str) -> Result<usize, String> {
    value
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| format!("{flag} erwartet eine Zahl"))
}

fn parse_args() -> Result<Options, String> {
    let mut options = Options {
        mode: Mode::Interactive,
        messages: DEFAULT_MESSAGES,
        initial: DEFAULT_INITIAL,
        latin_only: false,
        simulate_incoming: false,
        scroll_speed: 1000.0,
        scroll_seconds: 15.0,
        scroll_down: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--measure-startup" => options.mode = Mode::MeasureStartup,
            "--autoscroll" => options.mode = Mode::Autoscroll,
            "--messages" => options.messages = parse_count(args.next(), "--messages")?,
            "--initial" => options.initial = parse_count(args.next(), "--initial")?,
            "--latin-only" => options.latin_only = true,
            "--simulate-incoming" => options.simulate_incoming = true,
            "--scroll-down" => options.scroll_down = true,
            "--scroll-seconds" => {
                options.scroll_seconds = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or("--scroll-seconds erwartet eine Zahl")?;
            }
            "--scroll-speed" => {
                options.scroll_speed = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or("--scroll-speed erwartet Pixel pro Sekunde")?;
            }
            other => return Err(format!("Unbekannte Option: {other}")),
        }
    }
    Ok(options)
}

fn main() -> glib::ExitCode {
    let main_start = Instant::now();
    let options = match parse_args() {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}\n{USAGE}");
            return glib::ExitCode::FAILURE;
        }
    };

    if let Err(error) = gtk::init() {
        eprintln!("GTK konnte nicht initialisiert werden: {error}");
        return glib::ExitCode::FAILURE;
    }
    metrics::phase("gtk_init", main_start);
    if let Err(error) = adw::init() {
        eprintln!("libadwaita konnte nicht initialisiert werden: {error}");
        return glib::ExitCode::FAILURE;
    }
    metrics::phase("adw_init", main_start);

    let app = adw::Application::builder()
        .application_id(APP_ID)
        // Measurement runs must not hand over to an already running instance.
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_startup(move |_| metrics::phase("startup", main_start));
    app.connect_activate(move |app| activate(app, options, main_start));
    // GTK must not see our own flags.
    app.run_with_args(&[] as &[&str])
}

fn activate(app: &adw::Application, options: Options, main_start: Instant) {
    metrics::phase("activate", main_start);
    let mut generator = if options.latin_only {
        Generator::latin_only(42)
    } else {
        Generator::new(42)
    };
    let mut older = generator.messages(options.messages);
    // GtkListView instantiates up to ~200 rows on first layout regardless of what is
    // visible, so the first frame only gets the newest messages; the rest follows.
    let initial = if options.initial == 0 {
        older.len()
    } else {
        options.initial.min(older.len())
    };
    let recent = older.split_off(older.len() - initial);
    let chat = ui::build(app, recent);
    metrics::phase("built", main_start);

    let app_weak = app.downgrade();
    let quit = move || {
        if let Some(app) = app_weak.upgrade() {
            app.quit();
        }
    };

    let messages = chat.messages.clone();
    let list = chat.message_list.clone();
    let scroller = chat.message_scroller.clone();
    let mode = options.mode;
    let scroll_speed = options.scroll_speed;
    let scroll_seconds = options.scroll_seconds;
    let scroll_down = options.scroll_down;
    let older = RefCell::new(older);
    metrics::on_first_frame(&chat.window, main_start, move || {
        report_rows("first_frame");
        if mode == Mode::MeasureStartup {
            quit();
            return;
        }
        let list = list.clone();
        let scroller = scroller.clone();
        let quit = quit.clone();
        load_history(&messages, older.take(), main_start, move || {
            if mode != Mode::Autoscroll {
                return;
            }
            let config = metrics::AutoscrollConfig {
                pixels_per_second: scroll_speed,
                duration_s: scroll_seconds,
                downward: scroll_down,
            };
            let quit = quit.clone();
            metrics::autoscroll(&list, &scroller, config, move || {
                report_rows("autoscroll");
                quit();
            });
        });
    });

    if options.simulate_incoming {
        simulate_incoming(&chat.window, &chat.messages, &chat.message_list);
    }

    chat.window.present();
}

// Prepends older messages in idle chunks so the main loop keeps rendering; stands in
// for paging history out of the SQLite cache.
fn load_history(
    messages: &MessageModel,
    mut older: Vec<Message>,
    main_start: Instant,
    on_done: impl FnOnce() + 'static,
) {
    let messages = messages.clone();
    let mut on_done = Some(on_done);
    glib::idle_add_local(move || {
        let chunk = older.split_off(older.len().saturating_sub(HISTORY_CHUNK));
        messages.prepend(chunk);
        if !older.is_empty() {
            return glib::ControlFlow::Continue;
        }
        metrics::phase("history_loaded", main_start);
        report_rows("history_loaded");
        if let Some(on_done) = on_done.take() {
            on_done();
        }
        glib::ControlFlow::Break
    });
}

fn report_rows(at: &str) {
    use std::sync::atomic::Ordering;
    metrics::report(
        &format!("{at}_rows_created"),
        ui::MESSAGE_ROWS_CREATED.load(Ordering::Relaxed),
    );
    metrics::report(
        &format!("{at}_rows_bound"),
        ui::MESSAGE_ROWS_BOUND.load(Ordering::Relaxed),
    );
}

// Appends a message every 5 s and announces it, to test screen reader output for
// live updates. Off by default so idle measurements stay free of timers.
fn simulate_incoming(
    window: &adw::ApplicationWindow,
    messages: &MessageModel,
    list: &gtk::ListView,
) {
    let window = window.downgrade();
    let messages = messages.clone();
    let list = list.downgrade();
    let mut generator = Generator::new(7);
    glib::timeout_add_local(Duration::from_secs(5), move || {
        let (Some(window), Some(list)) = (window.upgrade(), list.upgrade()) else {
            return glib::ControlFlow::Break;
        };
        let message = generator.message(messages.n_items() as usize);
        let announcement = format!("Neue Nachricht von {}: {}", message.author, message.text);
        messages.append(message);
        ui::scroll_to_end(&list, &messages);
        window
            .upcast_ref::<gtk::Widget>()
            .announce(&announcement, gtk::AccessibleAnnouncementPriority::Medium);
        glib::ControlFlow::Continue
    });
}
