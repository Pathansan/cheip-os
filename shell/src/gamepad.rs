//! A game controller on the touch screen: for games and emulators that only
//! know real controllers. The fingers come from the input backend before Slint
//! sees them (every finger, at once), and go out through the kernel's uinput as
//! a controller every program knows. The interface only draws it.

use std::sync::atomic::{AtomicBool, Ordering};

const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const HAT_X: u16 = 16;
const HAT_Y: u16 = 17;
/// The buttons of an Xbox 360 controller as the kernel's driver numbers them
const KEYS: [u16; 11] = [0x130, 0x131, 0x133, 0x134, 0x136, 0x137, 0x13a, 0x13b, 0x13c, 0x13d, 0x13e];

/// The controller is on the screen: several fingers are play, not gestures
pub static LIVE: AtomicBool = AtomicBool::new(false);

pub fn live() -> bool {
    LIVE.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Does {
    Key(u16),
    /// a trigger, pressed all the way: the axis it is
    Trigger(u16),
    Dpad,
    /// a stick: its X axis (Y is the next one)
    Stick(u16),
}

#[derive(Clone, Debug)]
pub struct Item {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// what is drawn on it ("cross", "circle"... are PlayStation's shapes)
    pub label: &'static str,
    pub does: Does,
}

impl Item {
    fn round(&self) -> bool {
        self.w == self.h
    }

    /// The finger is on it, with some room around: thumbs do not see
    fn hit(&self, x: f32, y: f32, room: f32) -> bool {
        let (cx, cy) = (self.x + self.w / 2.0, self.y + self.h / 2.0);
        if self.round() {
            (x - cx).hypot(y - cy) <= self.w / 2.0 + room
        } else {
            (x - cx).abs() <= self.w / 2.0 + room && (y - cy).abs() <= self.h / 2.0 + room
        }
    }
}

/// Where everything sits in a window of this size, in points: the thumbs'
/// corners sideways, the lower half upright
pub fn layout(w: f32, h: f32) -> Vec<Item> {
    let u = (h / 360.0).min(w / 456.0).min(1.3);
    let top = h - 360.0 * u;
    let mut v = Vec::new();
    let mut put = |cx: f32, cy: f32, iw: f32, ih: f32, label, does| {
        v.push(Item { x: cx - iw * u / 2.0, y: top + (cy - ih / 2.0) * u, w: iw * u, h: ih * u, label, does });
    };
    let r = |x: f32| w - x * u;
    put(66.0 * u, 34.0, 84.0, 36.0, "L2", Does::Trigger(2));
    put(66.0 * u, 78.0, 84.0, 36.0, "L1", Does::Key(0x136));
    put(r(66.0), 34.0, 84.0, 36.0, "R2", Does::Trigger(5));
    put(r(66.0), 78.0, 84.0, 36.0, "R1", Does::Key(0x137));
    put(88.0 * u, 172.0, 124.0, 124.0, "", Does::Dpad);
    put(r(88.0), 130.0, 50.0, 50.0, "triangle", Does::Key(0x134));
    put(r(46.0), 172.0, 50.0, 50.0, "circle", Does::Key(0x131));
    put(r(88.0), 214.0, 50.0, 50.0, "cross", Does::Key(0x130));
    put(r(130.0), 172.0, 50.0, 50.0, "square", Does::Key(0x133));
    put(168.0 * u, 278.0, 96.0, 96.0, "", Does::Stick(0));
    put(r(168.0), 278.0, 96.0, 96.0, "", Does::Stick(3));
    put(66.0 * u, 296.0, 42.0, 42.0, "L3", Does::Key(0x13d));
    put(r(66.0), 296.0, 42.0, 42.0, "R3", Does::Key(0x13e));
    // between the sticks sideways, between the shoulder buttons upright
    let (dx, y) = if w / u > 620.0 { (42.0, 306.0) } else { (40.0, 78.0) };
    put(w / 2.0 - dx * u, y, 68.0, 28.0, "SELECT", Does::Key(0x13a));
    put(w / 2.0 + dx * u, y, 68.0, 28.0, "START", Does::Key(0x13b));
    // the emulator's own menu (the middle button of a real one)
    put(w / 2.0, y - 38.0, 68.0, 28.0, "MENU", Does::Key(0x13c));
    v
}

/// An event for the kernel: type, code, value
pub type Out = (u16, u16, i32);

/// Which finger holds what
#[derive(Default)]
pub struct Pad {
    pub items: Vec<Item>,
    /// per finger: the item it holds now, and whether it may slide to others
    held: [Option<(Option<usize>, bool)>; 32],
    /// per item: where its knob is, -1..1
    pub at: Vec<(f32, f32)>,
    room: f32,
}

impl Pad {
    pub fn new(w: f32, h: f32) -> Self {
        let items = layout(w, h);
        let room = items.first().map_or(0.0, |i| i.h / 5.0);
        Pad { at: vec![(0.0, 0.0); items.len()], items, held: [None; 32], room }
    }

    pub fn pressed(&self, i: usize) -> bool {
        self.held.iter().flatten().any(|(n, _)| *n == Some(i))
    }

    /// The nearest item under the finger
    fn find(&self, x: f32, y: f32, buttons_only: bool) -> Option<usize> {
        let far = |i: &Item| (x - i.x - i.w / 2.0).hypot(y - i.y - i.h / 2.0);
        self.items
            .iter()
            .enumerate()
            .filter(|(_, i)| !buttons_only || matches!(i.does, Does::Key(_) | Does::Trigger(_)))
            .filter(|(_, i)| i.hit(x, y, self.room))
            .min_by(|(_, a), (_, b)| far(a).total_cmp(&far(b)))
            .map(|(n, _)| n)
    }

    fn turn(&mut self, n: usize, x: f32, y: f32, out: &mut Vec<Out>) {
        let i = &self.items[n];
        let (dx, dy) = ((x - i.x - i.w / 2.0) / (i.w / 2.0), (y - i.y - i.h / 2.0) / (i.h / 2.0));
        let far = dx.hypot(dy);
        match i.does {
            Does::Stick(axis) => {
                let k = if far > 1.0 { 1.0 / far } else { 1.0 };
                self.at[n] = (dx * k, dy * k);
                out.push((EV_ABS, axis, (dx * k * 32767.0) as i32));
                out.push((EV_ABS, axis + 1, (dy * k * 32767.0) as i32));
            }
            Does::Dpad => {
                // eight directions; the very middle is none
                let way = |a: f32| if far < 0.2 || a.abs() < far * 0.38 { 0.0 } else { a.signum() };
                self.at[n] = (way(dx), way(dy));
                out.push((EV_ABS, HAT_X, way(dx) as i32));
                out.push((EV_ABS, HAT_Y, way(dy) as i32));
            }
            _ => {}
        }
    }

    fn set(&mut self, n: usize, down: bool, out: &mut Vec<Out>) {
        match self.items[n].does {
            Does::Key(k) => out.push((EV_KEY, k, down as i32)),
            Does::Trigger(a) => out.push((EV_ABS, a, if down { 255 } else { 0 })),
            Does::Stick(a) if !down => {
                self.at[n] = (0.0, 0.0);
                out.extend([(EV_ABS, a, 0), (EV_ABS, a + 1, 0)]);
            }
            Does::Dpad if !down => {
                self.at[n] = (0.0, 0.0);
                out.extend([(EV_ABS, HAT_X, 0), (EV_ABS, HAT_Y, 0)]);
            }
            _ => {}
        }
    }

    /// A finger (kind 0 down, 1 move, 2 up). None: not the controller's
    pub fn touch(&mut self, kind: i32, slot: i32, x: f32, y: f32) -> Option<Vec<Out>> {
        let slot = usize::try_from(slot).ok().filter(|s| *s < 32)?;
        let mut out = Vec::new();
        match (kind, self.held[slot]) {
            (0, _) => {
                let n = self.find(x, y, false)?;
                let slides = matches!(self.items[n].does, Does::Key(_) | Does::Trigger(_));
                let already = self.pressed(n);
                self.held[slot] = Some((Some(n), slides));
                if !already {
                    self.set(n, true, &mut out);
                    self.turn(n, x, y, &mut out);
                }
            }
            (1, Some((Some(n), false))) => self.turn(n, x, y, &mut out),
            (1, Some((was, true))) => {
                // a thumb rolls from one button to the next without lifting
                let now = self.find(x, y, true);
                if now != was {
                    let already = now.is_some_and(|n| self.pressed(n));
                    self.held[slot] = Some((now, true));
                    if let Some(n) = was.filter(|n| !self.pressed(*n)) {
                        self.set(n, false, &mut out);
                    }
                    if let Some(n) = now.filter(|_| !already) {
                        self.set(n, true, &mut out);
                    }
                }
            }
            (2, Some((was, _))) => {
                self.held[slot] = None;
                if let Some(n) = was.filter(|n| !self.pressed(*n)) {
                    self.set(n, false, &mut out);
                }
            }
            (_, None) => return None,
            _ => {}
        }
        Some(out)
    }

    /// Everything let go (the controller leaves the screen)
    pub fn release(&mut self) -> Vec<Out> {
        let mut out = Vec::new();
        for n in 0..self.items.len() {
            if self.pressed(n) {
                self.set(n, false, &mut out);
            }
        }
        self.held = [None; 32];
        out
    }
}

/// The controller as the kernel knows it; gone when dropped
struct Port(std::fs::File);

impl Port {
    #[cfg(target_os = "linux")]
    fn open() -> std::io::Result<Port> {
        use std::io::Write;
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_CLOEXEC | libc::O_NONBLOCK).open("/dev/uinput")?;
        // _IOW('U', nr, int)
        let set = |nr: u32, v: u16| {
            let req = (1u32 << 30) | (4 << 16) | (0x55 << 8) | nr;
            match unsafe { libc::ioctl(f.as_raw_fd(), req as _, v as libc::c_int) } {
                n if n < 0 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            }
        };
        set(100, EV_KEY)?;
        set(100, EV_ABS)?;
        for k in KEYS {
            set(101, k)?;
        }
        // struct uinput_user_dev: the name, who it is, then for each of the
        // 64 axes its highest, lowest, noise and dead zone
        let mut d = [0u8; 80 + 8 + 4 + 4 * 64 * 4];
        let name = b"Microsoft X-Box 360 pad";
        d[..name.len()].copy_from_slice(name);
        for (n, v) in [3u16, 0x045e, 0x028e, 0x0110].into_iter().enumerate() {
            d[80 + n * 2..82 + n * 2].copy_from_slice(&v.to_ne_bytes());
        }
        for (axis, low, high) in
            [(0u16, -32768i32, 32767i32), (1, -32768, 32767), (3, -32768, 32767), (4, -32768, 32767), (2, 0, 255), (5, 0, 255), (HAT_X, -1, 1), (HAT_Y, -1, 1)]
        {
            set(103, axis)?;
            let at = 92 + axis as usize * 4;
            d[at..at + 4].copy_from_slice(&high.to_ne_bytes());
            d[at + 256..at + 260].copy_from_slice(&low.to_ne_bytes());
        }
        f.write_all(&d)?;
        // UI_DEV_CREATE
        if unsafe { libc::ioctl(f.as_raw_fd(), 0x5501 as _) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Port(f))
    }

    #[cfg(not(target_os = "linux"))]
    fn open() -> std::io::Result<Port> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    fn send(&mut self, out: &[Out]) {
        use std::io::Write;
        // struct input_event: two longs of time (the kernel fills them in)
        const TIME: usize = 2 * std::mem::size_of::<usize>();
        let mut b = Vec::with_capacity((out.len() + 1) * (TIME + 8));
        for (t, c, v) in out.iter().chain(&[(0, 0, 0)]) {
            b.extend([0u8; TIME]);
            b.extend(t.to_ne_bytes());
            b.extend(c.to_ne_bytes());
            b.extend(v.to_ne_bytes());
        }
        let _ = self.0.write_all(&b);
    }
}

