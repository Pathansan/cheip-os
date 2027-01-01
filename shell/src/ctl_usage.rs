//! Battery use and data use per app: when the phone is read, the file the
//! books are kept in, and Settings > Network & internet > Data use. The books
//! are in usage.rs, the reading in usage_read.rs, the Battery page's part in
//! ctl_battery.rs.
//!
//! Read once a minute while the screen is on, and when it goes off or on or
//! the cable comes or goes. Nothing runs while it is off: the counters of the
//! kernel go on by themselves and are read when it is on again.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::Mutex;

use slint::ComponentHandle;

use crate::controller::{glyph, model, shared, toast, ui_handle};
use crate::i18n::{tr, trf};
use crate::usage::{self, Book, Period, Seen};
use crate::usage_read as phone;
use crate::{AppWindow, Icons, Sys, Usage, UseRow};

const TICK: u64 = 60;
/// Written this often at most (and when the screen goes off)
const SAVE_EVERY: i64 = 900;
const SAVE_OFF: i64 = 300;
/// The choices of the monthly warning, in tenths of a GB (0: no warning)
const LIMITS: [u64; 13] = [0, 2, 5, 10, 20, 30, 50, 80, 100, 150, 200, 300, 500];
const GB: u64 = 1_000_000_000;

static BOOK: Mutex<Option<Book>> = Mutex::new(None);
/// Counts the readings: a page is drawn again only when there was one
static VERSION: AtomicU32 = AtomicU32::new(1);
static BUSY: AtomicBool = AtomicBool::new(false);
/// Asked for while one was being made: another right after it
static AGAIN: AtomicBool = AtomicBool::new(false);
static SAVED: AtomicI64 = AtomicI64::new(0);
static READER: Mutex<Option<(phone::Cpu, phone::Nets)>> = Mutex::new(None);

struct Front {
    row: String,
    since: f64,
    cpu: f64,
    secs: HashMap<String, f64>,
    cpus: HashMap<String, f64>,
}

thread_local! {
    /// What is in front of a lit screen ("" while it is off)
    static FRONT: RefCell<Option<Front>> = const { RefCell::new(None) };
    static TIMER: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
    /// The data page as it was last drawn, and "Clear" was tapped once
    static DRAWN: Cell<(u32, i32)> = const { Cell::new((0, -1)) };
    static NAMES: RefCell<BTreeMap<String, String>> = const { RefCell::new(BTreeMap::new()) };
}

fn file() -> PathBuf {
    crate::store::Store::data_dir().join("usage.txt")
}

/// The book, read from its file the first time
pub fn with_book<R>(f: impl FnOnce(&mut Book) -> R) -> R {
    let mut b = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    f(b.get_or_insert_with(|| {
        if !live() {
            return Book::default();
        }
        std::fs::read_to_string(file()).map(|t| Book::from_text(&t)).unwrap_or_default()
    }))
}

static LIVE: AtomicBool = AtomicBool::new(false);

fn live() -> bool {
    LIVE.load(Ordering::Relaxed)
}

pub fn version() -> u32 {
    VERSION.load(Ordering::Relaxed)
}

fn write(text: &str) {
    use std::io::Write;
    let path = file();
    let tmp = path.with_extension("tmp");
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let done = o.open(&tmp).and_then(|mut f| {
        f.write_all(text.as_bytes())?;
        f.sync_data()
    });
    if done.is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

pub fn now() -> (i64, i64) {
    let t = chrono::Local::now();
    (t.timestamp(), t.offset().local_minus_utc() as i64)
}

/// Another app is in front, or the screen went off ("") or on. From the
/// interface, on every change
fn front(row: &str) {
    if !live() {
        return;
    }
    let (up, cpu) = (phone::uptime(), phone::own_cpu());
    let was_off = FRONT.with(|f| {
        let mut f = f.borrow_mut();
        let f = f.get_or_insert_with(|| Front { row: String::new(), since: up, cpu, secs: HashMap::new(), cpus: HashMap::new() });
        settle(f, up, cpu);
        let was = f.row.is_empty();
        f.row = usage::row_of(row);
        was
    });
    if row.is_empty() || was_off {
        sample();
    }
    TIMER.with(|t| {
        let mut t = t.borrow_mut();
        if row.is_empty() {
            *t = None;
        } else if t.is_none() {
            let timer = slint::Timer::default();
            timer.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(TICK), sample);
            *t = Some(timer);
        }
    });
}

