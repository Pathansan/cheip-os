//! Settings > Battery: the level of the last day, and what took the battery.
//! The numbers are kept by ctl_usage.rs (books in usage.rs). Measured: the
//! battery's level, the time on the screen, the processor time. Worked out:
//! each row's share of the battery. The page says so.

use std::cell::Cell;

use crate::controller::model;
use crate::ctl_usage::{face, now, version, with_book};
use crate::i18n::{tr, trf};
use crate::usage::{percents, Span, Use, HOME, SYSTEM};
use crate::{AppWindow, Sys, Usage, UseRow};
use slint::ComponentHandle;

/// Rows shown by name, the small ones after them together
const NAMED: usize = 8;

thread_local! {
    static DRAWN: Cell<(u32, i32)> = const { Cell::new((0, -1)) };
}

pub fn start() {
    crate::ctl_usage::start();
}

/// The cable came or went: the time on the battery ends or begins here
pub fn cable() {
    crate::ctl_usage::sample();
}

fn dur(secs: f64) -> String {
    let secs = secs.max(0.0) as u64;
    let (h, m) = (secs / 3600, secs % 3600 / 60);
    if h > 0 {
        format!("{h} h {m} min")
    } else if m > 0 || secs == 0 {
        format!("{m} min")
    } else {
        "< 1 min".into()
    }
}

/// The level every half hour of the last day, 0..1; -1: not known. Between two
/// readings (the screen was off) it is on the straight line
fn half_hours(levels: &[(i64, i32, bool)], now: i64) -> Vec<f32> {
    (0..48)
        .map(|n| {
            let t = now - (47 - n) * 1800;
            let after = levels.iter().position(|l| l.0 >= t);
            let level = match after {
                Some(0) if levels[0].0 - t < 1800 => levels[0].1 as f64,
                Some(0) => return -1.0,
                Some(i) => {
                    let (a, b) = (levels[i - 1], levels[i]);
                    a.1 as f64 + (b.1 - a.1) as f64 * (t - a.0) as f64 / (b.0 - a.0).max(1) as f64
                }
                None => match levels.last() {
                    Some(l) => l.1 as f64,
                    None => return -1.0,
                },
            };
            (level / 100.0).clamp(0.0, 1.0) as f32
        })
        .collect()
}

/// The rows of the list: (row, use, percent), the last one the rest together.
/// The percents make 100
fn shares(rows: Vec<(String, Use)>) -> Vec<(String, Use, i32)> {
    let mut v = rows;
    let mut rest = Use::default();
    while v.len() > NAMED {
        if let Some((_, u)) = v.pop() {
            rest = Use { points: rest.points + u.points, screen: rest.screen + u.screen, cpu: rest.cpu + u.cpu };
        }
    }
    if rest != Use::default() {
        v.push(("@rest".into(), rest));
    }
    let p = percents(&v.iter().map(|r| r.1.points).collect::<Vec<_>>());
    v.into_iter().zip(p).map(|((r, u), p)| (r, u, p)).collect()
}

/// What the Battery page shows
pub fn push(ui: &AppWindow) {
    let g = ui.global::<Usage>();
    let sys = ui.global::<Sys>();
    let key = (version(), g.get_span());
    if !sys.get_bat_ready() {
        crate::ctl_usage::fresh_names();
        g.set_armed(0);
        crate::ctl_usage::sample();
    } else if DRAWN.with(|d| d.get()) == key {
        return;
    }
    DRAWN.with(|d| d.set(key));
    let (t, _) = now();
    let span = [Span::SinceFull, Span::Day, Span::Week][g.get_span().clamp(0, 2) as usize];
    let (rows, levels, full_at, begun) = with_book(|b| (b.battery_rows(span, t), b.levels.clone(), b.full_at, b.begun));
    let since = match (span, full_at, begun) {
        (Span::SinceFull, Some(at), _) => trf("Since the full charge, %1 ago", &[&dur((t - at) as f64)]),
        (Span::SinceFull, None, Some(at)) => trf("Not charged full yet: counted for %1", &[&dur((t - at) as f64)]),
        _ => String::new(),
    };
    show(ui, rows, &levels, t, since);
}

