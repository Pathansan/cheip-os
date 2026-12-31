//! Wayland compositor for outside apps (the browser, later Android through
//! Waydroid). The protocol side runs on its own thread; the shell draws the
//! windows: every new frame of an app is put together here (surface, its
//! subsurfaces and popups) into one RGBA picture and handed to the UI thread,
//! which shows it in the app window like a system app. Touch and keys from
//! the shell come back here and go to the app.
//!
//! Buffers are shared memory (wl_shm): the apps draw on the CPU (GTK with the
//! cairo renderer, Firefox with software WebRender). GPU buffers (dmabuf) are
//! shown as textures without a copy when the shell draws with the GPU.
//!
//! Cost per frame matters on the Lumia (one screen is 720x1224x4 = 3.5 MB):
//! - a commit copies only the rectangles the app says it damaged into a
//!   buffer kept per surface, so a blinking caret copies a few rows, not the
//!   whole page;
//! - on the GPU path the pixels stay in the app's own byte order and the shell
//!   uploads only the damaged rows into a texture it keeps (no swizzle, no
//!   new texture per frame);
//! - frame callbacks go out once the shell has drawn the frame, so the app
//!   draws at the display's pace and never faster than the shell can show.

use std::collections::HashMap;
use std::os::unix::io::OwnedFd;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use smithay::backend::allocator::{dmabuf::Dmabuf, Buffer, Format, Fourcc, Modifier};
use smithay::delegate_compositor;
use smithay::delegate_dmabuf;
use smithay::delegate_text_input_manager;
use smithay::wayland::text_input::{TextInputHandle, TextInputManagerState};
use smithay::delegate_data_device;
use smithay::delegate_idle_inhibit;
use smithay::delegate_kde_decoration;
use smithay::delegate_output;
use smithay::delegate_seat;
use smithay::delegate_shm;
use smithay::delegate_xdg_decoration;
use smithay::delegate_xdg_shell;
use smithay::delegate_fractional_scale;
use smithay::delegate_viewporter;
use smithay::wayland::fractional_scale::{with_fractional_scale, FractionalScaleHandler, FractionalScaleManagerState};
use smithay::wayland::viewporter::{ViewportCachedState, ViewporterState};
use smithay::input::keyboard::{FilterResult, XkbConfig};
use smithay::input::pointer::{AxisFrame, ButtonEvent, MotionEvent as MouseMotion};
use smithay::input::touch::{DownEvent, MotionEvent, UpEvent};
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::output::{Mode, Output, PhysicalProperties, Scale, Subpixel};
use smithay::reexports::calloop::{channel, generic::Generic, EventLoop, Interest, PostAction};
use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as Decoration;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration_manager::Mode as KdeDecoration;
use smithay::reexports::wayland_server::backend::{ClientData, ClientId, DisconnectReason};
use smithay::reexports::wayland_server::protocol::{wl_buffer, wl_output, wl_seat, wl_shm, wl_surface::WlSurface};
use smithay::reexports::wayland_server::{Client, Display, Resource};
use smithay::utils::{Logical, Point, Rectangle, Serial, Transform, SERIAL_COUNTER};
use smithay::wayland::buffer::BufferHandler;
use smithay::wayland::dmabuf::{get_dmabuf, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier};
use smithay::wayland::compositor::{
    get_parent, send_surface_state, with_states, with_surface_tree_downward, BufferAssignment, CompositorClientState, Damage,
    CompositorHandler, CompositorState, SubsurfaceCachedState, SurfaceAttributes, SurfaceData, TraversalAction, with_surface_tree_upward,
};
use smithay::wayland::idle_inhibit::{IdleInhibitHandler, IdleInhibitManagerState};
use smithay::wayland::output::{OutputHandler, OutputManagerState};
use smithay::wayland::selection::data_device::{
    ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
};
use smithay::wayland::selection::SelectionHandler;
use smithay::wayland::shell::kde::decoration::{KdeDecorationHandler, KdeDecorationState};
use smithay::wayland::shell::xdg::decoration::{XdgDecorationHandler, XdgDecorationState};
use smithay::wayland::shell::xdg::{
    PopupSurface, PositionerState, SurfaceCachedState as XdgCachedState, ToplevelSurface, XdgShellHandler, XdgShellState, XdgToplevelSurfaceData,
};
use smithay::wayland::shm::{with_buffer_contents, ShmHandler, ShmState};
use smithay::wayland::socket::ListeningSocketSource;

/// The shell imports app buffers as GPU textures (set by ToWl::Gpu)
static GPU: AtomicBool = AtomicBool::new(false);

/// Screen pixels per point of the apps' pictures: 2 on a 720p phone
static SCALE: AtomicI32 = AtomicI32::new(2);

fn scale() -> i32 {
    SCALE.load(Ordering::Relaxed)
}

/// The same not rounded, in 120ths (420 is 3.5): what the screen really has
static EXACT: AtomicI32 = AtomicI32::new(240);

fn exact_scale() -> f64 {
    EXACT.load(Ordering::Relaxed) as f64 / 120.0
}

/// The app on the screen asks for it to stay on (a video, a game)
pub static KEEP_ON: AtomicBool = AtomicBool::new(false);

/// One surface of a window on the GPU path, in window points
pub struct Layer {
    /// the surface, stable while it lives (to keep its texture)
    pub key: u64,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub content: LayerContent,
}

pub enum LayerContent {
    /// same picture as in the last scene
    Keep,
    /// a new GPU buffer: make it a texture, give `token` back once replaced
    Dma { w: i32, h: i32, fourcc: u32, modifier: u64, fd: std::os::fd::OwnedFd, offset: u32, stride: u32, token: u64 },
    /// shared memory pixels kept by the compositor (premultiplied, `w` x `h`,
    /// rows of w*4 bytes, BGRA when `bgra`): the shell keeps a texture per
    /// surface and uploads only the `damage` rows (y0, y1). Sent on every
    /// scene, with no damage when nothing changed, so a shell that lost its
    /// texture (window hidden and shown) can upload it whole again
    Shm { w: i32, h: i32, bgra: bool, pixels: Arc<Mutex<Vec<u8>>>, damage: Vec<(i32, i32)> },
}

/// From the compositor to the shell
pub enum ToUi {
    /// The window as layers (surface, subsurfaces, popups): GPU buffers are
    /// shown without a copy. Firefox draws the page in a subsurface
    Scene { id: u32, layers: Vec<Layer> },
    /// A new window (an app's main window), and the process it belongs to
    Opened { id: u32, app_id: String, title: String, pid: i32 },
    Title { id: u32, title: String },
    /// A new picture of the window: RGBA, premultiplied, w x h pixels, in
    /// the buffer type the shell's image takes (no copy on the UI side)
    Frame { id: u32, buf: slint::SharedPixelBuffer<slint::Rgba8Pixel> },
    Closed { id: u32 },
    /// Two apps at once: the one touched last (keyboard, back)
    Front { id: u32 },
    /// The window asked for the whole screen, or gave it back
    Fullscreen { id: u32, on: bool },
    /// The app wants text (a field got focus) or not any more
    Keyboard(bool),
    /// Whether the app on the screen says when it wants text at all: one that
    /// never does needs a way to call the keyboard
    KnowsText(bool),
    /// A new GPU frame of the window, shown without a copy: the shell makes
    /// it a texture. Give `token` back (ToWl::Release) once it is replaced
    Dma { id: u32, w: i32, h: i32, fourcc: u32, modifier: u64, fd: std::os::fd::OwnedFd, offset: u32, stride: u32, token: u64 },
}

/// From the shell to the compositor
pub enum ToWl {
    /// Touch in window points (logical): 0 down, 1 move, 2 up. `time` is when
    /// the finger did it (monotonic ms, now_ms()), not when it got here: apps
    /// work out the speed of a swipe from it
    Touch { id: u32, kind: u8, slot: i32, x: f64, y: f64, time: u32 },
    /// The fingers' positions sent so far belong to one moment: the app gets
    /// them together (a pinch is two fingers moving at once)
    TouchFrame,
    /// Text typed on the shell keyboard
    Text(String),
    /// The same, as key presses only: a game reads keys, not text
    Typed(String),
    /// A key by evdev code (backspace, enter, arrows, KEY_BACK for Android)
    Key(u32),
    /// A key goes down (true) or comes up: held as long as the finger is on it
    Hold(u32, bool),
    /// Keys held, then a key (Alt+Left: back in a browser)
    Chord(Vec<u32>, u32),
    /// One step back in this window: an open menu closes, then a window
    /// opened over another one; else Alt+Left, back in most apps
    Back { id: u32 },
    /// Window size in points (the space under the status bar)
    Size { w: i32, h: i32 },
    /// Two apps at once: this window shares the screen with the shown one,
    /// the upper (or left) one gets `part` (0 to 1) of it; `low`: the shown
    /// one is the lower. None: alone
    Split(Option<(u32, f32, bool)>),
    /// Ask the app to close the window
    Close { id: u32 },
    /// The shell shows this window (frames are made only for it)
    Show(Option<u32>),
    /// The shell's GPU can take app buffers as textures (true) or not
    Gpu(bool),
    /// A GPU frame is no longer on screen: its buffer goes back to the app
    Release(u64),
    /// The shell has drawn the last frame it was given: the compositor may
    /// send the next one and tell the app to draw again (frame callbacks)
    Presented,
}

/// Now on the clock of the input events (CLOCK_MONOTONIC, ms)
pub fn now_ms() -> u32 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    (ts.tv_sec as u64 * 1000 + ts.tv_nsec as u64 / 1_000_000) as u32
}

pub struct Handle {
    pub tx: channel::Sender<ToWl>,
    /// The UI took the last frame: the compositor may make the next one
    pub taken: Arc<AtomicBool>,
    pub socket: String,
}

/// The surface's current GPU buffer, kept (not released) while on screen
struct SurfaceDma {
    buf: wl_buffer::WlBuffer,
    dma: Dmabuf,
    fresh: bool,
    scale: i32,
}

#[derive(Default)]
struct SurfacePixels {
    w: i32,
    h: i32,
    scale: i32,
    /// new content counter, and the one last sent in a scene
    version: u64,
    sent: u64,
    /// The surface's picture, premultiplied, rows of w*4 bytes. Kept between
    /// commits so a commit copies only what it damaged; shared with the UI
    /// thread, which uploads the damaged rows into its texture from here
    pixels: Arc<Mutex<Vec<u8>>>,
    /// byte order in `pixels`: BGRA (the app's own ARGB8888 bytes, kept as
    /// they are on the GPU path) or RGBA (what the CPU path draws)
    bgra: bool,
    /// rows changed since the last scene, in buffer pixels
    damage: Vec<(i32, i32)>,
}

/// A damaged rectangle in buffer pixels
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

/// Rows (y0, y1) touched by a list of row ranges, sorted and merged, so the
/// shell uploads every row once
fn merge_rows(mut rows: Vec<(i32, i32)>) -> Vec<(i32, i32)> {
    rows.retain(|r| r.1 > r.0);
    rows.sort_unstable();
    let mut out: Vec<(i32, i32)> = Vec::with_capacity(rows.len());
    for r in rows {
        match out.last_mut() {
            Some(l) if r.0 <= l.1 => l.1 = l.1.max(r.1),
            _ => out.push(r),
        }
    }
    out
}

/// Copy one rectangle of a client buffer into the kept picture. `swap`
/// exchanges R and B (ARGB8888 bytes are B G R A in memory), `opaque` sets
/// alpha to 255 (the X formats leave that byte undefined). A whole pixel is
/// one u32, so the compiler turns the loops into NEON on the phone; with
/// nothing to change the row is a plain memcpy
fn copy_rect(src: &[u8], stride: usize, dst: &mut [u8], w: usize, r: Rect, swap: bool, opaque: bool) {
    let amask: u32 = if opaque { 0xff00_0000 } else { 0 };
    let (x0, x1) = (r.x as usize * 4, (r.x + r.w) as usize * 4);
    for y in r.y as usize..(r.y + r.h) as usize {
        let s = &src[y * stride + x0..y * stride + x1];
        let o = &mut dst[y * w * 4 + x0..y * w * 4 + x1];
        if !swap && !opaque {
            o.copy_from_slice(s);
            continue;
        }
        for (sp, op) in s.chunks_exact(4).zip(o.chunks_exact_mut(4)) {
            let v = u32::from_le_bytes([sp[0], sp[1], sp[2], sp[3]]);
            let v = if swap { (v & 0xff00_ff00) | ((v >> 16) & 0xff) | ((v & 0xff) << 16) } else { v };
            op.copy_from_slice(&(v | amask).to_le_bytes());
        }
    }
}

/// Damage of a commit in buffer pixels, clipped to the buffer. None means
/// the whole buffer: no damage given, or surface damage we can't map to
/// buffer pixels exactly (a viewport scales it, a transform turns it)
fn buffer_damage(damage: &[Damage], scale: i32, scaled: bool, transformed: bool, w: i32, h: i32) -> Option<Vec<Rect>> {
    if damage.is_empty() || transformed {
        return None;
    }
    let mut out = Vec::with_capacity(damage.len());
    for d in damage {
        let (x, y, rw, rh) = match d {
            Damage::Buffer(r) => (r.loc.x, r.loc.y, r.size.w, r.size.h),
            Damage::Surface(_) if scaled => return None,
            Damage::Surface(r) => (r.loc.x.saturating_mul(scale), r.loc.y.saturating_mul(scale), r.size.w.saturating_mul(scale), r.size.h.saturating_mul(scale)),
        };
        let (x0, y0) = (x.clamp(0, w), y.clamp(0, h));
        let (x1, y1) = (x.saturating_add(rw).clamp(0, w), y.saturating_add(rh).clamp(0, h));
        if x1 > x0 && y1 > y0 {
            out.push(Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 });
        }
    }
    // many small rectangles: one bounding box is cheaper than many short rows
    if out.len() > 32 {
        let x0 = out.iter().map(|r| r.x).min().unwrap_or(0);
        let y0 = out.iter().map(|r| r.y).min().unwrap_or(0);
        let x1 = out.iter().map(|r| r.x + r.w).max().unwrap_or(w);
        let y1 = out.iter().map(|r| r.y + r.h).max().unwrap_or(h);
        out = vec![Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }];
    }
    Some(out)
}

struct Win {
    id: u32,
    top: ToplevelSurface,
    title: String,
    dirty: bool,
    /// windows under a dialog or a second window of the same app: the new
    /// one takes the place of the app's window (shown and touched) until it
    /// closes, then the one under it comes back (Flare's error dialog took
    /// every touch, unseen)
    under: Vec<ToplevelSurface>,
    /// the app: its process group, and whether its connection ended
    group: i32,
    ended: Arc<AtomicBool>,
    /// the name it gave itself (Android: "waydroid." and the package)
    app_id: String,
}

/// The app_id of the window Waydroid puts Android's keyboard in
const ANDROID_IME: &str = "waydroid.InputMethod";

/// Android's windows that belong over the app on screen: its keyboard, and
/// the questions of the system ("install this app?", a permission). Waydroid
/// gives each a window of its own; never shown, so nothing could be answered
const ANDROID_OVER: [&str; 4] = [
    ANDROID_IME,
    "waydroid.com.android.packageinstaller",
    "waydroid.com.google.android.packageinstaller",
    "waydroid.com.android.permissioncontroller",
];

