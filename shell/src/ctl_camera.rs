//! Camera app: the preview runs while the app is open and the screen on,
//! the shutter takes a photo or starts and stops a video, the buttons flip
//! between front and rear and step through the rear lenses.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::camera::{self, CamInfo, Preview, Rec, Still};
use crate::controller::ui_handle;
use crate::{AppWindow, Cam, Shell};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

/// A photo is being taken: the preview stays off until the frame is in
static CAPTURING: AtomicBool = AtomicBool::new(false);
/// A frame is on its way to the interface: newer ones wait their turn
static PENDING: AtomicBool = AtomicBool::new(false);
/// The microphone works in recordings (off after one failed)
static REC_AUDIO: AtomicBool = AtomicBool::new(true);

#[derive(Default)]
struct St {
    cams: Vec<CamInfo>,
    idx: usize,
    /// The rear lens to go back to from the front camera
    rear: usize,
    preview: Option<Preview>,
    /// Screen rotation the preview was started for
    ui_rot: u32,
    retry_at: Option<Instant>,
    rec_path: Option<PathBuf>,
    rec_audio: bool,
    /// Where a tap asked for the focus
    focus: Option<Focus>,
}

/// A place the user tapped to focus on: it holds until the camera is pointed
/// at something else, then the middle counts again
struct Focus {
    /// On the sensor, 0 to 1 across and down
    at: (f32, f32),
    since: Instant,
    /// The view once the lens and the light have come to rest
    view: Option<Vec<f32>>,
    /// Looks in a row that found another view
    away: u8,
}

/// The newest picture in a few brightness values, kept only while a tap holds
static VIEW: std::sync::Mutex<Option<Vec<f32>>> = std::sync::Mutex::new(None);
static WATCH: AtomicBool = AtomicBool::new(false);

/// The brightness of 8 x 8 parts of an RGBA picture against that of all of it
fn view(w: u32, h: u32, data: &[u8]) -> Option<Vec<f32>> {
    const N: usize = 8;
    let (w, h) = (w as usize, h as usize);
    if w < N * 4 || h < N * 4 || data.len() != w * h * 4 {
        return None;
    }
    let mut out = Vec::with_capacity(N * N);
    for j in 0..N {
        for i in 0..N {
            let mut sum = 0u32;
            for k in 0..16 {
                let x = (i * w + (2 * (k % 4) + 1) * w / 8) / N;
                let y = (j * h + (2 * (k / 4) + 1) * h / 8) / N;
                let p = &data[(y * w + x) * 4..];
                sum += p[0] as u32 + 2 * p[1] as u32 + p[2] as u32;
            }
            out.push(sum as f32 / 64.0 + 1.0);
        }
    }
    let mean = out.iter().sum::<f32>() / out.len() as f32;
    out.iter_mut().for_each(|v| *v /= mean);
    Some(out)
}

/// How far two views are apart: 0 the same, over 0.25 something else
fn apart(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| (a - b).abs()).sum::<f32>() / a.len().max(1) as f32
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St::default());
    static TIMER: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

fn image(w: u32, h: u32, data: &[u8]) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(data, w, h))
}

fn on_frame(w: u32, h: u32, data: Vec<u8>) {
    if PENDING.swap(true, Ordering::AcqRel) {
        return;
    }
    if WATCH.load(Ordering::Relaxed) {
        *VIEW.lock().unwrap_or_else(|e| e.into_inner()) = view(w, h, &data);
    }
    let _ = slint::invoke_from_event_loop(move || {
        PENDING.store(false, Ordering::Release);
        if let Some(ui) = ui_handle() {
            let c = ui.global::<Cam>();
            c.set_frame(image(w, h, &data));
            c.set_live(true);
        }
    });
}

/// Clockwise degrees for the preview, photos and videos: the sensor's turn,
/// less the screen's when the phone is held on its side. The front camera
/// looks the other way, so for it the screen's turn is added: taken off, its
/// picture was upside down on a phone held sideways
fn total_rot(cam: &CamInfo, ui_rot: u32) -> u32 {
    let ui = ui_rot % 360;
    (cam.rotation + if cam.front { ui } else { 360 - ui }) % 360
}

