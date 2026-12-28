//! Pipe inside the shell: YouTube without an account, whose files live in
//! apps/pipe. Here what ties it to the system: the player and its frames,
//! the controls on the lock screen and in the shade, turning the screen,
//! files, the network switch.
#[path = "../../apps/pipe/src/db.rs"]
mod db;
#[path = "../../apps/pipe/src/ui.rs"]
mod ui;
#[path = "../../apps/pipe/src/yt.rs"]
mod yt;

use std::cell::{Cell, RefCell};
use std::time::Duration;

use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::player::{Event, Player};
use crate::{controller, Audio, Shell};

pub type Win = crate::AppWindow;

thread_local! {
    static PLAYER: RefCell<Option<Player>> = const { RefCell::new(None) };
    static HEARD: RefCell<ui::Heard> = const { RefCell::new(ui::Heard::Nothing) };
    static PUMP: slint::Timer = slint::Timer::default();
    /// the screen was turned from here
    static TURNED: Cell<bool> = const { Cell::new(false) };
}

fn on_screen(ui: &Win) -> bool {
    let s = ui.global::<Shell>();
    s.get_app_open() && s.get_app_id() == "pipe" && !s.get_screen_off() && s.get_screen() == crate::ScreenId::Home
}

/// The next picture is drawn as soon as it is there. The limit for a screen
/// nobody touches (30 a second) counts from the end of the last drawing: with
/// a video of 30 every picture came one refresh late, 20 a second were left
fn at_once() {
    #[cfg(feature = "device")]
    i_slint_backend_linuxkms::hold_full_rate(150);
}

fn make_player(ui: &Win) -> Result<Player, String> {
    if crate::yuvgl::available() {
        // the newest frame waiting for the screen: a busy shell drops the ones between
        let waiting = std::sync::Arc::new(std::sync::Mutex::new(None));
        let w = ui.as_weak();
        return Player::new_yuv(move |sample| {
            if waiting.lock().unwrap_or_else(|e| e.into_inner()).replace(sample).is_some() {
                return;
            }
            let waiting = waiting.clone();
            let _ = w.upgrade_in_event_loop(move |ui| {
                let Some(sample) = waiting.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
                if on_screen(&ui) {
                    if let Some(img) = crate::yuvgl::picture(&sample) {
                        at_once();
                        ui::frame(&ui, img);
                    }
                }
            });
        });
    }
    let w = std::sync::Mutex::new(ui.as_weak());
    Player::new(480, move |pw, ph, data| {
        let Ok(w) = w.lock().map(|w| w.clone()) else { return };
        let _ = w.upgrade_in_event_loop(move |ui| {
            if on_screen(&ui) {
                ui::frame(&ui, Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&data, pw, ph)));
            }
        });
    })
}

/// Listens to the player: often until it plays, then with the clock of the app
fn listen() -> bool {
    PLAYER.with(|p| {
        let p = p.borrow();
        let Some(p) = p.as_ref() else { return false };
        match p.net_poll() {
            Event::Eos => HEARD.with(|h| *h.borrow_mut() = ui::Heard::End),
            Event::Error(e) => HEARD.with(|h| *h.borrow_mut() = ui::Heard::Failed(e)),
            Event::None => {}
        }
        p.filling()
    })
}

fn play(ui: &Win, uri: &str, at: u64, _picture: bool) -> Result<(), String> {
    crate::ctl_audio::lend(Some(crate::ctl_audio::Guest { toggle: ui::toggle, step: ui::step, seek: ui::seek, stop: ui::stop }));
    PLAYER.with(|p| {
        let mut p = p.borrow_mut();
        if p.is_none() {
            *p = Some(make_player(ui)?);
        }
        let Some(p) = p.as_mut() else { return Err(String::new()) };
        p.load_at(uri, at)
    })?;
    HEARD.with(|h| *h.borrow_mut() = ui::Heard::Nothing);
    pump();
    Ok(())
}

/// Looks at the player often, until it plays
fn pump() {
    PUMP.with(|t| {
        t.start(slint::TimerMode::Repeated, Duration::from_millis(80), || {
            if !listen() {
                PUMP.with(|t| t.stop());
            }
        })
    });
}

/// The calling thread goes behind the picture and the sound: threads take over
/// the high rank of the interface that starts them
fn behind() {
    #[cfg(feature = "device")]
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS as _, 0, 10);
    }
}

fn stop(ui: &Win) {
    PUMP.with(|t| t.stop());
    PLAYER.with(|p| {
        if let Some(p) = p.borrow_mut().as_mut() {
            p.stop();
        }
    });
    HEARD.with(|h| *h.borrow_mut() = ui::Heard::Nothing);
    if crate::ctl_audio::lent() {
        crate::ctl_audio::lend(None);
        ui.global::<Audio>().set_active(false);
        ui.global::<Audio>().set_playing(false);
    }
}

fn now(ui: &Win, title: &str, by: &str, art: Option<Image>, playing: bool) {
    crate::ctl_audio::lend(Some(crate::ctl_audio::Guest { toggle: ui::toggle, step: ui::step, seek: ui::seek, stop: ui::stop }));
    let a = ui.global::<Audio>();
    a.set_title(title.into());
    a.set_sub(by.into());
    a.set_has_art(art.is_some());
    a.set_art(art.unwrap_or_default());
    a.set_live(false);
    a.set_source("Pipe".into());
    a.set_playing(playing);
    a.set_active(true);
}

