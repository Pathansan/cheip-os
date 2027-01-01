//! Auto-rotate: the accelerometer (Kionix KX022 on the Lumia 735, through
//! IIO; a DSP's accelerometer through iio-sensor-proxy) says how the phone is
//! held, the backend turns the screen and the
//! interface turns into place with an animation.
//!
//! Apps, the home and the shade turn; the lock screen stays upright.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::controller::{remember, shared, ui_handle};
use crate::{AppWindow, Shell, Sys};
use slint::ComponentHandle;

/// Wanted rotation from the sensor, degrees (0, 90, 180, 270)
static WANTED: AtomicU32 = AtomicU32::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// The search for a sensor that counts: an older one still asleep ends itself
static SEARCH: AtomicU32 = AtomicU32::new(0);
static SCREEN_ON: AtomicBool = AtomicBool::new(true);

thread_local! {
    static NOW: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static TIMER: std::cell::RefCell<Option<slint::Timer>> = const { std::cell::RefCell::new(None) };
}

fn accel_dir() -> Option<std::path::PathBuf> {
    std::fs::read_dir("/sys/bus/iio/devices").ok()?.flatten().map(|e| e.path()).find(|p| p.join("in_accel_x_raw").exists())
}

fn read(dir: &std::path::Path, axis: &str) -> Option<f32> {
    std::fs::read_to_string(dir.join(format!("in_accel_{axis}_raw"))).ok()?.trim().parse().ok()
}

const IDENTITY: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// "a, b, c; d, e, f; g, h, i" from in_mount_matrix or mount_matrix (identity
/// when missing)
///
/// kxcjk-1013 (the Lumias' Kionix) names the file in_accel_mount_matrix and
/// went unread: orientation() and roll_deg() were tuned on the Lumia 735's
/// raw readings. Its matrix (1, -1, 1 on the diagonal) is applied with the
/// y row turned back, so the 735 reads exactly as before and a Lumia whose
/// chip sits another way round (the 636: -1, 1, 1) reads like the 735
fn mount_matrix(dir: &std::path::Path) -> [[f32; 3]; 3] {
    let parse = |t: String| -> Option<[[f32; 3]; 3]> {
        let v: Vec<f32> = t.split(|c| c == ',' || c == ';').filter_map(|x| x.trim().parse().ok()).collect();
        (v.len() == 9).then(|| [[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]]])
    };
    if let Some(t) = standard_matrix(dir).and_then(|p| std::fs::read_to_string(p).ok()) {
        return parse(t).unwrap_or(IDENTITY);
    }
    let Some(mut m) = std::fs::read_to_string(dir.join("in_accel_mount_matrix")).ok().and_then(parse) else { return IDENTITY };
    for c in &mut m[1] {
        *c = -*c;
    }
    m
}

/// The mount matrix under the names that are read as they are: in_mount_matrix,
/// or mount_matrix (st_accel, so ST's chips and Silan's SC7A20; st_lsm6dsx and
/// InvenSense's inv_icm426xx and inv_icm45600)
fn standard_matrix(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    ["in_mount_matrix", "mount_matrix"].iter().map(|n| dir.join(n)).find(|p| p.exists())
}

/// The chip's mount matrix, and whether the device tree turned it: then the
/// axes follow the standard (x > 0: right edge up), otherwise x reads the
/// other way, as on the Lumia 735
fn chip(dir: &std::path::Path) -> ([[f32; 3]; 3], bool) {
    let m = mount_matrix(dir);
    // Trust identity mount-matrix when explicitly given by the device tree
    // (e.g. Lumia 950 XL cityman-imu uses the phone's own axes)
    let given = dir.join("of_node/mount-matrix").exists() || dir.join("device/of_node/mount-matrix").exists();
    (m, standard_matrix(dir).is_some() && (given || m != IDENTITY))
}