fn is_android(app_id: &str) -> bool {
    app_id.starts_with("waydroid")
}

/// A window from its creation to its place on the screen: what it is (app,
/// title, the window it belongs to) comes with its first commit, its first
/// picture later
struct Fresh {
    top: ToplevelSurface,
    /// has its size; goes on top of this window once it has a picture
    over: Option<u32>,
}

/// The app's last window closed. The next one often follows at once (a
/// start picture, a sign-in, then the app): the place on the screen is kept
/// for a moment, or the shell would go home in between
struct Gone {
    id: u32,
    group: i32,
    ended: Arc<AtomicBool>,
    app_id: String,
    at: Instant,
}

/// The new window (`group`, `app_id`) takes the place of one that closed a
/// moment ago: the same app closed and opened its window. All Android apps
/// are windows of one program, so there the app's name has to be the same
/// too: an app opened right after another one closed (the system's own, while
/// Android starts) got that one's place, and was never shown
fn takes_place(group: i32, app_id: &str, gone_group: i32, gone_app_id: &str) -> bool {
    group > 0 && gone_group == group && (!app_id.starts_with("waydroid") && !gone_app_id.starts_with("waydroid") || gone_app_id == app_id)
}

/// Where a window's picture is: screen points = `x`, `y` + window points *
/// `zoom`. Window points start at the window's own corner (inside its shadow)
#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    zoom: f64,
    x: f64,
    y: f64,
}

impl View {
    /// A point of the screen, in the window's points
    fn window_point(&self, x: f64, y: f64) -> Point<f64, Logical> {
        ((x - self.x) / self.zoom, (y - self.y) / self.zoom).into()
    }
}

/// The smallest size a window agreed to, kept with its surface. Apps made for
/// phones take the size they are given; one made for a computer comes out
/// wider than the screen: it gets all the room it needs and is shown smaller
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Need {
    w: i32,
    h: i32,
    /// how often it was raised for this screen size: an app that always
    /// answers with a little more than it was given must not shrink for ever
    tries: u8,
}

/// The room a window has on the screen; `full` is its size without the keyboard
#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    full: (i32, i32),
}

impl Area {
    fn whole(size: (i32, i32), full: (i32, i32)) -> Area {
        Area { x: 0, y: 0, w: size.0, h: size.1, full }
    }

    fn has(&self, x: f64, y: f64) -> bool {
        x >= self.x as f64 && y >= self.y as f64 && x < (self.x + self.w) as f64 && y < (self.y + self.h) as f64
    }
}

/// The strip between two apps, where the shell draws the handle (points)
pub const SPLIT_GAP: i32 = 14;

/// Two apps at once: one above the other, side by side on a screen turned
/// sideways. The first gets `part` of the room, never less than a quarter
fn halves(room: (i32, i32), part: f32) -> [Area; 2] {
    let wide = room.0 > room.1;
    let long = (if wide { room.0 } else { room.1 } - SPLIT_GAP).max(2);
    let a = ((long as f32 * part.clamp(0.25, 0.75)).round() as i32).clamp(1, long - 1);
    let (b, from) = (long - a, a + SPLIT_GAP);
    if wide {
        [Area { x: 0, y: 0, w: a, h: room.1, full: (a, room.1) }, Area { x: from, y: 0, w: b, h: room.1, full: (b, room.1) }]
    } else {
        [Area { x: 0, y: 0, w: room.0, h: a, full: (room.0, a) }, Area { x: 0, y: from, w: room.0, h: b, full: (room.0, b) }]
    }
}

/// Never smaller than this: an app that needs more is cut off
const MIN_ZOOM: f64 = 0.25;

fn zoom_for(need: Need, full: (i32, i32)) -> f64 {
    let fit = |have: i32, need: i32| if need > have && have > 0 { have as f64 / need as f64 } else { 1.0 };
    fit(full.0, need.w).min(fit(full.1, need.h)).max(MIN_ZOOM)
}

/// The size to ask a window for so that it fills `size` points at `zoom`
fn size_at(size: (i32, i32), zoom: f64) -> (i32, i32) {
    ((size.0 as f64 / zoom).round() as i32, (size.1 as f64 / zoom).round() as i32)
}

/// Pixels per point an app should draw with to be shown at `zoom`
fn buffer_scale(zoom: f64) -> i32 {
    ((scale() as f64 * zoom - 0.05).ceil() as i32).clamp(1, scale())
}

/// Tell an app how finely to draw a surface shown at `zoom`: the whole number
/// every app knows, and the exact one for those that ask for it. Android took
/// the whole one alone: with a small display size (3.5) it drew for 4, a third
/// more pixels than the screen has, and they were shrunk again
fn tell_scale(surface: &WlSurface, states: &SurfaceData, zoom: f64) {
    send_surface_state(surface, states, buffer_scale(zoom), Transform::Normal);
    with_fractional_scale(states, |f| f.set_preferred_scale((exact_scale() * zoom).max(1.0)));
}

struct KeptNeed(Mutex<Need>);

fn need_of(surface: &WlSurface) -> Need {
    with_states(surface, |s| s.data_map.get::<KeptNeed>().map(|n| *n.0.lock().unwrap()).unwrap_or_default())
}

fn set_need(surface: &WlSurface, n: Need) {
    with_states(surface, |s| {
        s.data_map.insert_if_missing_threadsafe(|| KeptNeed(Mutex::new(Need::default())));
        if let Some(k) = s.data_map.get::<KeptNeed>() {
            *k.0.lock().unwrap() = n;
        }
    });
}

struct State {
    compositor: CompositorState,
    xdg: XdgShellState,
    shm: ShmState,
    seat_state: SeatState<State>,
    data_device: DataDeviceState,
    _outputs: OutputManagerState,
    dmabuf: DmabufState,
    _dmabuf_global: Option<DmabufGlobal>,
    output: Output,
    seat: Seat<State>,
    _decoration: XdgDecorationState,
    kde_decoration: KdeDecorationState,
    _idle: IdleInhibitManagerState,
    /// surfaces that ask for the screen to stay on
    awake: Vec<WlSurface>,
    wins: Vec<Win>,
    fresh: Vec<Fresh>,
    gone: Vec<Gone>,
    popups: Vec<(PopupSurface, u32)>,
    /// the windows of `ANDROID_OVER`, bottom first (the keyboard on top):
    /// drawn over the Android app on screen, never apps of the shell
    over: Vec<(ToplevelSurface, bool)>,
    next_id: u32,
    shown: Option<u32>,
    /// the second window on the screen, the part of the upper one, and
    /// whether that is the second one
    split: Option<(u32, f32, bool)>,
    /// of two, the one touched last
    front: Option<u32>,
    /// the room for a window now, and without the keyboard
    size: (i32, i32),
    full: (i32, i32),
    /// where the last finger went down, in points of its window from the top:
    /// the part kept in sight when the keyboard leaves too little room
    tap_y: f64,
    ui: Box<dyn Fn(ToUi) + Send>,
    taken: Arc<AtomicBool>,
    touch_focus: HashMap<i32, (WlSurface, Point<f64, Logical>, View)>,
    /// touches sent without the frame that closes them
    touch_pending: bool,
    /// Two fingers or more: the last move of each one, waiting for the app
    /// to draw the step before (see flush_moves)
    moves: Vec<(i32, f64, f64, u32)>,
    moves_at: Instant,
    /// pictures the apps handed over, and how many there were at the last flush
    commits: u64,
    moves_commits: u64,
    /// how long to wait for the app's drawing before the next step: twice
    /// what its last one took
    moves_wait: Duration,
    /// textures from app buffers in the shell (zero copy)
    gpu: bool,
    held: HashMap<u64, wl_buffer::WlBuffer>,
    next_token: u64,
    _text_input: TextInputManagerState,
    _viewporter: ViewporterState,
    _fractional: Option<FractionalScaleManagerState>,
    /// the app on the screen never asked for touch: a finger is its mouse
    mouse: bool,
    /// its button is held, and where each finger was last (on the screen)
    mouse_held: bool,
    mouse_at: Vec<(i32, f64, f64)>,
    /// the window its input was looked at for, when it came on the screen,
    /// and whether it knows about text
    input_of: Option<(u32, Instant, Option<bool>)>,
    /// text-input: instances told about the focus, keyboard asked for
    ti_seen: usize,
    ti_focus: Option<WlSurface>,
    kb_wanted: bool,
    /// the frame last handed to the shell: window, when, and whether the
    /// shell got anything to draw (frame callbacks wait for it)
    awaiting: Option<(u32, Instant, bool)>,
    /// surfaces and places of the last scene, to see when it changed
    last_layout: Vec<(u64, f32, f32, f32, f32)>,
}

#[derive(Default)]
struct ClientState {
    compositor_state: CompositorClientState,
    /// the browser (Cheip Web), known from the socket's peer when it connects
    browser: bool,
    /// the process at the other end, its group, and whether it hung up
    pid: i32,
    group: i32,
    ended: Arc<AtomicBool>,
}
impl ClientData for ClientState {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {
        self.ended.store(true, Ordering::Relaxed);
    }
}

impl BufferHandler for State {
    fn buffer_destroyed(&mut self, _: &wl_buffer::WlBuffer) {}
}

impl CompositorHandler for State {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor
    }
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }
    fn new_surface(&mut self, surface: &WlSurface) {
        with_states(surface, |s| tell_scale(surface, s, 1.0));
    }
    fn new_subsurface(&mut self, surface: &WlSurface, parent: &WlSurface) {
        let root = root_of(parent);
        let zoom = zoom_for(need_of(&root), self.area_of(&root).full);
        with_states(surface, |s| tell_scale(surface, s, zoom));
    }
    fn commit(&mut self, surface: &WlSurface) {
        self.commits += 1;
        // Copy the new buffer out of the client's memory at once and give it
        // back: the app can draw the next frame into it meanwhile
        with_states(surface, |states| {
            // a viewport scales the surface: its surface damage can't be
            // mapped to buffer pixels one to one
            let scaled = {
                let mut vp = states.cached_state.get::<ViewportCachedState>();
                let v = vp.current();
                v.src.is_some() || v.dst.is_some()
            };
            let mut guard = states.cached_state.get::<SurfaceAttributes>();
            let attrs = guard.current();
            let scale = attrs.buffer_scale.max(1);
            let transformed = attrs.buffer_transform != wl_output::Transform::Normal;
            // damage piles up from commit to commit until it is taken: taken
            // here every time (it grew without end before)
            let damage: Vec<Damage> = attrs.damage.drain(..).collect();
            // taken once: a second take() finds nothing, and a picture that was
            // taken away stayed on the screen (Android's permission question
            // looked dead: answered and gone, still shown)
            let assigned = attrs.buffer.take();
            let turn = attrs.buffer_transform;
            if let Some(BufferAssignment::NewBuffer(buf)) = assigned {
                let px = states.data_map.get_or_insert_threadsafe(|| Mutex::new(SurfacePixels::default()));
                let mut px = px.lock().unwrap();
                if let Ok(dma) = get_dmabuf(&buf) {
                    if is_yuv(dma) {
                        let crop = states.cached_state.get::<ViewportCachedState>().current().src;
                        copy_yuv(dma, &mut px, scale, turn, crop);
                    } else if GPU.load(Ordering::Relaxed) {
                        // zero copy: the shell samples the buffer itself
                        let slot = states.data_map.get_or_insert_threadsafe(|| Mutex::new(None::<SurfaceDma>));
                        let mut slot = slot.lock().unwrap();
                        if let Some(old) = slot.take() {
                            if old.fresh {
                                old.buf.release();
                            }
                        }
                        *slot = Some(SurfaceDma { buf: buf.clone(), dma: dma.clone(), fresh: true, scale });
                        px.w = 0;
                        return;
                    } else {
                        copy_dmabuf(dma, &mut px, scale);
                    }
                }
                if let Some(slot) = states.data_map.get::<Mutex<Option<SurfaceDma>>>() {
                    if let Some(old) = slot.lock().unwrap().take() {
                        if old.fresh {
                            old.buf.release();
                        }
                    }
                }
                let gpu = GPU.load(Ordering::Relaxed);
                let _ = with_buffer_contents(&buf, |ptr, len, d| {
                    let (w, h, stride, off) = (d.width, d.height, d.stride, d.offset);
                    if w <= 0 || h <= 0 || stride < w * 4 || (off + stride * h) as usize > len {
                        return;
                    }
                    // ARGB/XRGB8888 are B G R A in memory, ABGR/XBGR8888 are
                    // R G B A: the GPU path keeps the app's order (the texture
                    // upload takes either), the CPU path needs RGBA
                    let src_bgra = matches!(d.format, wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888);
                    let opaque = matches!(d.format, wl_shm::Format::Xrgb8888 | wl_shm::Format::Xbgr8888);
                    let keep_bgra = gpu && src_bgra;
                    let src = unsafe { std::slice::from_raw_parts(ptr.add(off as usize), (stride * h) as usize) };
                    let full_rect = Rect { x: 0, y: 0, w, h };
                    // the whole buffer when the kept picture can't take a part:
                    // new size, other byte order, never filled
                    let same = px.w == w && px.h == h && px.bgra == keep_bgra && px.version > 0;
                    let rects = if same { buffer_damage(&damage, scale, scaled, transformed, w, h) } else { None };
                    let rects = rects.unwrap_or_else(|| vec![full_rect]);
                    {
                        let mut pixels = px.pixels.lock().unwrap();
                        let need = (w * h * 4) as usize;
                        if pixels.len() != need {
                            // a new size: a new buffer (the UI may still upload
                            // from the old one, it holds its own Arc)
                            drop(pixels);
                            px.pixels = Arc::new(Mutex::new(vec![0u8; need]));
                            pixels = px.pixels.lock().unwrap();
                        }
                        for r in &rects {
                            copy_rect(src, stride as usize, &mut pixels, w as usize, *r, src_bgra != keep_bgra, opaque);
                        }
                    }
                    if !same {
                        px.damage.clear();
                    }
                    px.damage.extend(rects.iter().map(|r| (r.y, r.y + r.h)));
                    // rows from many commits: merged now and then, so a scene
                    // never carries a long list
                    if px.damage.len() > 64 {
                        let d = std::mem::take(&mut px.damage);
                        px.damage = merge_rows(d);
                    }
                    px.w = w;
                    px.h = h;
                    px.bgra = keep_bgra;
                    px.scale = scale;
                    px.version += 1;
                });
                buf.release();
            } else if matches!(assigned, Some(BufferAssignment::Removed)) && states.role != Some("xdg_toplevel") {
                // a window itself keeps its last picture until it goes
                if let Some(px) = states.data_map.get::<Mutex<SurfacePixels>>() {
                    let mut px = px.lock().unwrap();
                    px.w = 0;
                    px.h = 0;
                }
                if let Some(slot) = states.data_map.get::<Mutex<Option<SurfaceDma>>>() {
                    if let Some(old) = slot.lock().unwrap().take() {
                        if old.fresh {
                            old.buf.release();
                        }
                    }
                }
            }
        });
        // Mark the window this surface belongs to
        let root = root_of(surface);
        if &root == surface {
            self.window_commit(surface);
        }
        let popup_parent = self.popups.iter().find(|(p, _)| p.wl_surface() == &root).map(|(_, id)| *id);
        let lies_over = self.over.iter().any(|(t, _)| t.wl_surface() == &root);
        for w in self.wins.iter_mut() {
            if w.top.wl_surface() == &root || popup_parent == Some(w.id) || (lies_over && is_android(&w.app_id)) {
                w.dirty = true;
                self.output.enter(&root);
            }
        }
        // Title changes come with commits
        let mut changed = Vec::new();
        for w in self.wins.iter_mut() {
            let t = with_states(w.top.wl_surface(), |s| {
                s.data_map.get::<XdgToplevelSurfaceData>().and_then(|d| d.lock().ok().and_then(|d| d.title.clone()))
            })
            .unwrap_or_default();
            if t != w.title {
                w.title = t.clone();
                changed.push((w.id, t));
            }
        }
        for (id, title) in changed {
            (self.ui)(ToUi::Title { id, title });
        }
    }
}

