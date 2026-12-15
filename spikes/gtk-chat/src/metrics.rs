use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use gtk::glib;
use gtk::prelude::*;

// Printed as key=value lines on stdout so measure.sh can parse them.
pub fn report(key: &str, value: impl std::fmt::Display) {
    println!("{key}={value}");
}

// Wall-clock and process CPU time since main(); a large gap between both means the
// phase waited (I/O, IPC) instead of computing.
pub fn phase(name: &str, main_start: Instant) {
    report(&format!("{name}_ms"), main_start.elapsed().as_millis());
    if let Some(cpu_ms) = process_cpu_ms() {
        report(&format!("{name}_cpu_ms"), cpu_ms);
    }
}

// utime + stime from /proc/self/stat (fields 14 and 15), in clock ticks of 10 ms.
// USER_HZ is 100 on all mainstream Linux configurations.
fn process_cpu_ms() -> Option<u64> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let after_comm = &stat[stat.rfind(')')? + 2..];
    let mut fields = after_comm.split_whitespace().skip(11);
    let utime: u64 = fields.next()?.parse().ok()?;
    let stime: u64 = fields.next()?.parse().ok()?;
    Some((utime + stime) * 10)
}

pub fn on_first_frame(
    window: &impl IsA<gtk::Widget>,
    main_start: Instant,
    then: impl Fn() + 'static,
) {
    let then = Rc::new(then);
    window.connect_map(move |widget| {
        phase("map", main_start);
        let Some(clock) = widget.frame_clock() else {
            return;
        };
        let done = Rc::new(Cell::new(false));
        let then = Rc::clone(&then);
        clock.connect_after_paint(move |_| {
            if done.replace(true) {
                return;
            }
            let epoch_ns = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default();
            report("first_frame_epoch_ns", epoch_ns);
            phase("first_frame", main_start);
            then();
        });
    });
}

pub struct AutoscrollConfig {
    pub pixels_per_second: f64,
    pub duration_s: f64,
    // false: from the newest message upwards (typical in chats); true: from the top down.
    pub downward: bool,
}

// Scrolls upwards from the bottom and records frame-clock deltas. A frame counts as
// janky when it took more than 1.5x the median interval (refresh-rate independent).
pub fn autoscroll(
    list: &gtk::ListView,
    scrolled: &gtk::ScrolledWindow,
    config: AutoscrollConfig,
    on_done: impl Fn() + 'static,
) {
    if config.downward {
        list.scroll_to(0, gtk::ListScrollFlags::NONE, None);
    }
    let scrolled = scrolled.clone();
    let last = Cell::new(None::<i64>);
    let start = Cell::new(None::<i64>);
    let deltas = RefCell::new(Vec::<i64>::new());

    list.add_tick_callback(move |_, clock| {
        let now = clock.frame_time();
        let begin = start.get().unwrap_or(now);
        start.set(Some(begin));
        if let Some(prev) = last.replace(Some(now)) {
            deltas.borrow_mut().push(now - prev);
            let adj = scrolled.vadjustment();
            let step = config.pixels_per_second * (now - prev) as f64 / 1_000_000.0;
            let target = if config.downward {
                (adj.value() + step).min(adj.upper() - adj.page_size())
            } else {
                (adj.value() - step).max(adj.lower())
            };
            adj.set_value(target);
        }
        let elapsed_s = (now - begin) as f64 / 1_000_000.0;
        if elapsed_s < config.duration_s {
            return glib::ControlFlow::Continue;
        }
        print_frame_stats(&mut deltas.borrow_mut());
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
