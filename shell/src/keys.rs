//! Tasti fisici del telefono (volume e accensione) letti da evdev,
//! in un thread: i Lumia li espongono come gpio-keys o pm8941-pwrkey.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    VolumeUp,
    VolumeDown,
    Power,
    PowerLong,
    /// Two taps on the dark screen: on, never off
    Wake,
    /// Power and volume down together: a screenshot
    Screenshot,
    /// Hardware Home key (KEY_HOME, KEY_HOMEPAGE): back to the home screen
    Home,
    /// Hardware Back key (KEY_BACK): one step back, as the back gesture
    Back,
    /// Hardware Menu / recent apps key (KEY_MENU, KEY_APPSELECT): the app
    /// switcher, as the recents button
    Recents,
    /// Camera button (KEY_CAMERA): twice for the camera, once for the shutter
    /// inside it
    Camera,
    /// Camera button pressed halfway (KEY_CAMERA_FOCUS)
    CameraFocus,
}

/// Power held right now (the keys sit on two input devices: the combo for a
/// screenshot needs both)
static POWER_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static VOLDOWN_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The power press under way: its id, bit 31 once it is used (long press or
/// screenshot) so its release is not a short press too
static POWER_HELD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Changes with every press and release of a volume key: the repeats of a held
/// key stop when it is no longer the value they started with
#[cfg(any(feature = "native", test))]
static VOLUME_PRESS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Repeats `step` while `held`, at the kernel's own pace (250 ms, then every
/// 33 ms). At most the whole way of the volume, in case a release gets lost.
#[cfg(any(feature = "native", test))]
fn repeat_while(held: impl Fn() -> bool, step: impl Fn()) {
    use std::{thread::sleep, time::Duration};
    sleep(Duration::from_millis(250));
    for _ in 0..100 {
        if !held() {
            return;
        }
        step();
        sleep(Duration::from_millis(33));
    }
}

/// Seconds since the epoch of the last touch or key (screen timeout)
pub static LAST_ACTIVITY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Home and Back keys found when the shell started (Galaxy S4: Home pressed,
/// Back touched, on two devices; the touch keys below a Redmi 4A's screen):
/// navigation can then leave the screen
static NAV_KEYS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A camera button was found when the shell started
static CAMERA_KEY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn has_camera_key() -> bool {
    CAMERA_KEY.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn has_nav_keys() -> bool {
    NAV_KEYS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Seconds since the shell started, on a monotonic clock: setting the date or
/// time must not look like hours of inactivity and turn the screen off
pub fn mono_secs() -> u64 {
    static START: std::sync::OnceLock<web_time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(web_time::Instant::now).elapsed().as_secs() + 1
}

/// Milliseconds on the same clock (double presses)
pub fn mono_ms() -> u64 {
    static START: std::sync::OnceLock<web_time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(web_time::Instant::now).elapsed().as_millis() as u64 + 1
}

pub fn touch_activity() {
    LAST_ACTIVITY.store(mono_secs(), std::sync::atomic::Ordering::Relaxed);
}

/// Two short taps, one soon after the other
#[derive(Default)]
struct DoubleTap {
    down: u64,
    /// when the first of the two ended
    first: Option<u64>,
}

const BTN_TOUCH: u16 = 0x14a;

impl DoubleTap {
    /// The finger comes (true) or goes, at this time in ms: the second tap is over
    fn feed(&mut self, down: bool, ms: u64) -> bool {
        if down {
            self.down = ms;
            self.first = self.first.filter(|f| ms.saturating_sub(*f) < 400);
            return false;
        }
        if ms.saturating_sub(self.down) > 350 {
            self.first = None;
            return false;
        }
        if self.first.take().is_some() {
            return true;
        }
        self.first = Some(ms);
        false
    }
}

/// Tracks multi-touch slots across an evdev stream to detect a 3-finger downward
/// swipe (`dy >= 180` across 3 active slots, 1.5s debounce).
pub struct ThreeFingerSwipe {
    active: [bool; 10],
    start_y: [i32; 10],
    cur_y: [i32; 10],
    slot: usize,
    fired: bool,
    last_shot_ms: u64,
}

impl Default for ThreeFingerSwipe {
    fn default() -> Self {
        Self::new()
    }
}

impl ThreeFingerSwipe {
    pub fn new() -> Self {
        Self { active: [false; 10], start_y: [-1; 10], cur_y: [-1; 10], slot: 0, fired: false, last_shot_ms: 0 }
    }

    pub fn feed(&mut self, kind: u16, code: u16, value: i32, now_ms: u64) -> bool {
        const EV_SYN: u16 = 0x00;
        const EV_KEY: u16 = 0x01;
        const EV_ABS: u16 = 0x03;
        const ABS_MT_SLOT: u16 = 0x2f;
        const ABS_MT_POSITION_Y: u16 = 0x36;
        const ABS_MT_TRACKING_ID: u16 = 0x39;
        const BTN_TOUCH: u16 = 330;
        if kind == EV_ABS {
            match code {
                ABS_MT_SLOT => self.slot = (value.max(0) as usize).min(9),
                ABS_MT_TRACKING_ID => {
                    if value >= 0 {
                        self.active[self.slot] = true;
                        self.start_y[self.slot] = -1;
                        self.cur_y[self.slot] = -1;
                    } else {
                        self.active[self.slot] = false;
                        if self.active.iter().filter(|&&a| a).count() < 3 {
                            self.fired = false;
                        }
                    }
                }
                ABS_MT_POSITION_Y => {
                    self.cur_y[self.slot] = value;
                    if self.start_y[self.slot] < 0 {
                        self.start_y[self.slot] = value;
                    }
                }
                _ => {}
            }
        } else if kind == EV_KEY && code == BTN_TOUCH && value == 0 {
            self.active = [false; 10];
            self.fired = false;
        } else if kind == EV_SYN && code == 0 && !self.fired {
            let down_count = (0..10)
                .filter(|&i| self.active[i] && self.start_y[i] >= 0 && self.cur_y[i] - self.start_y[i] >= 180)
                .count();
            if down_count >= 3 && now_ms.saturating_sub(self.last_shot_ms) >= 1500 {
                self.fired = true;
                self.last_shot_ms = now_ms;
                return true;
            }
        }
        false
    }
}

#[cfg(feature = "native")]
pub fn listen<F: Fn(Key) + Send + Sync + Clone + 'static>(on_key: F) {
    use crate::evdev_lite::{enumerate, EV_KEY, KEY_A, KEY_APPSELECT, KEY_BACK, KEY_CAMERA, KEY_CAMERA_FOCUS, KEY_HOME, KEY_HOMEPAGE, KEY_MENU, KEY_POWER, KEY_VOLUMEDOWN, KEY_VOLUMEUP, KEY_WAKEUP};
    touch_activity();
    let (mut home, mut back) = (false, false);
    for mut dev in enumerate() {
        // a keyboard's Home is a text key, not the phone's
        if !dev.has_key(KEY_A) {
            home |= dev.has_key(KEY_HOME) || dev.has_key(KEY_HOMEPAGE);
            back |= dev.has_key(KEY_BACK);
            if dev.has_key(KEY_CAMERA) {
                CAMERA_KEY.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        if !(dev.has_key(KEY_VOLUMEUP) || dev.has_key(KEY_VOLUMEDOWN) || dev.has_key(KEY_POWER) || dev.has_key(KEY_HOME) || dev.has_key(KEY_HOMEPAGE) || dev.has_key(KEY_BACK) || dev.has_key(KEY_MENU) || dev.has_key(KEY_APPSELECT) || dev.has_key(KEY_CAMERA)) {
            // Touchscreen and the rest: note that the user is there, two taps on
            // the dark screen (Settings > Display & touch) and the three-finger
            // swipe down for a screenshot
            let on_touch = on_key.clone();
            let _ = std::thread::Builder::new().name("touch-watch".into()).spawn(move || {
                let mut swipe = ThreeFingerSwipe::new();
                let mut taps = DoubleTap::default();
                loop {
                    let Ok(events) = dev.read_events() else { return };
                    touch_activity();
                    for ev in &events {
                        if swipe.feed(ev.kind, ev.code, ev.value, mono_ms()) && !crate::gamepad::live() {
                            on_touch(Key::Screenshot);
                        }
                    }
                    // the always-on clock: the panel is lit, so the controller
                    // does not look for the two taps itself
                    let mut woke = false;
                    for e in events.iter().filter(|e| e.kind == EV_KEY && e.code == BTN_TOUCH) {
                        woke |= taps.feed(e.value == 1, mono_ms()) && crate::ctl_aod::shown();
                    }
                    if woke && !crate::ctl_near::covered_now() {
                        on_touch(Key::Wake);
                    }
                    // in a pocket the cloth taps too: not with something before
                    // the glass
                    if events.iter().any(|e| e.kind == EV_KEY && e.code == KEY_WAKEUP && e.value == 1) && !crate::ctl_near::covered_now() {
                        on_touch(Key::Wake);
                    }
                }
            });
            continue;
        }
        let on_key = on_key.clone();
        // Power: short press on release, long press after 600 ms held
        let held = &POWER_HELD;
        let repeats = dev.repeats();
        let _ = std::thread::Builder::new().name("keys".into()).spawn(move || loop {
            let Ok(events) = dev.read_events() else { return };
            for ev in events {
                if ev.kind != EV_KEY {
                    continue;
                }
                touch_activity();
                if ev.code == KEY_POWER {
                    use std::sync::atomic::Ordering::SeqCst;
                    if ev.value == 1 {
                        POWER_DOWN.store(true, SeqCst);
                        let id = (held.fetch_add(1, SeqCst) + 1) & 0x7fff_ffff;
                        held.store(id, SeqCst);
                        if VOLDOWN_DOWN.load(SeqCst) {
                            held.store(id | 0x8000_0000, SeqCst);
                            on_key(Key::Screenshot);
                            continue;
                        }
                        let on_key = on_key.clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_millis(600));
                            // Still the same press and not released: long press
                            if held.compare_exchange(id, id | 0x8000_0000, SeqCst, SeqCst).is_ok() {
                                on_key(Key::PowerLong);
                            }
                        });
                    } else if ev.value == 0 {
                        POWER_DOWN.store(false, SeqCst);
                        let v = held.load(SeqCst);
                        if v & 0x8000_0000 == 0 {
                            // Released before 600 ms: short press. Bump so the timer sees a new id
                            held.store((v + 1) & 0x7fff_ffff, SeqCst);
                            on_key(Key::Power);
                        } else {
                            held.store((v + 1) & 0x7fff_ffff, SeqCst);
                        }
                    }
                    continue;
                }
                if ev.code == KEY_VOLUMEDOWN {
                    use std::sync::atomic::Ordering::SeqCst;
                    VOLDOWN_DOWN.store(ev.value != 0, SeqCst);
                    if ev.value == 1 && POWER_DOWN.load(SeqCst) {
                        // the power press becomes part of the screenshot
                        POWER_HELD.fetch_or(0x8000_0000, SeqCst);
                        on_key(Key::Screenshot);
                        continue;
                    }
                    if ev.value == 2 && POWER_DOWN.load(SeqCst) {
                        continue;
                    }
                }
                if !repeats && ev.value != 2 && matches!(ev.code, KEY_VOLUMEUP | KEY_VOLUMEDOWN) {
                    use std::sync::atomic::Ordering::SeqCst;
                    let id = VOLUME_PRESS.fetch_add(1, SeqCst).wrapping_add(1);
                    if ev.value == 1 {
                        let on_key = on_key.clone();
                        let key = if ev.code == KEY_VOLUMEUP { Key::VolumeUp } else { Key::VolumeDown };
                        // with Power it is a screenshot, not a volume change
                        let held = move || VOLUME_PRESS.load(SeqCst) == id && !POWER_DOWN.load(SeqCst);
                        std::thread::spawn(move || {
                            repeat_while(held, || {
                                touch_activity();
                                on_key(key);
                            })
                        });
                    }
                }
                // Solo la pressione (1) e la ripetizione (2), non il rilascio
                if ev.value == 0 {
                    continue;
                }
                match ev.code {
                    KEY_VOLUMEUP => on_key(Key::VolumeUp),
                    KEY_VOLUMEDOWN => on_key(Key::VolumeDown),
                    KEY_HOME | KEY_HOMEPAGE if ev.value == 1 => on_key(Key::Home),
                    KEY_BACK if ev.value == 1 => on_key(Key::Back),
                    KEY_MENU | KEY_APPSELECT if ev.value == 1 => on_key(Key::Recents),
                    KEY_CAMERA if ev.value == 1 => on_key(Key::Camera),
                    KEY_CAMERA_FOCUS if ev.value == 1 => on_key(Key::CameraFocus),
                    _ => {}
                }
            }
        });
    }
    NAV_KEYS.store(home && back, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(not(feature = "native"))]
pub fn listen<F: Fn(Key) + Send + Sync + Clone + 'static>(_on_key: F) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

    #[test]
    fn a_held_key_repeats_until_released() {
        let n = AtomicU32::new(0);
        repeat_while(|| n.load(SeqCst) < 5, || { n.fetch_add(1, SeqCst); });
        assert_eq!(n.load(SeqCst), 5);
    }

    #[test]
    fn a_short_press_does_not_repeat() {
        repeat_while(|| false, || panic!("repeated"));
    }

    #[test]
    fn a_lost_release_ends_by_itself() {
        let n = AtomicU32::new(0);
        repeat_while(|| true, || { n.fetch_add(1, SeqCst); });
        assert_eq!(n.load(SeqCst), 100);
    }

    const EV_SYN: u16 = 0x00;
    const EV_KEY: u16 = 0x01;
    const EV_ABS: u16 = 0x03;
    const ABS_MT_SLOT: u16 = 0x2f;
    const ABS_MT_POSITION_Y: u16 = 0x36;
    const ABS_MT_TRACKING_ID: u16 = 0x39;

    fn touch_down(s: &mut ThreeFingerSwipe, slots: &[(i32, i32)], now: u64) -> bool {
        let mut fired = false;
        for (i, &(tid, y)) in slots.iter().enumerate() {
            let _ = s.feed(EV_ABS, ABS_MT_SLOT, i as i32, now);
            let _ = s.feed(EV_ABS, ABS_MT_TRACKING_ID, tid, now);
            let _ = s.feed(EV_ABS, ABS_MT_POSITION_Y, y, now);
        }
        fired |= s.feed(EV_SYN, 0, 0, now);
        fired
    }

    fn touch_move(s: &mut ThreeFingerSwipe, ys: &[i32], now: u64) -> bool {
        for (i, &y) in ys.iter().enumerate() {
            let _ = s.feed(EV_ABS, ABS_MT_SLOT, i as i32, now);
            let _ = s.feed(EV_ABS, ABS_MT_POSITION_Y, y, now);
        }
        s.feed(EV_SYN, 0, 0, now)
    }

    #[test]
    fn three_finger_swipe_triggers_with_cooldown_and_rearms() {
        let mut s = ThreeFingerSwipe::new();
        // Omit ABS_MT_SLOT for slot 0 on first touch (defaults to 0), then slots 1 & 2
        assert!(!s.feed(EV_ABS, ABS_MT_TRACKING_ID, 1, 2000));
        assert!(!s.feed(EV_ABS, ABS_MT_POSITION_Y, 500, 2000));
        assert!(!s.feed(EV_ABS, ABS_MT_SLOT, 1, 2000));
        assert!(!s.feed(EV_ABS, ABS_MT_TRACKING_ID, 2, 2000));
        assert!(!s.feed(EV_ABS, ABS_MT_POSITION_Y, 500, 2000));
        assert!(!s.feed(EV_ABS, ABS_MT_SLOT, 2, 2000));
        assert!(!s.feed(EV_ABS, ABS_MT_TRACKING_ID, 3, 2000));
        assert!(!s.feed(EV_ABS, ABS_MT_POSITION_Y, 500, 2000));
        assert!(!s.feed(EV_SYN, 0, 0, 2000));

        // Swipe down >= 180 on all 3 fingers -> triggers once
        assert!(!s.feed(EV_ABS, ABS_MT_SLOT, 0, 2050));
        assert!(!s.feed(EV_ABS, ABS_MT_POSITION_Y, 720, 2050));
        assert!(!s.feed(EV_ABS, ABS_MT_SLOT, 1, 2050));
        assert!(!s.feed(EV_ABS, ABS_MT_POSITION_Y, 720, 2050));
        assert!(!s.feed(EV_ABS, ABS_MT_SLOT, 2, 2050));
        assert!(!s.feed(EV_ABS, ABS_MT_POSITION_Y, 720, 2050));
        assert!(s.feed(EV_SYN, 0, 0, 2050));

        // Further movement during same gesture does not re-fire
        assert!(!s.feed(EV_ABS, ABS_MT_POSITION_Y, 900, 2100));
        assert!(!s.feed(EV_SYN, 0, 0, 2100));

        // Lift fingers via BTN_TOUCH=0 and try within 1500ms cooldown -> blocked
        assert!(!s.feed(EV_KEY, 330, 0, 2200));
        assert!(!touch_down(&mut s, &[(4, 400), (5, 400), (6, 400)], 2300));
        assert!(!touch_move(&mut s, &[650, 650, 650], 2400));

        // After BTN_TOUCH=0 reset + cooldown >= 1500ms -> fires again
        assert!(!s.feed(EV_KEY, 330, 0, 4000));
        assert!(!touch_down(&mut s, &[(7, 400), (8, 400), (9, 400)], 4100));
        assert!(touch_move(&mut s, &[650, 650, 650], 4150));
    }

    #[test]
    fn two_fingers_do_not_trigger() {
        let mut s = ThreeFingerSwipe::new();
        assert!(!touch_down(&mut s, &[(1, 300), (2, 300)], 2000));
        assert!(!touch_move(&mut s, &[800, 800], 2100));
    }
}

#[cfg(test)]
mod double_tap {
    use super::DoubleTap;

    fn taps(l: &[(u64, u64)]) -> bool {
        let mut d = DoubleTap::default();
        l.iter().any(|(from, to)| {
            d.feed(true, *from);
            d.feed(false, *to)
        })
    }

    #[test]
    fn two_short_taps_wake() {
        assert!(taps(&[(1000, 1080), (1250, 1330)]));
        assert!(!taps(&[(1000, 1080)]));
        // too far apart; then the third is the second of a pair
        assert!(!taps(&[(1000, 1080), (1700, 1780)]));
        assert!(taps(&[(1000, 1080), (1700, 1780), (1900, 1980)]));
        // a finger that rests is no tap
        assert!(!taps(&[(1000, 1600), (1700, 1780)]));
        assert!(!taps(&[(1000, 1080), (1200, 1900)]));
    }
}