fn push_labels(ui: &AppWindow, s: &St) {
    let c = ui.global::<Cam>();
    let Some(cam) = s.cams.get(s.idx) else { return };
    let mp = cam.mp();
    c.set_label(if mp > 0 { format!("{mp} MP · 4:3").into() } else { "4:3".into() });
    c.set_front(cam.front);
    let rears = s.cams.iter().filter(|c| !c.front).count();
    c.set_lens(if !cam.front && rears > 1 { cam.lens_label().into() } else { "".into() });
    // every lens on the side in use, as pills over the picture
    let side: Vec<usize> = (0..s.cams.len()).filter(|&i| s.cams[i].front == cam.front).collect();
    if side.len() > 1 {
        let labels: Vec<slint::SharedString> = side.iter().map(|&i| s.cams[i].lens_label().into()).collect();
        c.set_lens_cur(side.iter().position(|&i| i == s.idx).unwrap_or(0) as i32);
        c.set_lenses(slint::ModelRc::new(slint::VecModel::from(labels)));
    } else {
        let labels: Vec<slint::SharedString> = ["1×", "2×", "4×"].iter().map(|l| (*l).into()).collect();
        let cur_idx = match camera::zoom() {
            z if z >= 400 => 2,
            z if z >= 200 => 1,
            _ => 0,
        };
        c.set_lens_cur(cur_idx);
        c.set_lenses(slint::ModelRc::new(slint::VecModel::from(labels)));
    }
    c.set_can_flip(s.cams.iter().any(|c| c.front) && rears > 0);
    c.set_has_flash(!cam.front && camera::torch_led().is_some());
}

/// Previews that are still being shut down: the camera is free at zero
static CLOSING: AtomicUsize = AtomicUsize::new(0);

/// Closing the camera takes seconds on a slow phone: off the interface
/// thread. Whoever opens it next waits for `CLOSING` (or `wait_closed`).
fn stop_preview(s: &mut St) {
    if let Some(p) = s.preview.take() {
        CLOSING.fetch_add(1, Ordering::AcqRel);
        std::thread::spawn(move || {
            p.finish();
            CLOSING.fetch_sub(1, Ordering::AcqRel);
        });
    }
}

