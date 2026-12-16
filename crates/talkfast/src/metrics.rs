// Measurement modes for scripts/measure-app.sh, enabled by TALKFAST_MEASURE:
//   startup  report the first frame and the first frame with the room list, then quit
//   scroll   open TALKFAST_MEASURE_ROOM, scroll upwards for TALKFAST_MEASURE_SECONDS
//            (default 30) and report frame times, then quit
// Results go to stdout as key=value lines. Without the variable nothing here runs.
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gtk::glib;
use gtk::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Startup,
    Scroll { room: String, seconds: u64 },
}

static START: OnceLock<Instant> = OnceLock::new();
static MODE: OnceLock<Option<Mode>> = OnceLock::new();

// Scroll speed of a user reading back through a chat; the same as in the M0 spike.
const SCROLL_PIXELS_PER_SECOND: f64 = 1000.0;
const DEFAULT_SCROLL_SECONDS: u64 = 30;

pub fn init() {
    START.get_or_init(Instant::now);
    MODE.get_or_init(|| match std::env::var("TALKFAST_MEASURE").ok()?.as_str() {
        "startup" => Some(Mode::Startup),
        "scroll" => Some(Mode::Scroll {
            room: std::env::var("TALKFAST_MEASURE_ROOM").ok()?,
            seconds: std::env::var("TALKFAST_MEASURE_SECONDS")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(DEFAULT_SCROLL_SECONDS),
        }),
        other => {
            eprintln!("Unbekannter Messmodus TALKFAST_MEASURE={other}");
            None
        }
    });
}

pub fn mode() -> Option<&'static Mode> {
    MODE.get().and_then(Option::as_ref)
}

pub fn report(key: &str, value: impl std::fmt::Display) {
    println!("{key}={value}");
}

// Wall-clock and process CPU time since main(); a large gap between both means the
// phase waited (I/O, IPC, keyring) instead of computing.
pub fn phase(name: &str) {
    let start = START.get().copied().unwrap_or_else(Instant::now);
    report(&format!("{name}_ms"), start.elapsed().as_millis());
    if let Some(cpu_ms) = process_cpu_ms() {
        report(&format!("{name}_cpu_ms"), cpu_ms);
    }
}

// utime + stime from /proc/self/stat (fields 14 and 15) in clock ticks of 10 ms;
// USER_HZ is 100 on all mainstream Linux configurations.
fn process_cpu_ms() -> Option<u64> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let after_comm = &stat[stat.rfind(')')? + 2..];
    let mut fields = after_comm.split_whitespace().skip(11);
    let utime: u64 = fields.next()?.parse().ok()?;
    let stime: u64 = fields.next()?.parse().ok()?;
    Some((utime + stime) * 10)
}

fn epoch_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default()
}

// Runs `then` after the next painted frame of the widget's window.
pub fn after_next_frame(widget: &impl IsA<gtk::Widget>, then: impl FnOnce() + 'static) {
    let Some(clock) = widget.frame_clock() else {
        then();
        return;
    };
    let then = RefCell::new(Some(then));
    let handler = Rc::new(RefCell::new(None));
    let handler_inner = handler.clone();
    let clock_inner = clock.clone();
    *handler.borrow_mut() = Some(clock.connect_after_paint(move |_| {
        if let Some(then) = then.borrow_mut().take() {
            then();
        }
        if let Some(id) = handler_inner.borrow_mut().take() {
            clock_inner.disconnect(id);
        }
    }));
    clock.request_phase(gtk::gdk::FrameClockPhase::PAINT);
    widget.queue_draw();
}

pub fn frame(name: &str) {
    report(&format!("{name}_epoch_ns"), epoch_ns());
    phase(name);
}

// Scrolls upwards and records frame-clock intervals. A frame counts as janky when it
// took more than 1.5x the median interval, independent of the refresh rate.
pub fn autoscroll(
    list: &gtk::ListView,
    scrolled: &gtk::ScrolledWindow,
    duration: Duration,
    on_done: impl Fn() + 'static,
) {
    let scrolled = scrolled.clone();
    let last = Cell::new(None::<i64>);
    let start = Cell::new(None::<i64>);
    let deltas = RefCell::new(Vec::<i64>::new());
    // Frames spent at the top, waiting for older messages to arrive.
    let at_top = Cell::new(0u32);
    list.add_tick_callback(move |_, clock| {
        let now = clock.frame_time();
        let begin = start.get().unwrap_or(now);
        start.set(Some(begin));
        if let Some(prev) = last.replace(Some(now)) {
            deltas.borrow_mut().push(now - prev);
            let adjustment = scrolled.vadjustment();
            let step = SCROLL_PIXELS_PER_SECOND * (now - prev) as f64 / 1_000_000.0;
            if adjustment.value() <= adjustment.lower() {
                at_top.set(at_top.get() + 1);
            }
            adjustment.set_value((adjustment.value() - step).max(adjustment.lower()));
        }
        if ((now - begin) as u128) < duration.as_micros() {
            return glib::ControlFlow::Continue;
        }
        print_frame_stats(&mut deltas.borrow_mut());
        report("frames_waiting_at_top", at_top.get());
        on_done();
        glib::ControlFlow::Break
    });
}

fn print_frame_stats(deltas: &mut [i64]) {
    if deltas.is_empty() {
        report("frames", 0);
        return;
    }
    deltas.sort_unstable();
    let pct = |p: f64| deltas[((deltas.len() - 1) as f64 * p).round() as usize] as f64 / 1000.0;
    let median = pct(0.5);
    let janky = deltas
        .iter()
        .filter(|&&d| d as f64 / 1000.0 > median * 1.5)
        .count();
    report("frames", deltas.len());
    report("frame_ms_p50", format!("{median:.2}"));
    report("frame_ms_p95", format!("{:.2}", pct(0.95)));
    report("frame_ms_p99", format!("{:.2}", pct(0.99)));
    report("frame_ms_max", format!("{:.2}", pct(1.0)));
    report("janky_frames", janky);
    report(
        "janky_percent",
        format!("{:.2}", janky as f64 * 100.0 / deltas.len() as f64),
    );
}
