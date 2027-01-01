//! Outside apps in the shell: the compositor thread (wl.rs) on one side, the
//! app window on the other. For now one app: the browser (Cheip Web), opened in
//! place of the built-in reader when it is installed. Android through
//! Waydroid comes in the same way next.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::Ordering;

use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::wl::{self, LayerContent, ToUi, ToWl};
use std::sync::Mutex;
use crate::{AppWindow, Shell, WlLayer};

/// App id in the shell -> program and the Wayland app_id it shows up with
const APPS: &[(&str, &[&str], &str)] = &[
    // Cheip Web (WebKit, light)
    ("browser", &["/usr/bin/cheip-web"], "org.cheipos.web"),
    // Cheip apps that are packages of their own (a program each, updated
    // one by one from the Store). Used only where they are switched on
    // (packaged_on) and until one fails to open: then the copy inside the
    // shell takes over
    ("calculator", &["/usr/bin/cheip-calc"], "org.cheipos.calc"),
];

/// Cheip apps as their own programs: on where /var/lib/cheip/packaged-apps
/// is (phones that test it), off everywhere else for now
fn packaged_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::path::Path::new("/var/lib/cheip/packaged-apps").exists())
}

/// Packaged apps that did not open in this session: their built-in copy is used
static FAILED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Where an outside app's errors go: the user's runtime folder (the shell
/// is a normal user now and cannot write in /run)
fn app_log(app: &str) -> String {
    format!("{}/cheip-app-{app}.log", std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/run".into()))
}

fn packaged(app: &str) -> bool {
    app != "browser" && APPS.iter().any(|(a, _, _)| *a == app)
}

#[derive(Default)]
struct Wl {
    handle: Option<wl::Handle>,
    /// shell app id -> compositor window id
    windows: HashMap<String, u32>,
    /// windows that asked for the whole screen
    full: std::collections::HashSet<u32>,
    /// window -> the process that drew it
    pids: HashMap<u32, i32>,
    /// launched, window not there yet
    pending: Option<String>,
    shown: Option<u32>,
    android_shown: bool,
    /// two apps at once: the other one
    second: Option<Second>,
    /// ... of the two, the window touched last
    front: Option<u32>,
}

/// The app that shares the screen with the shown one
struct Second {
    app: String,
    android: bool,
    /// its window, once there is one
    id: Option<u32>,
}

thread_local! {
    static WL: RefCell<Wl> = RefCell::new(Wl::default());
    static SCENE: RefCell<Scene> = RefCell::new(Scene::default());
}

/// Layers on screen (by surface) and textures waiting to be freed
#[derive(Default)]
struct Scene {
    cur: HashMap<u64, (Image, Option<gpu::Tex>)>,
    retire: Vec<Option<gpu::Tex>>,
    old: Vec<Option<gpu::Tex>>,
    /// shared memory surfaces: one texture each, kept and updated in place
    shm: HashMap<u64, gpu::ShmTex>,
    /// what the layer model shows now: (surface, texture, x, y, w, h). The
    /// same list again with no new pixels is not drawn again at all
    shown: Vec<(u64, u32, f32, f32, f32, f32)>,
}

/// A frame was handed to the renderer: once it is drawn, the compositor is
/// told (frame callbacks, next frame). False while no notifier is installed
static PACED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
thread_local! {
    static PRESENT_PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The UI took a frame from the compositor: with the rendering notifier,
/// "taken" is given back once the frame is really drawn (the app then draws
/// its next frame in step with the display); without it, at once
fn frame_taken(drawn_later: bool) {
    if drawn_later && PACED.load(Ordering::Relaxed) {
        PRESENT_PENDING.with(|p| p.set(true));
        return;
    }
    presented();
}

fn presented() {
    WL.with(|x| {
        if let Some(h) = &x.borrow().handle {
            h.taken.store(true, Ordering::Release);
            // wakes the compositor thread now instead of at its next tick
            let _ = h.tx.send(ToWl::Presented);
        }
    });
}

fn program(app: &str) -> Option<&'static str> {
    if packaged(app) && (!packaged_on() || FAILED.lock().map(|f| f.iter().any(|x| x == app)).unwrap_or(true)) {
        return None;
    }
    APPS.iter().find(|(a, _, _)| *a == app).and_then(|(_, p, _)| p.iter().copied().find(|p| std::path::Path::new(p).exists()))
}

/// Android (Waydroid) is set up: its images are there
pub fn android_ready() -> bool {
    std::path::Path::new("/var/lib/waydroid/images/system.img").exists()
        || std::path::Path::new("/usr/share/waydroid-extra/images/system.img").exists()
        || std::path::Path::new("/etc/waydroid-extra/images/system.img").exists()
}

pub fn android_session() -> bool {
    std::fs::read_dir("/proc")
        .map(|rd| {
            rd.flatten().any(|e| {
                std::fs::read(e.path().join("cmdline"))
                    .map(|c| {
                        let c = String::from_utf8_lossy(&c);
                        c.contains("waydroid") && c.contains("session") && c.contains("start")
                    })
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

/// Notifications of Android apps become the shell's own: every few seconds
/// while Android runs, never while it sleeps. One thread, until Android is gone
fn android_notes() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static ON: AtomicBool = AtomicBool::new(false);
    if ON.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(|| {
        let mut seen = crate::android_notes::Seen::default();
        let mut first = true;
        let mut silent = 0;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(5));
            if ANDROID_FROZEN.load(Ordering::Relaxed) {
                continue;
            }
            let dump = crate::system::helper_out(&["android", "notifs", if first { "first" } else { "" }]).unwrap_or_default();
            if !dump.contains("Notification List:") {
                // still starting, or shut down
                silent += 1;
                if silent > 30 && !android_session() {
                    break;
                }
                continue;
            }
            silent = 0;
            first = false;
            let news = seen.news(crate::android_notes::parse(&dump));
            if news.is_empty() {
                continue;
            }
            let _ = slint::invoke_from_event_loop(move || {
                let (Some(ui), Some(st)) = (crate::controller::ui_handle(), crate::controller::shared()) else { return };
                let mut s = st.borrow_mut();
                for n in news {
                    let (title, text) = if n.title.is_empty() { (n.text.as_str(), "") } else { (n.title.as_str(), n.text.as_str()) };
                    if n.importance >= 3 {
                        crate::controller::post(&ui, &mut s, &n.pkg, title, text, crate::feedback::Sound::Notification);
                    } else if !crate::controller::notif_off(&s, &n.pkg) {
                        s.notify(&n.pkg, title, text);
                        crate::controller::push_notifs(&ui, &s);
                    }
                }
            });
        }
        ON.store(false, Ordering::Relaxed);
    });
}

/// The directory of Android's own sound server, when one is up
fn android_pulse() -> Option<std::path::PathBuf> {
    use std::os::unix::fs::FileTypeExt;
    let dir = std::path::Path::new(&std::env::var_os("XDG_RUNTIME_DIR")?).join("android/pulse");
    std::fs::metadata(dir.join("native")).ok().filter(|m| m.file_type().is_socket()).map(|_| dir)
}

/// A session left by a shell that is gone (a restart, a crash) draws into a
/// screen that no longer exists: its apps showed the loading picture for
/// ever. Stopped once, before this shell starts anything of Android
fn drop_old_session() {
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| {
        if android_session() {
            eprintln!("android: a session from before the shell started, stopped");
            crate::system::helper(&["android", "stop"]);
            let _ = std::process::Command::new("timeout").args(["30", "waydroid", "session", "stop"]).status();
        }
    });
}

/// Android up (container + session in our compositor), from any thread;
/// waits a little for a fresh start
pub fn ensure_android() {
    drop_old_session();
    // Android sleeps (container frozen) after a while with no apps: wake it
    // first, or an install waits forever on a frozen container
    android_freeze(false);
    android_notes();
    if android_session() {
        return;
    }
    let Some(socket) = SOCKET.lock().ok().and_then(|s| s.clone()) else { return };
    crate::system::helper(&["android", "start"]);
    // its output kept for the phone report (Android not starting is hard
    // to see otherwise)
    let log = std::env::var("XDG_RUNTIME_DIR").map(|d| format!("{d}/cheip-waydroid-session.log")).unwrap_or_else(|_| "/tmp/cheip-waydroid-session.log".into());
    let out = std::fs::File::create(&log).ok();
    let err = out.as_ref().and_then(|f| f.try_clone().ok());
    let mut session = std::process::Command::new("waydroid");
    // a sound server of its own for Android, where the phone has one
    // (Waydroid hands this directory's socket to Android)
    if let Some(dir) = android_pulse() {
        session.env("PULSE_RUNTIME_PATH", dir);
    }
    let _ = session
        .args(["session", "start"])
        .env("WAYLAND_DISPLAY", &socket)
        .stdin(std::process::Stdio::null())
        .stdout(out.map(std::process::Stdio::from).unwrap_or_else(std::process::Stdio::null))
        .stderr(err.map(std::process::Stdio::from).unwrap_or_else(std::process::Stdio::null))
        .spawn();
    std::thread::sleep(std::time::Duration::from_secs(8));
}

static SOCKET: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The shell shows app GPU buffers as textures: told to the browser
/// (CHEIP_WL_GPU=1), which may then draw with the GPU
static GPU_IMPORT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// "Ready at start" (Settings, Android apps; off by default since 0.6.34):
/// Android starts two minutes after boot, then sleeps frozen and its memory
/// goes to swap after three minutes. The first Android app then opens in
/// seconds instead of a cold start, at the price of memory kept busy
pub const ANDROID_WARM: &str = "/var/lib/cheip/android-warm";

fn prewarm_android() {
    if !std::path::Path::new("/var/lib/waydroid/waydroid.cfg").exists() || !std::path::Path::new(ANDROID_WARM).exists() {
        return;
    }
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(120));
        let apps = crate::system::helper_out(&["android", "pkgs"]).map(|o| o.lines().any(|l| l.starts_with("package:"))).unwrap_or(false);
        drop_old_session();
        if !apps || android_session() {
            return;
        }
        eprintln!("android: starting in the background");
        ensure_android();
        for _ in 0..90 {
            std::thread::sleep(std::time::Duration::from_secs(5));
            if crate::system::helper(&["android", "booted"]) {
                eprintln!("android: ready, sleeping until an app opens");
                if !android_pending() && !ANDROID_SHOWN.load(std::sync::atomic::Ordering::Relaxed) {
                    android_sleep_empty();
                }
                return;
            }
        }
        // never came up: a container left booting in a loop kept the CPU
        // busy all night with the screen off (80% to 10% in 3 hours, 0.6.19)
        if !android_pending() && !ANDROID_SHOWN.load(std::sync::atomic::Ordering::Relaxed) {
            eprintln!("android: did not start in 7 min, stopped");
            crate::system::helper(&["android", "stop"]);
        }
    });
}

/// How readily the kernel closes an app the shell starts when memory runs
/// out: before the services that keep the phone online (dbus,
/// NetworkManager, ModemManager, the call daemon, the USB link: -900) and
/// the shell (-800). The shell's -800 is inherited by a child, so without
/// this the browser's engine was among the last things killed and a heavy
/// page took Wi-Fi, mobile data and dbus with it (20/12, Lumia 636:
/// NetworkManager, wpa_supplicant, qmi-proxy, cheip-phone and the system
/// bus killed, WebKit kept).
pub const APP_OOM_SCORE_ADJ: u16 = 300;

/// The command that starts an app: a small sh sets its own oom_score_adj
/// and then becomes the app (exec), so every process the app starts
/// inherits the value. Raising it needs no privilege, but it cannot be
/// written between fork and exec: the shell is not dumpable (the key of
/// the saved passwords), which makes its /proc files, and those of a
/// forked copy, root's until exec (checked on the 636: 300 never took).
/// CHEIP_GROUP: the control group the app counts in (usage_read::own_group)
pub fn app_command(prog: &str) -> std::process::Command {
    let mut c = std::process::Command::new("/bin/sh");
    c.arg("-c")
        .arg(format!("echo {APP_OOM_SCORE_ADJ} > /proc/self/oom_score_adj 2>/dev/null; [ -n \"$CHEIP_GROUP\" ] && echo 0 2>/dev/null > \"$CHEIP_GROUP\"; unset CHEIP_GROUP; exec \"$@\""))
        .arg("sh")
        .arg(prog);
    c
}

/// An Android window is on screen (never frozen under it)
static ANDROID_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Open a web page in the browser: Cheip Web is one instance, a second
/// start hands the address to the open window
pub fn open_url(ui: &AppWindow, url: &str) {
    let Some(prog) = program("browser") else { return };
    let socket = WL.with(|w| w.borrow().handle.as_ref().map(|h| h.socket.clone()));
    let Some(socket) = socket else { return };
    let running = WL.with(|w| w.borrow().windows.contains_key("browser"));
    let mut c = app_command(prog);
    crate::usage_read::own_group(&mut c, "browser");
    let _ = c
        .args(if running && !prog.ends_with("cheip-web") { vec!["--new-tab", url] } else { vec![url] })
        .env("XDG_RUNTIME_DIR", std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/run/user/0".into()))
        .env("WAYLAND_DISPLAY", &socket)
        .env("MOZ_ENABLE_WAYLAND", "1")
        .env("GDK_BACKEND", "wayland")
        .env("CHEIP_WL_GPU", if GPU_IMPORT.load(Ordering::Relaxed) { "1" } else { "0" })
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if !running {
        WL.with(|w| w.borrow_mut().pending = Some("browser".into()));
    }
    crate::ctl_browser::connect();
    let g = ui.global::<Shell>();
    let w = ui.window().size().to_logical(ui.window().scale_factor());
    g.invoke_open_app("browser".into(), w.width / 2.0 - 28.0, 60.0, 56.0);
}

/// Start the Android container (root, through the helper) and the Waydroid
/// session in our compositor, then open `pkg`. Retries the launch until its
/// window shows up: the first start of Android takes a while
fn android_launch(socket: String, pkg: String) {
    std::thread::spawn(move || {
        ensure_android();
        // first start of the day: Android boots in one to four minutes; the
        // app is launched once it is up (0.5.5 gave up after two minutes)
        let t = std::time::Instant::now();
        let status = |text: &'static str| {
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = crate::controller::ui_handle() {
                    ui.global::<Shell>().set_wl_status(text.into());
                }
            });
        };
        let mut booted = crate::system::android_booted();
        if !booted {
            status("Starting Android. The first time today takes a minute or two");
        }
        while !booted && t.elapsed() < std::time::Duration::from_secs(480) {
            if WAITING.with_pending(|p| p.as_deref() != Some(pkg.as_str())) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(5));
            booted = crate::system::android_booted();
        }
        if !booted {
            WAITING.set(None);
            status(crate::system::dev_str("Android did not start. Try again, or restart the phone"));
            crate::controller::toast_any("Android did not start");
            return;
        }
        status("Opening…");
        // once per Android: unused system apps off (memory)
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(40));
            crate::system::helper(&["android", "slim"]);
        });
        // "waydroid app launch" is Python: retried slowly, the first one
        // usually works once Android is up
        for _ in 0..10 {
            let opened = WAITING.with_pending(|p| p.as_deref() != Some(pkg.as_str()));
            if opened {
                return;
            }
            let _ = std::process::Command::new("waydroid")
                .args(["app", "launch", &pkg])
                .env("WAYLAND_DISPLAY", &socket)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            std::thread::sleep(std::time::Duration::from_secs(12));
        }
    });
}

