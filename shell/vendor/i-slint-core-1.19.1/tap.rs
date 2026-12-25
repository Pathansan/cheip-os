//! Cheip OS patch: tells the shell about taps, and whether they were meant for
//! a text field, so a tap elsewhere can put the on-screen keyboard away. Only
//! looks: every event goes on to the items as before.

use crate::api::Window;
use crate::input::MouseEvent;
use crate::items::{PointerEventButton, ScrollBehavior, TextInput};
use crate::lengths::{LogicalPoint, LogicalRect};
use crate::window::WindowInner;
use crate::{Coord, SharedString};
use core::cell::Cell;

/// A finger (or the left button) down and up again without moving away
#[derive(Clone, Copy, Debug)]
pub struct Tap {
    /// Where it went down, in the window
    pub x: Coord,
    /// Where it went down, in the window
    pub y: Coord,
    /// On the focused text field, or right next to it (its clear button, Send)
    pub on_field: bool,
    /// `asked()` when it went down
    pub asked: u32,
}

/// Further than this is a scroll or a swipe
const SLOP: Coord = 12 as Coord;

crate::thread_local!(static HOOK: Cell<Option<fn(Tap)>> = Cell::new(None));
crate::thread_local!(static DOWN: Cell<Option<(LogicalPoint, u32)>> = Cell::new(None));
crate::thread_local!(static ASKED: Cell<u32> = Cell::new(0));

/// `f` is called after each tap, once the items have had it
pub fn set_hook(f: fn(Tap)) {
    HOOK.with(|h| h.set(Some(f)));
}

/// How often a text field was given the focus so far (also when it had it)
pub fn asked() -> u32 {
    ASKED.with(|a| a.get())
}

pub(crate) fn text_field_asked() {
    ASKED.with(|a| a.set(a.get().wrapping_add(1)));
}

fn field(w: &WindowInner) -> Option<(crate::item_tree::ItemRc, LogicalRect)> {
    let item = w.focus_item.borrow().upgrade()?;
    item.downcast::<TextInput>()?;
    let g = item.geometry();
    let r = LogicalRect::new(item.map_to_window(g.origin), g.size);
    Some((item, r))
}

/// Before the items get the event
pub(crate) fn before(w: &WindowInner, event: &MouseEvent) -> Option<Tap> {
    match event {
        MouseEvent::Pressed { position, button: PointerEventButton::Left, .. } => {
            DOWN.with(|d| d.set(Some((*position, asked()))));
        }
        MouseEvent::Moved { position, .. } => DOWN.with(|d| {
            if let Some((p, _)) = d.get() {
                let v = *position - p;
                if v.x.abs() > SLOP || v.y.abs() > SLOP {
                    d.set(None);
                }
            }
        }),
        MouseEvent::Released { button: PointerEventButton::Left, .. } => {
            let (p, asked) = DOWN.with(|d| d.take())?;
            let on_field =
                field(w).is_some_and(|(_, r)| r.inflate(96 as Coord, 14 as Coord).contains(p));
            return Some(Tap { x: p.x, y: p.y, on_field, asked });
        }
        MouseEvent::Exit | MouseEvent::PinchGesture { .. } => DOWN.with(|d| d.set(None)),
        _ => {}
    }
    None
}

pub(crate) fn after(tap: Option<Tap>) {
    if let (Some(t), Some(f)) = (tap, HOOK.with(|h| h.get())) {
        f(t);
    }
}

/// The focused text field: its place in the window (x, y, width, height) and text
pub fn focused_text(window: &Window) -> Option<([Coord; 4], SharedString)> {
    let (item, r) = field(WindowInner::from_pub(window))?;
    let text = item.downcast::<TextInput>()?.as_pin_ref().text();
    Some(([r.origin.x, r.origin.y, r.size.width, r.size.height], text))
}

/// The page got shorter (the keyboard came up): scroll the focused field back
/// into view. A field as large as a page stays where it is
pub fn show_focused_text(window: &Window) {
    if let Some((item, r)) = field(WindowInner::from_pub(window))
        && r.size.height <= 140 as Coord
    {
        let geo = item.geometry().inflate(0 as Coord, 10 as Coord);
        item.try_scroll_rect_into_visible(geo, ScrollBehavior::Smooth);
    }
}