fn show(ui: &AppWindow, rows: Vec<(String, Use)>, levels: &[(i64, i32, bool)], t: i64, since: String) {
    let g = ui.global::<Usage>();
    let points: f64 = rows.iter().map(|r| r.1.points).sum();
    let lit = rows.iter().find(|r| r.0 == crate::usage::SCREEN).map(|r| r.1.screen).unwrap_or(0.0);
    let list = shares(rows);
    let top = list.iter().map(|r| r.1.points).fold(0.0, f64::max).max(1e-9);
    let show: Vec<UseRow> = list
        .iter()
        .filter(|r| r.1.points > 0.0)
        .map(|(id, u, p)| {
            let (name, glyph) = if id == "@rest" { (tr("Everything else"), ui.global::<crate::Icons>().get_apps()) } else { face(ui, id) };
            let mut d = Vec::new();
            if u.screen >= 1.0 {
                d.push(if id == crate::usage::SCREEN { trf("On for %1", &[&dur(u.screen)]) } else { trf("On screen %1", &[&dur(u.screen)]) });
            }
            if u.cpu >= 1.0 {
                let t = dur(u.cpu);
                d.push(if d.is_empty() { trf("Processor %1", &[&t]) } else { trf("processor %1", &[&t]) });
            }
            UseRow {
                name: name.into(),
                glyph,
                value: if *p == 0 { "< 1%".into() } else { format!("{p}%").into() },
                detail: d.join(" · ").into(),
                share: (u.points / top) as f32,
                share2: 0.0,
            }
        })
        .collect();
    g.set_levels(model(half_hours(levels, t)));
    let hour = |ago: i64| chrono::DateTime::from_timestamp(t - ago * 3600, 0).map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default();
    g.set_hours(model([24, 18, 12, 6].iter().map(|h| slint::SharedString::from(hour(*h))).collect()));
    g.set_used(trf("%1% of the battery used", &[&format!("{:.0}", points)]).into());
    g.set_lit(trf("Screen on for %1", &[&dur(lit)]).into());
    g.set_since(since.into());
    g.set_battery_rows(model(show));
    ui.global::<Sys>().set_bat_ready(true);
}

/// Sample numbers for the preview renders (site and README screenshots)
pub fn demo(ui: &AppWindow) {
    let u = |points: f64, screen_min: f64, cpu_min: f64| Use { points, screen: screen_min * 60.0, cpu: cpu_min * 60.0 };
    let rows = vec![
        (crate::usage::SCREEN.to_string(), u(21.4, 252.0, 0.0)),
        ("browser".into(), u(10.2, 96.0, 58.0)),
        (SYSTEM.into(), u(8.9, 0.0, 31.0)),
        ("music".into(), u(4.1, 12.0, 24.0)),
        ("maps".into(), u(3.6, 38.0, 17.0)),
        ("messages".into(), u(2.0, 41.0, 6.0)),
        (HOME.into(), u(1.7, 33.0, 5.0)),
        (crate::usage::ANDROID.into(), u(1.1, 0.0, 9.0)),
        ("notes".into(), u(0.5, 14.0, 2.0)),
        ("clock".into(), u(0.2, 6.0, 1.0)),
    ];
    let t = now().0;
    let levels: Vec<(i64, i32, bool)> = [(26, 48), (21, 38), (20, 36), (18, 74), (17, 92), (16, 100), (13, 97), (11, 90), (9, 81), (7, 74), (5, 66), (3, 59), (1, 50), (0, 46)].iter().map(|(h, l)| (t - h * 3600, *l, false)).collect();
    show(ui, rows, &levels, t, trf("Since the full charge, %1 ago", &[&dur(16.0 * 3600.0)]));
    DRAWN.with(|d| d.set((version(), ui.global::<Usage>().get_span())));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_makes_100() {
        let rows: Vec<(String, Use)> = (0..20).map(|n| (format!("a{n}"), Use { points: 20.0 / (n + 1) as f64, ..Default::default() })).collect();
        let s = shares(rows);
        assert_eq!(s.len(), NAMED + 1);
        assert_eq!(s.iter().map(|r| r.2).sum::<i32>(), 100);
        assert_eq!(s.last().unwrap().0, "@rest");
        assert!(shares(vec![]).is_empty());
    }

    #[test]
    fn a_level_for_each_half_hour() {
        let now = 1_000_000;
        assert!(half_hours(&[], now).iter().all(|l| *l < 0.0));
        // 40 % two hours before the day began, 60 % two hours into it
        let l = half_hours(&[(now - 93_600, 40, true), (now - 79_200, 60, true)], now);
        assert_eq!(l.len(), 48);
        assert!(l[0] > 0.5 && l[0] < 0.53, "{}", l[0]);
        assert_eq!(l[47], 0.6);
        // counted for an hour only
        let l = half_hours(&[(now - 3_600, 80, false), (now, 78, false)], now);
        assert_eq!((l[43], l[45], l[46], l[47]), (-1.0, 0.8, 0.79, 0.78));
    }

    #[test]
    fn times() {
        assert_eq!((dur(0.0).as_str(), dur(30.0).as_str(), dur(61.0).as_str(), dur(7_300.0).as_str()), ("0 min", "< 1 min", "1 min", "2 h 1 min"));
    }
}
