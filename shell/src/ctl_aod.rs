//! Always-on display: a dim clock on black while the screen is "off". For the
//! rest of the shell it is off (apps rest, the lock is on); only the panel
//! stays lit, where it matters little on an AMOLED: black pixels give no
//! light. The phone cannot sleep deeply meanwhile, hence "While charging".
//!
//! Pref p_aod: 0 off (as shipped), 1 while charging, 2 always

use slint::ComponentHandle;
use std::cell::Cell;

use crate::controller::ui_handle;
use crate::{system as sys, AppWindow, Shell, Sys};

/// Of the full light: read in a dark room without lighting it
const LIGHT: f32 = 0.06;
/// Below this the battery is worth more than the clock
const LOW: i32 = 15;

thread_local! {
    /// the brightness to go back to
    static BEFORE: Cell<Option<f32>> = const { Cell::new(None) };
}

/// The clock is on the screen (asked by the thread that reads the touches)
static SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn shown() -> bool {
    SHOWN.load(std::sync::atomic::Ordering::Relaxed)
}

fn wanted(mode: i32, charging: bool, battery: Option<i32>) -> bool {
    match mode {
        1 => charging,
        2 => charging || battery.is_none_or(|b| b > LOW),
        _ => false,
    }
}

fn wanted_now(ui: &AppWindow) -> bool {
    let s = ui.global::<Sys>();
    sys::has_backlight() && wanted(s.get_aod(), s.get_charging(), s.get_has_battery().then(|| s.get_battery()))
}

/// The clock instead of a dark screen, where it is wanted
pub fn begin(ui: &AppWindow) -> bool {
    if !wanted_now(ui) {
        return false;
    }
    BEFORE.with(|b| {
        if b.get().is_none() {
            b.set(sys::brightness());
        }
    });
    ui.global::<Shell>().set_aod(true);
    SHOWN.store(true, std::sync::atomic::Ordering::Relaxed);
    // never brighter than the screen was
    sys::set_brightness(BEFORE.with(|b| b.get()).map_or(LIGHT, |b| b.min(LIGHT)));
    sys::set_key_lights(false);
    true
}

/// The screen comes on, or goes dark for real
pub fn end(ui: &AppWindow) {
    ui.global::<Shell>().set_aod(false);
    SHOWN.store(false, std::sync::atomic::Ordering::Relaxed);
    if let Some(b) = BEFORE.with(|b| b.take()) {
        sys::set_brightness(b);
    }
}

/// The charger came or went, the battery ran low, the setting changed
pub fn check() {
    let Some(ui) = ui_handle() else { return };
    let g = ui.global::<Shell>();
    if !g.get_screen_off() {
        return;
    }
    let (on, want) = (g.get_aod(), wanted_now(&ui));
    if on && !want {
        sys::set_screen(false);
        end(&ui);
    } else if want && !on && begin(&ui) {
        sys::set_screen(true);
        sys::set_key_lights(false);
    }
}

#[cfg(test)]
mod tests {
    use super::wanted;

    #[test]
    fn the_clock_shows_only_when_asked_and_affordable() {
        assert!(!wanted(0, true, Some(100)));
        assert!(wanted(1, true, Some(3)));
        assert!(!wanted(1, false, Some(100)));
        assert!(wanted(2, false, Some(80)));
        assert!(!wanted(2, false, Some(LOW_FOR_TEST)));
        assert!(wanted(2, true, Some(LOW_FOR_TEST)));
        assert!(wanted(2, false, None));
    }
    const LOW_FOR_TEST: i32 = super::LOW;
}