/// The answer to a window that asked for a state. Before its first commit there
/// is none: that commit gets it, with the size (`window_commit`). Answered
/// early the window counted as known already and never came up: Android asks to
/// be maximized before anything else
fn answer(surface: &ToplevelSurface) {
    if surface.is_initial_configure_sent() {
        surface.send_configure();
    }
}

impl XdgShellHandler for State {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg
    }
    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        // nothing is known about it yet: see window_commit
        self.fresh.push(Fresh { top: surface, over: None });
    }
    fn fullscreen_request(&mut self, surface: ToplevelSurface, _: Option<wl_output::WlOutput>) {
        // told so it hides its bars, and the shell hides its own
        surface.with_pending_state(|s| s.states.set(xdg_toplevel::State::Fullscreen));
        answer(&surface);
        if let Some(id) = self.wins.iter().find(|w| w.top == surface).map(|w| w.id) {
            (self.ui)(ToUi::Fullscreen { id, on: true });
        }
    }
    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        surface.with_pending_state(|s| s.states.unset(xdg_toplevel::State::Fullscreen));
        answer(&surface);
        if let Some(id) = self.wins.iter().find(|w| w.top == surface).map(|w| w.id) {
            (self.ui)(ToUi::Fullscreen { id, on: false });
        }
    }
    // every window is maximized already
    fn maximize_request(&mut self, surface: ToplevelSurface) {
        answer(&surface);
    }
    // Cheip Web with "Faster pages" on: drawn at scale 1, shown twice as big.
    // A quarter of the pixels for the 1.2 GHz CPU to paint, a softer picture
    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        let app_id = with_states(surface.wl_surface(), |s| {
            s.data_map.get::<XdgToplevelSurfaceData>().and_then(|d| d.lock().ok().and_then(|d| d.app_id.clone()))
        })
        .unwrap_or_default();
        if app_id == "org.cheipos.web" && web_lowres() {
            with_states(surface.wl_surface(), |s| send_surface_state(surface.wl_surface(), s, 1, Transform::Normal));
        }
    }
    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.fresh.retain(|f| f.top != surface);
        if let Some(i) = self.over.iter().position(|(t, _)| t == &surface) {
            self.over.remove(i);
            for w in self.wins.iter_mut() {
                w.dirty = true;
            }
            return;
        }
        // a dialog closed: the window under it is back
        for w in self.wins.iter_mut() {
            if let Some(j) = w.under.iter().position(|u| u == &surface) {
                w.under.remove(j);
                return;
            }
            if w.top == surface {
                if let Some(prev) = w.under.pop() {
                    w.top = prev;
                    w.dirty = true;
                    let s = w.top.wl_surface().clone();
                    if let Some(k) = self.seat.get_keyboard() {
                        k.set_focus(self, Some(s), SERIAL_COUNTER.next_serial());
                    }
                    return;
                }
            }
        }
        if let Some(i) = self.wins.iter().position(|w| w.top == surface) {
            let id = self.wins[i].id;
            // the app's next window is on its way: it takes this one's place
            if let Some(j) = self.fresh.iter().position(|f| f.over == Some(id)) {
                let next = self.fresh.remove(j).top;
                let s = next.wl_surface().clone();
                self.wins[i].top = next;
                self.wins[i].dirty = true;
                self.focus(s);
                return;
            }
            let w = self.wins.remove(i);
            self.gone.push(Gone { id, group: w.group, ended: w.ended, app_id: w.app_id, at: Instant::now() });
        }
    }
    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        // menus and dropdowns kept inside the screen: flipped or slid back
        // when they would open past an edge (they went off screen on 04/12)
        let g = self.popup_geometry(&surface, &positioner);
        surface.with_pending_state(|s| s.geometry = g);
        let _ = surface.send_configure();
        if let Some(w) = surface.get_parent_surface().and_then(|p| self.window_of(&p)) {
            let zoom = zoom_for(need_of(w.top.wl_surface()), self.area(w.id).full);
            with_states(surface.wl_surface(), |s| tell_scale(surface.wl_surface(), s, zoom));
        }
        // the popup belongs to the window its parent surface is part of
        let mut parent = surface.get_parent_surface();
        let mut id = None;
        while let Some(p) = parent {
            if let Some(w) = self.wins.iter().find(|w| w.top.wl_surface() == &p) {
                id = Some(w.id);
                break;
            }
            if let Some((pp, pid)) = self.popups.iter().find(|(pp, _)| pp.wl_surface() == &p) {
                let _ = pp;
                id = Some(*pid);
                break;
            }
            parent = get_parent(&p);
        }
        if let Some(id) = id {
            self.popups.push((surface, id));
        }
    }
    fn popup_destroyed(&mut self, surface: PopupSurface) {
        if let Some(i) = self.popups.iter().position(|(p, _)| *p == surface) {
            let (_, id) = self.popups.remove(i);
            if let Some(w) = self.wins.iter_mut().find(|w| w.id == id) {
                w.dirty = true;
            }
        }
    }
    fn grab(&mut self, _: PopupSurface, _: wl_seat::WlSeat, _: Serial) {}
    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        let g = self.popup_geometry(&surface, &positioner);
        surface.with_pending_state(|s| s.geometry = g);
        surface.send_repositioned(token);
    }
}

impl ShmHandler for State {
    fn shm_state(&self) -> &ShmState {
        &self.shm
    }
}

impl SeatHandler for State {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;
    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }
}

impl SelectionHandler for State {
    type SelectionUserData = ();
    // An app copied something (Ctrl+C or its own menu): its text goes into
    // the keyboard's clipboard too, the last five copies
    fn new_selection(
        &mut self,
        ty: smithay::wayland::selection::SelectionTarget,
        source: Option<smithay::wayland::selection::SelectionSource>,
        seat: Seat<Self>,
    ) {
        if !matches!(ty, smithay::wayland::selection::SelectionTarget::Clipboard) {
            return;
        }
        let Some(src) = source else { return };
        let mimes = src.mime_types();
        let Some(mime) = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING", "TEXT"]
            .iter()
            .find(|m| mimes.iter().any(|x| x == *m))
            .map(|m| m.to_string())
        else {
            return;
        };
        let mut fds = [0i32; 2];
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return;
        }
        use std::os::fd::FromRawFd;
        let (rd, wr) = unsafe { (std::fs::File::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        if smithay::wayland::selection::data_device::request_data_device_client_selection(&seat, mime, wr).is_err() {
            return;
        }
        std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = Vec::new();
            // a copy is text, not a file: 64 KB at most
            let _ = rd.take(65536).read_to_end(&mut buf);
            let t = String::from_utf8_lossy(&buf).to_string();
            if !t.trim().is_empty() {
                let _ = slint::invoke_from_event_loop(move || crate::controller::clip_copied(&t));
            }
        });
    }
}
impl DataDeviceHandler for State {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device
    }
}
impl ClientDndGrabHandler for State {}
impl ServerDndGrabHandler for State {
    fn send(&mut self, _: String, _: OwnedFd, _: Seat<Self>) {}
}
impl OutputHandler for State {}

impl DmabufHandler for State {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf
    }
    fn dmabuf_imported(&mut self, _: &DmabufGlobal, dmabuf: Dmabuf, notifier: ImportNotifier) {
        // only linear buffers: those the CPU can read. In one plane, video in
        // one (Android) or several
        if is_yuv(&dmabuf) {
            let most = if dmabuf.format().code == Fourcc::Nv12 { 2 } else { 3 };
            if dmabuf.num_planes() <= most {
                let _ = notifier.successful::<State>();
            } else {
                notifier.failed();
            }
        } else if dmabuf.num_planes() == 1 && (dmabuf.format().modifier == Modifier::Linear || GPU.load(Ordering::Relaxed)) {
            let _ = notifier.successful::<State>();
        } else {
            notifier.failed();
        }
    }
}

/// Video as the decoder or the camera makes it: read by the CPU
fn is_yuv(d: &Dmabuf) -> bool {
    matches!(d.format().code, Fourcc::Nv12 | Fourcc::Yvu420)
}

/// A dmabuf mapped for reading, while the CPU reads it
struct Mapped {
    fd: OwnedFd,
    ptr: *mut libc::c_void,
    len: usize,
}

/// DMA_BUF_IOCTL_SYNC: start/end of a CPU access
fn dma_sync(fd: &OwnedFd, flags: u64) {
    use std::os::fd::AsRawFd;
    #[repr(C)]
    struct Sync {
        flags: u64,
    }
    const SYNC: u64 = 0x40086200; // _IOW('b', 0, u64)
    let s = Sync { flags };
    unsafe { libc::ioctl(fd.as_raw_fd(), SYNC as _, &s) };
}

impl Mapped {
    fn new(fd: std::os::fd::BorrowedFd<'_>) -> Option<Mapped> {
        use std::os::fd::AsRawFd;
        let fd = fd.try_clone_to_owned().ok()?;
        unsafe {
            // its real size: reading past the end would kill the shell
            let len = libc::lseek(fd.as_raw_fd(), 0, libc::SEEK_END);
            libc::lseek(fd.as_raw_fd(), 0, libc::SEEK_SET);
            let len = usize::try_from(len).ok().filter(|l| *l > 0)?;
            let ptr = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd.as_raw_fd(), 0);
            if ptr == libc::MAP_FAILED {
                return None;
            }
            dma_sync(&fd, 1); // READ | START
            Some(Mapped { fd, ptr, len })
        }
    }
    fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr as *const u8, self.len) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        dma_sync(&self.fd, 1 | 4); // READ | END
        unsafe { libc::munmap(self.ptr, self.len) };
    }
}

/// NV12 and YV12 buffers: made RGBA, turned and cut here, so the layer is an
/// ordinary picture for the rest of the shell. What can't be read leaves the
/// last picture
fn copy_yuv(d: &Dmabuf, px: &mut SurfacePixels, scale: i32, turn: wl_output::Transform, crop: Option<Rectangle<f64, Logical>>) {
    use crate::yuvcpu::{convert, Colors, Part, Planes, Turn};
    let size = d.size();
    if size.w <= 0 || size.h <= 0 {
        return;
    }
    let (w, h) = (size.w as usize, size.h as usize);
    let maps: Vec<Mapped> = d.handles().filter_map(Mapped::new).collect();
    let mut at: Vec<(usize, usize, usize)> = d.offsets().zip(d.strides()).enumerate().map(|(i, (o, s))| (i, o as usize, s as usize)).collect();
    if maps.len() != at.len() || at.is_empty() {
        return;
    }
    // Android names the first plane only: the others follow it, as its
    // allocator (minigbm) lays them out
    let alone = at.len() == 1;
    let (_, off, stride) = at[0];
    let nv12 = d.format().code == Fourcc::Nv12;
    if alone && nv12 {
        at.push((0, off + stride * h, stride));
    } else if alone {
        let c = (stride / 2).next_multiple_of(16);
        at.push((0, off + stride * h, c));
        at.push((0, off + stride * h + c * h.div_ceil(2), c));
    }
    let plane = |i: usize, skip: usize| -> Option<&[u8]> { maps[at.get(i)?.0].bytes().get(at[i].1 + skip..) };
    let (u, v) = if nv12 { (plane(1, 0), plane(1, 1)) } else { (plane(2, 0), plane(1, 0)) };
    let (Some(y), Some(u), Some(v)) = (plane(0, 0), u, v) else { return };
    let planes = Planes { y, y_stride: stride, u, v, c_stride: at[1].2, c_step: if nv12 { 2 } else { 1 }, w, h };
    // no word of the colours comes with a buffer. Android's camera pictures are
    // the NV12 ones, full range; its video decoders give YV12
    let colors = if nv12 && alone {
        Colors::Full601
    } else if h >= 720 {
        Colors::Video709
    } else {
        Colors::Video601
    };
    let k = scale as f64;
    let crop = crop.map(|c| Part {
        x: (c.loc.x * k).round().max(0.0) as usize,
        y: (c.loc.y * k).round().max(0.0) as usize,
        w: (c.size.w * k).round().max(1.0) as usize,
        h: (c.size.h * k).round().max(1.0) as usize,
    });
    // the UI may still upload the last picture (it holds its own Arc): never
    // written under it
    if Arc::strong_count(&px.pixels) > 1 {
        px.pixels = Arc::new(Mutex::new(Vec::new()));
    }
    let done = convert(&planes, colors, Turn::from_wl(turn as u32), crop, &mut px.pixels.lock().unwrap());
    let Some((w, h)) = done else { return };
    px.w = w as i32;
    px.h = h as i32;
    px.scale = scale;
    px.bgra = false;
    px.damage = vec![(0, px.h)];
    px.version += 1;
}

/// GPU buffers in linear layout (the only ones offered): map and copy
fn copy_dmabuf(d: &Dmabuf, px: &mut SurfacePixels, scale: i32) {
    use std::os::fd::AsRawFd;
    let size = d.size();
    let (w, h) = (size.w, size.h);
    let fmt = d.format().code;
    let Some(fd) = d.handles().next() else { return };
    let off = d.offsets().next().unwrap_or(0) as usize;
    let stride = d.strides().next().unwrap_or(0) as usize;
    if w <= 0 || h <= 0 || stride < w as usize * 4 {
        return;
    }
    let len = off + stride * h as usize;
    // DMA_BUF_IOCTL_SYNC: start/end of a CPU read
    #[repr(C)]
    struct Sync { flags: u64 }
    const SYNC: u64 = 0x40086200; // _IOW('b', 0, u64)
    let raw = fd.as_raw_fd();
    unsafe {
        let p = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, raw, 0);
        if p == libc::MAP_FAILED {
            return;
        }
        let s = Sync { flags: 1 | 0 }; // READ | START
        libc::ioctl(raw, SYNC as _, &s);
        let src = std::slice::from_raw_parts((p as *const u8).add(off), stride * h as usize);
        let opaque = matches!(fmt, Fourcc::Xrgb8888 | Fourcc::Xbgr8888);
        let bgr = matches!(fmt, Fourcc::Argb8888 | Fourcc::Xrgb8888);
        // the CPU path: RGBA, the whole buffer (one read of uncached memory)
        let need = (w * h * 4) as usize;
        if px.pixels.lock().unwrap().len() != need {
            px.pixels = Arc::new(Mutex::new(vec![0u8; need]));
        }
        copy_rect(src, stride, &mut px.pixels.lock().unwrap(), w as usize, Rect { x: 0, y: 0, w, h }, bgr, opaque);
        let e = Sync { flags: 1 | 4 }; // READ | END
        libc::ioctl(raw, SYNC as _, &e);
        libc::munmap(p, len);
    }
    px.w = w;
    px.h = h;
    px.scale = scale;
    px.bgra = false;
    px.damage = vec![(0, h)];
    px.version += 1;
}

