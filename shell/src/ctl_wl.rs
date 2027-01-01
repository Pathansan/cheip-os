//! Outside apps in the shell: the compositor thread (wl.rs) on one side, the
//! app window on the other. For now one app: the browser (Cheip Web), opened in
//! place of the built-in reader when it is installed. Android apps come in
//! the same way, through Cheip Bridge (bridge.rs).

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
    /// launched, window not there yet
    pending: Option<String>,
    shown: Option<u32>,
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

/// The shell shows app GPU buffers as textures: told to the browser
/// (CHEIP_WL_GPU=1), which may then draw with the GPU
static GPU_IMPORT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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
/// forked copy, root's until exec (checked on the 636: 300 never took)
pub fn app_command(prog: &str) -> std::process::Command {
    let mut c = std::process::Command::new("/bin/sh");
    c.arg("-c")
        .arg(format!("echo {APP_OOM_SCORE_ADJ} > /proc/self/oom_score_adj 2>/dev/null; exec \"$@\""))
        .arg("sh")
        .arg(prog);
    c
}

/// Open a web page in the browser: Cheip Web is one instance, a second
/// start hands the address to the open window
pub fn open_url(ui: &AppWindow, url: &str) {
    let Some(prog) = program("browser") else { return };
    let socket = WL.with(|w| w.borrow().handle.as_ref().map(|h| h.socket.clone()));
    let Some(socket) = socket else { return };
    let running = WL.with(|w| w.borrow().windows.contains_key("browser"));
    let _ = app_command(prog)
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

pub fn start(ui: &AppWindow) {
    let weak = ui.as_weak();
    let h = wl::start(move |ev| {
        let weak = weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                on_event(&ui, ev);
            }
        });
    });
    match &h {
        Some(h) => eprintln!("wayland: apps connect to {}", h.socket),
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
            if matches!(state, slint::RenderingState::AfterRendering) && PRESENT_PENDING.with(|p| p.replace(false)) {
                presented();
            }
        })
        .is_ok();
    PACED.store(installed, Ordering::Relaxed);
    WL.with(|w| w.borrow_mut().handle = h);
    // Nothing starts on its own (0.6.34): the browser kept ready in standby
    // held 400 MB with nothing open. An app starts when you open it
    let g = ui.global::<Shell>();
    #[cfg(feature = "device")]
    i_slint_backend_linuxkms::set_steady_hook(|kind, slot, x, y| match crate::controller::ui_handle() {
        Some(ui) => crate::ctl_tiles::steady(&ui, kind, slot, x, y),
        None => y,
    });
    i_slint_backend_linuxkms::set_touch_hook(touch_hook);
    g.on_wl_touch(|kind, slot, x, y| {
        if kind == 2 {
            LAST_TAP.with(|t| t.set(Some(std::time::Instant::now())));
            // a field that already had the focus before the tap (a terminal
            // like Console: its text input is on from the start): the tap
            // opens the keyboard (05/12)
            let term = crate::controller::ui_handle().map(|ui| {
                let id = ui.global::<Shell>().get_app_id().to_lowercase();
                ["console", "kgx", "terminal", "term"].iter().any(|t| id.contains(t))
            }).unwrap_or(false);
            if KB_WANT.with(|k| k.get()) || term {
                if let Some(ui) = crate::controller::ui_handle() {
                    let g = ui.global::<Shell>();
                    if g.get_wl_app() && g.get_app_open() && !g.get_wl_kb() {
                        g.set_wl_kb(true);
                    }
                }
            }
        }
        if HOOK_ALIVE.with(|h| h.get()) {
            // every finger comes from the hook: the TouchArea only says that
            // a touch began on the app, and where the app sits on screen
            if let (0, Some(first)) = (kind, new_touch(x as f32, y as f32)) {
                send_shown(|id| ToWl::Touch { id, kind: 0, slot: first, x: x as f64, y: y as f64, time: TOUCH_TIME.with(|t| t.get()) });
            }
            return;
        }
        send_shown(|id| ToWl::Touch { id, kind: kind as u8, slot, x: x as f64, y: y as f64, time: crate::wl::now_ms() });
        send(ToWl::TouchFrame);
    });
    g.on_wl_back(|| {
        // A browser: Alt+Left. An Android app: Escape, which Cheip Bridge
        // hands on as Android's own back
        let android = shown_app().is_some_and(|a| crate::bridge::is(&a));
        send_shown(|_| if android { ToWl::Key(1) } else { ToWl::Chord(vec![56], 105) });
    });
    g.on_wl_size(|w, h| {
        crate::bridge::SIZE.store((w.round() as u32) << 16 | (h.round() as u32 & 0xffff), Ordering::Relaxed);
        send(ToWl::Size { w: w.round() as i32, h: h.round() as i32 });
    });
    g.on_kb_top(|y| {
        KB_TOP.with(|k| k.set(y));
        #[cfg(feature = "device")]
        i_slint_backend_linuxkms::set_kb_top(y);
    });
    g.on_wl_pip(|w, h| send(ToWl::Pip { w: w.round() as i32, h: h.round() as i32 }));
    g.on_pip_open(|x, y, size| {
        if let Some((ui, app)) = crate::controller::ui_handle().zip(shown_app()) {
            ui.global::<Shell>().invoke_open_app(app.into(), x, y, size);
        }
    });
    // closed like from the recent apps: an app kept awake would play on, unseen
    g.on_pip_close(|| {
        if let Some((ui, app)) = crate::controller::ui_handle().zip(shown_app()) {
            ui.global::<Shell>().invoke_close_recent(app.into());
            pip_end(&ui);
        }
    });
}