/// How far the phone leans from level, in degrees (0 = upright or exactly
/// on its side), for the camera's level line. None with no accelerometer
/// file or when the phone lies flat
pub fn roll_deg() -> Option<f32> {
    static DIR: std::sync::OnceLock<Option<(std::path::PathBuf, ([[f32; 3]; 3], bool))>> = std::sync::OnceLock::new();
    let (dir, (m, mounted)) = DIR.get_or_init(|| accel_dir().map(|d| { let c = chip(&d); (d, c) })).as_ref()?;
    let (rx, ry, rz) = (read(dir, "x")?, read(dir, "y")?, read(dir, "z")?);
    let x = m[0][0] * rx + m[0][1] * ry + m[0][2] * rz;
    let y = m[1][0] * rx + m[1][1] * ry + m[1][2] * rz;
    let z = m[2][0] * rx + m[2][1] * ry + m[2][2] * rz;
    roll(x, y, z, *mounted)
}

/// The lean of one reading, None when flat
fn roll(x: f32, y: f32, z: f32, mounted: bool) -> Option<f32> {
    if (x * x + y * y).sqrt() < z.abs() * 0.5 {
        return None;
    }
    // the line was tuned on the Lumia 735, whose x reads the other way
    let roll = (if mounted { -x } else { x }).atan2(y).to_degrees();
    Some((roll + 45.0).rem_euclid(90.0) - 45.0)
}

/// How the phone is held, from one reading: None when flat or unsure.
/// `mounted`: the device tree says how the chip sits, so the axes follow the
/// standard and x > 0 is the right edge up.
/// `tablet`: a tablet turns upside down too, where `mounted`. Without a matrix
/// the kernel writes identity, which does not say which way y points
fn orientation(x: f32, y: f32, z: f32, mounted: bool, tablet: bool) -> Option<u32> {
    let (ax, ay) = (x.abs(), y.abs());
    // flat on the table: nothing to decide
    if ax.max(ay) < z.abs() * 0.55 {
        return None;
    }
    if ax > ay * 1.6 {
        // left and right were swapped on the Lumia 735: x > 0 is the top to the left
        return Some(if (x > 0.0) != mounted { 270 } else { 90 });
    }
    if ay > ax * 1.6 {
        // upside down stays upright on a phone, like Android
        return Some(if mounted && tablet && y < 0.0 { 180 } else { 0 });
    }
    None
}

/// The same answer three times in a row counts
fn settle(o: Option<u32>, last: &mut Option<u32>, same: &mut u32) {
    if o.is_some() && o == *last {
        *same += 1;
    } else {
        *same = 0;
    }
    *last = o;
    if let (Some(o), true) = (o, *same >= 2) {
        WANTED.store(o, Ordering::Relaxed);
    }
}

/// The accelerometer behind iio-sensor-proxy (a DSP's sensors): it gives the
/// orientation itself. The claim is dropped while the screen is off, so the
/// DSP stops reading
#[cfg(unix)]
fn follow_proxy() {
    use crate::sensorproxy::{rotation, Conn, Val};
    eprintln!("rotate: accelerometer through iio-sensor-proxy");
    let (mut last, mut same) = (None, 0);
    let mut conn: Option<Conn> = None;
    let mut logged = 0;
    while RUNNING.load(Ordering::SeqCst) {
        std::thread::sleep(std::time::Duration::from_millis(200));
        if !SCREEN_ON.load(Ordering::Relaxed) {
            conn = None;
            continue;
        }
        if conn.is_none() {
            conn = Conn::system().and_then(|mut c| c.claim("Accelerometer").then_some(c));
            if conn.is_none() {
                std::thread::sleep(std::time::Duration::from_secs(2));
                continue;
            }
        }
        let Some(c) = conn.as_mut() else { continue };
        let o = match c.get("AccelerometerOrientation") {
            Some(Val::Str(s)) => {
                let turned = rotation(&s, crate::system::TABLET.load(Ordering::Relaxed));
                if logged < 5 && turned != last {
                    eprintln!("rotate: proxy says {s}");
                    logged += 1;
                }
                turned
            }
            Some(_) => None,
            None => {
                conn = None;
                continue;
            }
        };
        settle(o, &mut last, &mut same);
    }
}