delegate_compositor!(State);
delegate_xdg_shell!(State);
delegate_shm!(State);
delegate_seat!(State);
delegate_data_device!(State);
delegate_output!(State);
delegate_dmabuf!(State);
delegate_text_input_manager!(State);
delegate_xdg_decoration!(State);
delegate_kde_decoration!(State);
delegate_idle_inhibit!(State);

/// No title bars on a phone: the shell says it draws them, and draws none.
/// An app that asks for its own keeps to that answer (Qt, SDL), one with a
/// header bar of its own (GTK) keeps the bar
impl XdgDecorationHandler for State {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|s| s.decoration_mode = Some(Decoration::ServerSide));
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }
    fn request_mode(&mut self, toplevel: ToplevelSurface, _: Decoration) {
        XdgDecorationHandler::new_decoration(self, toplevel);
    }
    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        XdgDecorationHandler::new_decoration(self, toplevel);
    }
}

impl KdeDecorationHandler for State {
    fn kde_decoration_state(&self) -> &KdeDecorationState {
        &self.kde_decoration
    }
}

impl IdleInhibitHandler for State {
    fn inhibit(&mut self, surface: WlSurface) {
        self.awake.push(surface);
    }
    fn uninhibit(&mut self, surface: WlSurface) {
        self.awake.retain(|s| s != &surface);
    }
}
// Firefox draws the page in a subsurface whose buffer is in screen pixels
// and sets its size in points with wp_viewport. Without the protocol the
// page came out twice as big and covered the toolbar (Firefox on 0.4.96)
delegate_viewporter!(State);

impl FractionalScaleHandler for State {
    /// Cheip Web keeps the whole number: its "Faster pages" builds on it
    fn can_view_fractional_scale(client: &Client) -> bool {
        !client_is_browser(client)
    }
}
delegate_fractional_scale!(State);

/// Where a window or a popup starts in its surface (after its shadow)
fn geometry_offset(surface: &WlSurface) -> Point<i32, Logical> {
    with_states(surface, |s| s.cached_state.get::<XdgCachedState>().current().geometry.map(|g| g.loc).unwrap_or_default())
}

/// The picture a surface shows now: its pixels and their scale
fn picture_size(s: &SurfaceData) -> Option<(i32, i32, i32)> {
    if let Some(slot) = s.data_map.get::<Mutex<Option<SurfaceDma>>>() {
        if let Some(d) = slot.lock().unwrap().as_ref() {
            let size = d.dma.size();
            return Some((size.w, size.h, d.scale));
        }
    }
    let px = s.data_map.get::<Mutex<SurfacePixels>>()?.lock().unwrap();
    (px.w > 0).then_some((px.w, px.h, px.scale))
}

/// A window's size without its shadow, in its points; None before its first picture
fn window_size(surface: &WlSurface) -> Option<(i32, i32)> {
    with_states(surface, |s| {
        let (w, h, scale) = picture_size(s)?;
        let (pw, ph) = surface_points(s, w, h, scale);
        let g = s.cached_state.get::<XdgCachedState>().current().geometry;
        Some(g.map(|g| (g.size.w, g.size.h)).unwrap_or((pw.ceil() as i32, ph.ceil() as i32)))
    })
}

/// The main surface a (sub)surface belongs to: a window's or a popup's
fn root_of(surface: &WlSurface) -> WlSurface {
    let mut root = surface.clone();
    while let Some(p) = get_parent(&root) {
        root = p;
    }
    root
}

/// app_id and title of a window
fn names(top: &ToplevelSurface) -> (String, String) {
    with_states(top.wl_surface(), |s| {
        s.data_map
            .get::<XdgToplevelSurfaceData>()
            .and_then(|d| d.lock().ok().map(|d| (d.app_id.clone().unwrap_or_default(), d.title.clone().unwrap_or_default())))
            .unwrap_or_default()
    })
}

/// The browser's "Faster pages" option (a file Cheip Web's settings write)
fn web_lowres() -> bool {
    let base = std::env::var("XDG_DATA_HOME").ok().map(std::path::PathBuf::from)
        .or_else(|| std::env::var("HOME").ok().map(|h| std::path::Path::new(&h).join(".local/share")));
    base.map(|b| b.join("cheip-web").join("lowres")).map(|f| std::fs::read_to_string(f).map(|v| v.trim() == "1").unwrap_or(false)).unwrap_or(false)
}

/// Size of a surface on screen, in points: the wp_viewport destination when
/// the client set one, otherwise the buffer divided by its scale
fn surface_points(states: &smithay::wayland::compositor::SurfaceData, w: i32, h: i32, scale: i32) -> (f32, f32) {
    if let Some(d) = states.cached_state.get::<ViewportCachedState>().current().dst {
        return (d.w as f32, d.h as f32);
    }
    let sc = scale.max(1) as f32;
    (w as f32 / sc, h as f32 / sc)
}

/// CHEIP_WL_DEBUG: every surface of a window, where and how big
fn debug_tree(surface: &WlSurface, off: Point<i32, Logical>) {
    let mut lines = Vec::new();
    with_surface_tree_downward(
        surface,
        Point::<i32, Logical>::from((-off.x, -off.y)),
        |_, states, loc| {
            let mut loc = *loc;
            if states.role == Some("subsurface") {
                loc += states.cached_state.get::<SubsurfaceCachedState>().current().location;
            }
            TraversalAction::DoChildren(loc)
        },
        |_, states, loc| {
            let mut loc = *loc;
            if states.role == Some("subsurface") {
                loc += states.cached_state.get::<SubsurfaceCachedState>().current().location;
            }
            let (w, h, sc) = states
                .data_map
                .get::<Mutex<SurfacePixels>>()
                .map(|p| {
                    let p = p.lock().unwrap();
                    (p.w, p.h, p.scale)
                })
                .unwrap_or((0, 0, 0));
            let (pw, ph) = surface_points(states, w, h, sc);
            lines.push(format!("{:?} at {},{} buffer {}x{} scale {} -> {}x{} pt", states.role, loc.x, loc.y, w, h, sc, pw, ph));
        },
        |_, _, _| true,
    );
    eprintln!("wl tree (offset {},{}): {}", off.x, off.y, lines.join(" | "));
}

/// Draw a surface tree into `out` (RGBA, ow x oh pixels), its main surface
/// at `at` (points of the window shown at `view`), bottom surface first:
/// upward is the drawing order (downward, top first, is for hit tests)
fn paint_tree(surface: &WlSurface, at: Point<i32, Logical>, view: &View, out: &mut [u8], ow: i32, oh: i32) {
    // screen pixels per point of the window, and where its corner is
    let k = view.zoom * scale() as f64;
    let (vx, vy) = (view.x * scale() as f64, view.y * scale() as f64);
    with_surface_tree_upward(
        surface,
        at,
        |_, states, loc| {
            let mut loc = *loc;
            if states.role == Some("subsurface") {
                let mut g = states.cached_state.get::<SubsurfaceCachedState>();
                loc += g.current().location;
            }
            TraversalAction::DoChildren(loc)
        },
        |_, states, loc| {
            let mut loc = *loc;
            if states.role == Some("subsurface") {
                let mut g = states.cached_state.get::<SubsurfaceCachedState>();
                loc += g.current().location;
            }
            let Some(px) = states.data_map.get::<Mutex<SurfacePixels>>() else { return };
            let px = px.lock().unwrap();
            if px.w == 0 {
                return;
            }
            let pixels = px.pixels.lock().unwrap();
            if pixels.len() < (px.w * px.h * 4) as usize {
                return;
            }
            // Buffer pixels to screen pixels; the size in points comes from
            // the viewport or the scale. Both edges are rounded, so two
            // surfaces side by side leave no gap
            let (pw, ph) = surface_points(states, px.w, px.h, px.scale);
            let edge = |start: f64, points: f64| (start + points * k).round() as i32;
            let (dx, dy) = (edge(vx, loc.x as f64), edge(vy, loc.y as f64));
            let dw = edge(vx, loc.x as f64 + pw as f64) - dx;
            let dh = edge(vy, loc.y as f64 + ph as f64) - dy;
            if dw <= 0 || dh <= 0 {
                return;
            }
            let to = Target { out, w: ow, h: oh, x: dx, y: dy };
            // a picture kept for the GPU path is BGRA: swap while drawing
            // (only until the next commit after the GPU path was turned off)
            if dw == px.w && dh == px.h {
                draw_same(&pixels, px.w, px.h, px.bgra, to);
            } else {
                draw_scaled(&pixels, px.w, px.h, px.bgra, to, dw, dh);
            }
        },
        |_, _, _| true,
    );
}

/// The picture being put together (RGBA, w x h pixels), and where in it a
/// surface starts
struct Target<'a> {
    out: &'a mut [u8],
    w: i32,
    h: i32,
    x: i32,
    y: i32,
}

/// A premultiplied pixel over another one
#[inline(always)]
fn over(d: &mut [u8], s: [u8; 4]) {
    if s[3] == 255 {
        d.copy_from_slice(&s);
    } else if s[3] > 0 {
        let a = 255 - s[3] as u32;
        for c in 0..4 {
            d[c] = (s[c] as u32 + d[c] as u32 * a / 255) as u8;
        }
    }
}

/// One buffer pixel per screen pixel (most apps, a browser at the screen's
/// scale or with a viewport): whole rows at once, no scaling maths
fn draw_same(src: &[u8], w: i32, h: i32, bgra: bool, to: Target) {
    let (x0, x1) = ((-to.x).max(0), (to.w - to.x).min(w));
    if x1 <= x0 {
        return;
    }
    for y in (-to.y).max(0)..(to.h - to.y).min(h) {
        let from = &src[((y * w + x0) * 4) as usize..((y * w + x1) * 4) as usize];
        let at = (to.y + y) * to.w + to.x;
        let dst = &mut to.out[((at + x0) * 4) as usize..((at + x1) * 4) as usize];
        for (d, s) in dst.chunks_exact_mut(4).zip(from.chunks_exact(4)) {
            over(d, if bgra { [s[2], s[1], s[0], s[3]] } else { [s[0], s[1], s[2], s[3]] });
        }
    }
}

/// What part of the source each of `to` pixels covers: the first source
/// pixel, and how much of it and the next ones, in 256ths
fn spans(from: i32, to: i32) -> Vec<(usize, Vec<u32>)> {
    let step = from as f64 / to as f64;
    (0..to)
        .map(|i| {
            let (a, b) = (i as f64 * step, ((i + 1) as f64 * step).min(from as f64));
            let first = (a as i32).min(from - 1);
            let last = ((b - 1e-9).max(a) as i32).clamp(first, from - 1);
            let mut w: Vec<u32> = (first..=last)
                .map(|p| (((b.min((p + 1) as f64) - a.max(p as f64)) / (b - a)) * 256.0).round().max(0.0) as u32)
                .collect();
            // exactly 256 in all: white stays white
            let sum: u32 = w.iter().sum();
            if let Some(m) = w.iter_mut().max_by_key(|v| **v) {
                *m = (*m + 256).saturating_sub(sum);
            }
            (first as usize, w)
        })
        .collect()
}

/// A picture drawn at another size (a computer's app made to fit the
/// phone): a pixel of the screen is the average of what it covers, so small
/// text keeps all its strokes. Sideways first, one source row at a time,
/// then the rows together; two channels at once in one u32
fn draw_scaled(src: &[u8], w: i32, h: i32, bgra: bool, to: Target, dw: i32, dh: i32) {
    const RB: u32 = 0x00ff_00ff;
    let (x0, x1) = ((-to.x).max(0), (to.w - to.x).min(dw));
    let (y0, y1) = ((-to.y).max(0), (to.h - to.y).min(dh));
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let xs = &spans(w, dw)[x0 as usize..x1 as usize];
    let ys = spans(h, dh);
    let n = xs.len();
    let row_at = |y: usize, out: &mut Vec<u32>| {
        out.clear();
        let row = &src[y * w as usize * 4..(y + 1) * w as usize * 4];
        for (first, weights) in xs {
            let (mut rb, mut ga) = (0u32, 0u32);
            for (p, k) in row[first * 4..].chunks_exact(4).zip(weights) {
                let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                rb += (v & RB) * k;
                ga += ((v >> 8) & RB) * k;
            }
            out.push(((rb >> 8) & RB) | (ga & !RB));
        }
    };
    // the source rows of the last line drawn: the next one starts with them
    let mut kept: Vec<(usize, Vec<u32>)> = Vec::new();
    let mut free: Vec<Vec<u32>> = Vec::new();
    let mut line = vec![(0u32, 0u32); n];
    for y in y0..y1 {
        let (first, weights) = &ys[y as usize];
        let need = *first..*first + weights.len();
        let mut i = 0;
        while i < kept.len() {
            if need.contains(&kept[i].0) {
                i += 1;
            } else {
                free.push(kept.swap_remove(i).1);
            }
        }
        for v in line.iter_mut() {
            *v = (0, 0);
        }
        for (r, k) in need.clone().zip(weights) {
            if !kept.iter().any(|(y, _)| *y == r) {
                let mut row = free.pop().unwrap_or_else(|| Vec::with_capacity(n));
                row_at(r, &mut row);
                kept.push((r, row));
            }
            let Some((_, row)) = kept.iter().find(|(y, _)| *y == r) else { continue };
            for (sum, v) in line.iter_mut().zip(row) {
                sum.0 += (v & RB) * k;
                sum.1 += ((v >> 8) & RB) * k;
            }
        }
        let at = ((to.y + y) * to.w + to.x + x0) as usize * 4;
        for (d, (rb, ga)) in to.out[at..at + n * 4].chunks_exact_mut(4).zip(&line) {
            let s = (((rb >> 8) & RB) | (ga & !RB)).to_le_bytes();
            over(d, if bgra { [s[2], s[1], s[0], s[3]] } else { s });
        }
    }
}

impl State {
    fn focus(&mut self, surface: WlSurface) {
        if let Some(k) = self.seat.get_keyboard() {
            k.set_focus(self, Some(surface), SERIAL_COUNTER.next_serial());
        }
    }

    /// The window a surface belongs to: its own, one under it, or a popup's
    fn window_of(&self, surface: &WlSurface) -> Option<&Win> {
        if let Some((_, id)) = self.popups.iter().find(|(p, _)| p.wl_surface() == surface) {
            return self.wins.iter().find(|w| w.id == *id);
        }
        self.wins.iter().find(|w| w.top.wl_surface() == surface || w.under.iter().any(|u| u.wl_surface() == surface))
    }

    /// The two windows on the screen, when there are two, the upper one first
    fn pair(&self) -> Option<([u32; 2], f32)> {
        let (a, (b, part, low)) = (self.shown?, self.split?);
        (a != b && [a, b].iter().all(|id| self.wins.iter().any(|w| w.id == *id))).then_some((if low { [b, a] } else { [a, b] }, part))
    }

    /// The window that gets keys and text: of two the one touched last
    fn front_id(&self) -> Option<u32> {
        match self.pair() {
            Some((ids, _)) => self.front.filter(|f| ids.contains(f)).or(Some(ids[0])),
            None => self.shown,
        }
    }