/// The app being opened, readable from other threads (the launch retries)
struct Waiting(std::sync::Mutex<Option<String>>);
impl Waiting {
    fn set(&self, v: Option<String>) {
        if let Ok(mut t) = WAITING_SINCE.lock() {
            *t = v.as_ref().map(|_| std::time::Instant::now());
        }
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = v;
    }
    fn with_pending<T>(&self, f: impl FnOnce(&Option<String>) -> T) -> T {
        f(&self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
}
static WAITING: Waiting = Waiting(std::sync::Mutex::new(None));

/// Pixels per point in the apps' pictures: as many as the shell itself has,
/// so their text is as sharp (never fewer than two). The whole number, and the
/// exact one for apps that can draw with it
fn app_scale(ui: &AppWindow) -> (i32, f32) {
    let var = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<f32>().ok());
    if let Some(v) = var("CHEIP_WL_SCALE") {
        let v = (v as i32).clamp(1, 4);
        return (v, v as f32);
    }
    // the window knows its scale only once it is on the screen: until then it
    // says 1, and the apps were drawn with two and stretched
    let gpu = std::env::var("CHEIP_RENDERER").is_ok_and(|r| r == "gpu");
    let own = ui.window().scale_factor().max(var("SLINT_SCALE_FACTOR").unwrap_or(1.0));
    let whole = app_scale_for(own, gpu);
    // the exact one only where the GPU carries the pictures and the whole
    // number is the nearest one, not a limit
    let exact = if gpu && (own - whole as f32).abs() <= 0.5 { own } else { whole as f32 };
    (whole, exact)
}

/// Where the GPU carries the pictures the nearest whole number (3.5 is drawn
/// with four and shrunk, not with three and stretched), else rounded down and
/// three at most
fn app_scale_for(own: f32, gpu: bool) -> i32 {
    if gpu {
        (own.round() as i32).clamp(2, 4)
    } else {
        ((own + 0.01) as i32).clamp(2, 3)
    }
}

pub fn start(ui: &AppWindow) {
    if crate::system::waydroid_installed() {
        let _ = std::thread::Builder::new().name("android-gps".into()).spawn(android_position);
    }
    let weak = ui.as_weak();
    let (scale, exact) = app_scale(ui);
    let h = wl::start(scale, exact, move |ev| {
        let weak = weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                on_event(&ui, ev);
            }
        });
    });
    match &h {
        Some(h) => eprintln!("wayland: apps connect to {}, {scale} pixels a point", h.socket),
        None => eprintln!("wayland: compositor not started"),
    }
    // GPU import of app pictures (dmabuf zero copy, kept textures for shared
    // memory) whenever the shell draws with GL; a failed import turns it off
    // again (ToWl::Gpu(false)) and the CPU path takes over
    if h.is_some() && std::env::var("CHEIP_RENDERER").map(|r| r == "gpu").unwrap_or(false) && gpu::available() {
        if let Some(h) = &h {
            let _ = h.tx.send(ToWl::Gpu(true));
            GPU_IMPORT.store(true, Ordering::Relaxed);
        }
    }
    // Frame pacing: the compositor hears that a frame was drawn right after
    // the renderer drew it. Renderers without notifiers (software) answer at
    // once as before
    let installed = ui
        .window()
        .set_rendering_notifier(|state, _| {
            if matches!(state, slint::RenderingState::AfterRendering) {
                crate::perf::frame();
                crate::screenrec::frame();
                if PRESENT_PENDING.with(|p| p.replace(false)) {
                    presented();
                }
            }
        })
        .is_ok();
    PACED.store(installed, Ordering::Relaxed);
    if let (Some(h), Ok(mut s)) = (&h, SOCKET.lock()) {
        *s = Some(h.socket.clone());
    }
    let socket_now = h.as_ref().map(|h| h.socket.clone());
    WL.with(|w| w.borrow_mut().handle = h);
    // Nothing starts on its own any more (0.6.34): Android started two
    // minutes after boot and the browser kept ready in standby held about
    // 400 MB with nothing open. Both start when you open them, Android ahead
    // of time only with "Ready at start" on
    let _ = socket_now;
    prewarm_android();
    let g = ui.global::<Shell>();
    #[cfg(feature = "device")]
    i_slint_backend_linuxkms::set_steady_hook(|kind, slot, x, y| match crate::controller::ui_handle() {
        Some(ui) => crate::ctl_tiles::steady(&ui, kind, slot, x, y),
        None => y,
    });
    #[cfg(feature = "device")]
    i_slint_backend_linuxkms::set_touch_hook(|kind, slot, x, y, time| {
        if kind != 3 && crate::gamepad::touch(kind, slot, x, y) {
            return true;
        }
        if kind == 0 {
            crate::words::touched(y);
        }
        touch_hook(kind, slot, x, y, time);
        false
    });
    g.on_wl_touch(|kind, slot, x, y| {
        if kind == 0 {
            TOUCHED_AT.with(|t| t.set((x, y)));
        }
        // a finger that moved was scrolling: no keyboard for it
        let (dx, dy) = TOUCHED_AT.with(|t| (x - t.get().0, y - t.get().1));
        if kind == 2 && dx.abs() < 12.0 && dy.abs() < 12.0 {
            LAST_TAP.with(|t| t.set(Some(std::time::Instant::now())));
            // a field that already had the focus before the tap (a terminal
            // like Console: its text input is on from the start): the tap
            // opens the keyboard (05/12)
            let term = crate::controller::ui_handle().is_some_and(|ui| is_terminal(&ui.global::<Shell>().get_app_id()));
            // A moment later, not at once: the keyboard makes the page smaller
            // and moves the field, and the browser then took this very tap for
            // one beside it. The field lost the focus and the keyboard went
            // away again: every first tap in a search page's field was lost
            if KB_WANT.with(|k| k.get()) || term {
                slint::Timer::single_shot(std::time::Duration::from_millis(200), move || {
                    let Some(ui) = crate::controller::ui_handle() else { return };
                    let g = ui.global::<Shell>();
                    if (KB_WANT.with(|k| k.get()) || term) && !BY_HAND.with(|h| h.get()) && g.get_wl_app() && g.get_app_open() && !g.get_wl_kb() {
                        g.set_wl_kb(true);
                    }
                });
            }
        }
        // a tap given back by the gesture strip (tap-through) is no finger the
        // hook knows: its press went to the app and its release never did, so
        // the button under the strip took it for a long press
        let given_back = crate::controller::ui_handle().is_some_and(|ui| ui.global::<Shell>().get_gbar_pass());
        if HOOK_ALIVE.with(|h| h.get()) && !given_back {
            // every finger comes from the hook: the TouchArea only says that
            // a touch began on the app, and where the app sits on screen
            if kind == 0 {
                touch_began(x, y);
            }
            return;
        }
        send_shown(|id| ToWl::Touch { id, kind: kind as u8, slot, x: x as f64, y: y as f64, time: crate::wl::now_ms() });
        send(ToWl::TouchFrame);
    });
    g.on_wl_back(|| {
        // Android: its own back key; a Linux app: its open menu or dialog
        // closes, else Alt+Left like a browser
        let android = WL.with(|w| w.borrow().android_shown);
        let two = WL.with(|w| w.borrow().second.as_ref().is_some_and(|s| s.id.is_some()));
        send_shown(|id| if android && !two { ToWl::Key(158) } else { ToWl::Back { id } });
    });
    g.on_wl_size(|w, h| {
        send(ToWl::Size { w: w.round() as i32, h: h.round() as i32 });
    });
    g.on_wl_pair(|first, second| pair(first.as_str(), second.as_str()));
    g.on_wl_split_to(split_to);
    g.on_wl_pair_apps(|first| {
        if let Some(ui) = crate::controller::ui_handle() {
            let first_android = crate::controller::catalog().iter().any(|c| c.0 == first.as_str() && c.2);
            let s = ui.global::<Shell>();
            s.set_pair_first_android(first_android);
            s.set_pair_apps(slint::ModelRc::new(slint::VecModel::from(pair_apps(&ui, first.as_str()))));
        }
    });
    g.on_kb_top(|y| {
        KB_TOP.with(|k| k.set(y));
        #[cfg(feature = "device")]
        i_slint_backend_linuxkms::set_kb_top(y);
        crate::words::kb_top(y);
    });
    ui.global::<crate::Kbd>().on_pc_key(|k, down| {
        if let Some(ui) = crate::controller::ui_handle() {
            pc_key(&ui, &k, down);
        }
    });
}

fn send(m: ToWl) {
    WL.with(|w| {
        if let Some(h) = &w.borrow().handle {
            let _ = h.tx.send(m);
        }
    });
}

/// A key of a computer's keyboard for the app on the screen
pub fn press(code: u32) {
    send(ToWl::Key(code));
}

fn send_shown(f: impl FnOnce(u32) -> ToWl) {
    let id = WL.with(|w| w.borrow().shown);
    if let Some(id) = id {
        send(f(id));
    }
}