/// The time up to now goes to what was in front
fn settle(f: &mut Front, up: f64, cpu: f64) {
    if !f.row.is_empty() {
        *f.secs.entry(f.row.clone()).or_default() += (up - f.since).max(0.0);
        *f.cpus.entry(f.row.clone()).or_default() += (cpu - f.cpu).max(0.0);
    }
    f.since = up;
    f.cpu = cpu;
}

/// Read the phone, on a thread
pub fn sample() {
    if !live() {
        return;
    }
    let Some(ui) = ui_handle() else { return };
    if BUSY.swap(true, Ordering::SeqCst) {
        AGAIN.store(true, Ordering::SeqCst);
        return;
    }
    let sys = ui.global::<Sys>();
    let (wall, tz) = now();
    let mut seen = Seen {
        wall,
        tz,
        charging: sys.get_charging(),
        level: sys.get_has_battery().then(|| sys.get_battery() as f64),
        bright: sys.get_brightness() as f64,
        ..Default::default()
    };
    let mut off = true;
    let up = phone::uptime();
    let own = FRONT.with(|f| {
        let mut f = f.borrow_mut();
        let Some(f) = f.as_mut() else { return HashMap::new() };
        settle(f, up, phone::own_cpu());
        off = f.row.is_empty();
        seen.front = f.secs.drain().collect();
        std::mem::take(&mut f.cpus)
    });
    #[cfg(feature = "native")]
    let groups = crate::ctl_wl::app_pids();
    #[cfg(not(feature = "native"))]
    let groups: Vec<(String, u32)> = Vec::new();
    let limit = limit_bytes(&ui);
    std::thread::spawn(move || {
        // even a panic in here must not end the counting for good
        struct Done;
        impl Drop for Done {
            fn drop(&mut self) {
                BUSY.store(false, Ordering::SeqCst);
                if AGAIN.swap(false, Ordering::SeqCst) {
                    let _ = slint::invoke_from_event_loop(sample);
                }
            }
        }
        let _done = Done;
        {
            let mut r = READER.lock().unwrap_or_else(|e| e.into_inner());
            let (cpu, nets) = r.get_or_insert_with(Default::default);
            let (apps, all) = cpu.step(&groups, &|| crate::system::android_apps().into_iter().map(|a| a.0).collect());
            seen.cpu = apps;
            seen.cpu_all = all;
            seen.counters = nets.read();
        }
        seen.cpu.extend(own);
        let (level, ma) = phone::battery();
        // the shell knows best when it is full
        seen.level = if seen.level == Some(100.0) { seen.level } else { level.or(seen.level) };
        seen.ma = ma;
        seen.up = up;
        seen.boot = phone::boot();
        let (warn, text) = with_book(|b| {
            b.see(&seen);
            let warn = b.over_limit(limit, wall, tz);
            let age = (wall - SAVED.load(Ordering::Relaxed)).abs();
            let due = warn || age >= if off { SAVE_OFF } else { SAVE_EVERY };
            (warn, due.then(|| b.to_text()))
        });
        if let Some(t) = text {
            SAVED.store(wall, Ordering::Relaxed);
            write(&t);
        }
        VERSION.fetch_add(1, Ordering::Relaxed);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = ui_handle() else { return };
            if warn {
                warn_now(&ui, limit);
            }
            if crate::ctl_settings::page_open("battery") {
                crate::ctl_battery::push(&ui);
            } else if crate::ctl_settings::page_open("datause") {
                push(&ui);
            }
        });
    });
}

fn warn_now(ui: &AppWindow, limit: u64) {
    let Some(st) = shared() else { return };
    let Ok(mut st) = st.try_borrow_mut() else { return };
    let text = trf("More than %1 of mobile data this month", &[&bytes(limit)]);
    crate::controller::post(ui, &mut st, "settings", &tr("Mobile data"), &text, crate::feedback::Sound::Notification);
}

fn limit_bytes(ui: &AppWindow) -> u64 {
    LIMITS.get(ui.global::<Usage>().get_limit().max(0) as usize).copied().unwrap_or(0) * GB / 10
}

/// "1.4 GB", as the networks count (1000)
pub fn bytes(n: u64) -> String {
    let f = n as f64;
    match n {
        0 => "0 MB".into(),
        1..=99_999 => "< 0.1 MB".into(),
        100_000..=9_949_999 => format!("{:.1} MB", f / 1e6),
        9_950_000..=999_499_999 => format!("{:.0} MB", f / 1e6),
        999_500_000..=99_949_999_999 => format!("{:.1} GB", f / 1e9),
        _ => format!("{:.0} GB", f / 1e9),
    }
}