/// Sensor thread: reads 5 times a second while auto-rotate is on and the
/// screen is on
fn start_sensor() {
    // no sensor (and no threads) in the browser demo
    if cfg!(target_arch = "wasm32") {
        return;
    }
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        // the driver is a module: at boot it can show up after the shell;
        // a DSP's sensors (iio-sensor-proxy) take longer still
        let mut tries = 0;
        let search = SEARCH.fetch_add(1, Ordering::SeqCst) + 1;
        let dir = loop {
            if !RUNNING.load(Ordering::SeqCst) || SEARCH.load(Ordering::SeqCst) != search {
                return;
            }
            if let Some(d) = accel_dir() {
                break d;
            }
            #[cfg(unix)]
            if crate::sensorproxy::Conn::system()
                .and_then(|mut c| c.get("HasAccelerometer"))
                .is_some_and(|v| matches!(v, crate::sensorproxy::Val::Bool(true)))
            {
                follow_proxy();
                return;
            }
            tries += 1;
            // a sensor service that came later than this found nobody
            // waiting, and the screen did not turn until the next start:
            // looked for as long as it is wanted, only less often
            let often = if crate::sensorproxy::may_come() { 120 } else { 30 };
            if tries == often {
                eprintln!("rotate: no accelerometer yet");
            }
            std::thread::sleep(std::time::Duration::from_secs(if tries < often { 1 } else { 15 }));
        };
        let (m, mounted) = chip(&dir);
        eprintln!("rotate: accelerometer at {}, mount {:?}", dir.display(), m);
        let (mut last, mut same) = (None, 0);
        let mut logged = 0;
        while RUNNING.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(200));
            if !SCREEN_ON.load(Ordering::Relaxed) {
                continue;
            }
            let (Some(rx), Some(ry), Some(rz)) = (read(&dir, "x"), read(&dir, "y"), read(&dir, "z")) else { continue };
            // the chip sits turned on the board: the device tree's mount
            // matrix brings its axes to the phone's
            let x = m[0][0] * rx + m[0][1] * ry + m[0][2] * rz;
            let y = m[1][0] * rx + m[1][1] * ry + m[1][2] * rz;
            let z = m[2][0] * rx + m[2][1] * ry + m[2][2] * rz;
            let o = orientation(x, y, z, mounted, crate::system::TABLET.load(Ordering::Relaxed));
            if logged < 5 && o.is_some() && o != last {
                eprintln!("rotate: x {x} y {y} z {z} -> {o:?}");
                logged += 1;
            }
            settle(o, &mut last, &mut same);
        }
    });
}

fn stop_sensor() {
    RUNNING.store(false, Ordering::SeqCst);
    WANTED.store(0, Ordering::Relaxed);
}

/// Turn the screen to `deg` with the animation
fn turn(ui: &AppWindow, deg: u32) {
    let from = NOW.with(|n| n.replace(deg));
    if from == deg {
        return;
    }
    let mut delta = deg as i32 - from as i32;
    if delta > 180 {
        delta -= 360;
    }
    if delta < -180 {
        delta += 360;
    }
    #[cfg(feature = "device")]
    i_slint_backend_linuxkms::set_runtime_rotation(deg);
    let sh = ui.global::<Shell>();
    sh.set_landscape(deg == 90 || deg == 270);
    // the new layout starts turned back to where the old one was, smaller
    // so it fits, then turns into place
    let anim = !ui.global::<crate::Theme>().get_lite();
    if anim {
        // while it turns the interface is drawn once into a layer and only
        // that picture is turned: smooth on a slow GPU
        sh.set_rotating(true);
        sh.set_rot_snap(true);
        sh.set_rot_from(-delta as f32);
        sh.set_rot_scale(if delta.abs() == 90 { 360.0 / 640.0 } else { 1.0 });
        let w = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(24), move || {
            if let Some(ui) = w.upgrade() {
                let sh = ui.global::<Shell>();
                sh.set_rot_snap(false);
                sh.set_rot_from(0.0);
                sh.set_rot_scale(1.0);
            }
        });
        let w = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(420), move || {
            if let Some(ui) = w.upgrade() {
                ui.global::<Shell>().set_rotating(false);
            }
        });
    }
    ui.window().request_redraw();
    eprintln!("rotate: screen at {deg}°");
}