/// Not on the interface thread
fn wait_closed() {
    let t0 = Instant::now();
    while CLOSING.load(Ordering::Acquire) > 0 && t0.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Leaving the app or switching camera: a recording ends and is kept
fn stop_all(ui: &AppWindow, s: &mut St) {
    if s.preview.as_ref().is_some_and(|p| p.recording) {
        stop_recording(ui, s);
    }
    stop_preview(s);
    camera::set_torch(false);
    ui.global::<Cam>().set_live(false);
    ui.global::<Cam>().set_focus_shown(false);
}

fn forget_focus(s: &mut St) {
    s.focus = None;
    WATCH.store(false, Ordering::Relaxed);
}

/// A tap on the picture, 0 to 1 across and down all the camera sees
fn focus_at(ui: &AppWindow, s: &mut St, x: f32, y: f32) {
    let Some(cam) = s.cams.get(s.idx) else { return };
    let Some(p) = s.preview.as_ref() else { return };
    let at = camera::on_sensor(x, y, total_rot(cam, s.ui_rot), cam.front, camera::zoom());
    p.focus_on(cam, Some(at));
    s.focus = Some(Focus { at, since: Instant::now(), view: None, away: 0 });
    *VIEW.lock().unwrap_or_else(|e| e.into_inner()) = None;
    WATCH.store(true, Ordering::Relaxed);
    let c = ui.global::<Cam>();
    c.set_focus_shown(true);
}

/// Four times a second: hide the ring after a while, and let go of the place
/// once the camera looks at something else
fn follow_focus(ui: &AppWindow, s: &mut St) {
    let Some(f) = s.focus.as_mut() else { return };
    let age = f.since.elapsed();
    if age > Duration::from_millis(2500) {
        ui.global::<Cam>().set_focus_shown(false);
    }
    // the search takes about 3 s, and the picture changes with it
    if age < Duration::from_secs(4) {
        return;
    }
    let Some(now) = VIEW.lock().unwrap_or_else(|e| e.into_inner()).clone() else { return };
    let Some(then) = f.view.as_ref() else {
        f.view = Some(now);
        return;
    };
    f.away = if apart(then, &now) > 0.25 { f.away + 1 } else { 0 };
    if f.away >= 3 {
        if let (Some(p), Some(cam)) = (s.preview.as_ref(), s.cams.get(s.idx)) {
            p.focus_on(cam, None);
        }
        forget_focus(s);
    }
}

fn start_preview(ui: &AppWindow, s: &mut St) {
    let Some(cam) = s.cams.get(s.idx).cloned() else { return };
    // Settings > Apps > Camera: the camera itself can be turned off
    if !crate::perms::allowed("camera", "cam") {
        ui.global::<Cam>().set_message(crate::i18n::tr("The camera is turned off for this app in Settings > Apps").into());
        s.retry_at = Some(Instant::now() + Duration::from_secs(3));
        return;
    }
    s.ui_rot = crate::ctl_rotate::current();
    let rot = total_rot(&cam, s.ui_rot);
    forget_focus(s);
    ui.global::<Cam>().set_can_focus(cam.isp() && !cam.front);
    match Preview::start(&cam, rot, cam.front, None, on_frame) {
        Ok(p) => {
            s.preview = Some(p);
            s.retry_at = None;
            let c = ui.global::<Cam>();
            c.set_message("".into());
            if c.get_flash() == 2 && !cam.front {
                camera::set_torch(true);
            }
        }
        Err(e) => {
            eprintln!("camera: {e}");
            ui.global::<Cam>().set_message(format!("Camera not ready: {e}").into());
            s.retry_at = Some(Instant::now() + Duration::from_secs(3));
        }
    }
}

fn start_recording(ui: &AppWindow, s: &mut St) {
    let Some(cam) = s.cams.get(s.idx).cloned() else { return };
    if CLOSING.load(Ordering::Acquire) > 0 {
        return;
    }
    // here the camera is needed again at once
    if let Some(p) = s.preview.take() {
        p.finish();
    }
    let path = camera::new_path("Videos", "VID", "mp4");
    s.ui_rot = crate::ctl_rotate::current();
    let rot = total_rot(&cam, s.ui_rot);
    let audio = REC_AUDIO.load(Ordering::Relaxed) && crate::perms::allowed("camera", "mic");
    let rec = Rec { path: &path, rot, audio };
    match Preview::start(&cam, rot, cam.front, Some(rec), on_frame) {
        Ok(p) => {
            eprintln!("camera: recording {} (audio {audio})", path.display());
            // the camera starts anew: the place tapped before counts on
            if let Some(f) = s.focus.as_mut() {
                f.since = Instant::now();
                f.view = None;
                p.focus_on(&cam, Some(f.at));
            }
            s.preview = Some(p);
            s.rec_path = Some(path);
            s.rec_audio = audio;
            let c = ui.global::<Cam>();
            c.set_recording(true);
            c.set_rec_time("0:00".into());
        }
        Err(e) => {
            eprintln!("camera: recording did not start: {e}");
            let _ = std::fs::remove_file(&path);
            if camera::hardware_failed(&e) {
                start_recording(ui, s);
            } else if audio {
                // most likely the microphone: try again without it
                REC_AUDIO.store(false, Ordering::Relaxed);
                start_recording(ui, s);
            } else {
                ui.global::<Cam>().set_message(crate::i18n::tr("Video recording is not available").into());
            }
        }
    }
}

fn stop_recording(ui: &AppWindow, s: &mut St) {
    let Some(p) = s.preview.take() else { return };
    let c = ui.global::<Cam>();
    c.set_recording(false);
    // the last preview frame stands for the video in the thumbnail
    c.set_last(c.get_frame());
    c.set_has_last(true);
    let path = s.rec_path.take();
    // closing the file takes a moment: off the interface thread, and the
    // preview waits until the camera is free again
    CAPTURING.store(true, Ordering::Release);
    std::thread::spawn(move || {
        p.finish();
        if let Some(path) = path {
            eprintln!("camera: saved {}", path.display());
        }
        CAPTURING.store(false, Ordering::Release);
    });
}

/// Photos taken and still being written
static SAVING: AtomicUsize = AtomicUsize::new(0);

/// A photo from the running camera: the preview goes on, and the shutter is
/// free again as soon as the picture is out of the camera
fn quick_photo(ui: &AppWindow, cam: &CamInfo, sink: gstreamer_app::AppSink, young: bool) {
    // each takes the memory of a full picture: two at a time
    if SAVING.load(Ordering::Acquire) >= 2 {
        return;
    }
    let c = ui.global::<Cam>();
    c.set_busy(true);
    SAVING.fetch_add(1, Ordering::AcqRel);
    let rot = total_rot(cam, crate::ctl_rotate::current());
    let wide = c.get_aspect() == 1;
    let zoom = camera::zoom();
    let flash = c.get_flash() == 1 && !cam.front;
    std::thread::spawn(move || {
        let t0 = Instant::now();
        if flash {
            camera::set_torch(true);
        }
        let shot = camera::Shot::take(&sink, if flash { 12 } else if young { 6 } else { 0 });
        if flash {
            camera::set_torch(false);
        }
        let taken = t0.elapsed();
        let _ = slint::invoke_from_event_loop(|| {
            if let Some(ui) = ui_handle() {
                ui.global::<Cam>().set_busy(false);
            }
        });
        let res = shot.and_then(|s| {
            // one after the other: two of the same second would take one name
            static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            let path = camera::new_path("Pictures", "IMG", "jpg");
            s.save(rot, wide, zoom, &path).map(|small| (path, small))
        });
        SAVING.fetch_sub(1, Ordering::AcqRel);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = ui_handle() else { return };
            let c = ui.global::<Cam>();
            match res {
                Ok((path, (w, h, data))) => {
                    eprintln!("camera: saved {}, taken after {} ms, written after {} ms", path.display(), taken.as_millis(), t0.elapsed().as_millis());
                    c.set_last(image(w, h, &data));
                    c.set_has_last(true);
                }
                Err(e) => {
                    eprintln!("camera: photo failed: {e}");
                    c.set_message(crate::i18n::tr("The photo could not be taken").into());
                }
            }
        });
    });
}