    /// The windows on the screen, bottom first. The keyboard takes half of it
    /// already: with it open the app typed in has the rest alone. Android's
    /// keyboard and questions are drawn with its app: that one comes last
    fn visible(&self) -> Vec<u32> {
        let Some((ids, _)) = self.pair() else { return self.shown.into_iter().collect() };
        if self.size.1 < self.full.1 {
            return self.front_id().into_iter().collect();
        }
        let mut ids = ids.to_vec();
        ids.sort_by_key(|id| self.wins.iter().any(|w| w.id == *id && is_android(&w.app_id)));
        ids
    }

    /// The room of a window
    fn area(&self, id: u32) -> Area {
        let whole = Area::whole(self.size, self.full);
        let Some((ids, part)) = self.pair() else { return whole };
        let Some(i) = ids.iter().position(|w| *w == id) else { return whole };
        if self.size.1 < self.full.1 && self.front_id() == Some(id) {
            return whole;
        }
        halves(self.full, part)[i]
    }

    fn area_of(&self, surface: &WlSurface) -> Area {
        let id = self.window_of(surface).map(|w| w.id).or_else(|| self.fresh.iter().find(|f| f.top.wl_surface() == surface).and_then(|f| f.over));
        id.map(|id| self.area(id)).unwrap_or(Area::whole(self.size, self.full))
    }

    /// Every window hears its size. `anew`: what it needed in a room of
    /// another shape says nothing about this one
    fn size_all(&mut self, anew: bool) {
        let all: Vec<ToplevelSurface> = self.wins.iter().flat_map(|w| w.under.iter().chain(std::iter::once(&w.top))).chain(self.fresh.iter().map(|f| &f.top)).cloned().collect();
        for top in all {
            if anew {
                let need = need_of(top.wl_surface());
                if need.w > 0 || need.h > 0 {
                    let need = Need { w: need.w, h: 0, tries: 0 };
                    set_need(top.wl_surface(), need);
                    self.send_scale(top.wl_surface(), zoom_for(need, self.area_of(top.wl_surface()).full));
                }
            }
            if top.is_initial_configure_sent() {
                self.ask(&top, false);
            }
        }
        for w in self.wins.iter_mut() {
            w.dirty = true;
        }
    }

    /// The shell has no picture of this window (any more): all of it again
    fn send_anew(&mut self, id: u32) {
        self.last_layout.clear();
        let Some(w) = self.wins.iter_mut().find(|w| w.id == id) else { return };
        w.dirty = true;
        // GPU buffers too: "the picture you have" is one the shell no
        // longer has. A terminal draws nothing by itself when it comes
        // back, and stayed an empty page until the first touch
        let Some(w) = self.wins.iter().find(|w| w.id == id) else { return };
        for (root, _, _) in self.roots(w) {
            with_surface_tree_upward(
                &root,
                (),
                |_, _, _| TraversalAction::DoChildren(()),
                |_, st, _| {
                    if let Some(slot) = st.data_map.get::<Mutex<Option<SurfaceDma>>>() {
                        if let Some(d) = slot.lock().unwrap().as_mut() {
                            d.fresh = true;
                        }
                    }
                },
                |_, _, _| true,
            );
        }
    }

    /// The window under a point of the screen (of two, the one it falls on)
    fn window_at(&self, x: f64, y: f64) -> Option<u32> {
        let ids = self.visible();
        if ids.len() < 2 {
            return ids.first().copied();
        }
        ids.into_iter().find(|id| self.area(*id).has(x, y))
    }

    /// Of two windows this one was touched: keys and text go there now
    fn to_front(&mut self, id: u32) {
        if self.pair().is_none() || self.front_id() == Some(id) {
            self.front = Some(id);
            return;
        }
        self.front = Some(id);
        // it has been on the screen for a while: how it takes its input is known
        self.input_of = Some((id, Instant::now().checked_sub(Duration::from_secs(1)).unwrap_or_else(Instant::now), None));
        self.input_tick();
        (self.ui)(ToUi::Front { id });
    }

    /// Ask a window to fill the screen: a phone's windows always have the
    /// whole app area
    fn ask(&self, top: &ToplevelSurface, first: bool) {
        let area = self.area_of(top.wl_surface());
        let size = size_at((area.w, area.h), zoom_for(need_of(top.wl_surface()), area.full));
        top.with_pending_state(|s| {
            s.states.set(xdg_toplevel::State::Activated);
            s.states.set(xdg_toplevel::State::Maximized);
            s.size = Some(size.into());
        });
        if first {
            top.send_configure();
        } else {
            top.send_pending_configure();
        }
    }

    /// The window a new one goes on top of: its parent, else the window the
    /// same app already has. Android is one program with a window for every
    /// app: those stay apart
    fn owner(&self, top: &ToplevelSurface, app_id: &str, group: i32) -> Option<u32> {
        if let Some(p) = top.parent() {
            if let Some(w) = self.window_of(&p) {
                return Some(w.id);
            }
            if let Some(f) = self.fresh.iter().find(|f| f.top.wl_surface() == &p) {
                return f.over;
            }
        }
        // An Android app opening its window anew while the old one is still
        // there (a sign-in, a link from outside: Aurora): the new one goes
        // over the old. As an app of its own it was never shown, and the old
        // one closing sent the user home
        if is_android(app_id) {
            return self.wins.iter().find(|w| w.app_id == app_id).map(|w| w.id);
        }
        if group <= 0 {
            return None;
        }
        self.wins.iter().find(|w| w.group == group).map(|w| w.id)
    }

    /// A window's own surface was committed. The first time it says what it
    /// is and gets its size; with its first picture it goes on the screen;
    /// after that it may turn out not to fit
    fn window_commit(&mut self, surface: &WlSurface) {
        let Some(i) = self.fresh.iter().position(|f| f.top.wl_surface() == surface) else {
            self.fit(surface);
            return;
        };
        let top = self.fresh[i].top.clone();
        if !top.is_initial_configure_sent() {
            let (app_id, title) = names(&top);
            let (pid, group, ended) = surface
                .client()
                .and_then(|c| c.get_data::<ClientState>().map(|c| (c.pid, c.group, c.ended.clone())))
                .unwrap_or_default();
            self.output.enter(surface);
            let owner = self.owner(&top, &app_id, group);
            self.fresh[i].over = owner;
            self.ask(&top, true);
            if owner.is_some() {
                return;
            }
            self.fresh.remove(i);
            if ANDROID_OVER.contains(&app_id.as_str()) {
                let keyboard = app_id == ANDROID_IME;
                let at = if keyboard { self.over.len() } else { self.over.iter().position(|(_, k)| *k).unwrap_or(self.over.len()) };
                self.over.insert(at, (top, keyboard));
                return;
            }
            // the app closed its window a moment ago: this one takes its place
            let old = self.gone.iter().position(|g| takes_place(group, &app_id, g.group, &g.app_id)).map(|g| self.gone.remove(g).id);
            let id = old.unwrap_or_else(|| {
                self.next_id += 1;
                self.next_id
            });
            // many games ask before their first picture, when there is no
            // window to tell the shell about yet
            let full = top.with_pending_state(|s| s.states.contains(xdg_toplevel::State::Fullscreen));
            self.wins.push(Win { id, top, title: String::new(), dirty: true, under: Vec::new(), group, ended, app_id: app_id.clone() });
            self.focus(surface.clone());
            if old.is_none() {
                (self.ui)(ToUi::Opened { id, app_id, title, pid });
            }
            (self.ui)(ToUi::Fullscreen { id, on: full });
            // one of two apps opened its window anew: its half, not all of it
            if self.pair().is_some() {
                self.size_all(false);
            }
            return;
        }
        if with_states(surface, |s| picture_size(s).is_none()) {
            return;
        }
        let Some(id) = self.fresh[i].over else { return };
        self.fresh.remove(i);
        let Some(w) = self.wins.iter_mut().find(|w| w.id == id) else { return };
        let old = std::mem::replace(&mut w.top, top);
        w.under.push(old);
        w.dirty = true;
        self.focus(surface.clone());
        self.fit(surface);
    }

    /// A window that came out bigger than it was asked to be cannot be that
    /// small: it gets the room it needs and is shown smaller
    fn fit(&mut self, surface: &WlSurface) {
        let Some(top) = self.window_of(surface).map(|w| std::iter::once(&w.top).chain(&w.under).find(|t| t.wl_surface() == surface).cloned()).unwrap_or(None) else { return };
        let (Some(asked), Some((w, h))) = (top.current_state().size, window_size(surface)) else { return };
        let old = need_of(surface);
        let mut need = old;
        if w > asked.w + 1 {
            need.w = need.w.max(w);
        }
        // too tall only counts without the keyboard, or the whole app would
        // shrink each time it opens (see `view`)
        let area = self.area_of(surface);
        if h > asked.h + 1 && area.h >= area.full.1 {
            need.h = need.h.max(h);
        }
        if need == old || need.tries >= 4 {
            return;
        }
        need.tries += 1;
        set_need(surface, need);
        let zoom = zoom_for(need, area.full);
        if std::env::var_os("CHEIP_WL_DEBUG").is_some() {
            eprintln!("wl fit: asked {}x{}, came out {w}x{h}, zoom {zoom:.3}", asked.w, asked.h);
        }
        self.send_scale(surface, zoom);
        self.ask(&top, false);
    }

    /// The scale to draw with, to every surface of a window
    fn send_scale(&self, surface: &WlSurface, zoom: f64) {
        with_surface_tree_downward(
            surface,
            (),
            |_, _, _| TraversalAction::DoChildren(()),
            |surf, states, _| tell_scale(surf, states, zoom),
            |_, _, _| true,
        );
    }

    /// Where a window is on the screen. One smaller than the room (a game
    /// with its own size) is in the middle. One taller than what the keyboard
    /// leaves shows the part around the last tap: the field being filled in
    fn view(&self, top: &ToplevelSurface) -> View {
        let area = self.area_of(top.wl_surface());
        let zoom = zoom_for(need_of(top.wl_surface()), area.full);
        let (ax, ay) = (area.x as f64, area.y as f64);
        let Some((w, h)) = window_size(top.wl_surface()) else { return View { zoom, x: ax, y: ay } };
        let (w, h) = (w as f64 * zoom, h as f64 * zoom);
        let (sw, sh) = (area.w as f64, area.h as f64);
        let x = if w < sw - 1.0 { ((sw - w) / 2.0).round() } else { 0.0 };
        let y = if h < sh - 1.0 {
            ((sh - h) / 2.0).round()
        } else if h > sh + 1.0 && area.h < area.full.1 {
            -(self.tap_y * zoom - sh / 2.0).clamp(0.0, h - sh).round()
        } else {
            0.0
        };
        View { zoom, x: ax + x, y: ay + y }
    }

    /// Where a popup starts, in the window's points: a submenu sits on its
    /// menu, that one on the window
    fn popup_place(&self, popup: &PopupSurface) -> Point<i32, Logical> {
        let mut at = popup.with_pending_state(|s| s.geometry.loc);
        let mut parent = popup.get_parent_surface();
        // (never more than a few menus deep: no way round in circles)
        for _ in 0..16 {
            let Some((p, _)) = parent.as_ref().and_then(|s| self.popups.iter().find(|(p, _)| p.wl_surface() == s)) else { break };
            at += p.with_pending_state(|s| s.geometry.loc);
            parent = p.get_parent_surface();
        }
        at
    }

    /// The surfaces of a window to draw, bottom first: the window, its
    /// popups; where each one's picture starts, in the window's points, and
    /// where that window is on the screen (Android's keyboard has all of it)
    fn roots(&self, w: &Win) -> Vec<(WlSurface, Point<i32, Logical>, View)> {
        let view = self.view(&w.top);
        let own = |s: &WlSurface, at: Point<i32, Logical>| (s.clone(), at - geometry_offset(s), view);
        let mut out = vec![own(w.top.wl_surface(), (0, 0).into())];
        out.extend(self.popups.iter().filter(|(_, id)| *id == w.id).map(|(p, _)| own(p.wl_surface(), self.popup_place(p))));
        if is_android(&w.app_id) {
            let split = self.pair().is_some();
            out.extend(self.over.iter().map(|(t, _)| {
                let (s, at, view) = own(t.wl_surface(), (0, 0).into());
                (s, at, if split { self.view(t) } else { view })
            }));
        }
        out
    }

    /// Windows that closed for good: no other one came, or the app ended
    fn say_closed(&mut self) {
        let mut i = 0;
        while i < self.gone.len() {
            // (some hang up and connect again while they start: mpv tries
            // its ways of drawing. The app is over when its processes are)
            let g = &self.gone[i];
            let over = g.ended.load(Ordering::Relaxed) && (g.group <= 0 || unsafe { libc::kill(-g.group, 0) } != 0);
            if over || g.at.elapsed() > Duration::from_millis(1500) {
                let id = self.gone.remove(i).id;
                (self.ui)(ToUi::Closed { id });
            } else {
                i += 1;
            }
        }
    }

    /// Frame callbacks for the frame last handed to the shell, once the shell
    /// has drawn it (ToWl::Presented): the app then draws its next frame
    /// while the display shows this one, never faster than the shell can show
    /// them. A frame the shell never draws (screen off, window hidden) frees
    /// the app after 100 ms; a commit that changed nothing on screen after one
    /// display refresh
    fn frame_done(&mut self) {
        let Some((id, at, sent)) = self.awaiting else { return };
        if sent {
            if !self.taken.load(Ordering::Acquire) && at.elapsed() < Duration::from_millis(100) {
                return;
            }
        } else if at.elapsed() < Duration::from_millis(16) {
            return;
        }
        self.taken.store(true, Ordering::Release);
        self.awaiting = None;
        let t = now_ms();
        let mut ids = self.visible();
        if !ids.contains(&id) {
            ids.push(id);
        }
        for id in &ids {
            send_frames(w_surface(&self.wins, *id).as_ref(), t);
        }
        for (top, _) in &self.over {
            send_frames(Some(top.wl_surface()), t);
        }
        for (p, pid) in &self.popups {
            if ids.contains(pid) {
                send_frames(Some(p.wl_surface()), t);
            }
        }
    }

    fn compose(&mut self) {
        self.frame_done();
        let Some(id) = self.shown else { return };
        if self.awaiting.is_some() || !self.taken.load(Ordering::Acquire) {
            return;
        }
        let ids = self.visible();
        let mut dirty = false;
        for w in self.wins.iter_mut().filter(|w| ids.contains(&w.id)) {
            dirty |= std::mem::take(&mut w.dirty);
        }
        if !dirty {
            return;
        }
        if self.gpu {
            let sent = self.compose_scene(id, &ids);
            self.awaiting = Some((id, Instant::now(), sent));
            return;
        }
        let (ow, oh) = (self.size.0 * scale(), self.size.1 * scale());
        // drawn straight into the buffer the shell's image takes: no copy on
        // the UI side
        let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(ow as u32, oh as u32);
        let out = buf.make_mut_bytes();
        for w in ids.iter().filter_map(|id| self.wins.iter().find(|w| w.id == *id)) {
            if std::env::var_os("CHEIP_WL_DEBUG").is_some() {
                eprintln!("wl view: {:?}", self.view(&w.top));
                debug_tree(w.top.wl_surface(), geometry_offset(w.top.wl_surface()));
            }
            for (surface, at, view) in self.roots(w) {
                paint_tree(&surface, at, &view, out, ow, oh);
            }
        }
        self.taken.store(false, Ordering::Release);
        (self.ui)(ToUi::Frame { id, buf });
        self.awaiting = Some((id, Instant::now(), true));
    }