fn shown_app() -> Option<String> {
    WL.with(|w| {
        let w = w.borrow();
        w.windows.iter().find(|(_, id)| Some(**id) == w.shown).map(|(app, _)| app.clone())
    })
}

fn send(m: ToWl) {
    WL.with(|w| {
        if let Some(h) = &w.borrow().handle {
            let _ = h.tx.send(m);
        }
    });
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
        ToUi::Opened { id, app_id, .. } => {
            let mut show = false;
            WL.with(|w| {
                let mut w = w.borrow_mut();
                // which shell app this window belongs to
                let lower = app_id.to_lowercase();
                let app = APPS
                    .iter()
                    .find(|(_, _, a)| lower.contains(a))
                    .map(|(s, _, _)| s.to_string())
                    .or_else(|| crate::bridge::matches_app_id(&lower))
                    // some keep the engine's own name (NewPipe): the one being opened
                    .or_else(|| w.pending.clone().filter(|p| lower == "android-translation-layer" && crate::bridge::is(p)))
                    .or_else(|| crate::linux_apps::matches_app_id(&lower))
                    // a window with no app_id while the browser was started
                    // in the background is the browser, not the app being
                    // opened (0.5.6: K-9 Mail showed the browser)
                    .or_else(|| if lower.is_empty() { PRELOAD.lock().ok().and_then(|mut p| p.take()).map(|a| a.to_string()) } else { None })
                    .or_else(|| w.pending.clone().filter(|p| lower.is_empty() || !p.contains('.') || lower.contains(&p.to_lowercase())));
                if let Some(app) = app {
                    if !w.windows.contains_key(&app) {
                        w.windows.insert(app.clone(), id);
                    }
                    if w.pending.as_deref() == Some(app.as_str()) {
                        w.pending = None;
                    }
                    if g.get_app_open() && g.get_app_id().as_str() == app {
                        w.shown = Some(id);
                        show = true;
                    }
                }
            });
            if show {
                send(ToWl::Show(Some(id)));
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
            let visible = shown == Some(id) && (g.get_app_open() || g.get_pip());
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
        ToUi::Full(on) => full_screen(ui, on && g.get_app_open()),
        // a text field in the app got focus: the keyboard opens by itself
        // Only after a tap in the app: a page that puts the cursor in a field
        // by itself (YouTube, search pages) opened the keyboard over half the
        // screen as soon as the browser opened (04/12)
        ToUi::Keyboard(on) => {
            KB_WANT.with(|k| k.set(on));
            let tapped = LAST_TAP.with(|t| t.get().map(|t| t.elapsed() < std::time::Duration::from_millis(3000)).unwrap_or(false));
            if g.get_wl_app() && g.get_app_open() && (!on || tapped) {
                g.set_wl_kb(on);
            }
        }
        ToUi::Frame { id, buf } => {
            let shown = WL.with(|x| x.borrow().shown);
            let visible = shown == Some(id) && (g.get_app_open() || g.get_pip());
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
                if w.shown == Some(id) {
                    w.shown = None;
                    was_shown = true;
                }
            });
            if was_shown {
                g.set_wl_has_frame(false);
                if g.get_pip() {
                    pip_end(ui);
                } else if g.get_app_open() && !crate::ctl_retro::ended(ui) {
                    g.invoke_close_app();
                }
            }
        }
    }
}