fn take_photo(ui: &AppWindow, s: &mut St) {
    let Some(cam) = s.cams.get(s.idx).cloned() else { return };
    let c = ui.global::<Cam>();
    if c.get_busy() {
        return;
    }
    if let Some((sink, young)) = s.preview.as_ref().and_then(|p| Some((p.still()?, p.elapsed() < Duration::from_millis(1500)))) {
        return quick_photo(ui, &cam, sink, young);
    }
    c.set_busy(true);
    CAPTURING.store(true, Ordering::Release);
    stop_preview(s);
    let rot = total_rot(&cam, crate::ctl_rotate::current());
    let wide = c.get_aspect() == 1;
    let flash = c.get_flash() == 1 && !cam.front;
    let torch = c.get_flash() == 2 && !cam.front;
    std::thread::spawn(move || {
        if flash {
            camera::set_torch(true);
        }
        wait_closed();
        let got = Still::grab(&cam, 8);
        if flash {
            camera::set_torch(false);
        }
        // the camera is free: the preview comes back while the photo is saved
        CAPTURING.store(false, Ordering::Release);
        let res = got.and_then(|(w, h, data)| {
            let path = camera::new_path("Pictures", "IMG", "jpg");
            let (w, h, data) = camera::apply_zoom_rgba(w, h, data, camera::zoom());
            let (w, h, data) = if wide { camera::crop_16_9(w, h, data) } else { (w, h, data) };
            camera::save_jpeg(w, h, data, rot, &path).map(|thumb| (path, thumb))
        });
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = ui_handle() else { return };
            let c = ui.global::<Cam>();
            c.set_busy(false);
            match res {
                Ok((path, (tw, th, td))) => {
                    eprintln!("camera: saved {}", path.display());
                    c.set_last(image(tw, th, &td));
                    c.set_has_last(true);
                }
                Err(e) => {
                    eprintln!("camera: photo failed: {e}");
                    c.set_message(crate::i18n::tr("The photo could not be taken").into());
                }
            }
            if torch {
                camera::set_torch(true);
            }
        });
    });
}

fn pref_i(key: &str) -> i32 {
    crate::controller::shared().and_then(|st| st.try_borrow().ok().and_then(|s| s.store.data.prefs.get(key).and_then(|v| v.parse().ok()))).unwrap_or(0)
}

fn set_pref_i(key: &str, v: i32) {
    if let Some(st) = crate::controller::shared() {
        if let Ok(mut st) = st.try_borrow_mut() {
            st.store.data.prefs.insert(key.into(), v.to_string());
            st.store.save();
        }
    }
}

