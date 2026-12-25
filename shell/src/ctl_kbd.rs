//! The on-screen keyboard and the page above it: a tap outside puts the
//! keyboard away, and the field being typed in stays in view.
//!
//! Every tap still does what it did. The keyboard goes only after it, and
//! not when it was on the field, gave the focus to a field, or was a scroll.

use crate::controller::ui_handle;
use crate::{AppWindow, Shell};
use i_slint_core::tap::{self, Tap};
use slint::ComponentHandle;
use std::time::Duration;

pub fn wire(ui: &AppWindow) {
    tap::set_hook(tapped);
    // twice: at once, and when a sheet that moves up has arrived
    ui.on_keyboard_moved(|| {
        for ms in [40, 480] {
            slint::Timer::single_shot(Duration::from_millis(ms), || {
                if let Some(ui) = ui_handle() {
                    tap::show_focused_text(ui.window());
                }
            });
        }
    });
}

fn tapped(t: Tap) {
    let Some(ui) = ui_handle() else { return };
    // on the keyboard itself, or on the gesture strip under it
    if ui.get_keyboard_open() && t.y >= ui.get_keyboard_top() {
        return;
    }
    if ui.get_typing() {
        if t.on_field {
            return;
        }
        // a field that shows up because of the tap asks for the focus a moment later
        slint::Timer::single_shot(Duration::from_millis(60), move || {
            let Some(ui) = ui_handle() else { return };
            if ui.get_typing() && tap::asked() == t.asked {
                ui.invoke_keyboard_away();
            }
        });
    } else if ui.global::<Shell>().get_wl_app() && ui.global::<Shell>().get_app_open() {
        crate::ctl_wl::tapped(&ui);
    }
}
