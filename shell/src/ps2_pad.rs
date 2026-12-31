//! A real game controller on the pages of the PlayStation 2: its buttons move
//! a ring over the games and the settings. The thread sleeps until a button is
//! pressed or a controller is plugged in, and ends when the pages are closed.

use crate::evdev_lite::{self as ev, Device};
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Nav {
    Up,
    Down,
    Left,
    Right,
    Ok,
    Back,
    More,
    Prev,
    Next,
    Start,
    Menu,
}

/// The button that opens the menu over a game (the middle one)
const MODE: u16 = 0x13c;

/// What a button does here; the four directions repeat while held
fn button(code: u16) -> Option<Nav> {
    Some(match code {
        0x130 => Nav::Ok,
        0x131 => Nav::Back,
        0x133 | 0x134 => Nav::More,
        0x136 => Nav::Prev,
        0x137 => Nav::Next,
        0x13b => Nav::Start,
        MODE => Nav::Menu,
        0x220 => Nav::Up,
        0x221 => Nav::Down,
        0x222 => Nav::Left,
        0x223 => Nav::Right,
        _ => return None,
    })
}

/// The way an axis points: a stick has to go more than half way, and to come
/// well back before it counts again
fn way(axis: u16, value: f32, was: Option<Nav>) -> Option<Nav> {
    let (less, more) = if axis.is_multiple_of(2) { (Nav::Left, Nav::Right) } else { (Nav::Up, Nav::Down) };
    let far = |n| if was == Some(n) { 0.35 } else { 0.6 };
    if value < -far(less) {
        Some(less)
    } else if value > far(more) {
        Some(more)
    } else {
        None
    }
}

struct Pad {
    dev: Device,
    /// for the axes 0, 1 (left stick), 16, 17 (cross): lowest and highest
    range: [(i32, i32); 4],
    held: [Option<Nav>; 4],
}

const AXES: [u16; 4] = [0, 1, 16, 17];

/// The controllers there are, without the shell's own on the touch screen
fn pads(mode: i32) -> Vec<Pad> {
    let mut v = Vec::new();
    for e in std::fs::read_dir("/dev/input").into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with("event") {
            continue;
        }
        let place = std::fs::canonicalize(format!("/sys/class/input/{name}")).unwrap_or_default();
        if place.starts_with("/sys/devices/virtual/input") {
            continue;
        }
        let Some(dev) = Device::open(&e.path()).filter(|d| d.has_key(0x130)) else { continue };
        if mode == 1 {
            dev.grab();
        } else {
            dev.only_key(MODE);
        }
        let range = AXES.map(|a| dev.range(a).unwrap_or((-1, 1)));
        v.push(Pad { dev, range, held: [None; 4] });
    }
    v
}

/// Written to wake the thread: it looks at the new mode
static WAKE: Mutex<Option<std::fs::File>> = Mutex::new(None);
static MODE_NOW: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// 0: no controller is listened to. 1: all buttons, for the pages alone.
/// 2: only the button that opens the menu, the game gets everything
pub fn listen(mode: i32, tell: fn(Nav)) {
    use std::sync::atomic::Ordering::SeqCst;
    let mut wake = WAKE.lock().unwrap_or_else(|e| e.into_inner());
    if MODE_NOW.swap(mode, SeqCst) == mode {
        return;
    }
    if let Some(w) = wake.as_mut() {
        if w.write_all(b"x").is_ok() {
            return;
        }
    }
    if mode == 0 {
        return;
    }
    let mut p = [0; 2];
    if unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC) } < 0 {
        return;
    }
    let (r, w) = unsafe { (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1])) };
    *wake = Some(w.into());
    std::thread::spawn(move || loop {
        let m = MODE_NOW.load(SeqCst);
        if m == 0 {
            let mut wake = WAKE.lock().unwrap_or_else(|e| e.into_inner());
            // (opened again in this very moment: it goes on)
            if MODE_NOW.load(SeqCst) == 0 {
                *wake = None;
                return;
            }
            continue;
        }
        round(m, &r, tell);
    });
}

/// Until the mode changes or a controller comes or goes
fn round(mode: i32, wake: &OwnedFd, tell: fn(Nav)) {
    let watch = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
    let watch = (watch >= 0).then(|| unsafe { OwnedFd::from_raw_fd(watch) });
    if let Some(w) = &watch {
        unsafe { libc::inotify_add_watch(w.as_raw_fd(), c"/dev/input".as_ptr(), libc::IN_CREATE | libc::IN_ATTRIB) };
    }
    let mut pads = pads(mode);
    let mut again: Option<(Nav, Instant)> = None;
    loop {
        let fd = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let mut f = vec![fd(wake.as_raw_fd()), fd(watch.as_ref().map_or(-1, |w| w.as_raw_fd()))];
        f.extend(pads.iter().map(|p| fd(p.dev.fd())));
        let wait = again.map_or(-1, |(_, t)| t.saturating_duration_since(Instant::now()).as_millis() as i32 + 1);
        let n = unsafe { libc::poll(f.as_mut_ptr(), f.len() as _, wait) };
        if n < 0 {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        if n == 0 {
            if let Some((nav, t)) = again.as_mut() {
                tell(*nav);
                *t = Instant::now() + Duration::from_millis(110);
            }
            continue;
        }
        if f[0].revents != 0 {
            let mut b = [0u8; 16];
            unsafe { libc::read(wake.as_raw_fd(), b.as_mut_ptr().cast(), b.len()) };
            return;
        }
        if f[1].revents != 0 {
            // a moment for udev to give it its rights
            std::thread::sleep(Duration::from_millis(400));
            return;
        }
        for (p, f) in pads.iter_mut().zip(&f[2..]).filter(|(_, f)| f.revents != 0) {
            let _ = f;
            let Ok(events) = p.dev.read_events() else {
                // unplugged
                std::thread::sleep(Duration::from_millis(200));
                return;
            };
            for e in events {
                let mut go = |nav: Option<Nav>, down: bool| {
                    let turns = |n| matches!(n, Nav::Up | Nav::Down | Nav::Left | Nav::Right);
                    match nav {
                        Some(n) if down => {
                            tell(n);
                            if turns(n) {
                                again = Some((n, Instant::now() + Duration::from_millis(380)));
                            }
                        }
                        Some(n) if again.is_some_and(|(a, _)| a == n) => again = None,
                        _ => {}
                    }
                };
                if e.kind == ev::EV_KEY && e.value < 2 {
                    go(button(e.code), e.value == 1);
                } else if let (ev::EV_ABS, Some(i)) = (e.kind, AXES.iter().position(|a| *a == e.code)) {
                    let (low, high) = p.range[i];
                    let v = (e.value - low) as f32 / (high - low).max(1) as f32 * 2.0 - 1.0;
                    let (was, now) = (p.held[i], way(e.code, v, p.held[i]));
                    if was != now {
                        p.held[i] = now;
                        go(was, false);
                        go(now, true);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stick_counts_once() {
        assert_eq!(way(0, -0.7, None), Some(Nav::Left));
        assert_eq!(way(0, -0.5, None), None);
        assert_eq!(way(0, -0.5, Some(Nav::Left)), Some(Nav::Left));
        assert_eq!(way(1, 0.7, None), Some(Nav::Down));
        assert_eq!(way(17, -1.0, None), Some(Nav::Up));
        assert_eq!(way(1, 0.1, Some(Nav::Down)), None);
        assert_eq!((button(0x130), button(MODE), button(30)), (Some(Nav::Ok), Some(Nav::Menu), None));
    }
}