    /// GPU path: every surface of the window as its own layer. Returns false
    /// when nothing on screen changed (nothing sent to the shell)
    fn compose_scene(&mut self, id: u32, ids: &[u32]) -> bool {
        // (the numbers of surfaces are counted by each app for itself: the
        // window's own number keeps those of two apps apart)
        let roots: Vec<(WlSurface, Point<i32, Logical>, View, u32)> =
            ids.iter().filter_map(|id| self.wins.iter().find(|w| w.id == *id)).flat_map(|w| self.roots(w).into_iter().map(|(s, at, v)| (s, at, v, w.id))).collect();
        // surfaces in drawing order (bottom first, as in paint_tree) with their place
        let mut list: Vec<(WlSurface, Point<i32, Logical>, View, u32)> = Vec::new();
        for (root, at, view, win) in &roots {
            with_surface_tree_upward(
                root,
                *at,
                |_, states, loc| {
                    let mut loc = *loc;
                    if states.role == Some("subsurface") {
                        loc += states.cached_state.get::<SubsurfaceCachedState>().current().location;
                    }
                    TraversalAction::DoChildren(loc)
                },
                |surf, states, loc| {
                    let mut loc = *loc;
                    if states.role == Some("subsurface") {
                        loc += states.cached_state.get::<SubsurfaceCachedState>().current().location;
                    }
                    list.push((surf.clone(), loc, *view, *win));
                },
                |_, _, _| true,
            );
        }
        let mut layers = Vec::new();
        let mut layout = Vec::with_capacity(list.len());
        let mut changed = false;
        for (surf, loc, view, win) in &list {
            let key = (*win as u64) << 32 | surf.id().protocol_id() as u64;
            let layer = with_states(surf, |st| {
                if let Some(slot) = st.data_map.get::<Mutex<Option<SurfaceDma>>>() {
                    let mut slot = slot.lock().unwrap();
                    if let Some(d) = slot.as_mut() {
                        let size = d.dma.size();
                        let sc = d.scale.max(1) as f32;
                        let content = if d.fresh {
                            d.fresh = false;
                            let fd = d.dma.handles().next().and_then(|f| f.try_clone_to_owned().ok())?;
                            let fmt = d.dma.format();
                            Some((
                                LayerContent::Dma {
                                    w: size.w,
                                    h: size.h,
                                    fourcc: fmt.code as u32,
                                    modifier: u64::from(fmt.modifier),
                                    fd,
                                    offset: d.dma.offsets().next().unwrap_or(0),
                                    stride: d.dma.strides().next().unwrap_or(0),
                                    token: 0,
                                },
                                Some(d.buf.clone()),
                            ))
                        } else {
                            Some((LayerContent::Keep, None))
                        }?;
                        let _ = sc;
                        let (pw, ph) = surface_points(st, size.w, size.h, d.scale);
                        return Some((pw, ph, content));
                    }
                }
                let px = st.data_map.get::<Mutex<SurfacePixels>>()?;
                let mut px = px.lock().unwrap();
                if px.w == 0 {
                    return None;
                }
                // the kept picture itself (no copy): the shell uploads the
                // rows changed since the last scene into its texture
                let damage = if px.version != px.sent {
                    px.sent = px.version;
                    merge_rows(std::mem::take(&mut px.damage))
                } else {
                    Vec::new()
                };
                let content = LayerContent::Shm { w: px.w, h: px.h, bgra: px.bgra, pixels: px.pixels.clone(), damage };
                let (pw, ph) = surface_points(st, px.w, px.h, px.scale);
                Some((pw, ph, (content, None)))
            });
            let Some((lw, lh, (mut content, buf))) = layer else { continue };
            match &mut content {
                LayerContent::Dma { token, .. } => {
                    changed = true;
                    if let Some(buf) = buf {
                        self.next_token += 1;
                        *token = self.next_token;
                        self.held.insert(self.next_token, buf);
                    }
                }
                LayerContent::Shm { damage, .. } if !damage.is_empty() => changed = true,
                _ => {}
            }
            let zoom = view.zoom as f32;
            let layer = Layer {
                key,
                x: view.x as f32 + loc.x as f32 * zoom,
                y: view.y as f32 + loc.y as f32 * zoom,
                w: lw * zoom,
                h: lh * zoom,
                content,
            };
            layout.push((layer.key, layer.x, layer.y, layer.w, layer.h));
            layers.push(layer);
        }
        // surfaces added, gone or moved also change the picture
        if layout != self.last_layout {
            changed = true;
            self.last_layout = layout;
        }
        if !changed {
            return false;
        }
        self.taken.store(false, Ordering::Release);
        (self.ui)(ToUi::Scene { id, layers });
        true
    }

    /// Where a popup goes: as asked, but constrained to the visible window
    /// (the app's area on screen), in the parent's coordinates
    fn popup_geometry(&self, surface: &PopupSurface, positioner: &PositionerState) -> Rectangle<i32, Logical> {
        let Some(parent) = surface.get_parent_surface() else { return positioner.get_geometry() };
        let Some(w) = self.window_of(&parent) else { return positioner.get_geometry() };
        // the parent is the window itself, or another popup of it
        let from = self.popups.iter().find(|(p, _)| p.wl_surface() == &parent).map(|(p, _)| self.popup_place(p)).unwrap_or_default();
        let view = self.view(&w.top);
        let area = self.area(w.id);
        let corner = view.window_point(area.x as f64, area.y as f64);
        let room = size_at((area.w, area.h), view.zoom);
        let target = Rectangle::new((corner.x.ceil() as i32 - from.x, corner.y.ceil() as i32 - from.y).into(), room.into());
        positioner.get_unconstrained_geometry(target)
    }

    /// The surface of window `id` under a point of the screen, where that
    /// surface starts (window points), and how the window is shown
    fn surface_at(&self, id: u32, x: f64, y: f64) -> Option<(WlSurface, Point<f64, Logical>, View)> {
        // two apps, one of them Android's: its keyboard lies over both
        if self.pair().is_some() && self.visible().iter().any(|v| self.wins.iter().any(|w| w.id == *v && is_android(&w.app_id))) {
            for (k, _) in self.over.iter().rev() {
                let view = self.view(k);
                let corner = Point::from((0, 0)) - geometry_offset(k.wl_surface());
                let (surface, corner) = touched(k.wl_surface(), corner, view.window_point(x, y));
                if &surface != k.wl_surface() {
                    return Some((surface, corner.to_f64(), view));
                }
            }
        }
        let id = if self.pair().is_some() { self.window_at(x, y).unwrap_or(id) } else { id };
        let w = self.wins.iter().find(|w| w.id == id)?;
        let view = self.view(&w.top);
        let at = view.window_point(x, y);
        // popups first (they are on top)
        for (p, _) in self.popups.iter().rev().filter(|(_, pid)| *pid == id) {
            let from = self.popup_place(p);
            let size = window_size(p.wl_surface()).unwrap_or_else(|| p.with_pending_state(|s| (s.geometry.size.w, s.geometry.size.h)));
            if at.x >= from.x as f64 && at.y >= from.y as f64 && at.x < (from.x + size.0) as f64 && at.y < (from.y + size.1) as f64 {
                let corner = from - geometry_offset(p.wl_surface());
                let (surface, corner) = touched(p.wl_surface(), corner, at);
                return Some((surface, corner.to_f64(), view));
            }
        }
        // Android's keyboard and questions lie over its app
        for (k, _) in self.over.iter().rev().filter(|_| is_android(&w.app_id) && self.pair().is_none()) {
            let corner = Point::from((0, 0)) - geometry_offset(k.wl_surface());
            let (surface, corner) = touched(k.wl_surface(), corner, at);
            if &surface != k.wl_surface() {
                return Some((surface, corner.to_f64(), view));
            }
        }
        let corner = Point::from((0, 0)) - geometry_offset(w.top.wl_surface());
        let (surface, corner) = touched(w.top.wl_surface(), corner, at);
        Some((surface, corner.to_f64(), view))
    }

    /// The moves of a pinch go out one step at a time: the next one when the
    /// app has drawn the one before (or has had twice its usual time, for
    /// a step that changed nothing on screen). Zooming a page without a GPU draws all of it again: at 100
    /// steps a second they queued up, the page froze for a second and then
    /// jumped to the end. Only the newest place of each finger matters, so
    /// nothing is lost
    fn flush_moves(&mut self, now: bool) {
        let drawn = self.commits != self.moves_commits;
        let since = self.moves_at.elapsed();
        if self.moves.is_empty() || !(now || drawn || since >= self.moves_wait) {
            return;
        }
        if drawn && !now {
            self.moves_wait = (since * 2).clamp(Duration::from_millis(16), Duration::from_millis(400));
        }
        let Some(touch) = self.seat.get_touch() else { return };
        for (slot, x, y, t) in std::mem::take(&mut self.moves) {
            let Some((surface, corner, view)) = self.touch_focus.get(&slot).cloned() else { continue };
            touch.motion(self, Some((surface, corner)), &MotionEvent { slot: Some(slot as u32).into(), location: view.window_point(x, y), time: t });
        }
        touch.frame(self);
        self.touch_pending = false;
        self.moves_at = Instant::now();
        self.moves_commits = self.commits;
    }

    fn handle(&mut self, msg: ToWl) {
        let t = now_ms();
        // the first finger down on one of two apps: that one is in front
        if let ToWl::Touch { kind: 0, x, y, .. } = msg {
            if self.touch_focus.is_empty() && self.mouse_at.is_empty() && self.pair().is_some() {
                match self.window_at(x, y) {
                    Some(id) => self.to_front(id),
                    None => return,
                }
            }
        }
        match msg {
            ToWl::TouchFrame => {
                self.flush_moves(false);
                if std::mem::take(&mut self.touch_pending) {
                    if let Some(touch) = self.seat.get_touch() {
                        touch.frame(self);
                    }
                }
            }
            ToWl::Touch { id, kind, slot, x, y, time: t } if self.mouse => self.finger_as_mouse(id, kind, slot, x, y, t),
            ToWl::Touch { id, kind, slot, x, y, time: t } => {
                let Some(touch) = self.seat.get_touch() else { return };
                if kind == 1 && self.touch_focus.len() > 1 {
                    self.moves.retain(|m| m.0 != slot);
                    self.moves.push((slot, x, y, t));
                    return;
                }
                // a finger lands or lifts: the others are where they are now
                self.flush_moves(true);
                self.moves_wait = Duration::from_millis(16);
                self.moves_at = Instant::now();
                self.moves_commits = self.commits;
                match kind {
                    0 => {
                        let Some((surface, corner, view)) = self.surface_at(id, x, y) else { return };
                        let loc = view.window_point(x, y);
                        self.tap_y = loc.y;
                        // a finger keeps the view it went down with
                        self.touch_focus.insert(slot, (surface.clone(), corner, view));
                        let root = root_of(&surface);
                        let on_over = self.over.iter().any(|(t, _)| t.wl_surface() == &root);
                        // a menu leaves the keyboard with its window: Firefox closes
                        // its menus when the window loses it, so the tap that
                        // should have chosen something closed the menu
                        let root = match self.popups.iter().find(|(p, _)| p.wl_surface() == &root) {
                            Some((_, of)) => w_surface(&self.wins, *of).unwrap_or(root),
                            None => root,
                        };
                        if !on_over && self.seat.get_keyboard().map(|k| k.current_focus().as_ref() != Some(&root)).unwrap_or(false) {
                            self.focus(root);
                        }
                        touch.down(self, Some((surface, corner)), &DownEvent { slot: Some(slot as u32).into(), location: loc, serial: SERIAL_COUNTER.next_serial(), time: t });
                    }
                    1 => {
                        let Some((surface, corner, view)) = self.touch_focus.get(&slot).cloned() else { return };
                        touch.motion(self, Some((surface, corner)), &MotionEvent { slot: Some(slot as u32).into(), location: view.window_point(x, y), time: t });
                    }
                    _ => {
                        touch.up(self, &UpEvent { slot: Some(slot as u32).into(), serial: SERIAL_COUNTER.next_serial(), time: t });
                        self.touch_focus.remove(&slot);
                    }
                }
                self.touch_pending = true;
            }
            ToWl::Text(s) if self.text_active() => {
                if let Some(ti) = self.seat.user_data().get::<TextInputHandle>() {
                    ti.with_active_text_input(|t, _| t.commit_string(Some(s.clone())));
                    ti.done(false);
                }
            }
            // Backspace is always a real key press: web page fields (WebKit)
            // ignored delete_surrounding_text, and a hardware keyboard sends
            // the key with an input method active too
            ToWl::Text(s) | ToWl::Typed(s) => {
                for c in s.chars() {
                    if let Some((code, shift)) = keycode(c) {
                        self.key(code, shift, t);
                    }
                }
            }
            ToWl::Key(code) => self.key(code, false, t),
            ToWl::Hold(code, down) => {
                use smithay::backend::input::KeyState;
                if let Some(k) = self.seat.get_keyboard() {
                    let state = if down { KeyState::Pressed } else { KeyState::Released };
                    k.input::<(), _>(self, (code + 8).into(), state, SERIAL_COUNTER.next_serial(), t, |_, _, _| FilterResult::Forward);
                }
            }
            ToWl::Chord(mods, code) => {
                let Some(k) = self.seat.get_keyboard() else { return };
                use smithay::backend::input::KeyState;
                for m in &mods {
                    k.input::<(), _>(self, (m + 8).into(), KeyState::Pressed, SERIAL_COUNTER.next_serial(), t, |_, _, _| FilterResult::Forward);
                }
                self.key(code, false, t);
                for m in mods.iter().rev() {
                    k.input::<(), _>(self, (m + 8).into(), KeyState::Released, SERIAL_COUNTER.next_serial(), t, |_, _, _| FilterResult::Forward);
                }
            }
            ToWl::Back { id } => {
                let two = self.pair().is_some();
                let id = if two { self.front_id().unwrap_or(id) } else { id };
                if two && self.wins.iter().any(|w| w.id == id && is_android(&w.app_id)) {
                    return self.key(158, false, t);
                }
                if let Some((p, _)) = self.popups.iter().rev().find(|(_, pid)| *pid == id) {
                    p.send_popup_done();
                } else if let Some(w) = self.wins.iter().find(|w| w.id == id && !w.under.is_empty()) {
                    w.top.send_close();
                } else {
                    self.handle(ToWl::Chord(vec![56], 105));
                }
            }
            ToWl::Size { w, h } => {
                if w <= 0 || h <= 0 || (w, h) == self.size {
                    return;
                }
                // the keyboard takes height only: a new width is the phone
                // turned, where a window may fit in another way
                let turned = w != self.size.0;
                let before = self.visible();
                self.full = if turned { (w, h) } else { (w, h.max(self.full.1)) };
                self.size = (w, h);
                self.size_all(turned);
                // the keyboard is gone and the second app is back: the shell
                // dropped its picture, and the half stayed black
                for id in self.visible() {
                    if !before.contains(&id) {
                        self.send_anew(id);
                    }
                }
            }
            ToWl::Split(to) => {
                let to = to.filter(|(id, _, _)| self.wins.iter().any(|w| w.id == *id));
                let other = to.map(|t| t.0) != self.split.map(|t| t.0);
                self.split = to;
                self.size_all(true);
                if other {
                    self.front = to.map(|t| t.0);
                    for id in self.visible() {
                        self.send_anew(id);
                    }
                    if let Some(s) = self.front_id().and_then(|id| w_surface(&self.wins, id)) {
                        self.focus(s);
                    }
                    if let (Some(_), Some(id)) = (self.pair(), self.front_id()) {
                        (self.ui)(ToUi::Front { id });
                    }
                }
            }
            ToWl::Close { id } => {
                if let Some(w) = self.wins.iter().find(|w| w.id == id) {
                    w.top.send_close();
                }
            }
            ToWl::Gpu(on) => {
                self.gpu = on;
                GPU.store(on, Ordering::Relaxed);
                self.last_layout.clear();
            }
            ToWl::Presented => {
                self.taken.store(true, Ordering::Release);
            }
            ToWl::Release(token) => {
                if let Some(b) = self.held.remove(&token) {
                    b.release();
                }
            }
            ToWl::Show(id) => {
                self.shown = id;
                // the shell dropped its textures when it hid the window: the
                // next scene goes out even if the app changed nothing
                self.last_layout.clear();
                for id in self.visible() {
                    self.send_anew(id);
                }
            }
        }
    }