fn limit_text(i: i32) -> String {
    match LIMITS.get(i.max(0) as usize).copied().unwrap_or(0) {
        0 => tr("No warning"),
        t => trf("A notification at %1", &[&if t % 10 == 0 { format!("{} GB", t / 10) } else { format!("{} MB", t * 100) }]),
    }
}

/// Name and symbol of a row
pub fn face(ui: &AppWindow, row: &str) -> (String, slint::SharedString) {
    let i = ui.global::<Icons>();
    match row {
        usage::SCREEN => (tr("Screen"), i.get_brightness()),
        usage::SYSTEM => (tr("System"), i.get_gear_f()),
        usage::HOME => (tr("Home and lock screen"), i.get_home_f()),
        usage::ANDROID => (tr("Android system"), i.get_android_f()),
        usage::SHELL => (tr("Cheip OS apps"), i.get_apps()),
        id => {
            let name = NAMES.with(|n| {
                let mut n = n.borrow_mut();
                if !n.contains_key(id) {
                    n.extend(crate::controller::catalog().into_iter().map(|(id, name, android, _)| (id, if android { name } else { tr(&name) })));
                }
                n.get(id).cloned()
            });
            // an app that has been removed since
            let name = name.or_else(|| crate::controller::SYSTEM_APPS.iter().find(|a| a.0 == id).map(|a| tr(a.1)));
            let own = id.strip_prefix("linux.");
            (name.unwrap_or_else(|| own.unwrap_or(id).to_string()), if own.is_some() { i.get_apps() } else { glyph(ui, id) })
        }
    }
}

/// The names again when a page is opened: the language or the apps changed
pub fn fresh_names() {
    NAMES.with(|n| n.borrow_mut().clear());
}

/// The rows of the data page. The rest is what no row claims: `per_app` says
/// whether the kernel counted each app
fn rows(total: [u64; 2], parts: Vec<(String, [u64; 2])>) -> Vec<(String, [u64; 2])> {
    let mut rest = total;
    for (_, b) in &parts {
        rest = [rest[0].saturating_sub(b[0]), rest[1].saturating_sub(b[1])];
    }
    let mut v = parts;
    // many: the small ones together
    while v.len() > 14 {
        if let Some((_, b)) = v.pop() {
            rest = [rest[0] + b[0], rest[1] + b[1]];
        }
    }
    if rest[0] + rest[1] > 0 {
        v.push(("@rest".into(), rest));
    }
    v
}

/// What Settings > Network & internet > Data use shows
pub fn push(ui: &AppWindow) {
    let g = ui.global::<Usage>();
    let key = (version(), g.get_period());
    if DRAWN.with(|d| d.replace(key)) == key {
        return;
    }
    let (t, tz) = now();
    let period = if g.get_period() == 0 { Period::Today } else { Period::Month };
    let (total, parts) = with_book(|b| b.data_rows(period, t, tz));
    show(ui, total, parts, phone::per_app());
}

fn show(ui: &AppWindow, total: [u64; 2], parts: Vec<(String, [u64; 2])>, per_app: bool) {
    let g = ui.global::<Usage>();
    let all = rows(total, parts);
    let top = all.iter().map(|r| r.1[0] + r.1[1]).max().unwrap_or(0).max(1) as f32;
    let list: Vec<UseRow> = all
        .iter()
        .map(|(id, b)| {
            let (name, glyph) = match id.as_str() {
                usage::ANDROID => (tr("Android apps together"), ui.global::<Icons>().get_android_f()),
                "@rest" if per_app => (tr("System, hotspot and the rest"), ui.global::<Icons>().get_gear_f()),
                "@rest" => (tr("Everything else together"), ui.global::<Icons>().get_apps()),
                id => face(ui, id),
            };
            let detail = match b {
                [0, _] => tr("Mobile data"),
                [_, 0] => "Wi-Fi".into(),
                [w, m] => format!("Wi-Fi {} · {} {}", bytes(*w), tr("Mobile data"), bytes(*m)),
            };
            UseRow { name: name.into(), glyph, value: bytes(b[0] + b[1]).into(), detail: detail.into(), share: b[0] as f32 / top, share2: b[1] as f32 / top }
        })
        .collect();
    g.set_wifi(bytes(total[0]).into());
    g.set_mobile(bytes(total[1]).into());
    g.set_per_app(per_app);
    g.set_limit_text(limit_text(g.get_limit()).into());
    g.set_limit_steps(LIMITS.len() as i32 - 1);
    g.set_data_rows(model(list));
}

/// Data use was opened
pub fn opened(ui: &AppWindow) {
    fresh_names();
    ui.global::<Usage>().set_armed(0);
    DRAWN.with(|d| d.set((0, -1)));
    push(ui);
    sample();
}