#[derive(Default)]
struct State {
    pad: Pad,
    port: Option<Port>,
    model: Option<std::rc::Rc<slint::VecModel<crate::PadKey>>>,
}

thread_local! {
    static STATE: std::cell::RefCell<State> = std::cell::RefCell::default();
}

fn row(p: &Pad, n: usize) -> crate::PadKey {
    let i = &p.items[n];
    crate::PadKey {
        x: i.x,
        y: i.y,
        w: i.w,
        h: i.h,
        label: i.label.into(),
        kind: match i.does {
            Does::Key(_) | Does::Trigger(_) => 0,
            Does::Dpad => 1,
            Does::Stick(_) => 2,
        },
        on: p.pressed(n),
        kx: p.at[n].0,
        ky: p.at[n].1,
    }
}

/// From the backend, for every finger. True: the controller took it, nothing
/// else may see it
pub fn touch(kind: i32, slot: i32, x: f32, y: f32) -> bool {
    if !live() {
        return false;
    }
    let pressed = STATE.with(|s| {
        let s = &mut *s.borrow_mut();
        let out = s.pad.touch(kind, slot, x, y)?;
        if !out.is_empty() {
            if let Some(p) = &mut s.port {
                p.send(&out);
            }
            if let Some(m) = &s.model {
                use slint::Model;
                for n in 0..s.pad.items.len() {
                    let r = row(&s.pad, n);
                    if m.row_data(n).is_some_and(|old| old != r) {
                        m.set_row_data(n, r);
                    }
                }
            }
        }
        let menu = out.contains(&(EV_KEY, 0x13c, 1));
        Some((out.iter().any(|(t, c, v)| (*t == EV_KEY && *v == 1) || (*t == EV_ABS && matches!(c, 2 | 5) && *v == 255)), menu))
    });
    if let Some((true, menu)) = pressed {
        if let Some(ui) = crate::controller::ui_handle() {
            use slint::ComponentHandle;
            ui.global::<crate::Shell>().invoke_haptic();
            // PlayStation 2 has a menu of the shell's own
            if menu && ui.global::<crate::Ps2>().get_playing() {
                ui.global::<crate::Ps2>().invoke_open_menu();
            }
        }
    }
    pressed.is_some()
}