fn on_event(ui: &AppWindow, ev: ToUi) {
    let g = ui.global::<Shell>();
    match ev {
        ToUi::Opened { id, app_id, pid, .. } => {
            let mut show = false;
            // the shell started it, or something it started did: sure, and
            // whatever name the window gives itself
            let started = app_of(pid);
            WL.with(|w| {
                let mut w = w.borrow_mut();
                // which shell app this window belongs to
                let lower = app_id.to_lowercase();
                w.pids.insert(id, pid);
                let app = started
                    .or_else(|| APPS.iter().find(|(_, _, a)| lower.contains(a)).map(|(s, _, _)| s.to_string()))
                    .or_else(|| lower.strip_prefix("waydroid.").map(|p| p.to_string()))
                    .or_else(|| crate::linux_apps::matches_app_id(&lower))
                    // a window with no app_id while the browser was started
                    // in the background is the browser, not the app being
                    // opened (0.5.6: K-9 Mail showed the browser)
                    .or_else(|| if lower.is_empty() { PRELOAD.lock().ok().and_then(|mut p| p.take()).map(|a| a.to_string()) } else { None })
                    .or_else(|| w.pending.clone().filter(|p| lower.is_empty() || !p.contains('.') || p.starts_with("linux.") || lower.contains(&p.to_lowercase())));
                if let Some(app) = app {
                    if !w.windows.contains_key(&app) {
                        w.windows.insert(app.clone(), id);
                    }
                    if w.pending.as_deref() == Some(app.as_str()) {
                        w.pending = None;
                        WAITING.set(None);
                    }
                    if g.get_app_open() && g.get_app_id().as_str() == app {
                        w.shown = Some(id);
                        show = true;
                    }
                    // the second of two apps is there
                    if let Some(s) = w.second.as_mut().filter(|s| s.app == app && s.id.is_none()) {
                        s.id = Some(id);
                        if s.android {
                            WAITING.set(None);
                        }
                        slint::Timer::single_shot(std::time::Duration::ZERO, tell_split);
                    }
                }
            });
            // an Android app on screen, none being opened, and Android puts
            // up another one's window
            if let Some(pkg) = app_id.strip_prefix("waydroid.").filter(|_| !show) {
                if WL.with(|w| w.borrow().android_shown && w.borrow().shown.is_some() && w.borrow().pending.is_none()) {
                    follow(pkg.to_string());
                }
            }
            if show {
                send(ToWl::Show(Some(id)));
                whole_screen(&g);
            } else if WL.with(|w| w.borrow().windows.get("browser") == Some(&id)) {
                // the browser in standby: paused once its window is up
                std::thread::spawn(|| {
                    std::thread::sleep(std::time::Duration::from_secs(4));
                    let _ = slint::invoke_from_event_loop(|| {
                        let Some(ui) = crate::controller::ui_handle() else { return };
                        let g = ui.global::<Shell>();
                        if !(g.get_app_open() && g.get_app_id().as_str() == "browser") {
                            pause_app("browser", true);
                        }
                    });
                });
            }
        }
        ToUi::Scene { id, layers } => {
            let shown = WL.with(|x| x.borrow().shown);
            let visible = shown == Some(id) && g.get_app_open();
            let mut out: Vec<WlLayer> = Vec::new();
            let mut failed = false;
            let mut uploaded = false;
            let mut same = false;
            SCENE.with(|sc| {
                let mut guard = sc.borrow_mut();
                let sc = &mut *guard;
                let mut next: HashMap<u64, (Image, Option<gpu::Tex>)> = HashMap::new();
                let mut next_shm: HashMap<u64, gpu::ShmTex> = HashMap::new();
                let mut list = Vec::with_capacity(layers.len());
                for l in layers {
                    let entry = match l.content {
                        LayerContent::Keep => sc.cur.remove(&l.key),
                        LayerContent::Shm { w, h, bgra, pixels, damage } => {
                            if let Some(old) = sc.cur.remove(&l.key) {
                                sc.retire.push(old.1);
                            }
                            let old = sc.shm.remove(&l.key);
                            if !visible {
                                // nothing uploaded: the texture would miss these
                                // rows, so it goes and comes back whole later
                                if let Some(t) = old {
                                    gpu::free_shm(t);
                                }
                                None
                            } else {
                                let had = old.as_ref().map(|t| t.tex.get());
                                let px = pixels.lock().unwrap_or_else(|e| e.into_inner());
                                match gpu::upload_shm(old, w, h, bgra, &px, &damage) {
                                    Some(t) => {
                                        uploaded |= had != Some(t.tex.get()) || !damage.is_empty();
                                        let img = unsafe {
                                            slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(t.tex, (w as u32, h as u32).into()).build()
                                        };
                                        next_shm.insert(l.key, t);
                                        Some((img, None))
                                    }
                                    None => {
                                        // no GL context: a copy the renderer
                                        // uploads itself (the old way)
                                        let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w as u32, h as u32);
                                        let n = (w * h * 4) as usize;
                                        let dst = buf.make_mut_bytes();
                                        if px.len() >= n {
                                            dst.copy_from_slice(&px[..n]);
                                            if bgra {
                                                for p in dst.chunks_exact_mut(4) {
                                                    p.swap(0, 2);
                                                }
                                            }
                                        }
                                        uploaded = true;
                                        Some((Image::from_rgba8_premultiplied(buf), None))
                                    }
                                }
                            }
                        }
                        LayerContent::Dma { w, h, fourcc, modifier, fd, offset, stride, token } => {
                            if let Some(old) = sc.cur.remove(&l.key) {
                                sc.retire.push(old.1);
                            }
                            if !visible {
                                send(ToWl::Release(token));
                                None
                            } else {
                                match gpu::import(w, h, fourcc, modifier, &fd, offset, stride) {
                                    Some(mut tex) => {
                                        tex.set_token(token);
                                        let img = unsafe {
                                            slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(tex.tex, (w as u32, h as u32).into()).build()
                                        };
                                        Some((img, Some(tex)))
                                    }
                                    None => {
                                        eprintln!("wayland: GPU buffer import failed ({fourcc:#x}, modifier {modifier:#x})");
                                        failed = true;
                                        send(ToWl::Release(token));
                                        None
                                    }
                                }
                            }
                        }
                    };
                    if let Some((img, tex)) = entry {
                        let tid = tex.as_ref().map(|t| t.tex.get()).or_else(|| next_shm.get(&l.key).map(|t| t.tex.get())).unwrap_or(0);
                        list.push((l.key, tid, l.x, l.y, l.w, l.h));
                        out.push(WlLayer { x: l.x, y: l.y, w: l.w, h: l.h, img: img.clone() });
                        next.insert(l.key, (img, tex));
                    }
                }
                // surfaces gone from the window
                let gone: Vec<_> = sc.cur.drain().map(|(_, v)| v.1).collect();
                sc.retire.extend(gone);
                sc.cur = next;
                for (_, t) in sc.shm.drain() {
                    gpu::free_shm(t);
                }
                sc.shm = next_shm;
                // the same textures at the same places and no new pixels:
                // nothing to draw (texture 0 is a CPU copy, always new). A new
                // model otherwise, also when only rows of a kept texture
                // changed: that redraws with any renderer, partial ones too
                same = !uploaded && list == sc.shown && list.iter().all(|l| l.1 != 0);
                sc.shown = list;
                // textures replaced two scenes ago are off screen now
                let old: Vec<_> = std::mem::take(&mut sc.old);
                for t in old.into_iter().flatten() {
                    send(ToWl::Release(gpu::drop_tex(t)));
                }
                sc.old = std::mem::take(&mut sc.retire);
            });
            if failed {
                send(ToWl::Gpu(false));
            }
            if visible && !same {
                g.set_wl_layers(slint::ModelRc::new(slint::VecModel::from(out)));
            }
            if visible {
                g.set_wl_scene(true);
                g.set_wl_has_frame(true);
            }
            frame_taken(visible && !same);
        }
        ToUi::Title { .. } => {}
        ToUi::Front { id } => {
            WL.with(|w| w.borrow_mut().front = Some(id));
            KB_WANT.with(|k| k.set(false));
        }
        ToUi::Fullscreen { id, on } => {
            WL.with(|w| {
                let full = &mut w.borrow_mut().full;
                if on {
                    full.insert(id);
                } else {
                    full.remove(&id);
                }
            });
            whole_screen(&g);
        }
        // a text field in the app got focus: the keyboard opens by itself
        // Only after a tap in the app: a page that puts the cursor in a field
        // by itself (YouTube, search pages) opened the keyboard over half the
        // screen as soon as the browser opened (04/12)
        ToUi::Keyboard(on) => {
            KB_WANT.with(|k| k.set(on));
            let tapped = LAST_TAP.with(|t| t.get().map(|t| t.elapsed() < std::time::Duration::from_millis(3000)).unwrap_or(false));
            if g.get_wl_app() && g.get_app_open() && !BY_HAND.with(|h| h.get()) && (!on || tapped) {
                g.set_wl_kb(on);
            }
        }
        ToUi::KnowsText(knows) => {
            let app = g.get_app_id();
            let hand = app.starts_with("linux.") && WL.with(|w| w.borrow().front.or(w.borrow().shown).and_then(|id| w.borrow().pids.get(&id).copied())).is_some_and(|p| by_hand(p, knows));
            BY_HAND.with(|h| h.set(hand));
            // Esc, Tab, Ctrl, the arrows in place of the edit bar: at once
            // where they are what the keyboard is for
            let term = is_terminal(&app);
            g.set_wl_kb_key(hand || term);
            ui.global::<crate::Kbd>().set_pc(hand || term);
        }
        ToUi::Frame { id, buf } => {
            let shown = WL.with(|x| x.borrow().shown);
            let visible = shown == Some(id) && g.get_app_open();
            if visible {
                g.set_wl_frame(Image::from_rgba8_premultiplied(buf));
                g.set_wl_scene(false);
                g.set_wl_has_frame(true);
            }
            frame_taken(visible);
        }
        ToUi::Dma { id, w, h, fourcc, modifier, fd, offset, stride, token } => {
            let shown = WL.with(|x| x.borrow().shown);
            if shown == Some(id) && g.get_app_open() {
                match gpu::import(w, h, fourcc, modifier, &fd, offset, stride) {
                    Some(tex) => {
                        let img = unsafe {
                            slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(tex.tex, (w as u32, h as u32).into()).build()
                        };
                        g.set_wl_frame(img);
                        g.set_wl_has_frame(true);
                        // the frame before last is surely off screen now
                        for old in gpu::push(tex, token) {
                            send(ToWl::Release(old));
                        }
                    }
                    None => {
                        eprintln!("wayland: GPU buffer import failed ({fourcc:#x}, modifier {modifier:#x}), copying on the CPU");
                        send(ToWl::Gpu(false));
                        send(ToWl::Release(token));
                    }
                }
            } else {
                send(ToWl::Release(token));
            }
            frame_taken(shown == Some(id) && g.get_app_open());
        }
        ToUi::Closed { id } => {
            let mut was_shown = false;
            WL.with(|w| {
                let mut w = w.borrow_mut();
                w.windows.retain(|_, v| *v != id);
                w.pids.remove(&id);
                w.full.remove(&id);
                if w.shown == Some(id) {
                    w.shown = None;
                    was_shown = true;
                }
            });
            // one of two apps closed: the other has the screen again
            let other = WL.with(|w| w.borrow().second.as_ref().map(|s| (s.app.clone(), s.id)));
            match other {
                Some((_, Some(b))) if b == id => {
                    end_pair(false);
                    return;
                }
                Some((app, Some(_))) if was_shown && g.get_app_open() => {
                    alone(ui, &app);
                    return;
                }
                _ => {}
            }
            if was_shown {
                g.set_wl_has_frame(false);
                if g.get_app_open() && !crate::controller::ui_handle().is_some_and(|ui| crate::ctl_ps2::ended(&ui) || crate::ctl_retro::ended(&ui)) {
                    g.invoke_close_app();
                }
            }
        }
    }
}

/// The app in front takes the whole screen: its window asked for it, or it
/// is one of the Store's games that does not ask
fn whole_screen(g: &Shell) {
    let app = g.get_app_id();
    // only Linux apps are taken at their word: Android's windows ask as a
    // matter of course, and the browser says so itself (WebG.full)
    let asked = app.starts_with("linux.")
        && WL.with(|w| {
            let w = w.borrow();
            w.shown.is_some_and(|id| w.full.contains(&id) && w.windows.get(app.as_str()) == Some(&id))
        });
    g.set_wl_full(asked || crate::linux_apps::by_id(&app).is_some_and(|a| a.full));
}

/// The app a window's process belongs to: one the shell started, or something
/// that one started in turn
fn app_of(pid: i32) -> Option<String> {
    if pid <= 0 {
        return None;
    }
    let apps = app_pids();
    let find = |p: i32| apps.iter().rev().find(|(_, q)| *q as i32 == p).map(|(a, _)| a.clone());
    if let Some(a) = find(unsafe { libc::getpgid(pid) }) {
        return Some(a);
    }
    // it left its process group: up through its parents
    let mut p = pid;
    for _ in 0..16 {
        if let Some(a) = find(p) {
            return Some(a);
        }
        let stat = std::fs::read_to_string(format!("/proc/{p}/stat")).ok()?;
        // after the name in brackets: the state, the parent
        p = stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()?;
        if p <= 1 {
            return None;
        }
    }
    None
}

/// The user calls the keyboard for this app: a game (SDL says it wants text
/// from the start to the end, and every tap would open the keyboard), or a
/// program that never says. GTK, Qt 6 and the browsers' engines ask for the
/// keyboard when a text field is tapped, and until then look like they never do
fn by_hand(pid: i32, knows: bool) -> bool {
    let maps = std::fs::read_to_string(format!("/proc/{pid}/maps")).unwrap_or_default();
    let has = |lib: &str| maps.contains(lib);
    has("/libSDL") || (!knows && !["/libgtk-", "/libQt6Gui", "/libxul.so", "/chrom", "/electron"].iter().any(|l| has(l)))
}

/// The next `open` follows Android to another of its apps (see `follow`)
static HANDOVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// An Android app opened another one ("Open" in a store, a link): the screen
/// goes with it. Its window is new, and only the app the shell had opened was
/// ever shown: the home came up, with the other app running unseen
fn follow(pkg: String) {
    slint::Timer::single_shot(std::time::Duration::from_millis(0), move || {
        let Some(ui) = crate::controller::ui_handle() else { return };
        let g = ui.global::<Shell>();
        if !g.get_app_open() || g.get_app_id().as_str() == pkg {
            return;
        }
        if !crate::controller::catalog().iter().any(|(id, _, android, _)| *android && *id == pkg) {
            return;
        }
        HANDOVER.store(true, Ordering::Relaxed);
        let w = ui.window().size().to_logical(ui.window().scale_factor());
        g.invoke_open_app(pkg.into(), w.width / 2.0 - 28.0, w.height / 2.0 - 28.0, 56.0);
    });
}

// ---- two apps at once ----

thread_local! {
    /// chosen, opened as soon as the first one is
    static PAIR_NEXT: RefCell<Option<String>> = const { RefCell::new(None) };
    /// how much of the screen the upper one has
    static PART: std::cell::Cell<f32> = const { std::cell::Cell::new(0.5) };
}

/// Apps with a window of their own can share the screen: the browser, those
/// from the Store and Android's. Not games that take all of it, and not the
/// apps the shell draws itself. One Android app at a time, as everywhere
fn can_pair(app: &str, android: bool) -> bool {
    if app.starts_with("linux.") {
        return app != "linux.armsx2-cheip" && crate::linux_apps::by_id(app).is_some_and(|a| !a.full);
    }
    if android { android_ready() } else { program(app).is_some() }
}

pub fn pairable(app: &str, android: bool) -> bool {
    can_pair(app, android)
}

fn pair_apps(ui: &AppWindow, first: &str) -> Vec<crate::AppEntry> {
    let cat = crate::controller::catalog();
    let first_android = cat.iter().any(|c| c.0 == first && c.2);
    let ids: Vec<String> = cat.iter().filter(|c| c.0 != first && !(first_android && c.2) && can_pair(&c.0, c.2)).map(|c| c.0.clone()).collect();
    crate::controller::entries_for(ui, &ids)
}

fn pair(first: &str, second: &str) {
    let Some(ui) = crate::controller::ui_handle() else { return };
    PAIR_NEXT.with(|p| *p.borrow_mut() = Some(second.to_string()));
    PART.with(|p| p.set(0.5));
    let w = ui.window().size().to_logical(ui.window().scale_factor());
    ui.global::<Shell>().invoke_open_app(first.into(), w.width / 2.0 - 28.0, w.height / 2.0 - 28.0, 56.0);
}

/// The second app, next to the one that has just been opened
fn open_second(ui: &AppWindow, app: &str) {
    let Some((_, _, android, _)) = crate::controller::catalog().into_iter().find(|c| c.0 == app) else { return };
    let (first_android, win, socket) = WL.with(|w| {
        let w = w.borrow();
        (w.android_shown, w.windows.get(app).copied(), w.handle.as_ref().map(|h| h.socket.clone()))
    });
    let Some(socket) = socket else { return };
    if !can_pair(app, android) || (android && first_android) || ui.global::<Shell>().get_app_id().as_str() == app {
        return;
    }
    if android {
        ANDROID_SHOWN.store(true, Ordering::Relaxed);
        if ANDROID_FROZEN.load(Ordering::Relaxed) {
            std::thread::spawn(|| android_freeze(false));
        }
        let others = crate::controller::other_android_apps(app);
        if !others.is_empty() {
            for o in &others {
                crate::ctl_mem::mark_killed(o);
            }
            stop_android_apps(others, false);
        }
    }
    if app == "browser" {
        crate::ctl_browser::connect();
        crate::ctl_browser::wake();
    }
    pause_app(app, false);
    BG_GEN.fetch_add(1, Ordering::Relaxed);
    WL.with(|w| w.borrow_mut().second = Some(Second { app: app.to_string(), android, id: win }));
    crate::controller::add_recent(app);
    if win.is_some() {
        tell_split();
    } else if android {
        WAITING.set(Some(app.to_string()));
        android_launch(socket, app.to_string());
    } else if app.starts_with("linux.") {
        if let Some(argv) = crate::linux_apps::command(app).filter(|a| !a.is_empty()) {
            spawn_app(app, &argv[0], &argv[1..], &socket);
        }
    } else if let Some(prog) = program(app) {
        spawn_app(app, prog, &[], &socket);
    }
}

