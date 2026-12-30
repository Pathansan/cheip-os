//! The keyboard's emoji page: the emoji by group (emoji.txt, made by
//! tools/emoji.py) and the last ones used. Drawn with the system's colour
//! font (font-noto-emoji).

use crate::{AppWindow, Kbd};
use slint::{ComponentHandle, Global, ModelRc, SharedString, VecModel};

const LIST: &str = include_str!("emoji.txt");
/// The last ones used, newest first, in the preferences
const PREF: &str = "emoji_recent";
const KEPT: usize = 40;

/// Group 0 is the last ones used, 1 and up are the lines of the list
fn group(n: usize) -> Vec<&'static str> {
    let lines = LIST.lines().filter(|l| !l.starts_with("# "));
    n.checked_sub(1).and_then(|n| lines.into_iter().nth(n)).map(|l| l.split(' ').collect()).unwrap_or_default()
}

/// `e` just used: first in the list, once
fn used(recent: &str, e: &str) -> String {
    std::iter::once(e).chain(recent.split(' ').filter(|x| !x.is_empty() && *x != e)).take(KEPT).collect::<Vec<_>>().join(" ")
}

fn recent() -> String {
    crate::controller::shared().and_then(|st| st.try_borrow().ok().and_then(|s| s.store.data.prefs.get(PREF).cloned())).unwrap_or_default()
}

fn show(ui: &AppWindow, n: i32, cols: i32) {
    let last = recent();
    // nothing used yet: the faces
    let n = if n <= 0 && last.is_empty() { 1 } else { n.max(0) };
    let cols = cols.clamp(1, 40);
    let all: Vec<&str> = if n == 0 { last.split(' ').collect() } else { group(n as usize) };
    let rows: Vec<ModelRc<SharedString>> =
        all.chunks(cols as usize).map(|r| ModelRc::new(VecModel::from(r.iter().map(|e| SharedString::from(*e)).collect::<Vec<_>>()))).collect();
    let k = Kbd::get(ui);
    k.set_emoji_cols(cols);
    k.set_emoji_group(n);
    k.set_emoji_rows(ModelRc::new(VecModel::from(rows)));
}

/// Remembered at once, written when the typing pauses: a write waits for the
/// card, too slow for every tap
fn remember(e: &str) {
    thread_local!(static WRITE: slint::Timer = slint::Timer::default());
    let Some(st) = crate::controller::shared() else { return };
    if let Ok(mut s) = st.try_borrow_mut() {
        let list = used(s.store.data.prefs.get(PREF).map(|x| x.as_str()).unwrap_or(""), e);
        s.store.data.prefs.insert(PREF.into(), list);
    }
    WRITE.with(|t| {
        t.start(slint::TimerMode::SingleShot, std::time::Duration::from_secs(3), || {
            if let Some(st) = crate::controller::shared() {
                if let Ok(s) = st.try_borrow() {
                    s.store.save();
                }
            }
        })
    });
}

pub fn wire(ui: &AppWindow) {
    let k = Kbd::get(ui);
    let w = ui.as_weak();
    k.on_emoji_show(move |n, cols| {
        if let Some(ui) = w.upgrade() {
            show(&ui, n, cols);
        }
    });
    let w = ui.as_weak();
    k.on_emoji_tap(move |e| {
        if let Some(ui) = w.upgrade() {
            remember(&e);
            Kbd::get(&ui).invoke_key(e);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nine_groups_and_nothing_empty() {
        for n in 1..=9 {
            let g = group(n);
            assert!(g.len() > 50, "group {n}: {}", g.len());
            assert!(g.iter().all(|e| !e.is_empty() && !e.is_ascii()), "group {n}");
        }
        assert!(group(0).is_empty() && group(10).is_empty());
        assert_eq!(group(1)[0], "😀");
        assert!(group(5).contains(&"✈️") && group(9).contains(&"🇮🇹"));
        // the keycap of # starts like a comment and is not one
        assert!(group(8).contains(&"#️⃣"));
        // no skin tones
        assert!((1..=9).flat_map(group).all(|e| !e.chars().any(|c| ('\u{1F3FB}'..='\u{1F3FF}').contains(&c))));
    }

    #[test]
    fn the_last_used_come_first_and_once() {
        assert_eq!(used("", "🎉"), "🎉");
        assert_eq!(used("🎉 ❤️", "😀"), "😀 🎉 ❤️");
        assert_eq!(used("😀 🎉 ❤️", "❤️"), "❤️ 😀 🎉");
        let mut r = String::new();
        for e in group(4) {
            r = used(&r, e);
        }
        assert_eq!(r.split(' ').count(), KEPT);
        assert_eq!(r.split(' ').next(), group(4).last().copied());
    }
}
