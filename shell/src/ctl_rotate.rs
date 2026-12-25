//! Auto-rotate: the accelerometer (Kionix KX022 on the Lumia 735, through
//! IIO; lis3lv02d on the N9; a DSP's accelerometer through iio-sensor-proxy) says how the phone is
//! held, the backend turns the screen and the
//! interface turns into place with an animation.
//!
//! Apps, the home and the shade turn; the lock screen stays upright.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};

use crate::awake::SCREEN;
use crate::controller::{remember, shared, ui_handle};
use crate::{AppWindow, Shell, Sys};
use slint::ComponentHandle;

/// Wanted rotation from the sensor, degrees (0, 90, 270)
static WANTED: AtomicU32 = AtomicU32::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);

thread_local! {
    static NOW: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static TIMER: std::cell::RefCell<Option<slint::Timer>> = const { std::cell::RefCell::new(None) };
    /// Auto-rotate is on and the shell itself turns (see `apply`)
    static FOLLOW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn accel_dir() -> Option<std::path::PathBuf> {
    std::fs::read_dir("/sys/bus/iio/devices").ok()?.flatten().map(|e| e.path()).find(|p| p.join("in_accel_x_raw").exists())
}

fn read(dir: &std::path::Path, axis: &str) -> Option<f32> {
    std::fs::read_to_string(dir.join(format!("in_accel_{axis}_raw"))).ok()?.trim().parse().ok()
}

/// ST's lis3lv02d (Nokia N9) is no IIO device: one file, "(x,y,z)" in mg
const LIS3: &str = "/sys/devices/platform/lis3lv02d/position";

/// Which way the lis3 reads when the phone is upright: > 0 as elsewhere, < 0
/// turned half a turn on the board (then x is mirrored too). Nothing in the
/// device tree says it, so it is learned from how the phone is held in use:
/// nobody uses it upside down for long
static UPRIGHT: AtomicI32 = AtomicI32::new(3);
const UPRIGHT_MAX: i32 = 150;
/// Sure enough to be kept for the next start
const UPRIGHT_SURE: i32 = 25;

#[derive(Clone)]
enum Accel {
    Iio(std::path::PathBuf, [[f32; 3]; 3]),
    Lis3,
}

impl Accel {
    fn find() -> Option<Accel> {
        if let Some(d) = accel_dir() {
            let m = mount_matrix(&d);
            return Some(Accel::Iio(d, m));
        }
        std::path::Path::new(LIS3).exists().then_some(Accel::Lis3)
    }

    /// x to the right, y to the top, z out of the screen
    fn sample(&self) -> Option<(f32, f32, f32)> {
        match self {
            Accel::Iio(dir, m) => {
                let (rx, ry, rz) = (read(dir, "x")?, read(dir, "y")?, read(dir, "z")?);
                let f = |i: usize| m[i][0] * rx + m[i][1] * ry + m[i][2] * rz;
                Some((f(0), f(1), f(2)))
            }
            Accel::Lis3 => {
                let (x, y, z) = parse_lis3(&std::fs::read_to_string(LIS3).ok()?)?;
                let s = if UPRIGHT.load(Ordering::Relaxed) < 0 { -1.0 } else { 1.0 };
                Some((x * s, y * s, z))
            }
        }
    }
}

fn parse_lis3(t: &str) -> Option<(f32, f32, f32)> {
    let mut v = t.trim().trim_matches(|c| c == '(' || c == ')').split(',').map(|n| n.trim().parse::<f32>());
    Some((v.next()?.ok()?, v.next()?.ok()?, v.next()?.ok()?))
}

/// One reading of the lis3 (as `sample` gives it) while the phone is used.
/// True when x and y just turned round
fn learn_upright(x: f32, y: f32) -> bool {
    if y.abs() < 450.0 || y.abs() < x.abs() * 2.0 {
        return false;
    }
    let old = UPRIGHT.load(Ordering::Relaxed);
    let raw = if old < 0 { -y } else { y };
    let new = (old + if raw > 0.0 { 1 } else { -1 }).clamp(-UPRIGHT_MAX, UPRIGHT_MAX);
    // no zero: it would count as upright on the way down only
    let new = if new == 0 { if raw > 0.0 { 1 } else { -1 } } else { new };
    UPRIGHT.store(new, Ordering::Relaxed);
    (old < 0) != (new < 0)
}

/// "a, b, c; d, e, f; g, h, i" from in_mount_matrix (identity when missing)
fn mount_matrix(dir: &std::path::Path) -> [[f32; 3]; 3] {
    let id = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let Ok(t) = std::fs::read_to_string(dir.join("in_mount_matrix")) else { return id };
    let v: Vec<f32> = t.split(|c| c == ',' || c == ';').filter_map(|x| x.trim().parse().ok()).collect();
    if v.len() != 9 {
        return id;
    }
    [[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]]]
}