/// The compositor and the shell's page hear of the two windows
fn tell_split() {
    let Some(ui) = crate::controller::ui_handle() else { return };
    let g = ui.global::<Shell>();
    let part = PART.with(|p| p.get());
    // the browser's own bar is at the bottom of the screen: its page is there too
    let low = g.get_app_id().as_str() == "browser";
    let to = WL.with(|w| w.borrow().second.as_ref().and_then(|s| s.id)).map(|id| (id, part, low));
    g.set_wl_part(part);
    g.set_wl_split(to.is_some());
    send(ToWl::Split(to));
}

/// Not two apps any more: the second one leaves the screen. `rest`: it goes
/// to the background (false: it has closed itself)
fn end_pair(rest: bool) {
    let Some(s) = WL.with(|w| {
        let mut w = w.borrow_mut();
        w.front = None;
        w.second.take()
    }) else {
        return;
    };
    tell_split();
    if s.android {
        WAITING.with_pending(|p| p.as_deref() == Some(s.app.as_str())).then(|| WAITING.set(None));
        if !WL.with(|w| w.borrow().android_shown) {
            android_left();
        }
    } else if rest {
        slint::Timer::single_shot(std::time::Duration::ZERO, move || pause_in_background(s.app));
    }
}

/// The second of two apps has the whole screen now
fn alone(ui: &AppWindow, app: &str) {
    let g = ui.global::<Shell>();
    let first = g.get_app_id().to_string();
    let android = WL.with(|w| {
        let mut w = w.borrow_mut();
        w.second = None;
        w.front = None;
        std::mem::take(&mut w.android_shown)
    });
    tell_split();
    let w = ui.window().size().to_logical(ui.window().scale_factor());
    g.invoke_open_app(app.into(), w.width / 2.0 - 28.0, w.height / 2.0 - 28.0, 56.0);
    if android {
        android_left();
    } else {
        slint::Timer::single_shot(std::time::Duration::ZERO, move || pause_in_background(first));
    }
}

/// The handle between the two was let go here. Pushed to an edge, the app
/// there leaves
fn split_to(part: f32) {
    let Some(ui) = crate::controller::ui_handle() else { return };
    let Some(app) = WL.with(|w| w.borrow().second.as_ref().map(|s| s.app.clone())) else { return };
    let low = ui.global::<Shell>().get_app_id().as_str() == "browser";
    if (0.15..=0.85).contains(&part) {
        PART.with(|p| p.set(part.clamp(0.25, 0.75)));
        tell_split();
    } else if (part < 0.15) != low {
        alone(&ui, &app);
    } else {
        end_pair(true);
    }
}

/// The shell opens `app`: show its window, start it if it isn't running
pub fn open(ui: &AppWindow, app: &str, android: bool) {
    // (an app opened over two goes alone; the second of them has the screen
    // to itself when it is that one)
    let next = PAIR_NEXT.with(|p| p.borrow_mut().take());
    if WL.with(|w| w.borrow().second.as_ref().map(|s| s.app == app)).unwrap_or(false) {
        WL.with(|w| w.borrow_mut().second = None);
        tell_split();
    } else {
        end_pair(true);
    }
    open_one(ui, app, android);
    if let Some(next) = next {
        // once the page of the first one is there
        slint::Timer::single_shot(std::time::Duration::from_millis(600), move || {
            let Some(ui) = crate::controller::ui_handle() else { return };
            let g = ui.global::<Shell>();
            if g.get_app_open() && g.get_wl_app() {
                open_second(&ui, &next);
            }
        });
    }
}

fn open_one(ui: &AppWindow, app: &str, android: bool) {
    let g = ui.global::<Shell>();
    // PlayStation 2: its games first, the emulator when one is chosen
    if crate::ctl_ps2::takes(ui, app) || crate::ctl_retro::takes(ui, app) {
        return;
    }
    if app == "browser" {
        crate::ctl_browser::connect();
        crate::ctl_browser::wake();
    }
    // a Linux app from the Store: its desktop file says how to start it
    let linux = if app.starts_with("linux.") { crate::linux_apps::command(app) } else { None };
    let prog = if android && android_ready() { Some("waydroid") } else if linux.is_some() { Some("") } else { program(app) };
    let Some(prog) = prog else {
        // a system app: the outside app (if one was shown) goes to the background
        hide(ui);
        g.set_wl_app(false);
        return;
    };
    // One Android app at a time: the others stop (their memory back). Two
    // or three at once filled the 738 MB and Android stopped answering
    // touches (04/12)
    // a window kept from before while Android sleeps: wake it, or the app
    // shows its last picture and never answers a touch
    if android && ANDROID_FROZEN.load(Ordering::Relaxed) {
        std::thread::spawn(|| android_freeze(false));
    }
    // (not when Android itself went to this app from another one: that one
    // waits for it to come back, after a sign-in for instance)
    if android && !HANDOVER.swap(false, Ordering::Relaxed) {
        let others = crate::controller::other_android_apps(app);
        if !others.is_empty() {
            for o in &others {
                crate::ctl_mem::mark_killed(o);
            }
            stop_android_apps(others, false);
        }
    }
    g.set_wl_app(true);
    g.set_wl_full(crate::linux_apps::by_id(app).is_some_and(|a| a.full));
    crate::gamepad::app_opened(&g, app);
    g.set_wl_has_frame(false);
    g.set_wl_status(if android && !android_session() { "Starting Android. The first time today takes a minute or two".into() } else { "Opening…".into() });
    WL.with(|w| w.borrow_mut().android_shown = android);
    ANDROID_SHOWN.store(android, std::sync::atomic::Ordering::Relaxed);
    g.set_wl_kb(false);
    g.set_wl_kb_key(false);
    BY_HAND.with(|h| h.set(false));
    let_go();
    let kbd = ui.global::<crate::Kbd>();
    kbd.set_pc_able(app.starts_with("linux."));
    kbd.set_pc(false);
    kbd.set_ctrl(false);
    kbd.set_alt(false);
    let (win, socket) = WL.with(|w| {
        let w = w.borrow();
        (w.windows.get(app).copied(), w.handle.as_ref().map(|h| h.socket.clone()))
    });
    let Some(socket) = socket else { return };
    match win {
        Some(id) => {
            pause_app(app, false);
            BG_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            WL.with(|w| w.borrow_mut().shown = Some(id));
            send(ToWl::Show(Some(id)));
            whole_screen(&g);
        }
        None => {
            // 0.6.24: a browser started in standby and paused before its
            // window came up (screen off a moment later) has no window yet:
            // it has to run again to make one. It stayed stopped on screen,
            // grey page, "the browser does not work"
            pause_app(app, false);
            WL.with(|w| {
                let mut w = w.borrow_mut();
                w.shown = None;
                w.pending = Some(app.to_string());
            });
            send(ToWl::Show(None));
            if android {
                WAITING.set(Some(app.to_string()));
                // the browser in the background holds 400 MB of the 738:
                // closed (its tabs are saved) so Android has room to start
                if !android_session() {
                    kill_app("browser");
                }
                android_launch(socket, app.to_string());
                return;
            }
            match &linux {
                Some(argv) => spawn_app(app, &argv[0], &[&argv[1..], &crate::ctl_ps2::args(app), &crate::ctl_retro::args(app)].concat(), &socket),
                None => spawn_app(app, prog, &[], &socket),
            }
        }
    }
}

/// An app started in the background, waiting for its window
static PRELOAD: std::sync::Mutex<Option<&'static str>> = std::sync::Mutex::new(None);

/// The next browser start is a standby one (CHEIP_WEB_STANDBY)
static BROWSER_STANDBY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    /// The last finger lifted in an outside app (the keyboard may open after it)
    static LAST_TAP: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
    // what the app's text input asks for right now (keyboard or not)
    static KB_WANT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// the app on the screen leaves the keyboard to the user (a key for it
    /// shows): see by_hand()
    static BY_HAND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// the key of a computer a finger holds down (see pc_key())
    static HELD: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    /// where the last finger went down
    static TOUCHED_AT: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((0.0, 0.0)) };
}

/// Android frozen (lxc freezer): no CPU at all, memory free to go to swap
static ANDROID_FROZEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn android_freeze(freeze: bool) {
    ANDROID_FROZEN.store(freeze, Ordering::Relaxed);
    crate::system::helper(&["android", if freeze { "freeze" } else { "unfreeze" }]);
}

/// The phone's position for Android apps: Waydroid has no GPS. Only while an
/// Android app is on the lit screen, the location is allowed, and an app asks
fn android_position() {
    let mut given = false;
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3));
        if !ANDROID_SHOWN.load(Ordering::Relaxed) || ANDROID_FROZEN.load(Ordering::Relaxed) || SCREEN_OFF.load(Ordering::Relaxed) {
            continue;
        }
        if !crate::modem::location_allowed() {
            if std::mem::take(&mut given) {
                crate::system::helper(&["android", "gps-off"]);
            }
            continue;
        }
        given = true;
        if !crate::system::helper(&["android", "gps-asked"]) {
            continue;
        }
        if let Some(((lat, lon), m)) = crate::ctl_maps::position() {
            crate::system::helper(&["android", "gps", &format!("{lat:.6}"), &format!("{lon:.6}"), &m.to_string()]);
        }
    }
}

/// Android plays something (music, a call) through its own sound server
static ANDROID_PLAYS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn android_plays() -> bool {
    ANDROID_PLAYS.load(Ordering::Relaxed)
}

/// Waits for the end of what Android plays: nobody wants the music to stop
/// with the screen, or with the next app. Not longer than `go_on` says
fn after_the_music(go_on: impl Fn() -> bool) {
    let Some(dir) = android_pulse() else { return };
    let server = format!("unix:{}", dir.join("native").display());
    let playing = || {
        std::process::Command::new("timeout")
            .args(["3", "pactl", "-s", &server, "list", "short", "sinks"])
            .stderr(std::process::Stdio::null())
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains("RUNNING"))
            .unwrap_or(false)
    };
    // a pause between two songs is not the end
    let mut quiet = 0;
    while go_on() && quiet < 2 {
        if playing() {
            quiet = 0;
            ANDROID_PLAYS.store(true, Ordering::Relaxed);
        } else {
            quiet += 1;
            if !ANDROID_PLAYS.load(Ordering::Relaxed) {
                return;
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
    ANDROID_PLAYS.store(false, Ordering::Relaxed);
}

/// No Android app open any more: Android sleeps and gives its RAM back. Its
/// memory goes into the compressed swap in RAM (no file on the microSD since
/// 0.6.29, so opening an app again only unpacks it). Without this a frozen
/// Android kept about 250 MB of the 737 and the shell crawled (05/12)
fn android_sleep_empty() {
    // an Android app opened again while this was on its way (closing apps
    // takes seconds): Android stays awake. It froze under a reopened NewPipe,
    // which showed its first screen and never answered a touch (05/12)
    if ANDROID_SHOWN.load(Ordering::Relaxed) || android_pending() {
        return;
    }
    ANDROID_FROZEN.store(true, Ordering::Relaxed);
    crate::system::helper(&["android", "freeze"]);
    if ANDROID_SHOWN.load(Ordering::Relaxed) || android_pending() {
        android_freeze(false);
        return;
    }
    // its memory into the compressed swap only after 3 minutes asleep: done
    // at once, every return to an Android app had to unpack all of it and
    // the app froze for a long time (0.6.32, 05/12)
    let epoch = SLEEP_EPOCH.fetch_add(1, Ordering::Relaxed) + 1;
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(180));
        if ANDROID_FROZEN.load(Ordering::Relaxed) && SLEEP_EPOCH.load(Ordering::Relaxed) == epoch {
            let mb = crate::system::page_out_android();
            eprintln!("android: asleep for 3 minutes, its memory ({mb} MB of mappings) sent to the compressed swap");
        }
    });
}

