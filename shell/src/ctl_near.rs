//! The phone at the ear: during a call through the earpiece the proximity
//! sensor turns the picture black and touch off, so the cheek presses nothing.
//! On an AMOLED black pixels are off; the panel itself stays on and the
//! picture is back at once. Phones without the sensor: nothing happens.

use slint::ComponentHandle;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::controller::ui_handle;
use crate::Phone;

/// A call that is not ringing (any more)
static CALL: AtomicBool = AtomicBool::new(false);
/// The power key asked for the picture: until the sensor is free again
static IGNORE: AtomicBool = AtomicBool::new(false);

/// APDS-9930 / TMD2772 counts: 50 to 150 with nothing before the glass (what
/// the glass itself throws back), 750 to 1023 against the ear. Two limits, so
/// a value at the edge does not flicker
pub fn covered(raw: i32, was: bool) -> bool {
    raw >= if was { 250 } else { 400 }
}

fn sensor() -> Option<std::path::PathBuf> {
    if cfg!(target_arch = "wasm32") {
        return None;
    }
    let dirs = std::fs::read_dir("/sys/bus/iio/devices").ok()?;
    // only the chips these limits were measured on: others count differently
    dirs.flatten()
        .map(|e| e.path())
        .filter(|p| std::fs::read_to_string(p.join("name")).is_ok_and(|n| matches!(n.trim(), "apds9930" | "tmd2772" | "tsl2772")))
        .flat_map(|p| [p.join("in_proximity0_raw"), p.join("in_proximity_raw")])
        .find(|p| p.exists())
}

/// Something right before the glass now (no sensor: never)
pub fn covered_now() -> bool {
    sensor().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|v| v.trim().parse().ok()).is_some_and(|raw| covered(raw, false))
}

fn show(near: bool) {
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = ui_handle() {
            let p = ui.global::<Phone>();
            p.set_at_ear(near && p.get_in_call() && !p.get_call_speaker());
        }
    });
}

/// Called whenever the call on screen changes: `talking` from the dialling or
/// the answer until the end
pub fn call(talking: bool) {
    if CALL.swap(talking, Ordering::SeqCst) == talking || !talking {
        return;
    }
    let Some(file) = sensor() else {
        CALL.store(false, Ordering::SeqCst);
        return;
    };
    IGNORE.store(false, Ordering::SeqCst);
    std::thread::spawn(move || {
        let mut near = false;
        while CALL.load(Ordering::SeqCst) {
            if let Some(raw) = std::fs::read_to_string(&file).ok().and_then(|v| v.trim().parse().ok()) {
                near = covered(raw, near);
                if !near {
                    IGNORE.store(false, Ordering::SeqCst);
                }
            }
            // said every time: the loudspeaker may have been switched meanwhile
            show(near && !IGNORE.load(Ordering::SeqCst));
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        show(false);
    });
}

/// The power key while the picture is black: it comes back, whatever the
/// sensor says (dirt on the glass must not lock anyone out of a call)
pub fn power_key(ui: &crate::AppWindow) -> bool {
    let p = ui.global::<Phone>();
    if !p.get_at_ear() {
        return false;
    }
    IGNORE.store(true, Ordering::SeqCst);
    p.set_at_ear(false);
    true
}

#[cfg(test)]
mod tests {
    use super::covered;

    #[test]
    fn the_ear_and_the_open_air() {
        for open in [0, 52, 150, 399] {
            assert!(!covered(open, false), "{open}");
        }
        for ear in [400, 750, 1023] {
            assert!(covered(ear, false), "{ear}");
        }
        // leaving takes a clear step back
        assert!(covered(300, true));
        assert!(!covered(150, true));
    }
}