/// How far the phone leans from level, in degrees (0 = upright or exactly
/// on its side), for the camera's level line. None with no accelerometer
/// file or when the phone lies flat
pub fn roll_deg() -> Option<f32> {
    static ACCEL: std::sync::OnceLock<Option<Accel>> = std::sync::OnceLock::new();
    let (x, y, z) = ACCEL.get_or_init(Accel::find).as_ref()?.sample()?;
    if (x * x + y * y).sqrt() < z.abs() * 0.5 {
        return None;
    }
    let roll = x.atan2(y).to_degrees();
    Some((roll + 45.0).rem_euclid(90.0) - 45.0)
}

/// How the phone is held, from one reading: None when flat or unsure
fn orientation(x: f32, y: f32, z: f32) -> Option<u32> {
    let (ax, ay) = (x.abs(), y.abs());
    // flat on the table: nothing to decide
    if ax.max(ay) < z.abs() * 0.55 {
        return None;
    }
    if ax > ay * 1.6 {
        // left and right were swapped on the Lumia 735: x > 0 is the top to the left
        return Some(if x > 0.0 { 270 } else { 90 });
    }
    if ay > ax * 1.6 {
        // upside down stays upright, like Android
        return Some(0);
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
        if !SCREEN.is_on() {
            conn = None;
            SCREEN.wait_on(|| !RUNNING.load(Ordering::SeqCst));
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
                if logged < 5 && rotation(&s) != last {
                    eprintln!("rotate: proxy says {s}");
                    logged += 1;
                }
                rotation(&s)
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
        let accel = loop {
            if let Some(a) = Accel::find() {
                break a;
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
            let limit = if crate::sensorproxy::may_come() { 120 } else { 30 };
            if tries > limit || !RUNNING.load(Ordering::SeqCst) {
                eprintln!("rotate: no accelerometer");
                RUNNING.store(false, Ordering::SeqCst);
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        };
        match &accel {
            Accel::Iio(dir, m) => eprintln!("rotate: accelerometer at {}, mount {:?}", dir.display(), m),
            Accel::Lis3 => eprintln!("rotate: accelerometer at {LIS3}, upright {}", UPRIGHT.load(Ordering::Relaxed)),
        }
        let (mut last, mut same) = (None, 0);
        let mut logged = 0;
        while RUNNING.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(200));
            // screen off: no look at the sensor and no waking up for it
            if !SCREEN.is_on() {
                SCREEN.wait_on(|| !RUNNING.load(Ordering::SeqCst));
                continue;
            }
            let Some((mut x, mut y, z)) = accel.sample() else { continue };
            if matches!(accel, Accel::Lis3) {
                let before = UPRIGHT.load(Ordering::Relaxed);
                if learn_upright(x, y) {
                    (x, y) = (-x, -y);
                }
                let up = UPRIGHT.load(Ordering::Relaxed);
                if before.abs() < UPRIGHT_SURE && up.abs() == UPRIGHT_SURE {
                    let v = if up < 0 { "-1" } else { "1" };
                    eprintln!("rotate: upright reads {v}");
                    let _ = slint::invoke_from_event_loop(move || remember("acc_upright", v.into()));
                }
            }
            // orientation() was made with a chip that reads x > 0 with the left
            // edge up; the lis3 (y > 0 upright, z > 0 face up) with the right one
            let o = orientation(if matches!(accel, Accel::Lis3) { -x } else { x }, y, z);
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
    SCREEN.poke();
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

/// Called often on the UI thread: follow the sensor when allowed
fn tick() {
    let Some(ui) = ui_handle() else { return };
    let on = ui.global::<Sys>().get_auto_rotate();
    let ok = allowed(&ui);
    let manual = MANUAL.load(Ordering::Relaxed);
    if manual != u32::MAX && !ok {
        // the app closed: upright again, the hand turn is over
        MANUAL.store(u32::MAX, Ordering::Relaxed);
        if !on {
            TIMER.with(|t| *t.borrow_mut() = None);
        }
    }
    let want = if !ok { 0 } else if manual != u32::MAX { manual } else if on { WANTED.load(Ordering::Relaxed) } else { 0 };
    turn(&ui, want);
}

/// Degrees the interface is turned now (0, 90, 270)
pub fn current() -> u32 {
    NOW.with(|n| n.get())
}

/// The rotate button: portrait to landscape and back, whatever the sensor says
pub fn rotate_by_hand(ui: &AppWindow) {
    let now = NOW.with(|n| n.get());
    let next = if now == 0 { 90 } else { 0 };
    MANUAL.store(next, Ordering::Relaxed);
    turn(ui, next);
    // the tick that ends it when the app closes, also with auto-rotate off
    follow(true);
}

/// The timer behind `tick`, running or not
fn follow(on: bool) {
    TIMER.with(|t| {
        let mut t = t.borrow_mut();
        if !on {
            *t = None;
        } else if t.is_none() {
            let timer = slint::Timer::default();
            timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(150), tick);
            *t = Some(timer);
        }
    });
}

/// The screen went off or came back (from `controller::screen_off_set`).
/// Off: one last tick turns the interface upright and ends a turn by hand,
/// then nothing runs. On: the sensor and the tick go on
pub fn screen(on: bool) {
    if !on {
        if TIMER.with(|t| t.borrow().is_some()) {
            tick();
        }
        follow(false);
    } else if FOLLOW.with(|f| f.get()) {
        follow(true);
    }
}

/// Running on the N9 (CHEIP_N9, set by its start script)
pub fn n9() -> bool {
    std::env::var_os("CHEIP_N9").is_some()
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
    // N9 on X11 (Leste): the shell is a window and n9-rotate turns the whole
    // screen; the switch only tells it to follow the sensor or stay upright.
    // On direct KMS (Alpine) the shell turns itself, as on other phones
    if n9() && std::env::var_os("DISPLAY").is_some() {
        let _ = ui;
        std::thread::spawn(move || { crate::system::helper(&["autorotate", if on { "on" } else { "off" }]); });
        return;
    }
    if on {
        if let Some(st) = shared() {
            if let Ok(s) = st.try_borrow() {
                match s.store.data.prefs.get("acc_upright").map(String::as_str) {
                    Some("-1") => UPRIGHT.store(-UPRIGHT_MAX, Ordering::Relaxed),
                    Some(_) => UPRIGHT.store(UPRIGHT_MAX, Ordering::Relaxed),
                    None => {}
                }
            }
        }
        start_sensor();
    } else {
        stop_sensor();
    }
    FOLLOW.with(|f| f.set(on));
    // switched on with the screen off: the timer starts when it comes on
    follow(on && SCREEN.is_on());
    if !on {
        turn(ui, 0);
    }
}