static SLEEP_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The screen is off (locked): nothing new starts
static SCREEN_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// What the screen going off paused, given back when it comes on
static STANDBY_PAUSED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
static STANDBY_ANDROID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Screen off: every app with a process of its own stops (no CPU, no
/// battery) except the ones kept awake in Settings > Battery; Android
/// freezes unless one of its apps is kept. Calls and messages live in the
/// shell and keep working. All of it is back the moment the screen is on
pub fn standby_enter(keep: &[String], keep_android: bool) {
    SCREEN_OFF.store(true, Ordering::Relaxed);
    let apps: Vec<String> = {
        let p = PIDS.lock().unwrap_or_else(|e| e.into_inner());
        let mut v: Vec<String> = p.iter().map(|(a, _)| a.clone()).collect();
        v.dedup();
        v
    };
    let mut paused = STANDBY_PAUSED.lock().unwrap_or_else(|e| e.into_inner());
    for a in apps {
        if keep.contains(&a) || paused.contains(&a) || (a == "browser" && crate::ctl_browser::downloading()) {
            continue;
        }
        pause_app(&a, true);
        paused.push(a);
    }
    if !keep_android && !android_pending() && !ANDROID_FROZEN.load(Ordering::Relaxed) {
        STANDBY_ANDROID.store(true, Ordering::Relaxed);
        std::thread::spawn(|| {
            if android_session() {
                after_the_music(|| SCREEN_OFF.load(Ordering::Relaxed));
                if SCREEN_OFF.load(Ordering::Relaxed) {
                    android_freeze(true);
                }
            } else {
                STANDBY_ANDROID.store(false, Ordering::Relaxed);
            }
        });
    }
}

/// Screen on: what standby paused goes on. Only the app on screen runs;
/// apps in the background stay paused as before
pub fn standby_leave() {
    if !SCREEN_OFF.swap(false, Ordering::Relaxed) {
        return;
    }
    let paused: Vec<String> = std::mem::take(&mut *STANDBY_PAUSED.lock().unwrap_or_else(|e| e.into_inner()));
    let shown_app: Option<String> = crate::controller::ui_handle().and_then(|ui| {
        let g = ui.global::<Shell>();
        (g.get_app_open() && g.get_wl_app()).then(|| g.get_app_id().to_string())
    });
    for a in paused {
        // (a PlayStation 2 game waits on behind its open menu)
        let second = WL.with(|w| w.borrow().second.as_ref().is_some_and(|s| s.app == a)) && shown_app.is_some();
        if (second || shown_app.as_deref() == Some(a.as_str())) && !crate::ctl_ps2::waits(&a) {
            pause_app(&a, false);
        }
    }
    let android_shown = ANDROID_SHOWN.load(Ordering::Relaxed);
    if STANDBY_ANDROID.swap(false, Ordering::Relaxed) && android_shown {
        std::thread::spawn(|| android_freeze(false));
    } else if android_shown && ANDROID_FROZEN.load(Ordering::Relaxed) {
        std::thread::spawn(|| android_freeze(false));
    }
}

/// Graphics memory (the GPU carveout, msm.vram) nearly gone while
/// no Android app is on screen: Android is shut down, the shell's own
/// drawing comes first. Called by the hardware poll
pub fn gpu_pressure() {
    if ANDROID_SHOWN.load(Ordering::Relaxed) || android_pending() {
        return;
    }
    // the carveout's size (cheip-gpu.conf) and what the GPU holds (debugfs)
    let Some(free_mb) = gpu_free_mb() else { return };
    gpu_pressure_free(free_mb);
}

/// The GPU carveout's size (MB); None: an IOMMU GPU that uses normal memory
pub fn gpu_carveout_mb() -> Option<u64> {
    // msm.vram on the kernel command line wins over the modprobe option
    std::fs::read_to_string("/proc/cmdline")
        .ok()
        .and_then(|c| {
            c.split_whitespace()
                .find_map(|a| a.strip_prefix("msm.vram="))
                .and_then(|v| v.trim_end_matches(['m', 'M']).parse::<u64>().ok())
        })
        .or_else(|| std::fs::read_to_string("/run/cheip-vram").ok().and_then(|v| v.trim().parse::<u64>().ok()))
}

/// Graphics memory left in the carveout (MB), from the GPU's own count
fn gpu_free_mb() -> Option<u64> {
    let vram_mb = gpu_carveout_mb()?;
    // no carveout (an IOMMU GPU, such as the Adreno 613 in the Redmi 12 5G):
    // nothing to run out of, and the old 64 MB guess stopped Android at boot
    let used_mb = std::fs::read_dir("/sys/kernel/debug/dri")
        .ok()
        .and_then(|rd| {
            rd.flatten().find_map(|e| {
                let g = std::fs::read_to_string(e.path().join("gem")).ok()?;
                let l = g.lines().find(|l| l.trim_start().starts_with("Resident:"))?;
                l.split(',').nth(1)?.split_whitespace().next()?.parse::<u64>().ok()
            })
        })
        .map(|b| b >> 20);
    Some(vram_mb.saturating_sub(used_mb?))
}

fn gpu_pressure_free(free_mb: u64) {
    static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if BUSY.load(Ordering::Relaxed) {
        return;
    }
    // kernel 0011: buffers that do not fit in the carveout come from CMA, so
    // a full carveout is normal and not a reason to stop Android (0.6.32 shut
    // it down while NewPipe was open: the app froze and restarted, 05/12)
    if std::fs::read_to_string("/sys/module/msm/parameters/vram_overflow").map(|v| v.trim() == "Y").unwrap_or(false) {
        return;
    }
    // Low for a moment is normal while switching apps: Android goes only when
    // graphics memory stays nearly gone for 45 s with Android out of sight
    static LOW_SINCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if free_mb >= 10 {
        LOW_SINCE.store(0, Ordering::Relaxed);
        return;
    }
    let since = LOW_SINCE.load(Ordering::Relaxed);
    if since == 0 {
        LOW_SINCE.store(now, Ordering::Relaxed);
        return;
    }
    if now.saturating_sub(since) < 45 {
        return;
    }
    LOW_SINCE.store(0, Ordering::Relaxed);
    BUSY.store(true, Ordering::Relaxed);
    std::thread::spawn(move || {
        if android_session() {
            eprintln!("android: graphics memory down to {free_mb} MB, Android shut down");
            crate::system::helper(&["android", "stop"]);
            ANDROID_FROZEN.store(false, Ordering::Relaxed);
        }
        std::thread::sleep(std::time::Duration::from_secs(30));
        BUSY.store(false, Ordering::Relaxed);
    });
}

/// Desktop apps started by the shell: (app, pid)
static PIDS: std::sync::Mutex<Vec<(String, u32)>> = std::sync::Mutex::new(Vec::new());

/// An app has ended. The system gives its process number to another program
/// sooner or later, and what the shell went on sending there (pause, go on,
/// close) would reach that one. What the app left running keeps the number
/// taken, and the app in the list
fn forget_ended(pid: u32) {
    let left = unsafe { libc::kill(-(pid as i32), 0) } == 0;
    if !left {
        PIDS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(_, p)| *p != pid);
    }
}

#[cfg(test)]
mod ended_tests {
    use std::os::unix::process::CommandExt;

    #[test]
    fn an_app_that_ended_is_forgotten() {
        let known = |pid: u32| super::app_pids().iter().any(|(_, p)| *p == pid);
        let mut app = std::process::Command::new("sleep").arg("60").process_group(0).spawn().unwrap();
        let pid = app.id();
        super::PIDS.lock().unwrap().push(("linux.ended".into(), pid));
        super::forget_ended(pid);
        assert!(known(pid));
        app.kill().unwrap();
        app.wait().unwrap();
        super::forget_ended(pid);
        assert!(!known(pid));
    }
}

fn mem_available_mb() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|m| m.lines().find(|l| l.starts_with("MemAvailable:")).and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()))
        .map(|kb| kb / 1024)
        .unwrap_or(u64::MAX)
}

/// With little memory left, an app in the background is closed (Firefox in
/// the background kept 500 MB in swap and the whole phone lagged, 01/12)
fn trim_background_apps() {
    // The Lumia idles at about 200 MB available with 900 MB of zram free:
    // the old 250 MB limit closed the browser every time it went to the
    // background, even while it was still starting. Only real pressure
    // counts now: little RAM and little swap left
    let swap_free = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|m| m.lines().find(|l| l.starts_with("SwapFree:")).and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()))
        .map(|kb| kb / 1024)
        .unwrap_or(0);
    if mem_available_mb() > 110 || swap_free > 250 {
        return;
    }
    let shown = WL.with(|w| {
        let w = w.borrow();
        w.shown.and_then(|id| w.windows.iter().find(|(_, v)| **v == id).map(|(k, _)| k.clone()))
    });
    let mut pids = PIDS.lock().unwrap_or_else(|e| e.into_inner());
    let second = WL.with(|w| w.borrow().second.as_ref().map(|s| s.app.clone()));
    let (keep, close): (Vec<_>, Vec<_>) = pids.drain(..).partition(|(app, _)| Some(app) == shown.as_ref() || Some(app) == second.as_ref());
    *pids = keep;
    for (app, pid) in close {
        eprintln!("wayland: low memory, closing {app} ({pid})");
        // the whole process group: Firefox has a process per tab
        let _ = std::process::Command::new("kill").args(["-TERM", &format!("-{pid}"), &pid.to_string()]).status();
    }
}

/// Start an outside app on the shell's Wayland socket; its stderr goes to
/// /run/cheip-app-<app>.log, its processes are remembered for closing
/// Folders of Cheip OS' own apps that an app from the Store has no business
/// reading: preferences and the vault, mail, the Telegram session, the
/// browser's cookies and history
fn private_dirs() -> Vec<std::path::PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else { return Vec::new() };
    [".local/share/cheip", ".config/cheip", ".local/share/cheip-mail", ".cache/cheip-mail", ".local/share/cheip-novagram", ".local/share/cheip-web", ".cache/cheip-web"]
        .iter()
        .map(|d| home.join(d))
        .filter(|d| d.is_dir())
        .collect()
}

/// Linux apps from the Store start inside bubblewrap with those folders
/// covered by empty ones: the rest of the system is as they expect it.
/// The browser too, keeping its own folders (`keep`): a page that broke
/// out of the engine would not find the mail or the Telegram session.
/// Tried once; where it cannot run (no bubblewrap, no user namespaces in
/// the kernel) apps start as before
fn sandbox_args(keep: &str) -> Option<Vec<String>> {
    // (plain apps work, an app with a sandbox of its own inside works)
    static OK: std::sync::OnceLock<(bool, bool)> = std::sync::OnceLock::new();
    let mut a: Vec<String> = vec!["--die-with-parent".into(), "--dev-bind".into(), "/".into(), "/".into()];
    // the shell makes its touch controller there; an app could type anywhere
    if std::path::Path::new("/dev/uinput").exists() {
        a.extend(hide_device(std::path::Path::new("/dev/uinput")));
    }
    for d in private_dirs() {
        if !keep.is_empty() && d.to_string_lossy().contains(keep) {
            continue;
        }
        a.push("--tmpfs".into());
        a.push(d.to_string_lossy().to_string());
    }
    let (plain, nested) = *OK.get_or_init(|| {
        let run = |inner: &[&str]| {
            std::process::Command::new("bwrap")
                .args(&a)
                .args(inner)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        };
        let plain = run(&["true"]);
        // the browser's engine starts its own sandbox for every page, with
        // its own namespaces and /proc: that has to work inside ours
        let nested = plain && run(&["bwrap", "--unshare-all", "--dev-bind", "/", "/", "--proc", "/proc", "--dev", "/dev", "true"]);
        eprintln!(
            "wayland: Cheip OS' own data is {} Store apps, {} the browser",
            if plain { "hidden from" } else { "open to (no bubblewrap here)" },
            if nested { "hidden from" } else { "open to" }
        );
        (plain, nested)
    });
    if keep.is_empty() { plain.then_some(a) } else { nested.then_some(a) }
}

/// The folders of the user's storage: everything in the home that is not
/// hidden. The hidden ones hold the accounts, keys and data of the apps
pub fn user_folders(home: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(home)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        // (a link is followed: only to a folder that is there)
        .filter(|p| p.is_dir())
        .collect();
    v.sort();
    v
}

/// A home of its own for a Store app, as on Android: the app's files
/// (settings, logins, caches) live in ~/.local/share/cheip-apps/<app> and
/// that folder is its whole home. It does not see the files of any other
/// app. The user's own folders are shared by all: Documents, Downloads and
/// the others, and the ones they made ("Roms" stayed invisible to the
/// emulators). The look of the system (GTK settings, fonts) is readable
fn own_home(app: &str) -> Vec<String> {
    let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else { return Vec::new() };
    let name: String = app.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).collect();
    let own = home.join(".local/share/cheip-apps").join(name);
    if std::fs::create_dir_all(&own).is_err() {
        return Vec::new();
    }
    let p = |x: &std::path::Path| x.to_string_lossy().to_string();
    let mut a = vec!["--bind".to_string(), p(&own), p(&home)];
    for d in user_folders(&home) {
        a.extend(["--bind".to_string(), p(&d), p(&d)]);
    }
    for d in [".config/gtk-3.0", ".config/gtk-4.0", ".config/fontconfig", ".local/share/fonts", ".icons", ".themes"] {
        if home.join(d).exists() {
            a.extend(["--ro-bind".to_string(), p(&home.join(d)), p(&home.join(d))]);
        }
    }
    a
}

/// bubblewrap arguments that put /dev/null in the place of the camera
/// (video and media devices) or of the sound card's recording devices, for
/// an app that was not given them. Only the devices themselves: where a
/// sound server records for the apps (PipeWire, PulseAudio) the microphone
/// is not closed by this
fn denied_devices(cam: bool, mic: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut deny = |p: std::path::PathBuf| out.extend(hide_device(&p));
    // some systems have a folder /dev/media too: bwrap refused to put
    // /dev/null over it and no Store app opened
    let device = |e: &std::fs::DirEntry| e.file_type().is_ok_and(|t| std::os::unix::fs::FileTypeExt::is_char_device(&t));
    if cam {
        for e in std::fs::read_dir("/dev").into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if device(&e) && (n.starts_with("video") || n.starts_with("media") || n.starts_with("v4l-subdev")) {
                deny(e.path());
            }
        }
    }
    if mic {
        for e in std::fs::read_dir("/dev/snd").into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if device(&e) && n.starts_with("pcm") && n.ends_with('c') {
                deny(e.path());
            }
        }
    }
    out
}

/// One entry of /dev out of an app's sight: /dev/null over a device, an empty
/// folder over a folder. On the Redmi 4A /dev/media is a folder: /dev/null
/// does not go over it, bubblewrap stopped there ("Destination is not a file")
/// and no Linux app opened
fn hide_device(p: &std::path::Path) -> Vec<String> {
    let at = p.to_string_lossy().to_string();
    if p.is_dir() {
        vec!["--tmpfs".to_string(), at]
    } else {
        vec!["--dev-bind".to_string(), "/dev/null".to_string(), at]
    }
}

#[cfg(test)]
mod sandbox_tests {
    #[test]
    fn folders_the_user_made_are_shared_hidden_ones_not() {
        let h = std::env::temp_dir().join(format!("cheip-folders-{}", std::process::id()));
        for d in ["Roms", "Documents", ".ssh", ".local/share/cheip"] {
            std::fs::create_dir_all(h.join(d)).unwrap();
        }
        std::fs::write(h.join("notes.txt"), "x").unwrap();
        let v = super::user_folders(&h);
        std::fs::remove_dir_all(&h).unwrap();
        assert_eq!(v, [h.join("Documents"), h.join("Roms")]);
    }

    #[test]
    fn a_folder_in_dev_is_not_a_device() {
        assert_eq!(super::hide_device(std::path::Path::new("/dev")), ["--tmpfs", "/dev"]);
        assert_eq!(super::hide_device(std::path::Path::new("/dev/zero")), ["--dev-bind", "/dev/null", "/dev/zero"]);
    }
}

/// Developer options > Administrator access in terminals. bubblewrap sets "no
/// new privileges" for good, so sudo and doas never work inside it: with this
/// on the terminals start without it. A flag of its own: the store is already
/// borrowed while an app opens, so it can't be asked then
static TERM_ADMIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// At start, and when the switch changes
pub fn set_term_admin(on: bool) {
    TERM_ADMIN.store(on, Ordering::Relaxed);
}

fn admin_terminal(app: &str) -> bool {
    TERM_ADMIN.load(Ordering::Relaxed) && crate::linux_apps::command_line(app)
}

