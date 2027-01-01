//! Live tiles: the home screen as a page of tiles (Settings > Wallpaper &
//! home). The rules of the layout are in tiles.rs, the page in tiles.slint.
//! What the tiles say comes from what the shell already knows and pushes;
//! nothing here asks or polls, and with the option off nothing here runs.
//!
//! Prefs: p_tiles 1 on; p_tiles_glass, p_tiles_alpha, p_tiles_more the look;
//! tiles_list the tiles in order; tiles_pos_N their places on N columns

use crate::controller::{self, ui_handle, State};
use crate::tiles::{self, Placed, Size, Tile};
use crate::*;
use slint::{ComponentHandle, Image, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Pictures on the Photos tile, and after how many seconds new ones are
/// looked for (only when the home comes back on the screen)
const PHOTOS: usize = 8;
const PHOTOS_AGE: i64 = 900;

#[derive(Default)]
struct Board {
    cols: i32,
    /// in the order of the model on the screen
    placed: Vec<Placed>,
    /// the layout before the drag, and the tile
    drag: Option<(String, Vec<Placed>)>,
    photos_at: i64,
    photos_busy: bool,
}

thread_local! {
    static FROM_TILE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BOARD: RefCell<Board> = RefCell::new(Board::default());
    static ITEMS: Rc<VecModel<TileItem>> = Rc::new(VecModel::default());
}

/// A setting of the tiles (controller::set_pref_ui; the state may be borrowed)
pub fn pref(ui: &AppWindow, k: &str, v: i32) {
    let g = ui.global::<Tiles>();
    match k {
        "tiles" => g.set_on(v != 0),
        "tiles_glass" => g.set_glass(v != 0),
        "tiles_alpha" => g.set_alpha(v.clamp(0, 100) as f32 / 100.0),
        "tiles_more" => g.set_more(v != 0),
        _ => {}
    }
}

fn special(id: &str) -> Option<(&'static str, SharedString)> {
    let ic = ui_handle()?;
    let ic = ic.global::<Icons>();
    match id {
        "tile:battery" => Some(("Battery", ic.get_battery_f())),
        _ => None,
    }
}

const SPECIAL: [&str; 1] = ["tile:battery"];

fn special_entry(id: &str) -> Option<AppEntry> {
    let (name, glyph) = special(id)?;
    let name = crate::i18n::tr(name);
    Some(AppEntry {
        id: id.into(),
        initial: controller::initial(&name),
        name: name.into(),
        glyph,
        tone: crate::style::app_tone("files").0,
        tone_on: crate::style::app_tone("files").1,
        ..Default::default()
    })
}

/// Every app and the tile that is no app. The icons the home already
/// holds are used again, not read again
fn entries(ui: &AppWindow, st: &State) -> Vec<AppEntry> {
    let sh = ui.global::<Shell>();
    let have: HashMap<String, AppEntry> =
        sh.get_apps().iter().chain(sh.get_dock().iter()).filter(|a| !a.folder).map(|a| (a.id.to_string(), a)).collect();
    let mut v: Vec<AppEntry> = controller::catalog()
        .into_iter()
        .map(|(id, name, android, icon)| have.get(&id).cloned().unwrap_or_else(|| controller::entry(ui, st, &id, &name, android, icon)))
        .collect();
    v.extend(SPECIAL.iter().filter_map(|id| special_entry(id)));
    v
}

/// The pinned tiles as saved, or those of a first start
fn list(st: &State) -> Vec<Tile> {
    if let Some(s) = st.store.data.prefs.get("tiles_list") {
        return tiles::read_list(s);
    }
    let mut grid = Vec::new();
    for (id, ..) in controller::grid_apps(st) {
        match st.store.data.folders.iter().find(|f| f.id == id) {
            Some(f) => grid.extend(f.apps.iter().cloned()),
            None => grid.push(id),
        }
    }
    let there: Vec<String> = controller::catalog().into_iter().map(|a| a.0).collect();
    let dock: Vec<String> = st.store.data.dock.iter().filter(|a| there.contains(a)).cloned().collect();
    grid.retain(|a| there.contains(a));
    tiles::first(&dock, &grid)
}

fn places(st: &State, cols: i32) -> Vec<Placed> {
    st.store.data.prefs.get(&format!("tiles_pos_{cols}")).map(|s| tiles::read_places(s)).unwrap_or_default()
}

/// Notifications waiting for an app: its own count, or its cards in the shade
fn count(ui: &AppWindow, st: &State, id: &str) -> i32 {
    let badge = controller::badge_for(st, id);
    if matches!(id, "messages" | "phone") {
        return badge;
    }
    if id == "mail" {
        let g = ui.global::<MailG>();
        let unread = g.get_rows().iter().filter(|r| r.unread).count() as i32;
        if g.get_box() == 0 && unread > 0 {
            return unread;
        }
    }
    badge.max(st.notifs.iter().filter(|n| n.app_id == id && n.progress < 0.0).count() as i32)
}

fn item(ui: &AppWindow, st: &State, a: &AppEntry, p: &Placed) -> TileItem {
    let (w, h) = p.size.cells();
    let mut it = TileItem {
        id: a.id.clone(),
        kind: a.id.trim_start_matches("tile:").into(),
        name: a.name.clone(),
        initial: a.initial.clone(),
        glyph: a.glyph.clone(),
        picture: a.picture.clone(),
        has_picture: a.has_picture,
        size: p.size.code(),
        x: p.x,
        y: p.y,
        w,
        h,
        ..Default::default()
    };
    live(ui, st, &mut it);
    it
}

/// What changes by itself: how much waits, and the last message
fn live(ui: &AppWindow, st: &State, it: &mut TileItem) {
    it.count = count(ui, st, it.id.as_str());
    if it.id == "messages" {
        (it.who, it.text) = Default::default();
        if let Some((number, m, _)) = st.store.threads().into_iter().find(|t| t.2 > 0) {
            it.who = st.store.contact_name(&number).unwrap_or(number).into();
            it.text = m.text.into();
        }
    }
}

/// A notification came or went: only the counts, no look at the installed
/// apps (that reads files)
pub fn push_live(ui: &AppWindow, st: &State) {
    if !ui.global::<Tiles>().get_on() {
        return;
    }
    let rows = ITEMS.with(|m| {
        m.iter()
            .map(|mut it| {
                live(ui, st, &mut it);
                it
            })
            .collect()
    });
    show(ui, rows);
}

/// The model on the screen: the same tiles in the same order change in place
/// (only a row that is different is drawn again), else a new list
fn show(ui: &AppWindow, rows: Vec<TileItem>) {
    let g = ui.global::<Tiles>();
    g.set_rows(BOARD.with(|b| tiles::rows(&b.borrow().placed)));
    ITEMS.with(|m| {
        let same = m.row_count() == rows.len() && m.iter().zip(&rows).all(|(a, b)| a.id == b.id);
        if same {
            for (i, r) in rows.into_iter().enumerate() {
                if m.row_data(i).as_ref() != Some(&r) {
                    m.set_row_data(i, r);
                }
            }
        } else {
            m.set_vec(rows);
        }
    });
}

/// Only the places changed (a drag)
fn show_places(ui: &AppWindow) {
    let rows = ITEMS.with(|m| {
        BOARD.with(|b| {
            let b = b.borrow();
            m.iter()
                .map(|mut it| {
                    if let Some(p) = b.placed.iter().find(|p| p.id == it.id.as_str()) {
                        let (w, h) = p.size.cells();
                        (it.x, it.y, it.w, it.h, it.size) = (p.x, p.y, w, h, p.size.code());
                    }
                    it
                })
                .collect::<Vec<_>>()
        })
    });
    show(ui, rows);
}

/// All tiles, from the state: after every change of the apps and their badges
pub fn push(ui: &AppWindow, st: &State) {
    if !ui.global::<Tiles>().get_on() {
        return;
    }
    let cols = BOARD.with(|b| b.borrow().cols);
    if cols == 0 || BOARD.with(|b| b.borrow().drag.is_some()) {
        return;
    }
    let apps = entries(ui, st);
    // an app that is gone (or not there yet: Android still starting) shows no
    // tile, but its place in the list stays
    let there: Vec<Tile> = list(st).into_iter().filter(|t| apps.iter().any(|a| a.id == t.id.as_str())).collect();
    let mut placed = tiles::arrange(&there, &places(st, cols), cols);
    // the order on the screen stays while the tiles are the same: they glide
    BOARD.with(|b| {
        let mut b = b.borrow_mut();
        if b.placed.len() == placed.len() && placed.iter().all(|p| b.placed.iter().any(|o| o.id == p.id)) {
            placed.sort_by_key(|p| b.placed.iter().position(|o| o.id == p.id));
        }
        b.placed = placed.clone();
    });
    let rows = placed.iter().filter_map(|p| apps.iter().find(|a| a.id == p.id.as_str()).map(|a| item(ui, st, a, p))).collect();
    show(ui, rows);
}

/// With the state, once nobody else has it
fn with_state(f: impl FnOnce(&AppWindow, &mut State) + 'static) {
    let (Some(ui), Some(st)) = (ui_handle(), controller::shared()) else { return };
    match st.try_borrow_mut() {
        Ok(mut s) => {
            f(&ui, &mut s);
            return;
        }
        Err(_) => {}
    }
    slint::Timer::single_shot(std::time::Duration::from_millis(20), move || with_state(f));
}

/// The layout on the screen is the user's: saved for this width, and in
/// reading order for the others
fn save(st: &mut State) {
    let (cols, placed) = BOARD.with(|b| {
        let b = b.borrow();
        (b.cols, b.placed.clone())
    });
    let mut l = tiles::order(&placed);
    l.extend(list(st).into_iter().filter(|t| !placed.iter().any(|p| p.id == t.id)));
    // an app that is away for now (Android still starting) finds its place
    // again if nothing else took it
    let mut all = placed;
    let away: Vec<Placed> = places(st, cols).into_iter().filter(|o| l.iter().any(|t| t.id == o.id) && !all.iter().any(|p| p.id == o.id)).collect();
    all.extend(away);
    let p = &mut st.store.data.prefs;
    p.insert("tiles_list".into(), tiles::write_list(&l));
    p.insert(format!("tiles_pos_{cols}"), tiles::write_places(&all));
    st.store.save();
}

fn id_at(i: i32) -> Option<String> {
    BOARD.with(|b| b.borrow().placed.get(usize::try_from(i).ok()?).map(|p| p.id.clone()))
}

fn pin(id: String) {
    with_state(move |ui, s| {
        let mut l = list(s);
        if !l.iter().any(|t| t.id == id) {
            l.push(Tile { id, size: Size::Medium });
            s.store.data.prefs.insert("tiles_list".into(), tiles::write_list(&l));
            s.store.save();
            push(ui, s);
            controller::toast(ui, "Pinned to Start");
        }
    });
}

fn unpin(id: String) {
    with_state(move |ui, s| {
        let mut l = list(s);
        l.retain(|t| t.id != id);
        s.store.data.prefs.insert("tiles_list".into(), tiles::write_list(&l));
        push(ui, s);
        save(s);
    });
}

/// All the apps by name, a letter before each group
fn fill_list(ui: &AppWindow, st: &State) {
    let pinned = list(st);
    let mut apps = entries(ui, st);
    let letter = |a: &AppEntry| -> String {
        let l = a.initial.to_string();
        if l.chars().next().is_some_and(char::is_alphabetic) { l } else { "#".into() }
    };
    apps.sort_by_cached_key(|a| {
        let l = letter(a);
        (l != "#", l, a.name.to_lowercase())
    });
    let mut rows: Vec<TileRow> = Vec::new();
    let mut heads: Vec<(String, i32)> = Vec::new();
    for a in apps {
        let l = letter(&a);
        if heads.last().is_none_or(|h| h.0 != l) {
            heads.push((l.clone(), rows.len() as i32));
            rows.push(TileRow { head: l.into(), ..Default::default() });
        }
        let on = pinned.iter().any(|t| t.id == a.id.as_str());
        rows.push(TileRow { head: "".into(), app: a, pinned: on });
    }
    // the plain alphabet with the letters in use lit, then any other letter
    let mut all: Vec<String> = std::iter::once('#').chain('A'..='Z').map(String::from).collect();
    all.extend(heads.iter().map(|h| h.0.clone()).filter(|l| !all.contains(l)).collect::<Vec<_>>());
    let letters: Vec<TileLetter> =
        all.into_iter().map(|l| TileLetter { row: heads.iter().find(|h| h.0 == l).map_or(-1, |h| h.1), l: l.into() }).collect();
    let g = ui.global::<Tiles>();
    g.set_list(ModelRc::new(VecModel::from(rows)));
    g.set_letters(ModelRc::new(VecModel::from(letters)));
}

/// Whether a tile has something on its other side now (as tiles.slint draws it)
fn two_sided(ui: &AppWindow, t: &TileItem) -> bool {
    if t.kind == "photos" {
        return ui.global::<Tiles>().get_photos().row_count() > 1;
    }
    if t.size == 0 {
        return false;
    }
    let sys = ui.global::<Sys>();
    match t.kind.as_str() {
        "messages" => sys.get_lock_notifs() && !t.who.is_empty(),
        "calendar" => t.size == 1 && ui.global::<Cal>().get_upcoming().row_count() > 0,
        "weather" => !ui.global::<Weather>().get_temp().is_empty(),
        "clock" => !ui.global::<Clock>().get_next_alarm().is_empty(),
        "music" => ui.global::<Audio>().get_active(),
        "battery" => sys.get_has_battery() && !sys.get_bat_time().is_empty(),
        _ => false,
    }
}

/// One tile among those on the screen (rows `top` to `bottom`) turns
fn turn(top: i32, bottom: i32) {
    let Some(ui) = ui_handle() else { return };
    let can: Vec<bool> = ITEMS.with(|m| m.iter().map(|t| t.y + t.h > top && t.y < bottom && two_sided(&ui, &t)).collect());
    let g = ui.global::<Tiles>();
    if let Some(i) = tiles::next_turn(&can, g.get_turn()) {
        g.set_turn(i as i32);
        g.set_gen(g.get_gen().wrapping_add(1));
    }
}

/// The newest pictures, small, as Files keeps them in its cache. Off the
/// interface thread
fn photos(ui: &AppWindow) {
    let now = chrono::Local::now().timestamp();
    let go = BOARD.with(|b| {
        let mut b = b.borrow_mut();
        let go = !b.photos_busy && b.placed.iter().any(|p| p.id == "photos") && (now - b.photos_at).abs() > PHOTOS_AGE;
        if go {
            b.photos_busy = true;
            b.photos_at = now;
        }
        go
    });
    if !go {
        return;
    }
    let w = ui.as_weak();
    let done = move |v: Vec<slint::SharedPixelBuffer<slint::Rgb8Pixel>>| {
        BOARD.with(|b| b.borrow_mut().photos_busy = false);
        if let Some(ui) = w.upgrade() {
            let v: Vec<Image> = v.into_iter().map(Image::from_rgb8).collect();
            ui.global::<Tiles>().set_photos(ModelRc::new(VecModel::from(v)));
        }
    };
    let live = controller::shared().is_some_and(|s| s.try_borrow().map(|s| s.live).unwrap_or(true));
    if live {
        crate::bg(move || {
            let v = recent_photos();
            let _ = slint::invoke_from_event_loop(move || done(v));
        });
    } else {
        done(recent_photos());
    }
}

fn recent_photos() -> Vec<slint::SharedPixelBuffer<slint::Rgb8Pixel>> {
    crate::media::scan(&crate::files::home())
        .into_iter()
        .filter(|e| e.kind == crate::files::Kind::Image && !e.path.components().any(|c| c.as_os_str() == "Screenshots"))
        .take(PHOTOS)
        .filter_map(|e| {
            let t = crate::media::thumb_path(&e.path);
            if !t.exists() && !crate::media::image_thumb(&e.path, &t, crate::media::THUMB) {
                return None;
            }
            let i = image::open(&t).ok()?.to_rgb8();
            Some(slint::SharedPixelBuffer::clone_from_slice(i.as_raw(), i.width(), i.height()))
        })
        .collect()
}

/// Where a finger came down on the tiles, and what it turned out to be:
/// None not known yet, true a swipe sideways, false anything else
#[derive(Clone, Copy)]
struct Finger {
    slot: i32,
    x: f32,
    y: f32,
    aside: Option<bool>,
}

thread_local! {
    static FINGER: std::cell::Cell<Option<Finger>> = const { std::cell::Cell::new(None) };
}

/// Sideways or not, once the finger went far enough to tell. A thumb draws an
/// arc: a third off the straight line is still a swipe
fn aside(dx: f32, dy: f32) -> Option<bool> {
    (dx.abs().max(dy.abs()) >= 12.0).then(|| dx.abs() > 1.3 * dy.abs())
}

/// The height the page is told for a finger (kind 0 down, 1 move). The page of
/// tiles scrolls, and a scrolling page takes every finger that went 8 px up or
/// down: only a swipe as straight as a ruler got to the list of all apps.
/// Between the tiles and the list a swipe sideways keeps the height it began at
pub fn steady(ui: &AppWindow, kind: i32, slot: i32, x: f32, y: f32) -> f32 {
    let g = ui.global::<Shell>();
    if kind == 0 {
        // the first finger only: Slint hears no other
        if FINGER.get().is_none_or(|f| f.slot == slot) {
            let here = ui.global::<Tiles>().get_on() && g.get_screen() == crate::ScreenId::Home && !g.get_app_open() && !g.get_controls_open() && !g.get_edit_mode();
            FINGER.set(here.then_some(Finger { slot, x, y, aside: None }));
        }
        return y;
    }
    let Some(mut f) = FINGER.get().filter(|f| f.slot == slot) else { return y };
    // held long enough: now it moves a tile, in every direction
    if g.get_edit_mode() {
        FINGER.set(None);
        return y;
    }
    if f.aside.is_none() {
        f.aside = aside(x - f.x, y - f.y);
        FINGER.set(Some(f));
    }
    if f.aside == Some(false) { y } else { f.y }
}

#[cfg(test)]
mod steady_tests {
    #[test]
    fn a_thumb_is_no_ruler() {
        assert_eq!(super::aside(7.0, 7.0), None);
        assert_eq!(super::aside(-40.0, 20.0), Some(true));
        assert_eq!(super::aside(30.0, -20.0), Some(true));
        assert_eq!(super::aside(15.0, 40.0), Some(false));
        assert_eq!(super::aside(20.0, 20.0), Some(false));
    }
}

/// An app is about to open: from a tile (or the list of apps beside them) it
/// comes the tiles' way, from anywhere else as always
pub fn opening(ui: &AppWindow) {
    let g = ui.global::<Tiles>();
    g.set_turning(FROM_TILE.get() && g.get_on() && !ui.global::<Theme>().get_lite());
}

fn open(id: &str, x: f32, y: f32, size: f32) {
    let Some(ui) = ui_handle() else { return };
    let sh = ui.global::<Shell>();
    match id {
        "tile:battery" => sh.invoke_widget_open("bat".into()),
        _ => {
            // the tiles turn away, the app turns in (tiles.slint)
            FROM_TILE.set(true);
            sh.invoke_open_app(id.into(), x, y, size);
            FROM_TILE.set(false);
        }
    }
}

pub fn wire(ui: &AppWindow) {
    let g = ui.global::<Tiles>();
    g.set_items(ModelRc::from(ITEMS.with(|m| m.clone())));
    // the page is there, or turned: from here on the tiles are kept up to date
    g.on_set_cols(|cols| {
        if cols < 1 {
            return;
        }
        BOARD.with(|b| {
            let mut b = b.borrow_mut();
            b.cols = cols;
            b.drag = None;
        });
        with_state(|ui, s| {
            push(ui, s);
            // the first layout stays as it is when apps come and go
            if !s.store.data.prefs.contains_key("tiles_list") && !BOARD.with(|b| b.borrow().placed.is_empty()) {
                save(s);
            }
            // outside of the borrowed state
            slint::Timer::single_shot(std::time::Duration::ZERO, || {
                if let Some(ui) = ui_handle() {
                    photos(&ui);
                }
            });
        });
    });
    g.on_shown(|| {
        if let Some(ui) = ui_handle() {
            photos(&ui);
        }
    });
    g.on_refresh(|| with_state(|ui, s| push_live(ui, s)));
    g.on_at(|x, y| {
        BOARD.with(|b| {
            b.borrow()
                .placed
                .iter()
                .position(|p| {
                    let (w, h) = p.size.cells();
                    x >= p.x as f32 && x < (p.x + w) as f32 && y >= p.y as f32 && y < (p.y + h) as f32
                })
                .map_or(-1, |i| i as i32)
        })
    });
    g.on_open(|id, x, y, size| open(id.as_str(), x, y, size));
    g.on_turn_one(turn);
    g.on_drag_start(|i| {
        if let Some(id) = id_at(i) {
            BOARD.with(|b| {
                let mut b = b.borrow_mut();
                b.drag = Some((id, b.placed.clone()));
            });
        }
    });
    g.on_drag_to(|x, y| {
        let Some(ui) = ui_handle() else { return };
        BOARD.with(|b| {
            let mut b = b.borrow_mut();
            let Some((id, before)) = b.drag.clone() else { return };
            b.placed = tiles::move_to(&before, &id, x, y, b.cols);
        });
        show_places(&ui);
    });
    g.on_drag_end(|| {
        let Some(ui) = ui_handle() else { return };
        let moved = BOARD.with(|b| {
            let mut b = b.borrow_mut();
            let Some((_, before)) = b.drag.take() else { return false };
            tiles::collapse(&mut b.placed);
            b.placed != before
        });
        show_places(&ui);
        with_state(move |ui, s| {
            if moved {
                save(s);
            }
            // what came in while the finger held the tile
            push(ui, s);
        });
    });
    g.on_resize(|i| {
        let (Some(ui), Some(id)) = (ui_handle(), id_at(i)) else { return };
        BOARD.with(|b| {
            let mut b = b.borrow_mut();
            let size = b.placed.iter().find(|p| p.id == id).map_or(Size::Medium, |p| p.size.next());
            b.placed = tiles::resize(&b.placed, &id, size, b.cols);
        });
        show_places(&ui);
        with_state(|_, s| save(s));
    });
    g.on_unpin_at(|i| {
        if let Some(id) = id_at(i) {
            unpin(id);
        }
    });
    g.on_pin(|id| pin(id.to_string()));
    g.on_unpin(|id| unpin(id.to_string()));
    g.on_fill_list(|| with_state(|ui, s| fill_list(ui, s)));
}