/// Emulators without touch controls of their own start with it on
fn wanted(app: &str) -> bool {
    crate::controller::shared()
        .and_then(|st| st.try_borrow().ok().and_then(|s| s.store.data.prefs.get(&format!("touchpad:{app}")).map(|v| v == "1")))
        .unwrap_or(app.contains("armsx2"))
}

/// The controller is plugged in (before the program starts: some look for
/// controllers only then) or out
fn plug(on: bool) -> bool {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if !on {
            s.port = None;
        } else if s.port.is_none() {
            match Port::open() {
                Ok(p) => s.port = Some(p),
                Err(e) => eprintln!("gamepad: no controller, /dev/uinput: {e}"),
            }
        }
        s.port.is_some()
    })
}

/// An outside app comes to the front
pub fn app_opened(g: &crate::Shell, app: &str) {
    let able = crate::linux_apps::by_id(app).is_some_and(|a| a.full);
    g.set_pad_able(able);
    g.set_pad_on(false);
    if able {
        // a moment later: the settings are held while an app opens
        let app = app.to_string();
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            use slint::ComponentHandle;
            if let Some(ui) = crate::controller::ui_handle() {
                ui.global::<crate::Shell>().set_pad_on(wanted(&app) && plug(true));
            }
        });
    }
}

pub fn wire(ui: &crate::AppWindow) {
    use slint::ComponentHandle;
    let g = ui.global::<crate::Shell>();
    let w = ui.as_weak();
    g.on_pad_toggle(move || {
        let Some(ui) = w.upgrade() else { return };
        let g = ui.global::<crate::Shell>();
        let on = !g.get_pad_on();
        crate::controller::remember(&format!("touchpad:{}", g.get_app_id()), if on { "1" } else { "0" }.into());
        g.set_pad_on(plug(on));
    });
    let w = ui.as_weak();
    g.on_pad_area(move |live, width, height| {
        let Some(ui) = w.upgrade() else { return };
        STATE.with(|s| {
            let s = &mut *s.borrow_mut();
            let out = s.pad.release();
            if let Some(p) = s.port.as_mut().filter(|_| !out.is_empty()) {
                p.send(&out);
            }
            s.pad = if live { Pad::new(width, height) } else { Pad::default() };
            let m = std::rc::Rc::new(slint::VecModel::from((0..s.pad.items.len()).map(|n| row(&s.pad, n)).collect::<Vec<_>>()));
            ui.global::<crate::Shell>().set_pad_keys(m.clone().into());
            s.model = Some(m);
        });
        LIVE.store(live, Ordering::Relaxed);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mid(p: &Pad, does: Does) -> (f32, f32) {
        let i = p.items.iter().find(|i| i.does == does).unwrap();
        (i.x + i.w / 2.0, i.y + i.h / 2.0)
    }

    #[test]
    fn everything_fits_and_nothing_overlaps() {
        for (w, h) in [(640.0, 360.0), (731.0, 411.0), (360.0, 640.0), (411.0, 731.0), (1280.0, 800.0), (800.0, 1280.0)] {
            let v = layout(w, h);
            for (n, a) in v.iter().enumerate() {
                assert!(a.x >= 0.0 && a.y >= 0.0 && a.x + a.w <= w && a.y + a.h <= h, "{w}x{h} {a:?}");
                for b in &v[n + 1..] {
                    let apart = if a.round() && b.round() {
                        (a.x + a.w / 2.0 - b.x - b.w / 2.0).hypot(a.y + a.h / 2.0 - b.y - b.h / 2.0) >= (a.w + b.w) / 2.0
                    } else {
                        a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y
                    };
                    assert!(apart, "{w}x{h} {a:?} over {b:?}");
                }
            }
        }
    }

    #[test]
    fn a_stick_and_two_buttons_at_once() {
        let mut p = Pad::new(640.0, 360.0);
        let (sx, sy) = mid(&p, Does::Stick(0));
        assert_eq!(p.touch(0, 0, sx, sy), Some(vec![(EV_ABS, 0, 0), (EV_ABS, 1, 0)]));
        let (cx, cy) = mid(&p, Does::Key(0x130));
        assert_eq!(p.touch(0, 1, cx, cy), Some(vec![(EV_KEY, 0x130, 1)]));
        let (rx, ry) = mid(&p, Does::Trigger(5));
        assert_eq!(p.touch(0, 2, rx, ry), Some(vec![(EV_ABS, 5, 255)]));
        // far outside the stick: all the way, and still the stick's finger
        assert_eq!(p.touch(1, 0, sx + 300.0, sy), Some(vec![(EV_ABS, 0, 32767), (EV_ABS, 1, 0)]));
        assert_eq!(p.touch(2, 1, cx, cy), Some(vec![(EV_KEY, 0x130, 0)]));
        assert_eq!(p.release(), vec![(EV_ABS, 5, 0), (EV_ABS, 0, 0), (EV_ABS, 1, 0)]);
        assert_eq!(p.touch(1, 0, sx, sy), None);
    }

    #[test]
    fn a_thumb_rolls_between_buttons_and_the_rest_is_the_games() {
        let mut p = Pad::new(640.0, 360.0);
        let (ax, ay) = mid(&p, Does::Key(0x130));
        let (bx, by) = mid(&p, Does::Key(0x131));
        p.touch(0, 0, ax, ay);
        assert_eq!(p.touch(1, 0, bx, by), Some(vec![(EV_KEY, 0x130, 0), (EV_KEY, 0x131, 1)]));
        assert_eq!(p.touch(2, 0, bx, by), Some(vec![(EV_KEY, 0x131, 0)]));
        assert_eq!(p.touch(0, 0, 320.0, 150.0), None);
        assert_eq!(p.touch(1, 0, ax, ay), None);
    }

    #[test]
    fn the_dpad_has_eight_ways() {
        let mut p = Pad::new(640.0, 360.0);
        let (x, y) = mid(&p, Does::Dpad);
        assert_eq!(p.touch(0, 0, x, y - 40.0), Some(vec![(EV_ABS, HAT_X, 0), (EV_ABS, HAT_Y, -1)]));
        assert_eq!(p.touch(1, 0, x + 30.0, y + 30.0), Some(vec![(EV_ABS, HAT_X, 1), (EV_ABS, HAT_Y, 1)]));
        assert_eq!(p.touch(2, 0, x, y), Some(vec![(EV_ABS, HAT_X, 0), (EV_ABS, HAT_Y, 0)]));
    }
}