/// Everything turns with auto-rotate on: apps, home, shade and the lock
/// screen (tablets live on their side). Detox stays upright
fn allowed(ui: &AppWindow) -> bool {
    let sh = ui.global::<Shell>();
    !sh.get_screen_off() && !ui.global::<crate::DetoxG>().get_active()
        && matches!(sh.get_screen(), crate::ScreenId::Home | crate::ScreenId::Lock | crate::ScreenId::Switcher)
}

/// Turned by hand (the viewers' rotate button): wins over the sensor until
/// the app closes. u32::MAX = not set
static MANUAL: AtomicU32 = AtomicU32::new(u32::MAX);
/// ... or, for a full screen, until the phone is held that way
static UNTIL_HELD: AtomicBool = AtomicBool::new(false);

/// Called often on the UI thread: follow the sensor when allowed
fn tick() {
    let Some(ui) = ui_handle() else { return };
    let on = ui.global::<Sys>().get_auto_rotate();
    SCREEN_ON.store(!ui.global::<Shell>().get_screen_off(), Ordering::Relaxed);
    let ok = allowed(&ui);
    let held = WANTED.load(Ordering::Relaxed);
    let mut manual = MANUAL.load(Ordering::Relaxed);
    let agree = UNTIL_HELD.load(Ordering::Relaxed) && (manual == 0) == (held == 0);
    if manual != u32::MAX && (!ok || agree) {
        // the app closed: upright again, the hand turn is over
        manual = u32::MAX;
        MANUAL.store(manual, Ordering::Relaxed);
        if !on {
            TIMER.with(|t| *t.borrow_mut() = None);
        }
    }
    let want = if !ok { 0 } else if manual != u32::MAX { manual } else if on { held } else { 0 };
    turn(&ui, want);
}

/// Degrees the interface is turned now (0, 90, 180, 270)
pub fn current() -> u32 {
    NOW.with(|n| n.get())
}

/// Where the rotate button goes: portrait to landscape and back. With
/// auto-rotate on, back to upside down when a tablet is held that way
fn by_hand(now: u32, sensor: u32, auto: bool) -> u32 {
    match (now % 180, sensor) {
        (0, _) => 90,
        // only with auto-rotate on: the sensor thread stores once more after it stops
        (_, 180) if auto => 180,
        _ => 0,
    }
}

/// The rotate button: portrait to landscape and back
pub fn rotate_by_hand(ui: &AppWindow) {
    let auto = ui.global::<Sys>().get_auto_rotate();
    hold(ui, by_hand(current(), WANTED.load(Ordering::Relaxed), auto), false);
}

/// A video in full screen lies on its side, however the phone is held, and
/// comes back after it. Once the phone is held that way the sensor goes on. A
/// tablet has room for it either way
pub fn full_screen(ui: &AppWindow, on: bool) {
    if on == (current() != 0) || ui.global::<Sys>().get_dev() == "tablet" {
        return;
    }
    let side = if WANTED.load(Ordering::Relaxed) == 270 { 270 } else { 90 };
    hold(ui, if on { side } else { 0 }, true);
}

fn hold(ui: &AppWindow, deg: u32, until_held: bool) {
    MANUAL.store(deg, Ordering::Relaxed);
    UNTIL_HELD.store(until_held, Ordering::Relaxed);
    turn(ui, deg);
    // the tick that ends it when the app closes, also with auto-rotate off
    TIMER.with(|t| {
        let mut t = t.borrow_mut();
        if t.is_none() {
            let timer = slint::Timer::default();
            timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(150), tick);
            *t = Some(timer);
        }
    });
}