pub fn start() {
    let Some(ui) = ui_handle() else { return };
    let (is_live, limit) = shared()
        .and_then(|s| s.try_borrow().ok().map(|s| (s.live, s.store.data.prefs.get("data_warn").and_then(|v| v.parse::<i32>().ok()).unwrap_or(0))))
        .unwrap_or((false, 0));
    LIVE.store(is_live, Ordering::Relaxed);
    let g = ui.global::<Usage>();
    g.set_limit(limit.clamp(0, LIMITS.len() as i32 - 1));
    g.set_limit_text(limit_text(g.get_limit()).into());
    g.on_front(|row| front(&row));
    g.on_pick_period(|_| {
        if let Some(ui) = ui_handle() {
            push(&ui);
        }
    });
    g.on_pick_span(|_| {
        if let Some(ui) = ui_handle() {
            crate::ctl_battery::push(&ui);
        }
    });
    g.on_limit_words(|i| limit_text(i).into());
    g.on_limit_picked(|i| {
        let Some(ui) = ui_handle() else { return };
        let g = ui.global::<Usage>();
        if g.get_limit() != i {
            g.set_limit(i);
            crate::controller::remember("data_warn", i.to_string());
            with_book(|b| b.new_limit());
        }
        g.set_limit_text(limit_text(i).into());
    });
    // 1: the battery's book, 2: the data's
    g.on_clear(|which| {
        let Some(ui) = ui_handle() else { return };
        let text = with_book(|b| {
            if which == 1 { b.clear_battery(now().0) } else { b.clear_data() }
            b.to_text()
        });
        VERSION.fetch_add(1, Ordering::Relaxed);
        if live() {
            std::thread::spawn(move || write(&text));
        }
        ui.global::<Usage>().set_armed(0);
        if which == 1 { crate::ctl_battery::push(&ui) } else { push(&ui) }
        toast(&ui, "Cleared");
    });
    if !is_live {
        return;
    }
    // an older version's list, now in a book of its own
    if let Some(s) = shared() {
        if let Ok(mut s) = s.try_borrow_mut() {
            s.store.data.prefs.remove("bat_use");
        }
    }
    front(&g.get_now_front());
    #[cfg(feature = "native")]
    std::thread::spawn(phone::set_up);
}

/// Made-up numbers for the preview pictures
pub fn demo(ui: &AppWindow, per_app: bool) {
    const MB: u64 = 1_000_000;
    let total = [6_420 * MB, 1_310 * MB];
    let parts: Vec<(String, [u64; 2])> = if per_app {
        vec![
            ("browser".into(), [2_640 * MB, 610 * MB]),
            (usage::ANDROID.into(), [2_080 * MB, 340 * MB]),
            (usage::SHELL.into(), [920 * MB, 260 * MB]),
            ("linux.org.example.Podcasts".into(), [310 * MB, 0]),
        ]
    } else {
        vec![(usage::ANDROID.into(), [2_080 * MB, 340 * MB])]
    };
    let g = ui.global::<Usage>();
    g.set_period(1);
    g.set_limit(4);
    show(ui, total, parts, per_app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts() {
        assert_eq!(bytes(0), "0 MB");
        assert_eq!(bytes(99_999), "< 0.1 MB");
        assert_eq!(bytes(1_250_000), "1.2 MB");
        assert_eq!(bytes(9_949_999), "9.9 MB");
        assert_eq!(bytes(999_499_999), "999 MB");
        assert_eq!(bytes(1_400_000_000), "1.4 GB");
        assert_eq!(bytes(120_000_000_000), "120 GB");
    }

    #[test]
    fn the_rows_make_the_whole() {
        let r = rows([100, 50], vec![("a".into(), [60, 0]), ("b".into(), [10, 20])]);
        assert_eq!(r.last().unwrap(), &("@rest".to_string(), [30, 30]));
        // measured a moment apart: never less than nothing
        assert_eq!(rows([10, 0], vec![("a".into(), [12, 0])]).len(), 1);
        let many: Vec<(String, [u64; 2])> = (0..30).map(|n| (format!("a{n}"), [30 - n, 0])).collect();
        let r = rows([1000, 0], many);
        assert_eq!((r.len(), r.iter().map(|r| r.1[0]).sum::<u64>()), (15, 1000));
    }

    #[test]
    fn limits_go_up() {
        assert!(LIMITS.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(limit_text(1), "A notification at 200 MB");
        assert_eq!(limit_text(3), "A notification at 1 GB");
    }
}
