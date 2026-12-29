//! Battery use since the charger was unplugged, like Android: how long the
//! screen was on and which apps took the most. Counted every 30 s while on
//! battery: the app in front (or the home) gets the time, apps with a
//! process of their own also get their processor time in the background.

use std::cell::RefCell;
use std::collections::BTreeMap;

use crate::controller::{glyph, remember, shared, ui_handle};
use crate::{BatApp, Shell, Sys};
use slint::ComponentHandle;

const TICK: u64 = 30;

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Use {
    /// seconds of screen on since unplugged
    screen: u64,
    /// unplugged at (unix seconds)
    since: i64,
    /// app id -> weight (seconds in front + background processor seconds)
    apps: BTreeMap<String, u64>,
}

thread_local! {
    static USE: RefCell<Option<Use>> = const { RefCell::new(None) };
    static TIMER: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
    static CPU: RefCell<BTreeMap<String, u64>> = RefCell::new(BTreeMap::new());
    static SAVES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn load() -> Use {
    shared()
        .and_then(|st| st.try_borrow().ok().and_then(|s| s.store.data.prefs.get("bat_use").and_then(|v| serde_json::from_str(v).ok())))
        .unwrap_or_else(|| Use { since: chrono::Local::now().timestamp(), ..Default::default() })
}

fn with_use<R>(f: impl FnOnce(&mut Use) -> R) -> R {
    USE.with(|u| {
        let mut u = u.borrow_mut();
        if u.is_none() {
            *u = Some(load());
        }
        f(u.as_mut().unwrap())
    })
}

fn save() {
    let v = with_use(|u| serde_json::to_string(u).unwrap_or_default());
    remember("bat_use", v);
}

/// The charger was unplugged: counting starts again
pub fn unplugged() {
    with_use(|u| *u = Use { since: chrono::Local::now().timestamp(), ..Default::default() });
    CPU.with(|c| c.borrow_mut().clear());
    save();
}

/// Processor seconds of the process group of each app with a process
#[cfg(feature = "native")]
fn cpu_secs() -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    let tck = 100u64;
    let groups = crate::ctl_wl::app_pids();
    if groups.is_empty() {
        return out;
    }
    if let Ok(it) = std::fs::read_dir("/proc") {
        for e in it.flatten() {
            let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else { continue };
            let Some((_, rest)) = stat.rsplit_once(')') else { continue };
            let f: Vec<&str> = rest.split_whitespace().collect();
            let (Some(pg), Some(ut), Some(stt)) = (f.get(2), f.get(11), f.get(12)) else { continue };
            let pg: u32 = pg.parse().unwrap_or(0);
            if let Some((app, _)) = groups.iter().find(|(_, g)| *g == pg) {
                let t = ut.parse::<u64>().unwrap_or(0) + stt.parse::<u64>().unwrap_or(0);
                *out.entry(app.clone()).or_insert(0) += t / tck;
            }
        }
    }
    out
}

fn tick() {
    let Some(ui) = ui_handle() else { return };
    let sys = ui.global::<Sys>();
    if sys.get_charging() {
        return;
    }
    let sh = ui.global::<Shell>();
    let on = !sh.get_screen_off();
    let front = if sh.get_app_open() { sh.get_app_id().to_string() } else { "home".to_string() };
    #[cfg(feature = "native")]
    let cpu = if shared().map(|s| s.try_borrow().map(|s| s.live).unwrap_or(false)).unwrap_or(false) { cpu_secs() } else { BTreeMap::new() };
    #[cfg(not(feature = "native"))]
    let cpu: BTreeMap<String, u64> = BTreeMap::new();
    with_use(|u| {
        if on {
            u.screen += TICK;
            *u.apps.entry(front).or_insert(0) += TICK;
        }
        // background processor time, counted from the last reading
        CPU.with(|c| {
            let mut c = c.borrow_mut();
            for (app, t) in &cpu {
                let before = c.get(app).copied().unwrap_or(*t);
                *u.apps.entry(app.clone()).or_insert(0) += t.saturating_sub(before);
                c.insert(app.clone(), *t);
            }
        });
    });
    // saved every 5 minutes
    let n = SAVES.with(|s| {
        s.set(s.get() + 1);
        s.get()
    });
    if n % 10 == 0 {
        save();
    }
    if crate::ctl_settings::page_open("battery") {
        push(&ui);
    }
}

fn dur(secs: u64) -> String {
    let (h, m) = (secs / 3600, secs % 3600 / 60);
    if h > 0 {
        format!("{h} h {m} min")
    } else {
        format!("{m} min")
    }
}

/// What the Battery page shows
pub fn push(ui: &crate::AppWindow) {
    let names: Vec<(String, String)> = crate::controller::catalog().into_iter().map(|(id, n, _, _)| (id, n)).collect();
    let (screen, since, mut apps) = with_use(|u| (u.screen, u.since, u.apps.clone().into_iter().collect::<Vec<_>>()));
    apps.sort_by(|a, b| b.1.cmp(&a.1));
    let total: u64 = apps.iter().map(|a| a.1).sum::<u64>().max(1);
    let rows: Vec<BatApp> = apps
        .iter()
        .take(6)
        .map(|(id, w)| {
            let name = if id == "home" { crate::i18n::tr("Home and system") } else { names.iter().find(|(i, _)| i == id).map(|(_, n)| crate::i18n::tr(n)).unwrap_or_else(|| id.clone()) };
            let share = *w as f32 / total as f32;
            BatApp {
                name: name.into(),
                glyph: glyph(ui, if id == "home" { "settings" } else { id }),
                share,
                detail: format!("{}%", (share * 100.0).round() as i32).into(),
            }
        })
        .collect();
    let sys = ui.global::<Sys>();
    let ago = (chrono::Local::now().timestamp() - since).max(0) as u64;
    sys.set_screen_on_time(if sys.get_charging() { crate::i18n::tr("Charging now").into() } else { crate::i18n::trf("Screen on %1 in the %2 since unplugged", &[&dur(screen), &dur(ago)]).into() });
    sys.set_bat_apps(crate::controller::model(rows));
    sys.set_bat_ready(true);
}

pub fn start() {
    TIMER.with(|t| {
        let timer = slint::Timer::default();
        timer.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(TICK), tick);
        *t.borrow_mut() = Some(timer);
    });
}

/// Sample numbers for the preview renders (site and README screenshots)
pub fn demo(ui: &crate::AppWindow) {
    let rows: Vec<BatApp> = [("Browser", "browser", 0.31), ("Home and system", "settings", 0.24), ("Music", "music", 0.17), ("Messages", "messages", 0.12), ("Phone", "phone", 0.09)]
        .iter()
        .map(|(n, id, s)| BatApp { name: (*n).into(), glyph: glyph(ui, id), share: *s, detail: format!("{}%", (s * 100.0_f32).round() as i32).into() })
        .collect();
    let sys = ui.global::<Sys>();
    sys.set_screen_on_time("Screen on 5 h 12 min in the 19 h 40 min since unplugged".into());
    sys.set_bat_apps(crate::controller::model(rows));
    sys.set_bat_ready(true);
}