    /// How the app on the screen takes its input. By the time it has shown
    /// its first picture for a moment it has asked for all it knows: one with
    /// no touch (some games and tools) gets a mouse, moved and pressed by the
    /// finger; one that never says when it wants text is told to the shell
    fn input_tick(&mut self) {
        let Some(id) = self.front_id() else { return };
        if self.input_of.map(|i| i.0) != Some(id) {
            self.input_of = Some((id, Instant::now(), None));
        }
        let Some((_, since, known)) = self.input_of else { return };
        let Some(surface) = w_surface(&self.wins, id).filter(|s| window_size(s).is_some()) else {
            self.input_of = Some((id, Instant::now(), known));
            return;
        };
        if since.elapsed() < Duration::from_millis(700) {
            return;
        }
        let mouse = self.seat.get_touch().map(|t| !t.used_by(&surface)).unwrap_or(false);
        if mouse != self.mouse {
            self.mouse = mouse;
            self.mouse_at.clear();
            self.mouse_held = false;
            if mouse {
                self.seat.add_pointer();
            } else {
                self.seat.remove_pointer();
            }
        }
        let text = self.ti_focus.as_ref().map(|f| f.id().same_client_as(&surface.id())).unwrap_or(false) && self.ti_seen > 0;
        if known != Some(text) {
            self.input_of = Some((id, since, Some(text)));
            (self.ui)(ToUi::KnowsText(text));
            if std::env::var_os("CHEIP_WL_DEBUG").is_some() {
                eprintln!("wl input: touch {}, text {text}", !mouse);
            }
        }
    }

    /// One finger is the mouse with its button held, two turn the wheel
    fn finger_as_mouse(&mut self, id: u32, kind: u8, slot: i32, x: f64, y: f64, time: u32) {
        use smithay::backend::input::{Axis, AxisSource, ButtonState};
        const LEFT: u32 = 0x110;
        let Some(mouse) = self.seat.get_pointer() else { return };
        let Some((surface, corner, view)) = self.surface_at(id, x, y) else { return };
        let location = view.window_point(x, y);
        let button = |s: &mut State, held: bool| {
            if s.mouse_held != held {
                s.mouse_held = held;
                let state = if held { ButtonState::Pressed } else { ButtonState::Released };
                mouse.button(s, &ButtonEvent { button: LEFT, state, serial: SERIAL_COUNTER.next_serial(), time });
            }
        };
        match kind {
            0 => {
                self.mouse_at.push((slot, x, y));
                if self.mouse_at.len() > 1 {
                    // a second finger: what the first one began is no click
                    button(self, false);
                } else {
                    self.tap_y = location.y;
                    let root = root_of(&surface);
                    if self.seat.get_keyboard().map(|k| k.current_focus().as_ref() != Some(&root)).unwrap_or(false) {
                        self.focus(root);
                    }
                    mouse.motion(self, Some((surface, corner)), &MouseMotion { location, serial: SERIAL_COUNTER.next_serial(), time });
                    mouse.frame(self);
                    button(self, true);
                }
            }
            1 => {
                let two = self.mouse_at.len() > 1;
                let Some(f) = self.mouse_at.iter_mut().find(|f| f.0 == slot) else { return };
                let (dx, dy) = (f.1 - x, f.2 - y);
                (f.1, f.2) = (x, y);
                if two {
                    // (both fingers move: half of it each)
                    let n = 2.0 * view.zoom;
                    mouse.axis(self, AxisFrame::new(time).source(AxisSource::Finger).value(Axis::Horizontal, dx / n).value(Axis::Vertical, dy / n));
                } else {
                    mouse.motion(self, Some((surface, corner)), &MouseMotion { location, serial: SERIAL_COUNTER.next_serial(), time });
                }
            }
            _ => {
                self.mouse_at.retain(|f| f.0 != slot);
                if self.mouse_at.is_empty() {
                    button(self, false);
                }
            }
        }
        mouse.frame(self);
    }

    /// Tell the shell whether the window on the screen wants it to stay on
    fn keep_on(&mut self) {
        self.awake.retain(|s| s.is_alive());
        let ids = self.visible();
        let on = self.awake.iter().any(|s| self.window_of(&root_of(s)).is_some_and(|w| ids.contains(&w.id)));
        KEEP_ON.store(on, Ordering::Relaxed);
    }

    fn text_active(&self) -> bool {
        let mut any = false;
        if let Some(ti) = self.seat.user_data().get::<TextInputHandle>() {
            ti.with_active_text_input(|_, _| any = true);
        }
        any
    }

    /// text-input-v3 without an input method program: the shell's keyboard is
    /// the input method. Tell the app's text fields they have focus, and tell
    /// the shell when one of them wants text
    fn text_input_tick(&mut self) {
        let Some(ti) = self.seat.user_data().get::<TextInputHandle>().cloned() else { return };
        let focus = self.seat.get_keyboard().and_then(|k| k.current_focus());
        let mut n = 0;
        ti.with_focused_text_input(|_, _| n += 1);
        if (focus != self.ti_focus || n != self.ti_seen) && std::env::var_os("CHEIP_WL_DEBUG").is_some() {
            eprintln!("text input: focus {:?} -> {:?}, instances {} -> {n}", self.ti_focus.as_ref().map(|s| s.id()), focus.as_ref().map(|s| s.id()), self.ti_seen);
        }
        if focus != self.ti_focus || n != self.ti_seen {
            if focus != self.ti_focus {
                ti.leave();
                ti.set_focus(focus.clone());
            }
            ti.enter();
            self.ti_focus = focus;
            self.ti_seen = n;
        }
        // a menu or a dropdown open: no keyboard over it (GTK keeps the text
        // field active behind its popovers, and the keyboard covered the list)
        let want = self.text_active() && self.popups.is_empty();
        if want != self.kb_wanted && std::env::var_os("CHEIP_WL_DEBUG").is_some() {
            eprintln!("text input: active {want}, focused instances {n}");
        }
        if want != self.kb_wanted {
            self.kb_wanted = want;
            (self.ui)(ToUi::Keyboard(want));
        }
    }

    fn key(&mut self, code: u32, shift: bool, t: u32) {
        let Some(k) = self.seat.get_keyboard() else { return };
        use smithay::backend::input::KeyState;
        const SHIFT: u32 = 42;
        if shift {
            k.input::<(), _>(self, (SHIFT + 8).into(), KeyState::Pressed, SERIAL_COUNTER.next_serial(), t, |_, _, _| FilterResult::Forward);
        }
        k.input::<(), _>(self, (code + 8).into(), KeyState::Pressed, SERIAL_COUNTER.next_serial(), t, |_, _, _| FilterResult::Forward);
        k.input::<(), _>(self, (code + 8).into(), KeyState::Released, SERIAL_COUNTER.next_serial(), t, |_, _, _| FilterResult::Forward);
        if shift {
            k.input::<(), _>(self, (SHIFT + 8).into(), KeyState::Released, SERIAL_COUNTER.next_serial(), t, |_, _, _| FilterResult::Forward);
        }
    }
}

fn w_surface(wins: &[Win], id: u32) -> Option<WlSurface> {
    wins.iter().find(|w| w.id == id).map(|w| w.top.wl_surface().clone())
}

fn send_frames(surface: Option<&WlSurface>, time: u32) {
    let Some(surface) = surface else { return };
    with_surface_tree_downward(
        surface,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |_, states, _| {
            for cb in states.cached_state.get::<SurfaceAttributes>().current().frame_callbacks.drain(..) {
                cb.done(time);
            }
        },
        |_, _, _| true,
    );
}

/// The part of a window under a finger: a surface of its own inside the
/// window, where it takes touches (its input region), else the window
fn touched(root: &WlSurface, corner: Point<i32, Logical>, at: Point<f64, Logical>) -> (WlSurface, Point<i32, Logical>) {
    let found = std::cell::RefCell::new(None);
    with_surface_tree_downward(
        root,
        corner,
        |_, states, loc| {
            let mut loc = *loc;
            if states.role == Some("subsurface") {
                loc += states.cached_state.get::<SubsurfaceCachedState>().current().location;
            }
            if found.borrow().is_some() { TraversalAction::SkipChildren } else { TraversalAction::DoChildren(loc) }
        },
        |surf, states, loc| {
            if found.borrow().is_some() || surf == root {
                return;
            }
            let mut loc = *loc;
            if states.role == Some("subsurface") {
                loc += states.cached_state.get::<SubsurfaceCachedState>().current().location;
            }
            let Some((w, h, scale)) = picture_size(states) else { return };
            let (pw, ph) = surface_points(states, w, h, scale);
            let (x, y) = (at.x - loc.x as f64, at.y - loc.y as f64);
            if x < 0.0 || y < 0.0 || x >= pw as f64 || y >= ph as f64 {
                return;
            }
            let takes = states.cached_state.get::<SurfaceAttributes>().current().input_region.as_ref().map(|r| r.contains((x as i32, y as i32))).unwrap_or(true);
            if takes {
                *found.borrow_mut() = Some((surf.clone(), loc));
            }
        },
        |_, _, _| true,
    );
    found.into_inner().unwrap_or((root.clone(), corner))
}

/// US layout evdev key code for a character, and whether it needs shift
pub fn keycode(c: char) -> Option<(u32, bool)> {
    const ROW1: &str = "1234567890";
    const QWERTY: &str = "qwertyuiop";
    const ASDF: &str = "asdfghjkl";
    const ZXCV: &str = "zxcvbnm";
    let lower = c.to_ascii_lowercase();
    let shift = c.is_ascii_uppercase();
    if let Some(i) = ROW1.find(c) {
        return Some((2 + i as u32, false));
    }
    if let Some(i) = QWERTY.find(lower) {
        return Some((16 + i as u32, shift));
    }
    if let Some(i) = ASDF.find(lower) {
        return Some((30 + i as u32, shift));
    }
    if let Some(i) = ZXCV.find(lower) {
        return Some((44 + i as u32, shift));
    }
    Some(match c {
        ' ' => (57, false),
        '\n' => (28, false),
        '\t' => (15, false),
        '-' => (12, false),
        '_' => (12, true),
        '=' => (13, false),
        '+' => (13, true),
        '[' => (26, false),
        '{' => (26, true),
        ']' => (27, false),
        '}' => (27, true),
        ';' => (39, false),
        ':' => (39, true),
        '\'' => (40, false),
        '"' => (40, true),
        '`' => (41, false),
        '~' => (41, true),
        '\\' => (43, false),
        '|' => (43, true),
        ',' => (51, false),
        '<' => (51, true),
        '.' => (52, false),
        '>' => (52, true),
        '/' => (53, false),
        '?' => (53, true),
        '!' => (2, true),
        '@' => (3, true),
        '#' => (4, true),
        '$' => (5, true),
        '%' => (6, true),
        '^' => (7, true),
        '&' => (8, true),
        '*' => (9, true),
        '(' => (10, true),
        ')' => (11, true),
        _ => return None,
    })
}

/// The key of a text of one character
pub fn one_key(t: &str) -> Option<(u32, bool)> {
    let mut chars = t.chars();
    let c = chars.next()?;
    if chars.next().is_some() { None } else { keycode(c) }
}

/// The GPU's render node, as a device number for linux-dmabuf v4
fn render_node() -> Option<libc::dev_t> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata("/dev/dri/renderD128").ok()?;
    Some(m.rdev() as libc::dev_t)
}

/// The browser (Cheip Web: python3 running cheip-web), decided when it
/// connects. Global filters run while the display is locked: asking the
/// display for the client's credentials from one (get_credentials) waited
/// on that same lock for ever. Every app (the browser, Linux apps, Android)
/// hung at its first connection, with the wheel turning (0.6.18 to 0.6.20)
fn client_is_browser(c: &Client) -> bool {
    c.get_data::<ClientState>().map(|s| s.browser).unwrap_or(false)
}

/// The process at the other end of a Wayland connection
fn peer_pid(stream: &std::os::unix::net::UnixStream) -> i32 {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let r = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, &mut cred as *mut _ as *mut libc::c_void, &mut len) };
    if r == 0 { cred.pid.max(0) } else { 0 }
}

/// That process is Cheip Web
fn is_browser(pid: i32) -> bool {
    pid > 0 && std::fs::read(format!("/proc/{pid}/cmdline")).map(|c| String::from_utf8_lossy(&c).contains("cheip-web")).unwrap_or(false)
}

/// linux-dmabuf for the apps. Mesa's EGL on Wayland finds the GPU through
/// wl_drm or through linux-dmabuf v4 feedback (main device); we have
/// neither on v3, so GL apps fell back to software GL drawing into wl_shm.
/// The browser with "Faster scrolling (GPU)" on gets v4 with the render
/// node, so GTK and WebKit draw with the GPU into buffers the shell shows
/// without a copy. Every other app (Linux apps, Waydroid, Firefox) keeps v3
/// exactly as before: the Adreno has 64 MB of graphics memory in all, and a
/// GL app nobody tuned for that could starve the shell's own drawing.
/// CHEIP_WL_DMABUF_V4=0 turns v4 off for the browser too, =all gives it to
/// every app: for a phone whose GPU has an IOMMU and no such limit (Lumia
/// 950 XL), set in /etc/conf.d/cheip-shell or the start script
fn dmabuf_globals(dh: &smithay::reexports::wayland_server::DisplayHandle, dmabuf: &mut DmabufState, formats: Vec<Format>) -> DmabufGlobal {
    let v4 = std::env::var("CHEIP_WL_DMABUF_V4").unwrap_or_default();
    let v4_ok = v4 != "0";
    // never with a small carveout, whatever the setting says. A device whose
    // GPU shares the RAM may name all of it in /run/cheip-vram (so that
    // Android is not shut down for graphics memory): that is no carveout
    let every_app = v4 == "all" && crate::ctl_wl::gpu_carveout_mb().is_none_or(|mb| mb >= 1024);
    let feedback = if v4_ok {
        render_node().and_then(|dev| smithay::wayland::dmabuf::DmabufFeedbackBuilder::new(dev, formats.clone()).build().ok())
    } else {
        None
    };
    let Some(feedback) = feedback else {
        return dmabuf.create_global::<State>(dh, formats);
    };
    if every_app {
        return dmabuf.create_global_with_default_feedback::<State>(dh, &feedback);
    }
    let v4 = dmabuf.create_global_with_filter_and_default_feedback::<State, _>(dh, &feedback, |c| client_is_browser(c));
    // (the handle is only an id: the global stays as long as the display)
    let _ = dmabuf.create_global_with_filter::<State, _>(dh, formats, |c| !client_is_browser(c));
    v4
}