/// The shell opens `app`: show its window, start it if it isn't running
pub fn open(ui: &AppWindow, app: &str) {
    let g = ui.global::<Shell>();
    if crate::ctl_retro::takes(ui, app) {
        return;
    }
    if app == "browser" {
        crate::ctl_browser::connect();
        crate::ctl_browser::wake();
    }
    // a Linux app from the Store: its desktop file says how to start it
    let linux = if crate::bridge::is(app) { crate::bridge::command(app) } else if app.starts_with("linux.") { crate::linux_apps::command(app) } else { None };
    let prog = if linux.is_some() { Some("") } else { program(app) };
    let Some(prog) = prog else {
        // a system app: the outside app (if one was shown) goes to the background
        hide(ui);
        g.set_wl_app(false);
        return;
    };
    // the small window's app comes back to the whole screen, or leaves it to
    // another
    if g.get_pip() {
        if WL.with(|w| w.borrow().windows.get(app).copied() == w.borrow().shown) {
            g.set_pip(false);
        } else {
            pip_end(ui);
        }
    }
    g.set_wl_app(true);
    g.set_wl_has_frame(false);
    g.set_wl_status(if crate::bridge::first_start(app) { crate::i18n::tr("Getting it ready. Only the first time takes this long").into() } else { "Opening…".into() });
    g.set_wl_kb(false);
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
            match &linux {
                Some(argv) => spawn_app(app, &argv[0], &[&argv[1..], &crate::ctl_retro::args(app)].concat(), &socket),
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
}

/// The screen is off (locked): nothing new starts
static SCREEN_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// What the screen going off paused, given back when it comes on
static STANDBY_PAUSED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Screen off: every app with a process of its own stops (no CPU, no
/// battery) except the ones kept awake in Settings > Battery. Calls and messages live in the
/// shell and keep working. All of it is back the moment the screen is on
pub fn standby_enter(keep: &[String]) {
    SCREEN_OFF.store(true, Ordering::Relaxed);
    let apps: Vec<String> = {
        let p = PIDS.lock().unwrap_or_else(|e| e.into_inner());
        let mut v: Vec<String> = p.iter().map(|(a, _)| a.clone()).collect();
        v.dedup();
        v
    };
    let mut paused = STANDBY_PAUSED.lock().unwrap_or_else(|e| e.into_inner());
    for a in apps {
        if keep.contains(&a) || paused.contains(&a) {
            continue;
        }
        pause_app(&a, true);
        paused.push(a);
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
        if shown_app.as_deref() == Some(a.as_str()) {
            pause_app(&a, false);
        }
    }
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
    let (keep, close): (Vec<_>, Vec<_>) = pids.drain(..).partition(|(app, _)| Some(app) == shown.as_ref());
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

/// The user's home, and the folder a Store app has in its place
fn homes(app: &str) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
    let name: String = app.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).collect();
    let own = home.join(".local/share/cheip-apps").join(name);
    Some((home, own))
}

/// A removed app's own home goes with it (settings, logins, caches)
pub fn forget_home(app: &str) {
    if let Some((_, own)) = homes(app) {
        let _ = std::fs::remove_dir_all(own);
    }
}

/// The user's own folders, which every Store app sees
const SHARED: [&str; 6] = ["Documents", "Downloads", "Pictures", "Music", "Videos", "Movies"];

/// Where a file that a Store app speaks of is for us (own_home)
pub fn app_file(app: &str, path: &std::path::Path) -> std::path::PathBuf {
    let own = homes(app).and_then(|(home, own)| {
        let rest = path.strip_prefix(home).ok().filter(|r| !SHARED.iter().any(|d| r.starts_with(d)))?;
        Some(own.join(rest))
    });
    // without a sandbox an app has the user's home itself
    own.filter(|p| p.exists()).unwrap_or_else(|| path.to_path_buf())
}

/// A home of its own for a Store app, as on Android: the app's files
/// (settings, logins, caches) live in ~/.local/share/cheip-apps/<app> and
/// that folder is its whole home. It does not see the files of any other
/// app. The user's own folders (Documents, Downloads, Pictures, Music,
/// Videos) are shared by all, and the look of the system (GTK settings,
/// fonts) is readable
fn own_home(app: &str) -> Vec<String> {
    let Some((home, own)) = homes(app) else { return Vec::new() };
    // (with .local/share in it: Cheip Bridge's engine makes its folder there
    // and stops when that one is missing)
    if std::fs::create_dir_all(own.join(".local/share")).is_err() {
        return Vec::new();
    }
    let p = |x: &std::path::Path| x.to_string_lossy().to_string();
    let mut a = vec!["--bind".to_string(), p(&own), p(&home)];
    for d in SHARED {
        if home.join(d).is_dir() {
            a.extend(["--bind".to_string(), p(&home.join(d)), p(&home.join(d))]);
        }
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
    if cam {
        for e in std::fs::read_dir("/dev").into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.starts_with("video") || n.starts_with("media") || n.starts_with("v4l-subdev") {
                deny(e.path());
            }
        }
    }
    if mic {
        for e in std::fs::read_dir("/dev/snd").into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.starts_with("pcm") && n.ends_with('c') {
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
    fn a_folder_in_dev_is_not_a_device() {
        assert_eq!(super::hide_device(std::path::Path::new("/dev")), ["--tmpfs", "/dev"]);
        assert_eq!(super::hide_device(std::path::Path::new("/dev/zero")), ["--dev-bind", "/dev/null", "/dev/zero"]);
    }
}

fn spawn_app(app: &str, prog: &str, args: &[String], socket: &str) {
    let boxed = if app.starts_with("linux.") {
        // camera and microphone only for the apps allowed in their Store page
        sandbox_args("").map(|mut a| {
            a.extend(own_home(app));
            a.extend(crate::bridge::binds(app));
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
        c.env("GSK_RENDERER", "cairo").env("GDK_DISABLE", "gl,vulkan");
    }
    if crate::bridge::is(app) {
        // the whole screen for the app: no title bar of a computer, Back is the
        // phone's own (on_wl_back). Drawn by the CPU: through GL the icons
        // came out as noise and an app took 130 MB more (both measured by
        // zortald, #357); a game still has the GPU
        c.env("ATL_DISABLE_WINDOW_DECORATIONS", "1").env("ATL_NAVIGATION", "buttons").env("GSK_RENDERER", "cairo");
        // in the phone's language (Ydnerr, #579)
        c.env("ATL_APP_LANGUAGE", crate::i18n::current());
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
            crate::bridge::watch_store(app);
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
                                crate::controller::toast(&ui, &crate::i18n::trf("Opened the built-in copy. %1", &[&why]));
                            }
                            return;
                        }
                        if no_window && g.get_app_open() && g.get_app_id().as_str() == app_s {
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
fn pause_app(app: &str, stop: bool) {
    crate::ctl_mpris::paused(app, stop);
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

/// The app on screen was left: paused, and closed three minutes later. An app
/// kept awake in Settings > Battery (music, a download) goes on playing in the
/// background
fn pause_in_background(app: String) {
    fn on_screen(app: &str) -> bool {
        WL.with(|w| {
            let w = w.borrow();
            w.shown.is_some() && w.windows.get(app).copied() == w.shown
        })
    }
    if on_screen(&app) || crate::controller::standby_kept().contains(&app) {
        return;
    }
    // a player puts the sound card down first: stopped with it in its hands, it would keep
    // every other app silent
    let player = crate::ctl_mpris::quiet(|a| a == app);
    if !player {
        pause_app(&app, true);
    }
    // three minutes in the background: closed, its memory back
    let gen = BG_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    std::thread::spawn(move || {
        if player {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let app = app.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if !on_screen(&app) {
                    pause_app(&app, true);
                }
            });
        }
        std::thread::sleep(std::time::Duration::from_secs(180));
        let _ = slint::invoke_from_event_loop(move || {
            if !on_screen(&app) && BG_GEN.load(std::sync::atomic::Ordering::Relaxed) == gen {
                eprintln!("wayland: {app} closed after 3 minutes in the background");
                pause_app(&app, false);
                kill_app(&app);
                crate::ctl_mem::mark_killed(&app);
            }
        });
    });
}

/// The app on screen takes all of it, for a video, or gives it back: no status
/// bar, and the phone on its side
fn full_screen(ui: &AppWindow, on: bool) {
    let g = ui.global::<Shell>();
    if g.get_wl_full() != on {
        g.set_wl_full(on);
        crate::ctl_rotate::full_screen(ui, on);
    }
}

/// The app window closed or went to the background. A video goes on in a
/// small window
pub fn hide(ui: &AppWindow) {
    let g = ui.global::<Shell>();
    if !g.get_wl_app() || g.get_pip() {
        return;
    }
    full_screen(ui, false);
    if g.get_wl_scene() && crate::wl::AWAKE.load(Ordering::Relaxed) {
        g.set_pip(true);
        return;
    }
    put_away(ui);
}

/// The small window goes, and its app to the background
fn pip_end(ui: &AppWindow) {
    ui.global::<Shell>().set_pip(false);
    put_away(ui);
}

fn put_away(ui: &AppWindow) {
    let g = ui.global::<Shell>();
    // the app that goes to the background
    let gone: Option<String> = WL.with(|w| {
        let w = w.borrow();
        let id = w.shown?;
        w.windows.iter().find(|(_, v)| **v == id).map(|(k, _)| k.clone())
    });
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

/// Keyboard keys for the outside app; true if taken
pub fn key(ui: &AppWindow, t: &str) -> bool {
    let g = ui.global::<Shell>();
    if !(g.get_wl_app() && g.get_app_open() && g.get_wl_kb()) {
        return false;
    }
    use slint::platform::Key;
    let code = |k: Key| -> String { slint::SharedString::from(k).to_string() };
    let m = if t == code(Key::Backspace) {
        ToWl::Key(14)
    } else if t == "\n" || t == "\r" || t == code(Key::Return) {
        ToWl::Key(28)
    } else if t == code(Key::LeftArrow) {
        ToWl::Key(105)
    } else if t == code(Key::RightArrow) {
        ToWl::Key(106)
    } else if t == code(Key::UpArrow) {
        ToWl::Key(103)
    } else if t == code(Key::DownArrow) {
        ToWl::Key(108)
    } else {
        ToWl::Text(t.to_string())
    };
    send(m);
    true
}


/// App buffers as GL textures in the shell's own context (zero copy):
/// EGL_EXT_image_dma_buf_import + GL_OES_EGL_image
pub(crate) mod gpu {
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

    pub(crate) fn sym(lib: &std::ffi::CStr, name: &std::ffi::CStr) -> usize {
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
    if g.get_pip() && !on {
        pip_end(ui);
    }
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
    /// the finger that just landed is the first: the TouchArea says next if
    /// it is on the app
    static LANDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static WIN0: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((0.0, 0.0)) };
    static TOUCH_TIME: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static FIRST: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
    static OFFSET: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((0.0, 0.0)) };
    // fingers down on the app, one bit per slot
    static FINGERS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    // top Y of the on-screen keyboard in logical window points
    static KB_TOP: std::cell::Cell<f32> = const { std::cell::Cell::new(f32::MAX) };
}

/// The TouchArea was pressed at (x, y) of the app: the finger of a new touch,
/// which the app owns from here on. None when one of two fingers lifted: Slint
/// presses the one that stays once more, and that is no new touch
fn new_touch(x: f32, y: f32) -> Option<i32> {
    if !LANDED.with(|l| l.take()) {
        return None;
    }
    let (wx, wy) = WIN0.with(|w| w.get());
    OFFSET.with(|o| o.set((wx - x, wy - y)));
    let first = FIRST.with(|f| f.get());
    HOOK_OWNS.with(|h| h.set(true));
    FINGERS.with(|f| f.set(1 << first));
    Some(first)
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
    LANDED.with(|l| l.set(false));
    let bit = 1u32 << slot;
    if kind == 0 && FINGERS.with(|f| f.get()) == 0 {
        // a new touch: the app owns it only if it lands on the app (the
        // TouchArea, right after this, says so)
        HOOK_OWNS.with(|h| h.set(false));
        WIN0.with(|w| w.set((x, y)));
        FIRST.with(|f| f.set(slot));
        TOUCH_TIME.with(|t| t.set(time));
        LANDED.with(|l| l.set(true));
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

/// The shell is about to make a tap itself (on the gesture strip): the press
/// that follows is a new touch, though no finger says so
pub fn tap_lands() {
    LANDED.with(|l| l.set(true));
}

/// That tap is over: no finger leaves the screen for it, and without this the
/// app saw it held for ever
pub fn tap_over() {
    LANDED.with(|l| l.set(false));
    let fingers = FINGERS.with(|f| f.replace(0));
    HOOK_OWNS.with(|h| h.set(false));
    let ((x, y), (ox, oy)) = (WIN0.with(|w| w.get()), OFFSET.with(|o| o.get()));
    for slot in (0..32).filter(|s| fingers & (1u32 << s) != 0) {
        send_shown(|id| ToWl::Touch { id, kind: 2, slot, x: (x - ox) as f64, y: (y - oy) as f64, time: crate::wl::now_ms() });
    }
    send(ToWl::TouchFrame);
}

/// The screen is off (standby): background work that only serves the screen waits
pub fn standby() -> bool {
    SCREEN_OFF.load(Ordering::Relaxed)
}

#[cfg(test)]
mod finger_tests {
    use super::*;

    #[test]
    fn a_finger_that_stays_is_not_a_new_touch() {
        let down = || FINGERS.with(|f| f.get());
        touch_hook(0, 0, 80.0, 300.0, 1);
        assert_eq!(new_touch(80.0, 272.0), Some(0));
        touch_hook(0, 1, 640.0, 200.0, 2);
        assert_eq!(down(), 0b11);
        // the first lifts: Slint presses the second, the app must not hear it
        touch_hook(2, 0, 80.0, 300.0, 3);
        assert_eq!(new_touch(640.0, 172.0), None);
        assert_eq!((down(), OFFSET.with(|o| o.get())), (0b10, (0.0, 28.0)));
        // and its own lift still gets through
        touch_hook(2, 1, 640.0, 200.0, 4);
        assert_eq!((down(), HOOK_OWNS.with(|h| h.get())), (0, false));
        // the shell's own tap has no finger, counts and ends
        assert_eq!(new_touch(80.0, 272.0), None);
        tap_lands();
        assert!(new_touch(50.0, 32.0).is_some());
        tap_over();
        assert_eq!((down(), HOOK_OWNS.with(|h| h.get())), (0, false));
        // the next touch starts afresh
        touch_hook(0, 0, 50.0, 60.0, 5);
        assert!(new_touch(50.0, 32.0).is_some());
        touch_hook(2, 0, 50.0, 60.0, 6);
    }
}