thread_local! {
    static COUNT: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

/// The self-timer stops (a second tap on the shutter, leaving the app)
fn stop_countdown(ui: &AppWindow) {
    COUNT.with(|c| c.borrow_mut().take());
    ui.global::<Cam>().set_counting(0);
}

/// The self-timer: the seconds over the picture, then the photo
fn start_countdown(ui: &AppWindow, secs: i32) {
    ui.global::<Cam>().set_counting(secs);
    let t = slint::Timer::default();
    t.start(slint::TimerMode::Repeated, Duration::from_secs(1), || {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        let sh = ui.global::<Shell>();
        if !(sh.get_app_open() && sh.get_app_id() == "camera") {
            stop_countdown(&ui);
            return;
        }
        let left = c.get_counting() - 1;
        if left > 0 {
            c.set_counting(left);
            ui.global::<Shell>().invoke_haptic();
            return;
        }
        stop_countdown(&ui);
        ST.with(|st| take_photo(&ui, &mut st.borrow_mut()));
    });
    COUNT.with(|c| *c.borrow_mut() = Some(t));
}

/// Every 250 ms on the interface thread
fn tick() {
    let Some(ui) = ui_handle() else { return };
    let sh = ui.global::<Shell>();
    let c = ui.global::<Cam>();
    let want = c.get_available() && sh.get_app_open() && sh.get_app_id() == "camera" && !sh.get_screen_off()
        // left open and locked: behind the lock screen it ran on unseen, a
        // whole ampere of the battery
        && sh.get_screen() != crate::ScreenId::Lock;
    ST.with(|st| {
        let mut s = st.borrow_mut();
        if !want {
            if s.preview.is_some() || c.get_live() {
                stop_all(&ui, &mut s);
            }
            if c.get_review() && !sh.get_app_open() {
                c.set_review(false);
            }
            return;
        }
        if c.get_level() {
            match crate::ctl_rotate::roll_deg() {
                Some(r) => {
                    // a little smoothing: the sensor is read four times a second
                    c.set_roll(if c.get_roll_ok() { c.get_roll() * 0.4 + r * 0.6 } else { r });
                    c.set_roll_ok(true);
                }
                None => c.set_roll_ok(false),
            }
        }
        let running = s.preview.as_ref().map(|p| (p.error(), p.recording, p.elapsed()));
        if let Some((err, recording, elapsed)) = running {
            if let Some(e) = err {
                eprintln!("camera: {e}");
                let young = recording && elapsed < Duration::from_secs(3);
                // said whatever the age: the next recording must not try it again
                let encoder = recording && camera::hardware_failed(&e);
                if young && (encoder || s.rec_audio) {
                    // the microphone failed: the same video again without sound
                    // (or with it, on the software encoder)
                    if !encoder {
                        REC_AUDIO.store(false, Ordering::Relaxed);
                    }
                    let path = s.rec_path.take();
                    s.preview.take();
                    if let Some(path) = path {
                        let _ = std::fs::remove_file(path);
                    }
                    start_recording(&ui, &mut s);
                } else {
                    if recording {
                        stop_recording(&ui, &mut s);
                    }
                    stop_preview(&mut s);
                    c.set_message(crate::i18n::tr("Camera stopped").into());
                    s.retry_at = Some(Instant::now() + Duration::from_secs(3));
                }
                return;
            }
            if recording {
                let t = elapsed.as_secs();
                c.set_rec_time(format!("{}:{:02}", t / 60, t % 60).into());
            } else if crate::ctl_rotate::current() != s.ui_rot {
                // the phone turned: the picture turns with it
                stop_preview(&mut s);
                c.set_focus_shown(false);
            }
            follow_focus(&ui, &mut s);
            return;
        }
        if CAPTURING.load(Ordering::Acquire) || CLOSING.load(Ordering::Acquire) > 0 || s.retry_at.is_some_and(|t| Instant::now() < t) {
            return;
        }
        start_preview(&ui, &mut s);
    });
}

fn switch_to(ui: &AppWindow, idx: usize) {
    ST.with(|st| {
        let mut s = st.borrow_mut();
        if idx == s.idx || idx >= s.cams.len() || s.preview.as_ref().is_some_and(|p| p.recording) {
            return;
        }
        stop_preview(&mut s);
        camera::set_torch(false);
        s.idx = idx;
        camera::set_zoom(100);
        if !s.cams[idx].front {
            s.rear = idx;
        }
        s.retry_at = None;
        ui.global::<Cam>().set_live(false);
        ui.global::<Cam>().set_focus_shown(false);
        push_labels(ui, &s);
    });
}

/// `live`: on the phone (not the demo)
pub fn wire(ui: &AppWindow, live: bool) {
    let cams = if live { camera::list() } else { Vec::new() };
    for c in &cams {
        eprintln!("camera: {} {} {} rot {} max {:?}", c.id, c.model, if c.front { "front" } else { "rear" }, c.rotation, c.max);
    }
    let c = ui.global::<Cam>();
    c.set_available(!cams.is_empty());
    ST.with(|st| {
        let mut s = st.borrow_mut();
        s.cams = cams;
        push_labels(ui, &s);
    });
    if let Some(p) = camera::latest() {
        // the thumbnail of the newest photo, small, off the interface thread
        std::thread::spawn(move || {
            let Ok(img) = image::open(&p) else { return };
            let t = img.thumbnail(160, 160).to_rgba8();
            let (w, h) = (t.width(), t.height());
            let data = t.into_raw();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_handle() {
                    let c = ui.global::<Cam>();
                    c.set_last(image(w, h, &data));
                    c.set_has_last(true);
                }
            });
        });
    }

    c.on_shutter(|| {
        let Some(ui) = ui_handle() else { return };
        ST.with(|st| {
            let mut s = st.borrow_mut();
            if ui.global::<Cam>().get_mode() == 1 {
                if s.preview.as_ref().is_some_and(|p| p.recording) {
                    stop_recording(&ui, &mut s);
                } else if !CAPTURING.load(Ordering::Acquire) {
                    start_recording(&ui, &mut s);
                }
            } else {
                let c = ui.global::<Cam>();
                if c.get_counting() > 0 {
                    stop_countdown(&ui);
                } else if c.get_timer() > 0 && !c.get_busy() {
                    start_countdown(&ui, c.get_timer());
                } else {
                    take_photo(&ui, &mut s);
                }
            }
        });
    });
    c.set_timer(match pref_i("cam_timer") { 3 => 3, 10 => 10, _ => 0 });
    c.set_aspect(pref_i("cam_aspect").clamp(0, 1));
    c.set_grid(pref_i("cam_grid") == 1);
    c.set_level(pref_i("cam_level") == 1);
    c.on_timer_next(|| {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        let t = match c.get_timer() { 0 => 3, 3 => 10, _ => 0 };
        c.set_timer(t);
        set_pref_i("cam_timer", t);
    });
    c.on_aspect_next(|| {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        let a = 1 - c.get_aspect().clamp(0, 1);
        c.set_aspect(a);
        set_pref_i("cam_aspect", a);
    });
    c.on_grid_toggle(|| {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        let g = !c.get_grid();
        c.set_grid(g);
        set_pref_i("cam_grid", g as i32);
    });
    c.on_pick_lens(|i| {
        let Some(ui) = ui_handle() else { return };
        enum Pick {
            Camera(usize),
            Zoom(i32),
        }
        let action = ST.with(|st| {
            let s = st.borrow();
            let front = s.cams.get(s.idx)?.front;
            let side: Vec<usize> = (0..s.cams.len()).filter(|&k| s.cams[k].front == front).collect();
            if side.len() > 1 {
                side.get(i.max(0) as usize).copied().map(Pick::Camera)
            } else {
                Some(Pick::Zoom(i.clamp(0, 2)))
            }
        });
        match action {
            Some(Pick::Camera(k)) => switch_to(&ui, k),
            Some(Pick::Zoom(z_idx)) => {
                let pct = [100u32, 200, 400][z_idx as usize];
                camera::set_zoom(pct);
                ui.global::<Cam>().set_lens_cur(z_idx);
                // another cut of the picture: the ring would stand elsewhere, and
                // what the place looked like does not hold
                ui.global::<Cam>().set_focus_shown(false);
                ST.with(|st| {
                    if let Some(f) = st.borrow_mut().focus.as_mut() {
                        f.since = Instant::now();
                        f.view = None;
                    }
                });
            }
            None => {}
        }
    });
    c.on_flip(|| {
        let Some(ui) = ui_handle() else { return };
        let next = ST.with(|st| {
            let s = st.borrow();
            let cur = s.cams.get(s.idx)?;
            if cur.front {
                Some(s.rear)
            } else {
                s.cams.iter().position(|c| c.front)
            }
        });
        if let Some(i) = next {
            switch_to(&ui, i);
        }
    });
    c.on_next_lens(|| {
        let Some(ui) = ui_handle() else { return };
        let next = ST.with(|st| {
            let s = st.borrow();
            let rears: Vec<usize> = (0..s.cams.len()).filter(|&i| !s.cams[i].front).collect();
            let at = rears.iter().position(|&i| i == s.idx)?;
            Some(rears[(at + 1) % rears.len()])
        });
        if let Some(i) = next {
            switch_to(&ui, i);
        }
    });
    c.on_focus(|x, y| {
        let Some(ui) = ui_handle() else { return };
        ST.with(|st| focus_at(&ui, &mut st.borrow_mut(), x, y));
    });
    c.on_flash_mode(|| {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        let m = (c.get_flash() + 1) % 3;
        c.set_flash(m);
        let running = ST.with(|st| st.borrow().preview.is_some());
        camera::set_torch(m == 2 && running && !c.get_front());
    });
    c.on_set_mode(|m| {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        if !c.get_recording() && !c.get_busy() {
            c.set_mode(m);
        }
    });
    c.on_open_last(|| {
        let Some(p) = camera::latest() else { return };
        let is_video = p.extension().is_some_and(|e| e == "mp4");
        if is_video {
            std::thread::spawn(move || {
                // Wait briefly if recording EOS mux finalization is still running.
                for _ in 0..40 {
                    if !CAPTURING.load(Ordering::Acquire) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(ui) = ui_handle() else { return };
                    if let Some(shared) = crate::controller::shared() {
                        let mut st = shared.borrow_mut();
                        crate::ctl_files::open_video(&ui, &mut st, &p);
                    }
                    let sz = ui.window().size().to_logical(ui.window().scale_factor());
                    ui.global::<Shell>().invoke_open_app("files".into(), sz.width / 2.0, sz.height / 2.0, 56.0);
                });
            });
            return;
        }
        let title = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        std::thread::spawn(move || {
            let img = image::open(&p).ok();
            let pic = img.map(|i| i.thumbnail(1080, 1920).to_rgba8()).map(|t| (t.width(), t.height(), t.into_raw()));
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = ui_handle() else { return };
                let c = ui.global::<Cam>();
                if let Some((w, h, d)) = pic {
                    c.set_review_image(image(w, h, &d));
                }
                c.set_review_title(format!("{title} · in Pictures").into());
                c.set_review(true);
            });
        });
    });
    c.on_close_review(|| {
        if let Some(ui) = ui_handle() {
            ui.global::<Cam>().set_review(false);
        }
    });

    if live {
        let t = slint::Timer::default();
        t.start(slint::TimerMode::Repeated, Duration::from_millis(250), tick);
        TIMER.with(|x| *x.borrow_mut() = Some(t));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_view_is_told_from_other_light() {
        let pic = |f: &dyn Fn(u32, u32) -> u8| -> Vec<u8> { (0..240u32).flat_map(|y| (0..320u32).map(move |x| (x, y))).flat_map(|(x, y)| [f(x, y), f(x, y), f(x, y), 255]).collect() };
        let v = |d: Vec<u8>| view(320, 240, &d).unwrap();
        let a = v(pic(&|x, _| if x < 160 { 200 } else { 60 }));
        let dimmer = v(pic(&|x, _| if x < 160 { 100 } else { 30 }));
        let other = v(pic(&|x, _| if x < 160 { 60 } else { 200 }));
        assert!(apart(&a, &dimmer) < 0.05, "{}", apart(&a, &dimmer));
        assert!(apart(&a, &other) > 0.25, "{}", apart(&a, &other));
        assert!(view(320, 240, &[0; 12]).is_none());
    }

    #[test]
    fn upright_however_the_phone_is_held() {
        let cam = |front, rotation| CamInfo { id: String::new(), front, rotation, model: String::new(), max: (0, 0), dev: None };
        let (rear, front) = (cam(false, 270), cam(true, 90));
        assert_eq!([0, 90, 270].map(|ui| total_rot(&rear, ui)), [270, 180, 0]);
        assert_eq!([0, 90, 270].map(|ui| total_rot(&front, ui)), [90, 180, 0]);
    }
}