/// Start the compositor thread. `ui` is called on that thread with every
/// event for the shell (it should hand it over to the UI thread). The apps
/// draw with `scale` pixels per point; `exact` is the same not rounded
pub fn start(scale: i32, exact: f32, ui: impl Fn(ToUi) + Send + 'static) -> Option<Handle> {
    SCALE.store(scale.clamp(1, 4), Ordering::Relaxed);
    let exact = (exact * 120.0).round() as i32;
    EXACT.store(exact, Ordering::Relaxed);
    let (tx, rx) = channel::channel::<ToWl>();
    let taken = Arc::new(AtomicBool::new(true));
    let taken2 = taken.clone();
    let (stx, srx) = std::sync::mpsc::channel::<Option<String>>();
    std::thread::Builder::new()
        .name("wayland".into())
        .spawn(move || {
            let mut event_loop: EventLoop<State> = match EventLoop::try_new() {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("wayland: event loop: {e}");
                    let _ = stx.send(None);
                    return;
                }
            };
            let display: Display<State> = match Display::new() {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("wayland: display: {e}");
                    let _ = stx.send(None);
                    return;
                }
            };
            let dh = display.handle();
            let mut seat_state = SeatState::new();
            let mut seat = seat_state.new_wl_seat(&dh, "cheip");
            let _ = seat.add_keyboard(XkbConfig::default(), 400, 40);
            let _ = seat.add_touch();
            let output = Output::new(
                "cheip".into(),
                PhysicalProperties { size: (62, 110).into(), subpixel: Subpixel::Unknown, make: "Cheip".into(), model: "Phone".into() },
            );
            let mode = Mode { size: (360 * scale, 640 * scale).into(), refresh: 60_000 };
            output.change_current_state(Some(mode), Some(Transform::Normal), Some(Scale::Integer(scale)), Some((0, 0).into()));
            output.set_preferred(mode);
            let _ = output.create_global::<State>(&dh);
            let mut dmabuf = DmabufState::new();
            let formats: Vec<Format> = [Fourcc::Argb8888, Fourcc::Xrgb8888, Fourcc::Abgr8888, Fourcc::Xbgr8888, Fourcc::Nv12, Fourcc::Yvu420]
                .into_iter()
                .map(|code| Format { code, modifier: Modifier::Linear })
                .collect();
            let dmabuf_global = Some(dmabuf_globals(&dh, &mut dmabuf, formats));
            let mut state = State {
                dmabuf,
                _dmabuf_global: dmabuf_global,
                compositor: CompositorState::new_v6::<State>(&dh),
                // nothing to minimize or maximize on a phone: header bars
                // leave those buttons out
                xdg: XdgShellState::new_with_capabilities::<State>(&dh, [xdg_toplevel::WmCapabilities::Fullscreen]),
                _decoration: XdgDecorationState::new::<State>(&dh),
                kde_decoration: KdeDecorationState::new::<State>(&dh, KdeDecoration::Server),
                _idle: IdleInhibitManagerState::new::<State>(&dh),
                awake: Vec::new(),
                // ARGB8888 and XRGB8888 are always there; the RGBA-ordered
                // ones too, so an app that draws RGBA (Android, some GL
                // software paths) hands its bytes over as they are: the CPU
                // path needs no swap for them, the GPU path takes either
                shm: ShmState::new::<State>(&dh, vec![wl_shm::Format::Abgr8888, wl_shm::Format::Xbgr8888]),
                data_device: DataDeviceState::new::<State>(&dh),
                _outputs: OutputManagerState::new_with_xdg_output::<State>(&dh),
                seat_state,
                output,
                seat,
                wins: Vec::new(),
                fresh: Vec::new(),
                gone: Vec::new(),
                popups: Vec::new(),
                over: Vec::new(),
                next_id: 0,
                shown: None,
                split: None,
                front: None,
                size: (360, 612),
                full: (360, 612),
                tap_y: 0.0,
                ui: Box::new(ui),
                taken: taken2,
                touch_focus: HashMap::new(),
                touch_pending: false,
                moves: Vec::new(),
                moves_at: Instant::now(),
                commits: 0,
                moves_commits: 0,
                moves_wait: Duration::from_millis(16),
                gpu: false,
                held: HashMap::new(),
                next_token: 0,
                _text_input: TextInputManagerState::new::<State>(&dh),
                _viewporter: ViewporterState::new::<State>(&dh),
                // only where a whole number does not say it
                _fractional: (exact % 120 != 0).then(|| FractionalScaleManagerState::new::<State>(&dh)),
                mouse: false,
                mouse_held: false,
                mouse_at: Vec::new(),
                input_of: None,
                ti_seen: 0,
                ti_focus: None,
                kb_wanted: false,
                awaiting: None,
                last_layout: Vec::new(),
            };
            let source = match ListeningSocketSource::new_auto() {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("wayland: socket: {e}");
                    let _ = stx.send(None);
                    return;
                }
            };
            let _ = stx.send(Some(source.socket_name().to_string_lossy().into_owned()));
            let lh = event_loop.handle();
            let mut dh2 = dh.clone();
            let _ = lh.insert_source(source, move |stream, _, _| {
                let pid = peer_pid(&stream);
                let group = if pid > 0 { unsafe { libc::getpgid(pid) } } else { 0 };
                let _ = dh2.insert_client(stream, Arc::new(ClientState { browser: is_browser(pid), pid, group, ..Default::default() }));
            });
            let _ = lh.insert_source(Generic::new(display, Interest::READ, smithay::reexports::calloop::Mode::Level), |_, d, state| {
                unsafe {
                    let _ = d.get_mut().dispatch_clients(state);
                }
                Ok(PostAction::Continue)
            });
            let _ = lh.insert_source(rx, |ev, _, state| {
                if let channel::Event::Msg(m) = ev {
                    state.handle(m);
                }
            });
            let mut dh3 = dh.clone();
            loop {
                // Sleep until something happens when no app is on screen: a 16 ms
                // tick forever kept the CPU awake all night with the screen off
                let tick = if state.shown.is_some() || !state.gone.is_empty() { Some(Duration::from_millis(16)) } else { None };
                if event_loop.dispatch(tick, &mut state).is_err() {
                    break;
                }
                state.text_input_tick();
                state.input_tick();
                state.say_closed();
                state.keep_on();
                state.flush_moves(false);
                // (ToWl::Presented wakes the loop at once: the next frame goes
                // out right after the shell drew the last one, not at the next
                // 16 ms tick)
                state.compose();
                let _ = dh3.flush_clients();
            }
        })
        .ok()?;
    let socket = srx.recv().ok().flatten()?;
    Some(Handle { tx, taken, socket })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_apps_share_the_screen() {
        // upright: one above the other, the strip between them is nobody's
        let [a, b] = halves((360, 612), 0.5);
        assert_eq!((a.x, a.y, a.w, a.h), (0, 0, 360, 299));
        assert_eq!((b.x, b.y, b.w, b.h), (0, 313, 360, 299));
        assert!(a.has(10.0, 298.0) && !a.has(10.0, 300.0) && !b.has(10.0, 312.0) && b.has(10.0, 313.0) && b.has(359.0, 611.0));
        // sideways: beside each other, all of it used
        let [a, b] = halves((640, 332), 0.3);
        assert_eq!((a.h, b.h, b.x), (332, 332, a.w + SPLIT_GAP));
        assert_eq!(a.w + SPLIT_GAP + b.w, 640);
        // never next to nothing
        let [a, _] = halves((360, 612), 0.0);
        assert!(a.h > 140);
        let [a, b] = halves((1, 1), 0.5);
        assert!(a.h > 0 && b.h > 0);
    }

    #[test]
    fn a_new_window_takes_only_its_own_apps_place() {
        // the same program closed its window and opened another
        assert!(takes_place(7, "mpv", 7, "mpv"));
        assert!(takes_place(7, "", 7, "mpv"));
        assert!(!takes_place(7, "mpv", 8, "mpv"));
        assert!(!takes_place(0, "mpv", 0, "mpv"));
        // Android: one program, a window for every app
        assert!(takes_place(7, "waydroid.org.fdroid.fdroid", 7, "waydroid.org.fdroid.fdroid"));
        assert!(!takes_place(7, "waydroid.org.fdroid.fdroid", 7, "waydroid.com.android.settings"));
        assert!(!takes_place(7, "waydroid.org.fdroid.fdroid", 7, "Waydroid"));
    }

    #[test]
    fn a_window_made_for_a_computer_is_shown_smaller() {
        let phone = (360, 612);
        // fits: as it is
        assert_eq!(zoom_for(Need::default(), phone), 1.0);
        assert_eq!(zoom_for(Need { w: 360, h: 600, tries: 0 }, phone), 1.0);
        // too wide: the whole width on the screen, and the height that goes with it
        let z = zoom_for(Need { w: 800, h: 0, tries: 1 }, phone);
        assert_eq!(z, 0.45);
        assert_eq!(size_at(phone, z), (800, 1360));
        // sideways the same window is bigger, and there its height decides
        assert_eq!(zoom_for(Need { w: 800, h: 0, tries: 0 }, (640, 332)), 0.8);
        assert_eq!(zoom_for(Need { w: 800, h: 664, tries: 1 }, (640, 332)), 0.5);
        // never too small to see
        assert_eq!(zoom_for(Need { w: 9000, h: 0, tries: 1 }, phone), MIN_ZOOM);
    }

    #[test]
    fn a_finger_lands_on_the_same_place_in_the_window() {
        let v = View { zoom: 0.5, x: 20.0, y: -100.0 };
        let p = v.window_point(120.0, 50.0);
        assert_eq!((p.x, p.y), (200.0, 300.0));
    }

    #[test]
    fn a_smaller_picture_keeps_its_colours_and_edges() {
        // white stays white at any size
        for (w, dw) in [(7, 5), (800, 360), (5, 7), (3, 1)] {
            for (_, k) in spans(w, dw) {
                assert_eq!(k.iter().sum::<u32>(), 256);
            }
        }
        // 4x2 pixels, left half red, right half blue, drawn as 2x1: no mixing
        let (r, b) = ([200u8, 0, 0, 255], [0u8, 0, 100, 255]);
        let src: Vec<u8> = [r, r, b, b, r, r, b, b].concat();
        let mut out = vec![0u8; 2 * 4];
        draw_scaled(&src, 4, 2, false, Target { out: &mut out, w: 2, h: 1, x: 0, y: 0 }, 2, 1);
        assert_eq!(out, [r, b].concat());
        // three pixels in two: the middle one goes to both
        let g = [0u8, 90, 0, 255];
        let mut out = vec![0u8; 2 * 4];
        draw_scaled(&[r, g, b].concat(), 3, 1, false, Target { out: &mut out, w: 2, h: 1, x: 0, y: 0 }, 2, 1);
        assert!(out[0] > 120 && out[1] > 25 && out[2] == 0 && out[3] == 255, "{out:?}");
        assert!(out[4] == 0 && out[5] > 25 && out[6] > 60 && out[7] == 255, "{out:?}");
        // the app's own byte order, off the left edge and past the bottom
        let mut out = vec![9u8; 4];
        draw_scaled(&[[1u8, 2, 3, 255], [4, 5, 6, 255]].concat(), 2, 1, true, Target { out: &mut out, w: 1, h: 1, x: -2, y: 0 }, 4, 2);
        assert_eq!(out, [6, 5, 4, 255]);
    }

    #[test]
    fn a_picture_at_its_own_size() {
        // see-through pixels let the one below shine
        let mut out = [100u8, 100, 100, 255].to_vec();
        draw_same(&[0, 0, 0, 128], 1, 1, false, Target { out: &mut out, w: 1, h: 1, x: 0, y: 0 });
        assert_eq!(out, [49, 49, 49, 255]);
        // outside: nothing drawn, nothing read
        draw_same(&[1, 1, 1, 255], 1, 1, false, Target { out: &mut out, w: 1, h: 1, x: 1, y: 0 });
        draw_same(&[1, 1, 1, 255], 1, 1, false, Target { out: &mut out, w: 1, h: 1, x: 0, y: -1 });
        assert_eq!(out, [49, 49, 49, 255]);
    }

    #[test]
    fn rows_merge_sorted_and_overlapping() {
        assert_eq!(merge_rows(vec![(10, 20), (0, 5), (15, 30), (30, 31), (40, 40)]), vec![(0, 5), (10, 31)]);
        assert!(merge_rows(Vec::new()).is_empty());
    }

    #[test]
    fn damage_in_buffer_pixels() {
        let d = vec![Damage::Surface(Rectangle::new((5, 10).into(), (20, 4).into()))];
        // surface damage at scale 2 doubles
        assert_eq!(buffer_damage(&d, 2, false, false, 720, 1224), Some(vec![Rect { x: 10, y: 20, w: 40, h: 8 }]));
        // a viewport or a transform: the whole buffer
        assert_eq!(buffer_damage(&d, 2, true, false, 720, 1224), None);
        assert_eq!(buffer_damage(&d, 2, false, true, 720, 1224), None);
        // no damage given: the whole buffer
        assert_eq!(buffer_damage(&[], 1, false, false, 720, 1224), None);
        // buffer damage is clipped, the huge "everything" rectangle too
        let d = vec![Damage::Buffer(Rectangle::new((-5, 1200).into(), (i32::MAX, i32::MAX).into()))];
        assert_eq!(buffer_damage(&d, 2, true, false, 720, 1224), Some(vec![Rect { x: 0, y: 1200, w: 720, h: 24 }]));
    }

    #[test]
    fn copy_swaps_and_fills_alpha() {
        // 2x2 client buffer with a stride of 3 pixels, ARGB8888 (B G R A)
        let mut src = vec![0u8; 3 * 4 * 2];
        src[0..4].copy_from_slice(&[1, 2, 3, 4]);
        src[12 + 4..12 + 8].copy_from_slice(&[5, 6, 7, 0]);
        let mut dst = vec![9u8; 2 * 2 * 4];
        copy_rect(&src, 12, &mut dst, 2, Rect { x: 0, y: 0, w: 2, h: 2 }, true, false);
        assert_eq!(&dst[0..4], &[3, 2, 1, 4]);
        assert_eq!(&dst[12..16], &[7, 6, 5, 0]);
        // XRGB kept in BGRA order: no swap, alpha 255
        copy_rect(&src, 12, &mut dst, 2, Rect { x: 1, y: 1, w: 1, h: 1 }, false, true);
        assert_eq!(&dst[12..16], &[5, 6, 7, 255]);
        // only the rectangle is touched
        let mut dst = vec![9u8; 2 * 2 * 4];
        copy_rect(&src, 12, &mut dst, 2, Rect { x: 0, y: 0, w: 1, h: 1 }, false, false);
        assert_eq!(&dst[0..4], &[1, 2, 3, 4]);
        assert_eq!(&dst[4..16], &[9u8; 12]);
    }
}