/// The switch changed: a terminal keeps the rights it started with, so the
/// open ones close
pub fn close_terminals() {
    let mut open: Vec<String> = app_pids().into_iter().map(|(a, _)| a).filter(|a| crate::linux_apps::command_line(a)).collect();
    open.sort();
    open.dedup();
    for a in open {
        kill_app(&a);
    }
}

fn spawn_app(app: &str, prog: &str, args: &[String], socket: &str) {
    let boxed = if admin_terminal(app) {
        eprintln!("wayland: {app} starts outside the sandbox (administrator access in terminals)");
        None
    } else if app.starts_with("linux.") {
        // camera and microphone only for the apps allowed in their Store page
        sandbox_args("").map(|mut a| {
            a.extend(own_home(app));
            a.extend(denied_devices(!crate::perms::allowed(app, "cam"), !crate::perms::allowed(app, "mic")));
            if !crate::perms::allowed(app, "net") {
                a.push("--unshare-net".into());
            }
            a
        })
    } else if app == "browser" {
        sandbox_args("cheip-web").map(|mut a| {
            if !crate::perms::allowed("browser", "net") {
                a.push("--unshare-net".into());
            }
            a
        })
    } else {
        None
    };
    let mut c = match &boxed {
        Some(b) => {
            let mut c = app_command("bwrap");
            c.args(b).arg("--").arg(prog);
            c
        }
        None => app_command(prog),
    };
    crate::usage_read::own_group(&mut c, app);
    c.args(args);
    c.env("WAYLAND_DISPLAY", &socket)
        .env("XDG_SESSION_TYPE", "wayland")
        .env("GDK_BACKEND", "wayland")
        .env("MOZ_ENABLE_WAYLAND", "1")
        .env("XDG_RUNTIME_DIR", std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/run/user/0".into()))
        // No LIBGL_ALWAYS_SOFTWARE / MOZ_WEBRENDER: with them Firefox
        // 153 segfaults at start on the phone (tested 01/12); without
        // them it runs and draws into shm buffers
        .env_remove("DISPLAY")
        // GTK apps (Linux apps): GL drawing when the shell takes GPU buffers
        // (below), the shell keyboard as input method, no accessibility bus,
        // phone look
        .env("GTK_IM_MODULE", "wayland")
        .env("GTK_A11Y", "none")
        .env("NO_AT_BRIDGE", "1")
        .env("ADW_DISABLE_PORTAL", "1")
        // the other toolkits: Wayland, no title bar of their own, the phone
        // layout of the KDE apps
        .env("QT_QPA_PLATFORM", "wayland")
        .env("QT_WAYLAND_DISABLE_WINDOWDECORATION", "1")
        .env("QT_QUICK_CONTROLS_MOBILE", "1")
        .env("SDL_VIDEODRIVER", "wayland")
        .env("SDL_VIDEO_DRIVER", "wayland")
        .env("ELECTRON_OZONE_PLATFORM_HINT", "wayland")
        .env("SAL_USE_VCLPLUGIN", "gtk3")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null());
    // Cheip Web picks its renderer itself (CPU by default, the GPU when its
    // "Faster scrolling (GPU)" option is on and the shell imports GPU
    // buffers): forcing cairo here made that option do nothing but a slow
    // read-back of every page tile
    if app == "browser" {
        c.env("CHEIP_WL_GPU", if GPU_IMPORT.load(Ordering::Relaxed) { "1" } else { "0" });
        // a tablet: the pages sites make for computers (the shell draws tabs on top)
        c.env("CHEIP_WEB_DESK", if crate::system::TABLET.load(Ordering::Relaxed) { "1" } else { "0" });
        if BROWSER_STANDBY.swap(false, Ordering::Relaxed) {
            c.env("CHEIP_WEB_STANDBY", "1");
        }
    } else if GPU_IMPORT.load(Ordering::Relaxed) {
        // Linux apps (GTK 4) draw with GL like the browser does: scrolling,
        // menus and animations on the GPU instead of the 1.2 GHz CPU, the
        // buffers handed over without a copy. No Vulkan on the Adreno 305
        c.env("GDK_DISABLE", "vulkan").env("GSK_RENDERER", "gl").env("CHEIP_WL_GPU", "1");
    } else {
        c.env("GSK_RENDERER", "cairo").env("GDK_DISABLE", "gl,vulkan").env("QT_QUICK_BACKEND", "software");
    }
    // A Cheip app of its own draws through the compositor: the shell's own
    // screen settings (SLINT_BACKEND=linuxkms...) made it quit at once, which
    // is why the Calculator package never opened on the phone
    if packaged(app) {
        c.env_remove("SLINT_BACKEND").env_remove("SLINT_SCALE_FACTOR").env_remove("SLINT_KMS_ROTATION").env_remove("CHEIP_RENDERER");
    }
    // open and save with the Cheip OS picker (system/portal), not GTK's own
    // desktop dialog; only when the portal is there, else GTK's dialog stays
    if app != "browser" && std::path::Path::new("/usr/share/xdg-desktop-portal/portals/cheip.portal").exists() && std::path::Path::new("/usr/libexec/xdg-desktop-portal").exists() {
        c.env("GDK_DEBUG", "portals").env("XDG_CURRENT_DESKTOP", "cheip");
    }
    // stderr in /run, to see why an app closed
    match std::fs::File::create(app_log(app)) {
        Ok(f) => { c.stderr(f); }
        Err(_) => { c.stderr(std::process::Stdio::null()); }
    }
    // own process group, so a low-memory close takes every process
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    match c.spawn() {
        Ok(mut child) => {
            PIDS.lock().unwrap_or_else(|e| e.into_inner()).push((app.to_string(), child.id()));
            // An app that dies at start must not leave "Opening…" on
            // screen: back to the home, after a few seconds
            let app_s = app.to_string();
            std::thread::spawn(move || {
                let t = std::time::Instant::now();
                let quick = match child.wait() {
                    Ok(_) => t.elapsed() < std::time::Duration::from_secs(30),
                    Err(_) => false,
                };
                forget_ended(child.id());
                if quick {
                    eprintln!("wayland: {app_s} closed at start");
                    let _ = slint::invoke_from_event_loop(move || {
                        let Some(ui) = crate::controller::ui_handle() else { return };
                        let g = ui.global::<Shell>();
                        let no_window = WL.with(|w| !w.borrow().windows.contains_key(&app_s));
                        if no_window && packaged(&app_s) {
                            // a Cheip app of its own that did not open: say
                            // why (the last line it wrote) and use the copy
                            // inside the shell from now on
                            let why = std::fs::read_to_string(app_log(&app_s)).ok().and_then(|t| t.lines().rev().find(|l| !l.trim().is_empty()).map(|l| l.chars().take(110).collect::<String>())).unwrap_or_default();
                            eprintln!("wayland: packaged {app_s} failed: {why}");
                            if let Ok(mut f) = FAILED.lock() {
                                f.push(app_s.clone());
                            }
                            if g.get_app_open() && g.get_app_id().as_str() == app_s {
                                g.set_wl_app(false);
                                crate::controller::toast(&ui, &format!("Opened the built-in copy. {why}"));
                            }
                            return;
                        }
                        if no_window && g.get_app_open() && g.get_app_id().as_str() == app_s && !crate::ctl_ps2::ended(&ui) {
                            g.invoke_close_app();
                        }
                    });
                }
            });
        }
        Err(e) => {
            eprintln!("wayland: {prog}: {e}");
        }
    }
}

/// Close an outside app for real (from the recent apps): its processes are
/// ended and its memory given back at once
static BG_GEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// An outside app in the background is paused (no CPU at all, no battery);
/// it goes on exactly where it was when shown again
pub fn pause_app(app: &str, stop: bool) {
    let pids: Vec<u32> = PIDS.lock().map(|p| p.iter().filter(|(a, _)| a == app).map(|(_, pid)| *pid).collect()).unwrap_or_default();
    for pid in pids {
        let sig = if stop { "-STOP" } else { "-CONT" };
        // the whole group: the browser's web and network processes too
        let _ = std::process::Command::new("kill").args([sig, &format!("-{pid}")]).status();
    }
}

/// The apps with a process of their own and their process group
pub fn app_pids() -> Vec<(String, u32)> {
    PIDS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The program itself is asked to end, so it can save; not the sandbox
/// around it, which takes the program down with it at once
pub fn ask_to_quit(app: &str) {
    let groups: Vec<i32> = app_pids().iter().filter(|(a, _)| a == app).map(|(_, p)| *p as i32).collect();
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
        if groups.contains(&unsafe { libc::getpgid(pid) }) && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() != "bwrap") {
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
    }
}

pub fn kill_app(app: &str) {
    pause_app(app, false);
    let mut pids = PIDS.lock().unwrap_or_else(|e| e.into_inner());
    pids.retain(|(a, pid)| {
        if a == app {
            let _ = std::process::Command::new("kill").args(["-TERM", &format!("-{pid}"), &pid.to_string()]).status();
            false
        } else {
            true
        }
    });
    WL.with(|w| {
        w.borrow_mut().windows.remove(app);
    });
}

/// An Android app is being opened (Android may still be starting)
/// Store work inside Android (install, update, uninstall): Android must stay
/// awake meanwhile. A frozen Android answered nothing, an uninstall looked
/// done and the app came back (Aegis, 04/12)
static ANDROID_WORK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub struct AndroidWork;

impl AndroidWork {
    pub fn begin() -> AndroidWork {
        ANDROID_WORK.fetch_add(1, Ordering::SeqCst);
        AndroidWork
    }
}

impl Drop for AndroidWork {
    fn drop(&mut self) {
        ANDROID_WORK.fetch_sub(1, Ordering::SeqCst);
    }
}

pub fn android_pending() -> bool {
    if ANDROID_WORK.load(Ordering::SeqCst) > 0 {
        return true;
    }
    // at most 8 minutes (a cold start takes about 4): a launch that never
    // ends keeps nothing awake
    WAITING.with_pending(|p| p.is_some()) && WAITING_SINCE.lock().map(|t| t.map(|t| t.elapsed().as_secs() < 480).unwrap_or(false)).unwrap_or(false)
}

static WAITING_SINCE: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// Close Android apps for real; with no Android app left, Android sleeps
/// (frozen: its memory can go to swap, it is back in a second). It is never
/// shut down from here: a cold start takes two to three minutes, and 0.5.8
/// shut it down while it was still starting
pub fn stop_android_apps(pkgs: Vec<String>, sleep_android: bool) {
    std::thread::spawn(move || {
        for p in &pkgs {
            crate::system::helper(&["android", "force-stop", p]);
        }
        if sleep_android && !android_pending() && android_session() {
            android_sleep_empty();
        }
    });
}

/// The app on screen was left: paused, and closed three minutes later. An app
/// kept awake in Settings > Battery (music, a download) goes on playing in the
/// background
fn pause_in_background(app: String) {
    fn on_screen(app: &str) -> bool {
        WL.with(|w| {
            let w = w.borrow();
            w.shown.is_some() && (w.windows.get(app).copied() == w.shown || w.second.as_ref().is_some_and(|s| s.app == app))
        })
    }
    if on_screen(&app) || crate::controller::standby_kept().contains(&app) {
        return;
    }
    // paused, a download stopped too and the server hung up: a game of 1.9 GB
    // ended at 800 MB. It is looked at again until the last one is in
    if app == "browser" && crate::ctl_browser::downloading() {
        slint::Timer::single_shot(std::time::Duration::from_secs(10), move || pause_in_background(app));
        return;
    }
    pause_app(&app, true);
    // three minutes in the background: closed, its memory back. Where
    // there is plenty of it the app stays as it was left (paused, it
    // costs nothing else): closing it would lose what was not saved
    let gen = BG_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(180));
        let plenty = if crate::ctl_mem::roomy() { 300 } else { 700 };
        while mem_available_mb() > plenty && BG_GEN.load(std::sync::atomic::Ordering::Relaxed) == gen {
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
        let _ = slint::invoke_from_event_loop(move || {
            if !on_screen(&app) && BG_GEN.load(std::sync::atomic::Ordering::Relaxed) == gen {
                eprintln!("wayland: {app} closed after a while in the background");
                pause_app(&app, false);
                kill_app(&app);
                crate::ctl_mem::mark_killed(&app);
            }
        });
    });
}

/// No Android app on the screen any more: a little later all of it sleeps
fn android_left() {
    // 8 seconds out of Android (no app of it on screen, none being
    // opened, none kept awake): Android freezes, no CPU and its memory
    // free to go to swap. It never did before: Android kept running
    // behind the browser and the native apps (04/12)
    WL.with(|w| w.borrow_mut().android_shown = false);
    ANDROID_SHOWN.store(false, Ordering::Relaxed);
    let kept = crate::controller::kept_android();
    // its apps stop first: each one held its own graphics buffers, and a
    // frozen Android still held 120 MB of graphics memory, the shell ran
    // out and the home lost its icons (04/12)
    let apps = crate::controller::other_android_apps("");
    std::thread::spawn(move || {
        // 8 s: back in time for a quick switch, out of the way of the
        // app in front (it shared the 738 MB with a busy Android, 04/12)
        std::thread::sleep(std::time::Duration::from_secs(8));
        after_the_music(|| !ANDROID_SHOWN.load(Ordering::Relaxed));
        if !ANDROID_SHOWN.load(Ordering::Relaxed) && !android_pending() && android_session() && !ANDROID_FROZEN.load(Ordering::Relaxed) {
            // the apps stay (frozen with Android, back as they were) unless
            // graphics memory is short: then they stop and free it
            let short = gpu_free_mb().map(|f| f < 40).unwrap_or(true);
            let apps = if short { apps } else { Vec::new() };
            for p in &apps {
                crate::system::helper(&["android", "force-stop", p]);
            }
            let _ = slint::invoke_from_event_loop(move || {
                for p in &apps {
                    crate::ctl_mem::mark_killed(p);
                }
            });
            if !kept {
                eprintln!("android: nothing on screen for 8 s, Android frozen");
                android_sleep_empty();
            }
        }
    });
}