fn turn(ui: &Win, side: bool) {
    let sideways = crate::ctl_rotate::current() != 0;
    if side != sideways && (side || TURNED.with(|t| t.get())) {
        crate::ctl_rotate::rotate_by_hand(ui);
    }
    TURNED.with(|t| t.set(side));
}

pub fn wire(ui: &Win) {
    let _ = ui::HOST.set(ui::Host {
        tr: crate::i18n::tr,
        ui: controller::ui_handle,
        net_ok: || crate::perms::allowed("pipe", "net"),
        share: |ui, title, text| crate::ctl_share::share(ui, title, text),
        toast: controller::toast,
        pick_file: |ui, answer| {
            crate::ctl_pick::ask(ui, &crate::i18n::tr("Choose the file with your channels"), false, false, "Downloads", move |v| answer(v.and_then(|v| v.into_iter().next())));
        },
        play,
        pause: |on| {
            PLAYER.with(|p| {
                if let Some(p) = p.borrow_mut().as_mut() {
                    p.want_playing(!on);
                }
            })
        },
        stop,
        seek: |s| {
            PLAYER.with(|p| {
                if let Some(p) = p.borrow().as_ref() {
                    p.seek_secs(s);
                }
            })
        },
        at: || PLAYER.with(|p| p.borrow().as_ref().map(|p| (p.place(), p.duration(), p.filling())).unwrap_or((0, 0, false))),
        heard: || {
            // the network fell behind: back as soon as there is enough
            if listen() && !PUMP.with(|t| t.running()) {
                pump();
            }
            HEARD.with(|h| h.replace(ui::Heard::Nothing))
        },
        now,
        behind,
        progress: |ui, pos, len, filling| {
            let a = ui.global::<Audio>();
            a.set_buffering(filling);
            a.set_progress(if len > 0 { pos as f32 / len as f32 } else { 0.0 });
            a.set_pos(crate::media::fmt_duration(pos).into());
            a.set_dur(if len > 0 { crate::media::fmt_duration(len).into() } else { "".into() });
        },
        best: || if crate::player::hardware() && crate::yuvgl::available() { 1080 } else { 480 },
        on_screen,
        keep_awake: || crate::keys::LAST_ACTIVITY.store(crate::keys::mono_secs(), std::sync::atomic::Ordering::Relaxed),
        turn,
        open_file: |ui, f, title| {
            if f.extension().is_some_and(|e| e == "m4a") {
                crate::ctl_audio::play_file(ui, f);
                controller::toast(ui, title);
            } else if let Some(u) = crate::media::file_uri(f) {
                crate::ctl_files::play_url(&u, title);
            }
        },
    });
    ui::wire(ui);
}

/// Closed from the recent apps: the sound stops too
pub fn closed() {
    if let Some(ui) = controller::ui_handle() {
        ui::stop(&ui);
    }
}

/// Uninstalled: what it remembers goes with it
pub fn forget() {
    ui::forget();
}

/// The sample pages, for the pictures (screens)
pub fn preview(ui: &Win, mode: &str) {
    ui::demo(ui, mode);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays a video of YouTube without a screen: `cargo test -- --ignored plays_online`
    #[test]
    #[ignore]
    fn plays_online() {
        // keeps to the clock, as a sound card does: fakesink takes all the sound at once
        std::env::set_var("CHEIP_AUDIO_SINK", "fakeaudiosink");
        let s = yt::streams("jNQXAC9IVRw").or_else(|_| yt::streams("dQw4w9WgXcQ")).unwrap();
        let long = yt::streams("dQw4w9WgXcQ").unwrap();
        let f = std::env::temp_dir().join("pipe-test.m3u8");
        let n = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let m = n.clone();
        let mut p = Player::new(480, move |_, _, _| { m.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }).unwrap();
        for (uri, at, pic) in [(long.video.iter().find(|v| v.0 == 360).unwrap().1.clone(), 60, true), (long.audio.clone(), 100, false), (s.video[0].1.clone(), 0, true)] {
            let uri = if uri.starts_with('#') { std::fs::write(&f, uri).unwrap(); format!("file://{}", f.display()) } else { uri };
            n.store(0, std::sync::atomic::Ordering::Relaxed);
            let t = std::time::Instant::now();
            p.load_at(&uri, at).unwrap();
            assert_eq!(p.place(), at);
            let mut began = None;
            while t.elapsed().as_secs() < 14 && began.is_none_or(|b: Duration| t.elapsed() < b + Duration::from_secs(4)) {
                if let Event::Error(e) = p.net_poll() { panic!("{e}") }
                if !p.filling() && began.is_none() { began = Some(t.elapsed()); }
                std::thread::sleep(Duration::from_millis(80));
            }
            let frames = n.load(std::sync::atomic::Ordering::Relaxed);
            println!("from {at}: began {began:?}, at {} of {}, frames {frames}", p.place(), p.duration());
            assert!(began.is_some() && p.place() + 6 >= at + 3 && p.place() <= at + 14 && (frames > 20) == pic);
        }
    }
}