/// Switch auto-rotate on or off (quick settings tile, Display settings)
pub fn set(ui: &AppWindow, on: bool) {
    ui.global::<Sys>().set_auto_rotate(on);
    remember("autorotate", if on { "1" } else { "0" }.into());
    apply(ui, on);
    if let Some(st) = shared() {
        if let Ok(s) = st.try_borrow() {
            crate::controller::push_toggles(ui, &s);
        }
    }
}

/// At start and on change: the sensor runs only while auto-rotate is on
pub fn apply(ui: &AppWindow, on: bool) {
    if on {
        start_sensor();
    } else {
        stop_sensor();
    }
    TIMER.with(|t| {
        let mut t = t.borrow_mut();
        if on {
            let timer = slint::Timer::default();
            timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(150), tick);
            *t = Some(timer);
        } else {
            *t = None;
        }
    });
    if !on {
        turn(ui, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::{by_hand, chip, orientation, roll, IDENTITY};

    #[test]
    fn matrix_of_st_accel_is_read() {
        let dir = std::env::temp_dir().join(format!("cheip-rotate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("mount_matrix"), "-1, 0, 0; 0, 1, 0; 0, 0, -1\n").unwrap();
        let turned = chip(&dir);
        // what the kernel writes when the device tree has no mount-matrix
        std::fs::write(dir.join("mount_matrix"), "1, 0, 0; 0, 1, 0; 0, 0, 1\n").unwrap();
        let plain = chip(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(turned, ([[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]], true));
        assert_eq!(plain, (IDENTITY, false));
    }

    #[test]
    fn sides_follow_the_mount_matrix() {
        // readings of a Galaxy Tab A 10.5: right edge up, left edge up, upright
        assert_eq!(orientation(16139.0, 1106.0, 2013.0, true, false), Some(90));
        assert_eq!(orientation(-15566.0, -1912.0, -2141.0, true, false), Some(270));
        assert_eq!(orientation(-880.0, 8473.0, 8782.0, true, false), Some(0));
        // no mount matrix: as on the Lumia 735
        assert_eq!(orientation(16139.0, 1106.0, 2013.0, false, false), Some(270));
        assert_eq!(orientation(-250.0, -1490.0, -15870.0, true, false), None);
        // upside down: a tablet turns, a phone stays upright
        assert_eq!(orientation(-880.0, -8473.0, 8782.0, true, true), Some(180));
        assert_eq!(orientation(-880.0, -8473.0, 8782.0, true, false), Some(0));
        // no matrix: y could point either way, a tablet stays upright
        assert_eq!(orientation(-880.0, -8473.0, 8782.0, false, true), Some(0));
    }

    #[test]
    fn level_line_leans_the_same_way_with_a_matrix() {
        // turned 10 degrees clockwise: by the standard the left edge is up
        let (s, c) = 10f32.to_radians().sin_cos();
        for (x, mounted) in [(-s, true), (s, false)] {
            assert!((roll(x, c, 0.0, mounted).unwrap() - 10.0).abs() < 0.01);
        }
    }

    #[test]
    fn the_rotate_button_returns_to_upside_down() {
        assert_eq!(by_hand(0, 0, true), 90);
        assert_eq!(by_hand(90, 0, true), 0);
        assert_eq!(by_hand(180, 180, true), 90);
        assert_eq!(by_hand(90, 180, true), 180);
        // auto-rotate off, with what the sensor stored while stopping
        assert_eq!(by_hand(90, 180, false), 0);
    }

    #[cfg(unix)]
    #[test]
    fn proxy_bottom_up_turns_only_a_tablet() {
        use crate::sensorproxy::rotation;
        assert_eq!(rotation("bottom-up", true), Some(180));
        assert_eq!(rotation("bottom-up", false), Some(0));
    }
}