/// The app window closed or went to the background
pub fn hide(ui: &AppWindow) {
    let g = ui.global::<Shell>();
    if !g.get_wl_app() {
        return;
    }
    end_pair(true);
    // the app that goes to the background (Android: the whole of Android
    // sleeps a little later, below)
    let android_left = WL.with(|w| w.borrow().shown.is_some() && w.borrow().android_shown);
    let gone: Option<String> = WL.with(|w| {
        let w = w.borrow();
        let id = w.shown?;
        if w.android_shown {
            return None;
        }
        w.windows.iter().find(|(_, v)| **v == id).map(|(k, _)| k.clone())
    });
    if android_left {
        self::android_left();
    }
    // The state is taken while an app opens or closes, which is when this
    // runs: which apps are kept awake is asked right after. Asked here, the
    // answer was none, and the music of a kept app stopped on leaving it
    if let Some(app) = gone {
        slint::Timer::single_shot(std::time::Duration::ZERO, move || pause_in_background(app));
    }
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(2));
        trim_background_apps();
    });
    WL.with(|w| w.borrow_mut().shown = None);
    send(ToWl::Show(None));
    g.set_wl_kb(false);
    g.set_wl_has_frame(false);
    g.set_wl_frame(Image::default());
    for t in gpu::clear() {
        send(ToWl::Release(t));
    }
    g.set_wl_layers(slint::ModelRc::default());
    g.set_wl_scene(false);
    SCENE.with(|sc| {
        let mut guard = sc.borrow_mut();
        let sc = &mut *guard;
        let mut all: Vec<_> = sc.cur.drain().map(|(_, v)| v.1).collect();
        all.extend(sc.retire.drain(..));
        all.extend(sc.old.drain(..));
        for t in all.into_iter().flatten() {
            send(ToWl::Release(gpu::drop_tex(t)));
        }
        for (_, t) in sc.shm.drain() {
            gpu::free_shm(t);
        }
        sc.shown.clear();
    });
    // a frame given but never drawn must not hold the app back
    if PRESENT_PENDING.with(|p| p.replace(false)) {
        presented();
    }
}

/// Edit bar for the outside app: Ctrl+A, X, C, V; true if taken
pub fn edit(ui: &AppWindow, k: &str) -> bool {
    let g = ui.global::<Shell>();
    if !(g.get_wl_app() && g.get_app_open() && g.get_wl_kb()) {
        return false;
    }
    let code = match k {
        "a" => 30,
        "x" => 45,
        "c" => 46,
        "v" => 47,
        _ => return false,
    };
    send(ToWl::Chord(vec![29], code));
    true
}

/// A terminal: its keyboard is wanted from the start, with the keys of a computer
fn is_terminal(app: &str) -> bool {
    let id = app.to_lowercase();
    crate::linux_apps::by_id(app).is_some_and(|a| a.terminal) || ["console", "kgx", "terminal"].iter().any(|t| id.contains(t))
}

/// Ctrl and Alt wait for the key they go with: taken by it
fn waiting(kbd: &crate::Kbd) -> Vec<u32> {
    let mods = [(kbd.get_ctrl(), 29), (kbd.get_alt(), 56)].iter().filter(|m| m.0).map(|m| m.1).collect();
    kbd.set_ctrl(false);
    kbd.set_alt(false);
    mods
}

/// The key a finger holds down comes up (its row of keys may be gone by then)
fn let_go() {
    if let Some(code) = HELD.with(|h| h.take()) {
        send(ToWl::Hold(code, false));
    }
}

/// Esc, Tab, Ctrl, Alt or an arrow goes down or comes up: held as long as the
/// finger is on it, the app repeats it by itself
fn pc_key(ui: &AppWindow, k: &str, down: bool) {
    if !down {
        return let_go();
    }
    let g = ui.global::<Shell>();
    if !(g.get_wl_app() && g.get_app_open()) {
        return;
    }
    let code = match k {
        "esc" => 1,
        "tab" => 15,
        "ctrl" => 29,
        "alt" => 56,
        "up" => 103,
        "left" => 105,
        "right" => 106,
        "down" => 108,
        _ => return,
    };
    let kbd = ui.global::<crate::Kbd>();
    if code == 29 || code == 56 {
        // a game has its own use for them (Ctrl fires): a key like the others
        let game = crate::linux_apps::by_id(&g.get_app_id()).is_some_and(|a| a.category == "Games");
        if !game {
            return if code == 29 { kbd.set_ctrl(!kbd.get_ctrl()) } else { kbd.set_alt(!kbd.get_alt()) };
        }
    }
    let mods = waiting(&kbd);
    if !mods.is_empty() {
        return send(ToWl::Chord(mods, code));
    }
    let_go();
    HELD.with(|h| h.set(Some(code)));
    send(ToWl::Hold(code, true));
}

/// Keyboard keys for the outside app; true if taken
pub fn key(ui: &AppWindow, t: &str) -> bool {
    let g = ui.global::<Shell>();
    if !(g.get_wl_app() && g.get_app_open() && g.get_wl_kb()) {
        return false;
    }
    use slint::platform::Key;
    let code = |k: Key| -> String { slint::SharedString::from(k).to_string() };
    let special = if t == code(Key::Backspace) {
        Some(14)
    } else if t == "\n" || t == "\r" || t == code(Key::Return) {
        Some(28)
    } else if t == code(Key::LeftArrow) {
        Some(105)
    } else if t == code(Key::RightArrow) {
        Some(106)
    } else if t == code(Key::UpArrow) {
        Some(103)
    } else if t == code(Key::DownArrow) {
        Some(108)
    } else {
        None
    };
    let mut mods = waiting(&ui.global::<crate::Kbd>());
    let by_hand = BY_HAND.with(|h| h.get());
    send(match (special, crate::wl::one_key(t)) {
        (Some(c), _) if mods.is_empty() => ToWl::Key(c),
        (Some(c), _) => ToWl::Chord(mods, c),
        (None, Some((c, shift))) if !mods.is_empty() => {
            if shift {
                mods.push(42);
            }
            ToWl::Chord(mods, c)
        }
        // an app that never says when it wants text reads the keys themselves
        _ if by_hand && t.chars().all(|c| crate::wl::keycode(c).is_some()) => ToWl::Typed(t.to_string()),
        _ => ToWl::Text(t.to_string()),
    });
    true
}


/// App buffers as GL textures in the shell's own context (zero copy):
/// EGL_EXT_image_dma_buf_import + GL_OES_EGL_image
mod gpu {
    use std::cell::RefCell;
    use std::num::NonZeroU32;
    use std::os::fd::{AsRawFd, OwnedFd};

    pub struct Tex {
        pub tex: NonZeroU32,
        image: usize,
        token: u64,
    }

    struct Fns {
        dpy: unsafe extern "C" fn() -> usize,
        ctx: unsafe extern "C" fn() -> usize,
        create: unsafe extern "C" fn(usize, usize, u32, usize, *const i32) -> usize,
        destroy: unsafe extern "C" fn(usize, usize) -> u32,
        target: unsafe extern "C" fn(u32, usize),
        gen: unsafe extern "C" fn(i32, *mut u32),
        del: unsafe extern "C" fn(i32, *const u32),
        bind: unsafe extern "C" fn(u32, u32),
        param: unsafe extern "C" fn(u32, u32, i32),
        get: unsafe extern "C" fn(u32, *mut i32),
        active: unsafe extern "C" fn(u32),
        tex_image: unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const std::ffi::c_void),
        tex_sub_image: unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const std::ffi::c_void),
        pixel_store: unsafe extern "C" fn(u32, i32),
        get_string: unsafe extern "C" fn(u32) -> *const std::ffi::c_char,
        bind_buffer: unsafe extern "C" fn(u32, u32),
        get_error: unsafe extern "C" fn() -> u32,
    }

    fn sym(lib: &std::ffi::CStr, name: &std::ffi::CStr) -> usize {
        unsafe {
            let h = libc::dlopen(lib.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL);
            if h.is_null() {
                return 0;
            }
            libc::dlsym(h, name.as_ptr()) as usize
        }
    }

    fn fns() -> Option<&'static Fns> {
        use std::sync::OnceLock;
        static F: OnceLock<Option<Fns>> = OnceLock::new();
        F.get_or_init(|| {
            let egl = c"libEGL.so.1";
            let gles = c"libGLESv2.so.2";
            let gpa = sym(egl, c"eglGetProcAddress");
            if gpa == 0 {
                return None;
            }
            let gpa: unsafe extern "C" fn(*const std::ffi::c_char) -> usize = unsafe { std::mem::transmute(gpa) };
            let ext = |n: &std::ffi::CStr| unsafe { gpa(n.as_ptr()) };
            let gl = |n: &std::ffi::CStr| {
                let p = sym(gles, n);
                if p != 0 { p } else { ext(n) }
            };
            let v = [
                sym(egl, c"eglGetCurrentDisplay"),
                sym(egl, c"eglGetCurrentContext"),
                ext(c"eglCreateImageKHR"),
                ext(c"eglDestroyImageKHR"),
                ext(c"glEGLImageTargetTexture2DOES"),
                gl(c"glGenTextures"),
                gl(c"glDeleteTextures"),
                gl(c"glBindTexture"),
                gl(c"glTexParameteri"),
                gl(c"glGetIntegerv"),
                gl(c"glActiveTexture"),
                gl(c"glTexImage2D"),
                gl(c"glTexSubImage2D"),
                gl(c"glPixelStorei"),
                gl(c"glGetString"),
                gl(c"glBindBuffer"),
                gl(c"glGetError"),
            ];
            if v.iter().any(|p| *p == 0) {
                return None;
            }
            unsafe {
                Some(Fns {
                    dpy: std::mem::transmute(v[0]),
                    ctx: std::mem::transmute(v[1]),
                    create: std::mem::transmute(v[2]),
                    destroy: std::mem::transmute(v[3]),
                    target: std::mem::transmute(v[4]),
                    gen: std::mem::transmute(v[5]),
                    del: std::mem::transmute(v[6]),
                    bind: std::mem::transmute(v[7]),
                    param: std::mem::transmute(v[8]),
                    get: std::mem::transmute(v[9]),
                    active: std::mem::transmute(v[10]),
                    tex_image: std::mem::transmute(v[11]),
                    tex_sub_image: std::mem::transmute(v[12]),
                    pixel_store: std::mem::transmute(v[13]),
                    get_string: std::mem::transmute(v[14]),
                    bind_buffer: std::mem::transmute(v[15]),
                    get_error: std::mem::transmute(v[16]),
                })
            }
        })
        .as_ref()
    }

    pub fn available() -> bool {
        fns().is_some()
    }

    pub fn import(w: i32, h: i32, fourcc: u32, modifier: u64, fd: &OwnedFd, offset: u32, stride: u32) -> Option<Tex> {
        let f = fns()?;
        unsafe {
            // the shell's GL context stays current on the UI thread between frames
            if (f.ctx)() == 0 {
                eprintln!("wayland: no GL context to import a {w}x{h} picture into");
                return None;
            }
            let dpy = (f.dpy)();
            let mut attrs = vec![
                0x3057, w, // EGL_WIDTH
                0x3056, h, // EGL_HEIGHT
                0x3271, fourcc as i32, // EGL_LINUX_DRM_FOURCC_EXT
                0x3272, fd.as_raw_fd(), // PLANE0_FD
                0x3273, offset as i32, // PLANE0_OFFSET
                0x3274, stride as i32, // PLANE0_PITCH
            ];
            // DRM_FORMAT_MOD_INVALID: the driver's own layout, no modifier given
            if modifier != 0x00ff_ffff_ffff_ffff {
                attrs.extend_from_slice(&[0x3443, (modifier & 0xffff_ffff) as i32, 0x3444, (modifier >> 32) as i32]);
            }
            attrs.push(0x3038); // EGL_NONE
            let image = (f.create)(dpy, 0, 0x3270, 0, attrs.as_ptr()); // EGL_LINUX_DMA_BUF_EXT
            if image == 0 {
                let get = sym(c"libEGL.so.1", c"eglGetError");
                let code = if get != 0 { std::mem::transmute::<usize, unsafe extern "C" fn() -> i32>(get)() } else { 0 };
                eprintln!("wayland: EGL refused a {w}x{h} picture, {stride} bytes a row from {offset}: error {code:#x}");
                return None;
            }
            // keep the renderer's GL state as it was (Skia caches bindings)
            let mut active = 0i32;
            let mut bound = 0i32;
            (f.get)(0x84E0, &mut active); // GL_ACTIVE_TEXTURE
            (f.active)(0x84C0); // GL_TEXTURE0
            (f.get)(0x8069, &mut bound); // GL_TEXTURE_BINDING_2D
            let mut tex = 0u32;
            (f.gen)(1, &mut tex);
            (f.bind)(0x0DE1, tex);
            (f.param)(0x0DE1, 0x2801, 0x2601); // MIN_FILTER LINEAR
            (f.param)(0x0DE1, 0x2800, 0x2601); // MAG_FILTER LINEAR
            (f.param)(0x0DE1, 0x2802, 0x812F); // WRAP_S CLAMP_TO_EDGE
            (f.param)(0x0DE1, 0x2803, 0x812F); // WRAP_T
            (f.target)(0x0DE1, image);
            (f.bind)(0x0DE1, bound as u32);
            (f.active)(active as u32);
            let Some(tex) = NonZeroU32::new(tex) else {
                eprintln!("wayland: no texture for a {w}x{h} picture");
                (f.destroy)(dpy, image);
                return None;
            };
            Some(Tex { tex, image, token: 0 })
        }
    }

    /// A texture the shell owns for a shared memory surface: created once,
    /// then only the damaged rows are uploaded into it
    pub struct ShmTex {
        pub tex: NonZeroU32,
        pub w: i32,
        pub h: i32,
        /// stored as BGRA (GL_EXT_texture_format_BGRA8888): the app's
        /// ARGB8888 bytes go in as they are, no swizzle on any CPU
        bgra: bool,
    }

    /// GL_EXT_texture_format_BGRA8888 (Mesa has it on every GLES driver,
    /// freedreno included). Asked once, with the shell's context current
    fn has_bgra(f: &Fns) -> bool {
        use std::sync::OnceLock;
        static B: OnceLock<bool> = OnceLock::new();
        *B.get_or_init(|| unsafe {
            let p = (f.get_string)(0x1F03); // GL_EXTENSIONS
            !p.is_null() && std::ffi::CStr::from_ptr(p).to_string_lossy().split(' ').any(|e| e == "GL_EXT_texture_format_BGRA8888")
        })
    }

    /// Put a shared memory picture (w x h, rows of w*4 bytes, premultiplied,
    /// BGRA when `bgra`) into `tex`: whole when the texture is new or of
    /// another size or format, otherwise only the rows in `rows` (y0, y1).
    /// Whole rows go up as one block each, so no GL_UNPACK_ROW_LENGTH
    /// (GLES 2 has none). Returns None without a GL context: the caller
    /// shows the picture another way
    pub fn upload_shm(tex: Option<ShmTex>, w: i32, h: i32, bgra: bool, pixels: &[u8], rows: &[(i32, i32)]) -> Option<ShmTex> {
        let f = fns()?;
        if w <= 0 || h <= 0 || pixels.len() < (w * h * 4) as usize {
            return tex;
        }
        unsafe {
            if (f.ctx)() == 0 {
                return None;
            }
            let gl_bgra = bgra && has_bgra(f);
            // BGRA bytes with no BGRA textures: swapped here, rows only
            let swap = bgra && !gl_bgra;
            let fmt: u32 = if gl_bgra { 0x80E1 } else { 0x1908 }; // GL_BGRA_EXT : GL_RGBA
            // keep the renderer's GL state as it was (Skia caches bindings
            // and pixel store state)
            let (mut active, mut bound, mut align, mut row_len, mut pbo) = (0i32, 0i32, 4i32, 0i32, 0i32);
            (f.get)(0x84E0, &mut active); // GL_ACTIVE_TEXTURE
            (f.active)(0x84C0); // GL_TEXTURE0
            (f.get)(0x8069, &mut bound); // GL_TEXTURE_BINDING_2D
            (f.get)(0x0CF5, &mut align); // GL_UNPACK_ALIGNMENT
            // GLES 3 only: on GLES 2 these fail (GL_INVALID_ENUM, cleared
            // below) and the values stay 0, which is what we need anyway
            (f.get)(0x0CF2, &mut row_len); // GL_UNPACK_ROW_LENGTH
            (f.get)(0x88EF, &mut pbo); // GL_PIXEL_UNPACK_BUFFER_BINDING
            while (f.get_error)() != 0 {}
            if pbo != 0 {
                (f.bind_buffer)(0x88EC, 0); // GL_PIXEL_UNPACK_BUFFER
            }
            if row_len != 0 {
                (f.pixel_store)(0x0CF2, 0);
            }
            (f.pixel_store)(0x0CF5, 4);
            let reuse = tex.as_ref().filter(|t| t.w == w && t.h == h && t.bgra == gl_bgra).map(|t| t.tex);
            let fresh = reuse.is_none();
            let id = match reuse {
                Some(t) => t.get(),
                None => {
                    if let Some(old) = tex {
                        (f.del)(1, &old.tex.get());
                    }
                    let mut t = 0u32;
                    (f.gen)(1, &mut t);
                    t
                }
            };
            (f.bind)(0x0DE1, id);
            let mut tmp: Vec<u8> = Vec::new();
            let mut put = |y0: i32, y1: i32, whole: bool| {
                let bytes = &pixels[(y0 * w * 4) as usize..(y1 * w * 4) as usize];
                let data = if swap {
                    tmp.clear();
                    tmp.extend(bytes.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]));
                    tmp.as_ptr()
                } else {
                    bytes.as_ptr()
                };
                if whole {
                    (f.tex_image)(0x0DE1, 0, fmt as i32, w, h, 0, fmt, 0x1401, data as *const _); // GL_UNSIGNED_BYTE
                } else {
                    (f.tex_sub_image)(0x0DE1, 0, 0, y0, w, y1 - y0, fmt, 0x1401, data as *const _);
                }
            };
            if fresh {
                (f.param)(0x0DE1, 0x2801, 0x2601); // MIN_FILTER LINEAR
                (f.param)(0x0DE1, 0x2800, 0x2601); // MAG_FILTER LINEAR
                (f.param)(0x0DE1, 0x2802, 0x812F); // WRAP_S CLAMP_TO_EDGE
                (f.param)(0x0DE1, 0x2803, 0x812F); // WRAP_T
                put(0, h, true);
            } else {
                for &(y0, y1) in rows {
                    let (y0, y1) = (y0.clamp(0, h), y1.clamp(0, h));
                    if y1 > y0 {
                        put(y0, y1, false);
                    }
                }
            }
            (f.pixel_store)(0x0CF5, align);
            if row_len != 0 {
                (f.pixel_store)(0x0CF2, row_len);
            }
            if pbo != 0 {
                (f.bind_buffer)(0x88EC, pbo as u32);
            }
            (f.bind)(0x0DE1, bound as u32);
            (f.active)(active as u32);
            let tex = NonZeroU32::new(id)?;
            Some(ShmTex { tex, w, h, bgra: gl_bgra })
        }
    }

    pub fn free_shm(t: ShmTex) {
        if let Some(f) = fns() {
            unsafe {
                if (f.ctx)() != 0 {
                    (f.del)(1, &t.tex.get());
                }
            }
        }
    }

    impl Tex {
        pub fn set_token(&mut self, t: u64) {
            self.token = t;
        }
    }

    /// Free a texture; returns its buffer token for the app
    pub fn drop_tex(t: Tex) -> u64 {
        let k = t.token;
        free(t);
        k
    }

    fn free(t: Tex) {
        if let Some(f) = fns() {
            unsafe {
                if (f.ctx)() != 0 {
                    let id = t.tex.get();
                    (f.del)(1, &id);
                    (f.destroy)((f.dpy)(), t.image);
                }
            }
        }
    }

    thread_local! {
        static LIVE: RefCell<Vec<Tex>> = const { RefCell::new(Vec::new()) };
    }

    /// A new frame on screen; returns the buffers that can go back to the app
    pub fn push(mut t: Tex, token: u64) -> Vec<u64> {
        t.token = token;
        LIVE.with(|l| {
            let mut l = l.borrow_mut();
            l.push(t);
            let mut out = Vec::new();
            // keep the shown frame and the one before (maybe still being drawn)
            while l.len() > 2 {
                let old = l.remove(0);
                out.push(old.token);
                free(old);
            }
            out
        })
    }

    /// Window closed or hidden: all textures go
    pub fn clear() -> Vec<u64> {
        LIVE.with(|l| l.borrow_mut().drain(..).map(|t| { let k = t.token; free(t); k }).collect())
    }
}

