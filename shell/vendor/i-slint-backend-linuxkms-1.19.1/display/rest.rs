// Cheip OS, Nokia N9: the panel keeps the standby picture by itself.
//
// The N9's AMOLED panel has a memory and refreshes itself from it, but the
// kernel keeps the display engine and the link to the panel running as long as
// the output is on. The n9_aod kernel module changes what "output off" means:
// the panel stays lit with its last picture while everything behind it sleeps.
// So in standby the output goes off shortly after each frame (one a minute, for
// the clock) and comes back for the next. Without the module, or with its
// `park` parameter off, nothing here does anything.

use std::cell::{Cell, RefCell};

use drm::control::{Device, connector, property};

use crate::drmoutput::SharedFd;

const PARK: &str = "/sys/module/n9_aod/parameters/park";
const HELD: &str = "/sys/module/n9_aod/parameters/held";
/// The output goes off this long after the last frame
const AFTER_FRAME: std::time::Duration = std::time::Duration::from_millis(400);

const DPMS_ON: u64 = 0;
const DPMS_OFF: u64 = 3;

struct Output {
    device: SharedFd,
    connector: connector::Handle,
    dpms: property::Handle,
}

thread_local! {
    static OUTPUT: RefCell<Option<Output>> = const { RefCell::new(None) };
    static WANTED: Cell<bool> = const { Cell::new(false) };
    static RESTING: Cell<bool> = const { Cell::new(false) };
    /// The panel did not keep its picture once: not tried again
    static FAILED: Cell<bool> = const { Cell::new(false) };
    static TIMER: i_slint_core::timers::Timer = i_slint_core::timers::Timer::default();
}

fn yes(path: &str) -> bool {
    std::fs::read_to_string(path).is_ok_and(|v| v.trim() == "Y")
}

/// The output the shell draws on; only the N9 (with the module) has any use for it
pub(crate) fn register(device: &SharedFd, connector: connector::Handle) {
    if !std::path::Path::new(PARK).exists() {
        return;
    }
    let dpms = device.get_properties(connector).ok().and_then(|props| {
        props.iter().map(|(handle, _)| *handle).find(|handle| {
            device.get_property(*handle).is_ok_and(|info| info.name().to_bytes() == b"DPMS")
        })
    });
    if let Some(dpms) = dpms {
        OUTPUT.set(Some(Output { device: device.clone(), connector, dpms }));
    }
}

fn set_output(value: u64) -> bool {
    OUTPUT.with_borrow(|output| {
        let Some(output) = output else { return false };
        match output.device.set_property(output.connector, output.dpms, value) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("standby: output {}: {e}", if value == DPMS_ON { "on" } else { "off" });
                false
            }
        }
    })
}

/// Standby begins (`true`) or ends: on the way out the output is back before
/// this returns
pub fn rest_in_standby(on: bool) {
    WANTED.set(on);
    if on {
        frame_posted();
    } else {
        TIMER.with(|t| t.stop());
        wake();
    }
}

/// Before anything is drawn for the output or sent to it: it has to be on
pub(crate) fn wake() {
    if RESTING.get() && set_output(DPMS_ON) {
        RESTING.set(false);
    }
}

/// A frame is on its way to the panel: rest once no other follows
pub(crate) fn frame_posted() {
    if !WANTED.get() || FAILED.get() || OUTPUT.with_borrow(|o| o.is_none()) {
        return;
    }
    TIMER.with(|t| t.start(i_slint_core::timers::TimerMode::SingleShot, AFTER_FRAME, rest));
}

fn rest() {
    if !WANTED.get() || RESTING.get() || !yes(PARK) {
        return;
    }
    // the kernel lets the last frame reach the panel first
    if !set_output(DPMS_OFF) {
        FAILED.set(true);
        return;
    }
    RESTING.set(true);
    if !yes(HELD) {
        // it went dark instead: back on, and leave it on from now on
        eprintln!("standby: the panel does not keep the picture, the output stays on");
        FAILED.set(true);
        wake();
    }
}
