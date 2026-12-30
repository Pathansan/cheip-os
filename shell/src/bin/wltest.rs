//! Compositor check on a PC: starts wl.rs, runs a Wayland client, writes the
//! window it gets to /tmp/wltest-N.png, types some text and taps
use cheip_shell::wl::{self, ToUi, ToWl};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;

fn main() {
    let (tx, rx) = mpsc::channel::<ToUi>();
    let h = wl::start(1, 1.0, move |e| {
        let _ = tx.send(e);
    })
    .expect("compositor");
    eprintln!("socket {}", h.socket);
    if std::env::var("WLTEST_GPU").is_ok() {
        h.tx.send(ToWl::Gpu(true)).ok();
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let _child = std::process::Command::new(&args[0]).args(&args[1..]).env("WAYLAND_DISPLAY", &h.socket).env_remove("DISPLAY").spawn().expect("client");
    let mut frames = 0;
    let mut id_shown = None;
    let start = std::time::Instant::now();
    // WLTEST_SECS: how long to run (Firefox needs ~20 s on a PC runner)
    let secs: u64 = std::env::var("WLTEST_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
    // WLTEST_SIZE=WxH: the window size the shell asks for (logical points)
    if let Some((w, hh)) = std::env::var("WLTEST_SIZE").ok().and_then(|v| {
        let (a, b) = v.split_once('x')?;
        Some((a.parse::<i32>().ok()?, b.parse::<i32>().ok()?))
    }) {
        h.tx.send(ToWl::Size { w, h: hh }).ok();
    }
    let browser = std::env::var("WLTEST_BROWSER").is_ok();
    let mut swiped = false;
    let mut tapped = false;
    while start.elapsed() < Duration::from_secs(secs) {
        // Browser: at 35 s a finger drags the page up (pan), at 45 s the
        // 50 s shot shows whether the page followed
        // at 42 s a tap on the address bar: the keyboard must be asked for
        if browser && swiped && !tapped && start.elapsed() > Duration::from_secs(42) {
            if let Some(id) = id_shown {
                tapped = true;
                h.tx.send(ToWl::Touch { id, kind: 0, slot: 0, x: 180.0, y: 590.0, time: cheip_shell::wl::now_ms() }).ok();
                h.tx.send(ToWl::TouchFrame).ok();
                h.tx.send(ToWl::Touch { id, kind: 2, slot: 0, x: 180.0, y: 590.0, time: cheip_shell::wl::now_ms() }).ok();
                h.tx.send(ToWl::TouchFrame).ok();
                eprintln!("tap on the address bar");
            }
        }
        if browser && !swiped && start.elapsed() > Duration::from_secs(35) {
            if let Some(id) = id_shown {
                swiped = true;
                h.tx.send(ToWl::Touch { id, kind: 0, slot: 0, x: 180.0, y: 450.0, time: cheip_shell::wl::now_ms() }).ok();
                h.tx.send(ToWl::TouchFrame).ok();
                for i in 1..=20 {
                    std::thread::sleep(Duration::from_millis(16));
                    h.tx.send(ToWl::Touch { id, kind: 1, slot: 0, x: 180.0, y: 450.0 - 12.0 * i as f64, time: cheip_shell::wl::now_ms() }).ok();
                    h.tx.send(ToWl::TouchFrame).ok();
                }
                h.tx.send(ToWl::Touch { id, kind: 2, slot: 0, x: 180.0, y: 210.0, time: cheip_shell::wl::now_ms() }).ok();
                h.tx.send(ToWl::TouchFrame).ok();
                eprintln!("swipe sent");
            }
        }
        let Ok(e) = rx.recv_timeout(Duration::from_millis(200)) else { continue };
        match e {
            ToUi::Opened { id, app_id, title, .. } => {
                eprintln!("opened {id} app_id={app_id:?} title={title:?}");
                id_shown = Some(id);
                h.tx.send(ToWl::Show(Some(id))).ok();
            }
            ToUi::Title { id, title } => eprintln!("title {id}: {title}"),
            ToUi::Frame { id, buf } => {
                let (w, hh) = (buf.width(), buf.height());
                let rgba = buf.as_bytes();
                frames += 1;
                if frames == 1 || frames >= 4 {
                    let p = if browser {
                        // a few moments of the start, then the last frame
                        let t = start.elapsed().as_secs();
                        if [15, 30, 50].iter().any(|s| t == *s) { format!("/tmp/wltest-t{t}.png") } else { "/tmp/wltest-last.png".to_string() }
                    } else {
                        format!("/tmp/wltest-{frames}.png")
                    };
                    image::save_buffer(&p, &rgba, w, hh, image::ColorType::Rgba8).ok();
                    eprintln!("frame {frames} of {id}: {w}x{hh} -> {p}");
                }
                if frames == 3 && !browser {
                    h.tx.send(ToWl::Text("echo Cheip".into())).ok();
                    h.tx.send(ToWl::Key(28)).ok();
                    h.tx.send(ToWl::Touch { id, kind: 0, slot: 0, x: 100.0, y: 100.0, time: cheip_shell::wl::now_ms() }).ok();
                    h.tx.send(ToWl::TouchFrame).ok();
                    h.tx.send(ToWl::Touch { id, kind: 2, slot: 0, x: 100.0, y: 100.0, time: cheip_shell::wl::now_ms() }).ok();
                    h.tx.send(ToWl::TouchFrame).ok();
                }
                h.taken.store(true, Ordering::Release);
                h.tx.send(ToWl::Presented).ok();
            }
            ToUi::Closed { id } => eprintln!("closed {id}"),
            ToUi::Keyboard(on) => eprintln!("keyboard {on}"),
            ToUi::KnowsText(_) => {}
            ToUi::Fullscreen { .. } => {}
            ToUi::Scene { id, layers } => {
                frames += 1;
                for l in &layers {
                    let kind = match &l.content {
                        cheip_shell::wl::LayerContent::Keep => "keep".to_string(),
                        cheip_shell::wl::LayerContent::Shm { w, h: hh, bgra, pixels, damage } => {
                            if frames >= 4 {
                                let mut px = pixels.lock().unwrap().clone();
                                if *bgra {
                                    for p in px.chunks_exact_mut(4) {
                                        p.swap(0, 2);
                                    }
                                }
                                image::save_buffer("/tmp/wltest-scene.png", &px, *w as u32, *hh as u32, image::ColorType::Rgba8).ok();
                            }
                            format!("shm {w}x{hh} bgra {bgra} damage {damage:?}")
                        }
                        cheip_shell::wl::LayerContent::Dma { token, .. } => {
                            h.tx.send(ToWl::Release(*token)).ok();
                            "dma".into()
                        }
                    };
                    eprintln!("scene {frames} win {id}: layer {} at {},{} {}x{} {kind}", l.key, l.x, l.y, l.w, l.h);
                }
                // a scene comes only when something changed on screen (two
                // at start for a terminal), so typing waits for the second
                if frames == 2 {
                    h.tx.send(ToWl::Text("ls /".into())).ok();
                    h.tx.send(ToWl::Key(28)).ok();
                }
                h.taken.store(true, Ordering::Release);
                h.tx.send(ToWl::Presented).ok();
            }
            ToUi::Dma { token, .. } => {
                h.tx.send(ToWl::Release(token)).ok();
                h.taken.store(true, Ordering::Release);
                h.tx.send(ToWl::Presented).ok();
            }
        }
    }
    eprintln!("frames: {frames}, shown {id_shown:?}");
}