/// Screen off: no frames for the app on screen (it stops drawing); back on: again
pub fn screen(ui: &AppWindow, on: bool) {
    let g = ui.global::<Shell>();
    if !g.get_wl_app() || !g.get_app_open() {
        return;
    }
    let shown = WL.with(|w| w.borrow().shown);
    if on {
        if shown.is_none() {
            let app = g.get_app_id().to_string();
            if let Some(id) = WL.with(|w| w.borrow().windows.get(&app).copied()) {
                WL.with(|w| w.borrow_mut().shown = Some(id));
                send(ToWl::Show(Some(id)));
            } else if WL.with(|w| w.borrow().pending.is_none()) {
                // closed while the screen was dark (standby does that after a
                // minute): its last picture stayed and answered no touch
                slint::Timer::single_shot(std::time::Duration::ZERO, || {
                    let Some(ui) = crate::controller::ui_handle() else { return };
                    let g = ui.global::<Shell>();
                    let gone = WL.with(|w| {
                        let w = w.borrow();
                        w.shown.is_none() && w.pending.is_none() && !w.windows.contains_key(g.get_app_id().as_str())
                    });
                    if gone && g.get_wl_app() && g.get_app_open() {
                        g.invoke_close_app();
                    }
                });
            }
        }
    } else if shown.is_some() {
        WL.with(|w| w.borrow_mut().shown = None);
        send(ToWl::Show(None));
    }
}


// Fingers on a Wayland app (pinch zoom in the browser, maps in Android):
// Slint follows one finger and lifts it when a second one lands, so the
// backend reports every finger here and they go to the app as they are
thread_local! {
    static HOOK_ALIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static HOOK_OWNS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static WIN0: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((0.0, 0.0)) };
    static TOUCH_TIME: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static FIRST: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
    static OFFSET: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((0.0, 0.0)) };
    // fingers down on the app, one bit per slot
    static FINGERS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    // top Y of the on-screen keyboard in logical window points
    static KB_TOP: std::cell::Cell<f32> = const { std::cell::Cell::new(f32::MAX) };
}

#[cfg_attr(not(feature = "device"), allow(dead_code))]
fn touch_hook(kind: i32, slot: i32, x: f32, y: f32, time: u32) {
    HOOK_ALIVE.with(|h| h.set(true));
    if kind == 3 {
        // both fingers of a pinch go to the app in one step (the last finger
        // up ends the ownership before this: always sent, it costs nothing)
        send(ToWl::TouchFrame);
        return;
    }
    if !(0..32).contains(&slot) {
        return;
    }
    let bit = 1u32 << slot;
    if kind == 0 && FINGERS.with(|f| f.get()) == 0 {
        // a new touch: the app owns it only if it lands on the app (the
        // TouchArea, right after this, says so)
        HOOK_OWNS.with(|h| h.set(false));
        WIN0.with(|w| w.set((x, y)));
        FIRST.with(|f| f.set(slot));
        TOUCH_TIME.with(|t| t.set(time));
        return;
    }
    if !HOOK_OWNS.with(|h| h.get()) {
        // Touch landed outside the Wayland app and above the keyboard (e.g.
        // browser toolbar or shell chrome): drop the Wayland keyboard unless
        // the user tapped the floating keyboard toggle key right above it.
        let top = KB_TOP.with(|k| k.get());
        let (_, y0) = WIN0.with(|w| w.get());
        if kind == 2 && y0 < top && y < top {
            if let Some(ui) = crate::controller::ui_handle() {
                let g = ui.global::<Shell>();
                if g.get_wl_kb() && !(g.get_wl_kb_key() && y0 >= top - 48.0) {
                    g.set_wl_kb(false);
                }
            }
        }
        return;
    }
    let (ox, oy) = OFFSET.with(|o| o.get());
    let (lx, ly) = ((x - ox) as f64, (y - oy) as f64);
    let fingers = FINGERS.with(|f| f.get());
    match kind {
        0 => {
            FINGERS.with(|f| f.set(fingers | bit));
            send_shown(|id| ToWl::Touch { id, kind: 0, slot, x: lx, y: ly, time });
        }
        1 if fingers & bit != 0 => {
            // Scrolling inside a Wayland app drops the keyboard out of the way.
            let (x0, y0) = WIN0.with(|w| w.get());
            if !BY_HAND.with(|h| h.get()) && ((x - x0).abs() > 28.0 || (y - y0).abs() > 28.0) {
                if let Some(ui) = crate::controller::ui_handle() {
                    let g = ui.global::<Shell>();
                    if g.get_wl_kb() {
                        g.set_wl_kb(false);
                    }
                }
            }
            send_shown(|id| ToWl::Touch { id, kind: 1, slot, x: lx, y: ly, time });
        }
        2 if fingers & bit != 0 => {
            FINGERS.with(|f| f.set(fingers & !bit));
            send_shown(|id| ToWl::Touch { id, kind: 2, slot, x: lx, y: ly, time });
            if fingers & !bit == 0 {
                HOOK_OWNS.with(|h| h.set(false));
            }
        }
        _ => {}
    }
}

/// Slint says a touch began on the app, at this point of it
fn touch_began(x: f32, y: f32) {
    // One of two fingers was lifted: Slint presses again with the one that
    // stays. It is down already; sent once more it was a finger that is not
    // there, and moving on with one finger went on zooming
    if HOOK_OWNS.with(|h| h.get()) && FINGERS.with(|f| f.get()) != 0 {
        return;
    }
    let (wx, wy) = WIN0.with(|w| w.get());
    OFFSET.with(|o| o.set((wx - x, wy - y)));
    let first = FIRST.with(|f| f.get());
    HOOK_OWNS.with(|h| h.set(true));
    FINGERS.with(|f| f.set(1 << first));
    send_shown(|id| ToWl::Touch { id, kind: 0, slot: first, x: x as f64, y: y as f64, time: TOUCH_TIME.with(|t| t.get()) });
}

#[cfg(test)]
mod finger_tests {
    use super::*;

    #[test]
    fn after_a_pinch_the_finger_that_stays_is_the_only_one() {
        let fingers = || FINGERS.with(|f| f.get());
        for (lifted, stays) in [(0, 1), (1, 0)] {
            // the app sits 28 points down the window
            touch_hook(0, 0, 100.0, 228.0, 1);
            touch_began(100.0, 200.0);
            touch_hook(0, 1, 200.0, 328.0, 2);
            assert_eq!(fingers(), 0b11);
            touch_hook(2, lifted, 100.0, 228.0, 3);
            // Slint presses again with the finger that stays
            touch_began(200.0, 300.0);
            assert_eq!(fingers(), 1 << stays);
            assert_eq!(OFFSET.with(|o| o.get()), (0.0, 28.0));
            touch_hook(1, stays, 210.0, 338.0, 4);
            touch_hook(2, stays, 210.0, 338.0, 5);
            assert_eq!(fingers(), 0);
            assert!(!HOOK_OWNS.with(|h| h.get()));
        }
        // the next touch is a new one
        touch_hook(0, 0, 50.0, 78.0, 6);
        touch_began(50.0, 50.0);
        assert_eq!(fingers(), 1);
        touch_hook(2, 0, 50.0, 78.0, 7);
    }
}

/// The app on the screen asked for the screen to stay on (a film, a game)
pub fn keeps_screen_on() -> bool {
    wl::KEEP_ON.load(Ordering::Relaxed)
}

/// The screen is off (standby): background work that only serves the screen waits
pub fn standby() -> bool {
    SCREEN_OFF.load(Ordering::Relaxed)
}

#[cfg(test)]
mod scale_tests {
    #[test]
    fn apps_are_as_sharp_as_the_shell() {
        let f = super::app_scale_for;
        assert_eq!([f(1.0, true), f(2.0, true), f(3.0, true), f(4.0, true), f(5.0, true)], [2, 2, 3, 4, 4]);
        assert_eq!(f(4.0, false), 3);
    }
}
