//! Photos: the pictures and videos of the phone by day and by album, the full
//! screen view and the editor. The list comes from the index of Files, the
//! small pictures from its cache. Only what is on the screen (and half a screen
//! around it) is loaded, by threads that end when nothing is left to do.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use slint::{ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};

use crate::controller::{self, model, ui_handle, State};
use crate::files::{self, Entry};
use crate::i18n::{tr, trf};
use crate::photos::{self, Album, Edit, Geo, Grid, Rect, Shot, Tone, FULL};
use crate::{media, AppWindow, Files, PhotoAlbum, PhotoCell, PhotoDay, PhotoFact, PhotosG, Shell};

/// The long side in the full screen view: sharp up to 2.4 times on a 1080p
/// screen. A photo of the rear camera would take 80 MB as it is
const VIEW: u32 = 2560;
/// and in the editor, worked out again at every move of a slider
const EDIT: u32 = 1280;
/// Small pictures kept in memory, about 200 KB each
const KEEP: usize = 180;
/// Back within this time the app is as it was left, later it starts at the top
const FRESH: std::time::Duration = std::time::Duration::from_secs(600);

/// Width / height; 0: free, -1: that of the picture. As listed in photos.slint
const RATIOS: [f32; 7] = [0.0, -1.0, 1.0, 4.0 / 3.0, 3.0 / 4.0, 16.0 / 9.0, 9.0 / 16.0];

// ---------- work on threads ----------

#[derive(Clone, Copy, PartialEq)]
enum How {
    /// new jobs take the place of those waiting; the screen off: none is done
    Eyes,
    /// new jobs take the place of those waiting
    Last,
    /// every one is done
    Each,
}

/// Jobs for one thread at a time, which ends with the last of them
struct Queue<T>(Mutex<(VecDeque<T>, bool)>);

impl<T: Send + 'static> Queue<T> {
    const fn new() -> Self {
        Queue(Mutex::new((VecDeque::new(), false)))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, (VecDeque<T>, bool)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn clear(&self) {
        self.lock().0.clear();
    }

    fn next(&self, how: How) -> Option<T> {
        let mut q = self.lock();
        if how == How::Eyes && crate::ctl_wl::standby() {
            q.0.clear();
        }
        let j = q.0.pop_front();
        q.1 = j.is_some();
        j
    }

    fn go<R: Send + 'static>(&'static self, jobs: Vec<T>, how: How, work: fn(T) -> Option<R>, done: fn(R)) {
        if !LIVE.load(Ordering::Relaxed) {
            // the pictures of the screens: no event loop to come back with
            for j in jobs {
                if let Some(r) = work(j) {
                    done(r);
                }
            }
            return;
        }
        let mut q = self.lock();
        if how != How::Each {
            q.0.clear();
        }
        q.0.extend(jobs);
        if q.0.is_empty() || q.1 {
            return;
        }
        q.1 = true;
        drop(q);
        std::thread::spawn(move || {
            while let Some(j) = self.next(how) {
                // a broken file must not end the thread with the mark still set
                if let Ok(Some(r)) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(j))) {
                    let _ = slint::invoke_from_event_loop(move || done(r));
                }
            }
        });
    }
}

static LIVE: AtomicBool = AtomicBool::new(false);
static THUMBS: Queue<Want> = Queue::new();
static VIEWS: Queue<Want> = Queue::new();
static FACTS: Queue<Shot> = Queue::new();
static EDITS: Queue<Draw> = Queue::new();
static SAVES: Queue<(PathBuf, Edit)> = Queue::new();
static REMOVES: Queue<Vec<PathBuf>> = Queue::new();

struct Want {
    key: u64,
    path: PathBuf,
    video: bool,
}

struct Draw {
    key: u64,
    path: PathBuf,
    base: Option<Arc<image::RgbImage>>,
    geo: Geo,
    tone: Tone,
}

enum Pic {
    Rgb(SharedPixelBuffer<Rgb8Pixel>),
    Rgba(SharedPixelBuffer<Rgba8Pixel>),
}

impl Pic {
    fn new(i: image::DynamicImage) -> Pic {
        let (w, h) = (i.width(), i.height());
        if i.color().has_alpha() {
            Pic::Rgba(SharedPixelBuffer::clone_from_slice(i.into_rgba8().as_raw(), w, h))
        } else {
            Pic::Rgb(SharedPixelBuffer::clone_from_slice(i.into_rgb8().as_raw(), w, h))
        }
    }

    fn image(self) -> Image {
        match self {
            Pic::Rgb(b) => Image::from_rgb8(b),
            Pic::Rgba(b) => Image::from_rgba8(b),
        }
    }
}

/// The small pictures of before were PNG, ten times the size: nobody reads
/// them any more
fn drop_old_thumbs() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let Ok(rd) = std::fs::read_dir(media::cache_dir()) else { return };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.strip_suffix(".png").is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    });
}

/// The small picture (made now when it is not in the cache) and, for a video,
/// how long it is
fn load_thumb(w: Want) -> Option<(u64, Option<Pic>, String)> {
    let dst = media::thumb_path(&w.path);
    let mut long = String::new();
    if w.video {
        // the length is kept beside the picture: asking for it opens the video
        let side = dst.with_extension("len");
        match std::fs::read_to_string(&side).ok().filter(|_| dst.exists()) {
            Some(t) => long = t,
            None => {
                if let Some(s) = media::video_thumb(&w.path, &dst, 320) {
                    long = media::fmt_duration(s);
                    let _ = std::fs::write(&side, &long);
                }
            }
        }
    } else if !dst.exists() {
        media::image_thumb(&w.path, &dst, media::THUMB);
    }
    let pic = image::open(&dst).ok().map(|i| {
        let s = i.width().min(i.height());
        // a video's keeps its shape on disk; here only the middle is seen
        Pic::new(if i.width() == i.height() { i } else { i.crop_imm((i.width() - s) / 2, (i.height() - s) / 2, s, s) })
    });
    drop_old_thumbs();
    Some((w.key, pic, long))
}

fn load_view(w: Want) -> Option<(u64, Option<Pic>)> {
    let pic = if w.video {
        let t = media::thumb_path(&w.path);
        let dst = t.with_file_name(format!("{}-v.jpg", t.file_stem().unwrap_or_default().to_string_lossy()));
        if !dst.exists() {
            media::video_thumb(&w.path, &dst, EDIT);
        }
        image::open(&dst).ok()
    } else {
        photos::upright(&w.path, VIEW, VIEW)
    };
    Some((w.key, pic.map(Pic::new)))
}

fn draw(d: Draw) -> Option<(u64, Arc<image::RgbImage>, Pic)> {
    let base = match d.base {
        Some(b) => b,
        None => Arc::new(photos::upright(&d.path, EDIT, EDIT)?.into_rgb8()),
    };
    let pic = Pic::new(photos::preview(&base, d.geo, &d.tone).into());
    Some((d.key, base, pic))
}

// ---------- what the app knows ----------

struct Editing {
    shot: Shot,
    base: Option<Arc<image::RgbImage>>,
    /// upright, before any turn
    size: (u32, u32),
    geo: Geo,
    crop: Rect,
    ratio: usize,
    /// a finger on the frame: what it took, where, and the frame then
    held: Option<(u8, f32, f32, Rect)>,
}

impl Editing {
    /// The wanted ratio in parts of the picture's sides
    fn ratio(&self) -> Option<f32> {
        let (w, h) = self.geo.size(self.size.0, self.size.1);
        match RATIOS[self.ratio] {
            0.0 => None,
            r if r < 0.0 => Some(1.0),
            r => Some(r * h as f32 / w.max(1) as f32),
        }
    }
}

#[derive(Default)]
struct Ph {
    today: chrono::NaiveDate,
    all: Vec<Shot>,
    /// what the grid shows, in `all`: everything, or an album
    list: Vec<usize>,
    albums: Vec<Album>,
    tab: i32,
    album: Option<PathBuf>,
    grid: Grid,
    w: f32,
    h: f32,
    top: f32,
    /// where the whole grid was when an album was opened
    top_all: f32,
    range: Range<usize>,
    /// the picture in each cell; cells are used again as the page moves
    slots: Vec<Option<usize>>,
    cells: Rc<VecModel<PhotoCell>>,
    thumbs: HashMap<u64, Image>,
    order: VecDeque<u64>,
    broken: HashSet<u64>,
    lengths: HashMap<u64, SharedString>,
    sel: HashSet<u64>,
    /// place in `list`
    view: Option<usize>,
    /// at most three: this one and its neighbours. None: could not be opened
    views: Vec<(u64, Option<Image>)>,
    edit: Option<Editing>,
    left: Option<std::time::Instant>,
}

thread_local! {
    static PH: RefCell<Ph> = RefCell::new(Ph::default());
}

fn ph<R>(f: impl FnOnce(&mut Ph) -> R) -> R {
    PH.with(|p| f(&mut p.borrow_mut()))
}

impl Ph {
    fn shot(&self, i: usize) -> Option<&Shot> {
        self.list.get(i).and_then(|k| self.all.get(*k))
    }

    fn cell(&self, i: usize) -> PhotoCell {
        let Some(s) = self.shot(i) else { return PhotoCell::default() };
        let (x, y) = self.grid.at(i);
        let t = self.thumbs.get(&s.key);
        PhotoCell {
            show: true,
            idx: i as i32,
            x,
            y,
            has: t.is_some(),
            thumb: t.cloned().unwrap_or_default(),
            video: s.video,
            length: self.lengths.get(&s.key).cloned().unwrap_or_default(),
            selected: self.sel.contains(&s.key),
        }
    }

    /// Which pictures are listed, and the page made of them
    fn relist(&mut self) {
        let dir = self.album.clone();
        self.list = (0..self.all.len()).filter(|i| dir.as_deref().is_none_or(|d| self.all[*i].path.parent() == Some(d))).collect();
        self.regrid();
    }

    fn regrid(&mut self) {
        let g = Grid::new(self.list.iter().map(|i| self.all[*i].taken.date()), self.w.max(1.0));
        self.grid = g;
        self.top = self.top.clamp(0.0, (self.grid.height - self.h).max(0.0));
    }

    fn keep_thumb(&mut self, key: u64, img: Image) {
        if self.thumbs.insert(key, img).is_none() {
            self.order.push_back(key);
        }
        let mut look = self.order.len();
        while self.thumbs.len() > KEEP && look > 0 {
            look -= 1;
            let Some(k) = self.order.pop_front() else { break };
            let on = self.range.clone().any(|i| self.shot(i).is_some_and(|s| s.key == k));
            if on {
                self.order.push_back(k);
            } else {
                self.thumbs.remove(&k);
            }
        }
    }

    fn want(&self, s: &Shot) -> Option<Want> {
        (!self.thumbs.contains_key(&s.key) && !self.broken.contains(&s.key)).then(|| Want { key: s.key, path: s.path.clone(), video: s.video })
    }
}

fn on_screen(ui: &AppWindow) -> bool {
    let g = ui.global::<Shell>();
    g.get_app_open() && g.get_app_id() == "photos"
}

// ---------- the grid ----------

/// The cells under the eyes, and their pictures. `all`: every cell again
fn show_cells(ui: &AppWindow, all: bool) {
    let g = ui.global::<PhotosG>();
    let jobs = ph(|p| {
        let over = p.h / 2.0;
        let (a, b) = (p.top - over, p.top + p.h + over);
        let r = p.grid.visible(a, b);
        if !all && r == p.range {
            return None;
        }
        let mut all = all;
        if p.slots.len() < r.len() {
            // some more than now, so that it does not grow at every step
            let n = r.len() + p.grid.cols * 3;
            p.slots.resize(n, None);
            while p.cells.row_count() < n {
                p.cells.push(PhotoCell::default());
            }
            all = true;
        }
        let n = p.slots.len();
        if all {
            for k in 0..n {
                if !r.clone().any(|i| i % n == k) {
                    p.slots[k] = None;
                    p.cells.set_row_data(k, PhotoCell::default());
                }
            }
        }
        for i in r.clone() {
            if all || p.slots[i % n] != Some(i) {
                p.slots[i % n] = Some(i);
                p.cells.set_row_data(i % n, p.cell(i));
            }
        }
        p.range = r.clone();
        let days: Vec<PhotoDay> = p.grid.days[p.grid.days_in(a, b)].iter().map(|d| PhotoDay { label: photos::day_label(d.date, p.today).into(), y: d.y }).collect();
        g.set_days(model(days));
        // first what is seen, then what is about to be
        let seen = p.grid.visible(p.top, p.top + p.h);
        let rest = r.filter(|i| !seen.contains(i));
        Some(seen.clone().chain(rest).filter_map(|i| p.shot(i).and_then(|s| p.want(s))).collect::<Vec<_>>())
    });
    if let Some(jobs) = jobs {
        if !g.get_viewing() && (g.get_tab() == 0 || g.get_in_album()) {
            THUMBS.go(jobs, How::Eyes, load_thumb, thumb_done);
        }
    }
}

fn thumb_done((key, pic, long): (u64, Option<Pic>, String)) {
    let Some(ui) = ui_handle() else { return };
    if !on_screen(&ui) {
        return;
    }
    ph(|p| {
        match pic {
            Some(i) => p.keep_thumb(key, i.image()),
            None => {
                p.broken.insert(key);
            }
        }
        if !long.is_empty() {
            p.lengths.insert(key, long.into());
        }
        for i in p.range.clone() {
            if p.shot(i).is_some_and(|s| s.key == key) && !p.slots.is_empty() {
                let n = p.slots.len();
                p.cells.set_row_data(i % n, p.cell(i));
            }
        }
        let g = ui.global::<PhotosG>();
        if g.get_tab() == 1 {
            let m = g.get_albums();
            for (i, a) in p.albums.iter().enumerate() {
                if p.all.get(a.cover).is_some_and(|s| s.key == key) {
                    m.set_row_data(i, album_row(p, a));
                }
            }
        }
    });
}

fn album_row(p: &Ph, a: &Album) -> PhotoAlbum {
    let t = p.all.get(a.cover).and_then(|s| p.thumbs.get(&s.key));
    PhotoAlbum { name: a.name.clone().into(), count: a.count as i32, has: t.is_some(), cover: t.cloned().unwrap_or_default() }
}

fn show_albums(ui: &AppWindow) {
    let g = ui.global::<PhotosG>();
    let jobs = ph(|p| {
        g.set_albums(model(p.albums.iter().map(|a| album_row(p, a)).collect()));
        p.albums.iter().filter_map(|a| p.all.get(a.cover).and_then(|s| p.want(s))).collect::<Vec<_>>()
    });
    if g.get_tab() == 1 && !g.get_in_album() {
        THUMBS.go(jobs, How::Eyes, load_thumb, thumb_done);
    }
}

/// The page as it is now: its height, where it stands, what it is called
fn push_page(ui: &AppWindow, go: bool) {
    let g = ui.global::<PhotosG>();
    ph(|p| {
        g.set_grid_height(p.grid.height);
        g.set_cell(p.grid.cell());
        g.set_count(p.list.len() as i32);
        g.set_empty(p.all.is_empty());
        g.set_sel_count(p.sel.len() as i32);
        g.set_in_album(p.album.is_some());
        g.set_album(p.album.as_ref().and_then(|d| p.albums.iter().find(|a| a.dir == *d)).map(|a| a.name.clone()).unwrap_or_default().into());
        if go {
            g.set_goto(p.top);
            g.set_goto_gen(g.get_goto_gen() + 1);
        }
    });
    show_cells(ui, true);
}

/// The files changed, or are read for the first time
fn rebuild(ui: &AppWindow, all: &[Entry], today: chrono::NaiveDate) {
    let shots = photos::shots(all);
    let g = ui.global::<PhotosG>();
    let (changed, moved) = ph(|p| {
        if p.today == today && p.all == shots {
            return (false, false);
        }
        let top = p.top;
        let was = p.view.and_then(|i| p.shot(i)).map(|s| s.key);
        p.today = today;
        p.all = shots;
        p.albums = photos::albums(&p.all, &files::home());
        if p.album.as_ref().is_some_and(|d| !p.albums.iter().any(|a| a.dir == *d)) {
            p.album = None;
        }
        p.relist();
        let there: HashSet<u64> = p.all.iter().map(|s| s.key).collect();
        p.sel.retain(|k| there.contains(k));
        // the picture on the screen stays; when it is gone, the one after it
        if let Some(k) = was {
            let at = p.list.iter().position(|i| p.all[*i].key == k);
            p.view = at.or(p.view.map(|i| i.min(p.list.len().saturating_sub(1)))).filter(|_| !p.list.is_empty());
        }
        (true, p.top != top)
    });
    if !changed {
        return;
    }
    push_page(ui, moved);
    show_albums(ui);
    if g.get_viewing() {
        if ph(|p| p.view.is_none()) {
            close_view(ui);
        } else {
            show_view(ui);
        }
    }
}

/// The index of Files was read again (it holds its state: it is handed over)
pub fn indexed(ui: &AppWindow, st: &State) {
    ui.global::<PhotosG>().set_scanning(false);
    if on_screen(ui) {
        rebuild(ui, &st.fx.all, st.today);
    }
}

/// The app comes on the screen
fn opened(ui: &AppWindow) {
    let Some(st) = controller::shared() else { return };
    let g = ui.global::<PhotosG>();
    let old = ph(|p| p.left.take().is_some_and(|t| t.elapsed() > FRESH) && p.edit.is_none());
    if old {
        ph(|p| {
            p.sel.clear();
            p.view = None;
            p.album = None;
            p.tab = 0;
            p.top = 0.0;
            p.top_all = 0.0;
            p.relist();
        });
        g.set_viewing(false);
        g.set_info_open(false);
        g.set_asking(false);
        g.set_tab(0);
    }
    {
        let s = st.borrow();
        rebuild(ui, &s.fx.all, s.today);
    }
    push_page(ui, true);
    show_albums(ui);
    if g.get_viewing() {
        show_view(ui);
    }
    if LIVE.load(Ordering::Relaxed) {
        g.set_scanning(true);
        crate::ctl_files::index(ui, &st, true);
    } else {
        g.set_scanning(false);
    }
}

/// The app leaves the screen: no work waits and the pictures give their
/// memory back. Where it was, and an edit that is not saved, stay
pub fn left(ui: &AppWindow) {
    if !on_screen(ui) {
        return;
    }
    THUMBS.clear();
    VIEWS.clear();
    let g = ui.global::<PhotosG>();
    ph(|p| {
        p.left = Some(std::time::Instant::now());
        p.thumbs.clear();
        p.order.clear();
        p.views.clear();
        p.range = 0..0;
        p.slots.clear();
        p.cells.set_vec(Vec::new());
    });
    g.set_albums(Default::default());
    g.set_image(Image::default());
    g.set_prev_image(Image::default());
    g.set_next_image(Image::default());
}

// ---------- the full screen view ----------

/// The picture on the screen and those beside it, for the swipe
fn show_view(ui: &AppWindow) {
    let g = ui.global::<PhotosG>();
    let jobs = ph(|p| {
        let i = p.view?;
        let s = p.shot(i)?.clone();
        let near: Vec<usize> = [Some(i), Some(i + 1), i.checked_sub(1)].into_iter().flatten().filter(|k| *k < p.list.len()).collect();
        let keys: Vec<u64> = near.iter().filter_map(|k| p.shot(*k)).map(|s| s.key).collect();
        p.views.retain(|(k, _)| keys.contains(k));
        let of = |k: Option<usize>| -> Option<Image> {
            let key = p.shot(k?)?.key;
            p.views.iter().find(|v| v.0 == key).and_then(|v| v.1.clone())
        };
        g.set_image(of(Some(i)).unwrap_or_default());
        g.set_next_image(of(Some(i + 1)).unwrap_or_default());
        g.set_prev_image(of(i.checked_sub(1)).unwrap_or_default());
        g.set_failed(p.views.iter().any(|v| v.0 == s.key && v.1.is_none()));
        g.set_has_prev(i > 0);
        g.set_has_next(i + 1 < p.list.len());
        g.set_is_video(s.video);
        g.set_title(photos::day_label(s.taken.date(), p.today).into());
        g.set_sub(format!("{}  ·  {} / {}", s.taken.format("%H:%M"), i + 1, p.list.len()).into());
        let missing = near.iter().filter_map(|k| p.shot(*k)).filter(|s| !p.views.iter().any(|v| v.0 == s.key));
        Some(missing.map(|s| Want { key: s.key, path: s.path.clone(), video: s.video }).collect::<Vec<_>>())
    });
    if let Some(jobs) = jobs {
        VIEWS.go(jobs, How::Eyes, load_view, view_done);
    }
}

fn view_done((key, pic): (u64, Option<Pic>)) {
    let Some(ui) = ui_handle() else { return };
    let g = ui.global::<PhotosG>();
    if !on_screen(&ui) || !g.get_viewing() {
        return;
    }
    let img = pic.map(Pic::image);
    ph(|p| {
        let Some(i) = p.view else { return };
        let is = |k: Option<usize>| k.and_then(|k| p.shot(k)).is_some_and(|s| s.key == key);
        // swiped past it meanwhile: it goes
        if is(Some(i)) {
            g.set_failed(img.is_none());
            g.set_image(img.clone().unwrap_or_default());
        } else if is(Some(i + 1)) {
            g.set_next_image(img.clone().unwrap_or_default());
        } else if is(i.checked_sub(1)) {
            g.set_prev_image(img.clone().unwrap_or_default());
        } else {
            return;
        }
        p.views.retain(|v| v.0 != key);
        p.views.push((key, img));
    });
}

fn open_view(ui: &AppWindow, i: usize) {
    // the grid is covered: the picture comes first
    THUMBS.clear();
    ph(|p| p.view = Some(i));
    ui.global::<PhotosG>().set_viewing(true);
    show_view(ui);
}

fn close_view(ui: &AppWindow) {
    VIEWS.clear();
    let g = ui.global::<PhotosG>();
    g.set_viewing(false);
    g.set_info_open(false);
    g.set_asking(false);
    g.set_image(Image::default());
    g.set_prev_image(Image::default());
    g.set_next_image(Image::default());
    // the grid shows the picture that was looked at last
    let moved = ph(|p| {
        p.views.clear();
        let Some(i) = p.view.take() else { return false };
        let y = p.grid.at(i).1;
        let out = y < p.top || y + p.grid.pitch > p.top + p.h;
        if out {
            p.top = (y - p.h / 3.0).clamp(0.0, (p.grid.height - p.h).max(0.0));
        }
        out
    });
    push_page(ui, moved);
}

fn facts(s: Shot) -> Option<(u64, Vec<(String, String)>)> {
    let mut v = vec![
        (tr("Name"), s.name.clone()),
        (tr("Date"), format!("{} {}, {}", crate::calendar::long_label(s.taken.date()), s.taken.format("%Y"), s.taken.format("%H:%M"))),
        (tr("Size"), files::human_size(s.size)),
    ];
    if s.video {
        if let Ok(l) = std::fs::read_to_string(media::thumb_path(&s.path).with_extension("len")) {
            v.push((tr("Length"), l));
        }
    } else if let Some((w, h)) = photos::pixels(&s.path) {
        v.push((tr("Pixels"), format!("{w} x {h}  ·  {:.1} MP", w as f32 * h as f32 / 1e6)));
    }
    let home = files::home();
    let dir = s.path.parent().unwrap_or(&home);
    let dir = dir.strip_prefix(&home).map(|d| d.to_path_buf()).unwrap_or_else(|_| dir.to_path_buf());
    v.push((tr("Folder"), if dir.as_os_str().is_empty() { tr("Internal storage") } else { dir.to_string_lossy().to_string() }));
    Some((s.key, v))
}

fn facts_done((key, v): (u64, Vec<(String, String)>)) {
    let Some(ui) = ui_handle() else { return };
    if ph(|p| p.view.and_then(|i| p.shot(i)).is_some_and(|s| s.key == key)) {
        ui.global::<PhotosG>().set_facts(model(v.into_iter().map(|(a, b)| PhotoFact { label: a.into(), value: b.into() }).collect()));
    }
}

/// What Share and Delete are about: the picture on the screen, or the selected
fn chosen() -> Vec<PathBuf> {
    ph(|p| match p.view {
        Some(i) => p.shot(i).map(|s| s.path.clone()).into_iter().collect(),
        None => p.list.iter().map(|i| &p.all[*i]).filter(|s| p.sel.contains(&s.key)).map(|s| s.path.clone()).collect(),
    })
}

fn remove(v: Vec<PathBuf>) -> Option<(Vec<PathBuf>, usize)> {
    let n = v.len();
    let gone: Vec<PathBuf> = v.into_iter().filter(|p| {
        let t = media::thumb_path(p);
        let ok = files::remove(p);
        if ok {
            let _ = std::fs::remove_file(t.with_extension("len"));
            let _ = std::fs::remove_file(t);
        }
        ok
    }).collect();
    let bad = n - gone.len();
    Some((gone, bad))
}

fn remove_done((gone, bad): (Vec<PathBuf>, usize)) {
    let (Some(ui), Some(st)) = (ui_handle(), controller::shared()) else { return };
    {
        let mut s = st.borrow_mut();
        let gone: HashSet<&PathBuf> = gone.iter().collect();
        s.fx.all.retain(|e| !gone.contains(&e.path));
        ph(|p| p.sel.clear());
        rebuild(&ui, &s.fx.all, s.today);
    }
    ui.global::<PhotosG>().set_sel_count(0);
    let text = match (gone.len(), bad) {
        (_, b) if b > 0 => trf("%1 could not be deleted", &[&b.to_string()]),
        (1, _) => tr("Deleted"),
        (n, _) => trf("%1 deleted", &[&n.to_string()]),
    };
    controller::toast(&ui, &text);
}

// ---------- the editor ----------

fn tone(g: &PhotosG) -> Tone {
    let v = |x: f32| {
        // the middle is easy to find again
        let x = x * 2.0 - 1.0;
        if x.abs() < 0.03 { 0.0 } else { x }
    };
    Tone::new(v(g.get_bright()), v(g.get_contrast()), v(g.get_sat()))
}

fn push_crop(ui: &AppWindow) {
    let g = ui.global::<PhotosG>();
    ph(|p| {
        let Some(e) = &p.edit else { return };
        g.set_crop_x(e.crop.x);
        g.set_crop_y(e.crop.y);
        g.set_crop_w(e.crop.w);
        g.set_crop_h(e.crop.h);
        g.set_ratio(e.ratio as i32);
        let light = [g.get_bright(), g.get_contrast(), g.get_sat()].iter().any(|v| (v - 0.5).abs() >= 0.015);
        g.set_edited(light || e.geo != Geo::default() || !e.crop.is_full());
    });
}

/// The picture again, turned and lit as it is now
fn redraw(ui: &AppWindow) {
    let t = tone(&ui.global::<PhotosG>());
    let Some(d) = ph(|p| p.edit.as_ref().map(|e| Draw { key: e.shot.key, path: e.shot.path.clone(), base: e.base.clone(), geo: e.geo, tone: t })) else { return };
    EDITS.go(vec![d], How::Last, draw, draw_done);
}

fn draw_done((key, base, pic): (u64, Arc<image::RgbImage>, Pic)) {
    let Some(ui) = ui_handle() else { return };
    let ours = ph(|p| match p.edit.as_mut().filter(|e| e.shot.key == key) {
        Some(e) => {
            e.base = Some(base);
            true
        }
        None => false,
    });
    if ours {
        ui.global::<PhotosG>().set_edit_image(pic.image());
        push_crop(&ui);
    }
}

fn start_edit(ui: &AppWindow) {
    let g = ui.global::<PhotosG>();
    let img = g.get_image();
    let size = (img.size().width, img.size().height);
    let ok = size.0 > 0 && ph(|p| {
        let Some(s) = p.view.and_then(|i| p.shot(i)).filter(|s| !s.video).cloned() else { return false };
        p.edit = Some(Editing { shot: s, base: None, size, geo: Geo::default(), crop: FULL, ratio: 0, held: None });
        true
    });
    if !ok {
        return;
    }
    g.set_edit_image(img);
    g.set_edit_tab(0);
    plain(ui);
    g.set_ask_leave(false);
    g.set_editing(true);
}

/// Every setting back to the picture as it is
fn plain(ui: &AppWindow) {
    let g = ui.global::<PhotosG>();
    g.set_bright(0.5);
    g.set_contrast(0.5);
    g.set_sat(0.5);
    ph(|p| {
        if let Some(e) = p.edit.as_mut() {
            (e.geo, e.crop, e.ratio, e.held) = (Geo::default(), FULL, 0, None);
        }
    });
    push_crop(ui);
    redraw(ui);
}

fn stop_edit(ui: &AppWindow) {
    ph(|p| p.edit = None);
    EDITS.clear();
    let g = ui.global::<PhotosG>();
    g.set_editing(false);
    g.set_ask_leave(false);
    g.set_edit_image(Image::default());
}

fn save((p, e): (PathBuf, Edit)) -> Option<Result<Entry, String>> {
    // said here too when a decoder gives up in the middle: the wheel must stop
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| photos::save_copy(&p, &e))).unwrap_or_else(|_| Err("The picture could not be read".into()));
    Some(r.map(|path| Entry {
        name: path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        kind: files::Kind::Image,
        size: std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
        modified: chrono::Local::now().timestamp(),
        path,
    }))
}

fn save_done(r: Result<Entry, String>) {
    let (Some(ui), Some(st)) = (ui_handle(), controller::shared()) else { return };
    let g = ui.global::<PhotosG>();
    g.set_saving(false);
    let new = match r {
        Ok(e) => e,
        Err(e) => {
            eprintln!("cheip-shell: photo not saved: {e}");
            controller::toast(&ui, "Couldn't save the photo");
            return;
        }
    };
    stop_edit(&ui);
    let p = new.path.clone();
    {
        let mut s = st.borrow_mut();
        s.fx.all.insert(0, new);
        if on_screen(&ui) {
            rebuild(&ui, &s.fx.all, s.today);
        }
    }
    // the copy is what is looked at now
    if g.get_viewing() && on_screen(&ui) {
        let at = ph(|h| (0..h.list.len()).find(|i| h.shot(*i).is_some_and(|s| s.path == p)));
        if let Some(i) = at {
            ph(|h| h.view = Some(i));
            show_view(&ui);
        }
    }
    controller::toast(&ui, "Saved as a copy");
}

/// One step back inside the app; false: it closes
fn back(ui: &AppWindow) -> bool {
    let g = ui.global::<PhotosG>();
    if ui.global::<Files>().get_viewer() != "" {
        ui.global::<Files>().invoke_close_viewer();
    } else if g.get_asking() {
        g.set_asking(false);
    } else if g.get_ask_leave() {
        g.set_ask_leave(false);
    } else if g.get_saving() {
        // it ends by itself
    } else if g.get_editing() {
        if g.get_edited() { g.set_ask_leave(true) } else { stop_edit(ui) }
    } else if g.get_info_open() {
        g.set_info_open(false);
    } else if g.get_viewing() {
        close_view(ui);
    } else if g.get_sel_count() > 0 {
        ph(|p| p.sel.clear());
        push_page(ui, false);
    } else if g.get_in_album() {
        ph(|p| {
            p.album = None;
            p.relist();
            p.top = p.top_all;
        });
        push_page(ui, true);
        show_albums(ui);
    } else if g.get_tab() != 0 {
        g.set_tab(0);
        ph(|p| p.tab = 0);
        push_page(ui, true);
    } else {
        return false;
    }
    true
}

/// A callback with the window, off the borrow of the shell's state
macro_rules! on {
    (|$u:ident $(, $a:ident)*| $body:block) => {
        move |$($a),*| {
            let Some($u) = ui_handle() else { return };
            $body
        }
    };
}

pub fn wire(ui: &AppWindow, live: bool) {
    LIVE.store(live, Ordering::Relaxed);
    let g = ui.global::<PhotosG>();
    g.set_cells(ModelRc::from(ph(|p| p.cells.clone())));
    // after the page is made, not while
    g.on_opened(|| slint::Timer::single_shot(std::time::Duration::ZERO, || {
        if let Some(ui) = ui_handle() {
            opened(&ui);
        }
    }));
    g.on_woke(on!(|ui| {
        if on_screen(&ui) {
            if ui.global::<PhotosG>().get_viewing() {
                show_view(&ui);
            } else {
                show_cells(&ui, true);
                show_albums(&ui);
            }
        }
    }));
    g.on_layout(on!(|ui, w, h| {
        if w < 1.0 || h < 1.0 {
            return;
        }
        let turned = ph(|p| {
            let first = p.grid.visible(p.top, p.top + p.h).start;
            let turned = (p.w - w).abs() > 0.5;
            let at_top = p.top < 1.0;
            p.h = h;
            if turned {
                // the same pictures stay in sight
                p.w = w;
                p.regrid();
                p.top = if at_top { 0.0 } else { (p.grid.at(first).1 - photos::HEAD).clamp(0.0, (p.grid.height - h).max(0.0)) };
            }
            turned
        });
        push_page(&ui, turned);
    }));
    g.on_scrolled(on!(|ui, y| {
        ph(|p| {
            p.top = y;
            if p.album.is_none() {
                p.top_all = y;
            }
        });
        show_cells(&ui, false);
    }));
    g.on_set_tab(on!(|ui, t| {
        let g = ui.global::<PhotosG>();
        ph(|p| {
            p.sel.clear();
            p.album = None;
            p.relist();
            // the tab that is open already: to the top
            p.top = if t == 0 && p.tab == 0 { 0.0 } else { p.top_all };
            p.tab = t;
        });
        g.set_tab(t);
        push_page(&ui, true);
        show_albums(&ui);
    }));
    g.on_open_album(on!(|ui, i| {
        ph(|p| {
            p.album = p.albums.get(i as usize).map(|a| a.dir.clone());
            p.top = 0.0;
            p.relist();
        });
        push_page(&ui, true);
    }));
    let pick = |ui: &AppWindow, i: usize| {
        ph(|p| {
            let Some(k) = p.shot(i).map(|s| s.key) else { return };
            if !p.sel.remove(&k) {
                p.sel.insert(k);
            }
            let n = p.slots.len();
            if n > 0 && p.slots[i % n] == Some(i) {
                p.cells.set_row_data(i % n, p.cell(i));
            }
            ui.global::<PhotosG>().set_sel_count(p.sel.len() as i32);
        });
    };
    g.on_tap(on!(|ui, i| {
        if ui.global::<PhotosG>().get_sel_count() > 0 {
            pick(&ui, i as usize);
        } else {
            open_view(&ui, i as usize);
        }
    }));
    g.on_hold(on!(|ui, i| { pick(&ui, i as usize); }));
    g.on_back(|| ui_handle().is_some_and(|ui| back(&ui)));
    g.on_step(on!(|ui, d| {
        ph(|p| {
            if let Some(i) = p.view {
                p.view = Some((i as i32 + d).clamp(0, p.list.len().saturating_sub(1) as i32) as usize);
            }
        });
        show_view(&ui);
    }));
    g.on_play(on!(|ui| {
        let (Some(st), Some(p)) = (controller::shared(), chosen().pop()) else { return };
        let mut s = st.borrow_mut();
        crate::ctl_files::open_video(&ui, &mut s, &p);
    }));
    g.on_share(on!(|ui| { crate::ctl_share::share_files(&ui, &chosen()); }));
    g.on_info(on!(|ui| {
        let Some(s) = ph(|p| p.view.and_then(|i| p.shot(i)).cloned()) else { return };
        let g = ui.global::<PhotosG>();
        g.set_facts(Default::default());
        g.set_info_open(true);
        FACTS.go(vec![s], How::Last, facts, facts_done);
    }));
    g.on_remove(on!(|ui| {
        ui.global::<PhotosG>().set_asking(false);
        REMOVES.go(vec![chosen()], How::Each, remove, remove_done);
    }));

    g.on_edit(on!(|ui| { start_edit(&ui); }));
    g.on_leave_edit(on!(|ui| { stop_edit(&ui); }));
    g.on_adjust(on!(|ui| {
        push_crop(&ui);
        redraw(&ui);
    }));
    g.on_reset(on!(|ui| { plain(&ui); }));
    g.on_turn(on!(|ui| {
        ph(|p| {
            if let Some(e) = p.edit.as_mut() {
                e.geo = e.geo.then(Geo { turns: 1, mirror: false });
                e.crop = e.crop.turned();
                // 4:3 lies down as 3:4
                e.ratio = match e.ratio { 3 => 4, 4 => 3, 5 => 6, 6 => 5, r => r };
            }
        });
        redraw(&ui);
    }));
    g.on_mirror(on!(|ui| {
        ph(|p| {
            if let Some(e) = p.edit.as_mut() {
                e.geo = e.geo.then(Geo { turns: 0, mirror: true });
                e.crop = e.crop.mirrored();
            }
        });
        redraw(&ui);
    }));
    g.on_set_ratio(on!(|ui, r| {
        ph(|p| {
            if let Some(e) = p.edit.as_mut() {
                e.ratio = (r as usize).min(RATIOS.len() - 1);
                if let Some(q) = e.ratio() {
                    e.crop = Rect::of_ratio(q);
                }
            }
        });
        push_crop(&ui);
    }));
    g.on_crop_down(|x, y, tx, ty| {
        ph(|p| {
            if let Some(e) = p.edit.as_mut() {
                e.held = e.crop.grab(x, y, tx, ty).map(|part| (part, x, y, e.crop));
            }
        });
    });
    g.on_crop_move(on!(|ui, x, y| {
        ph(|p| {
            if let Some(e) = p.edit.as_mut() {
                if let Some((part, x0, y0, from)) = e.held {
                    e.crop = from.dragged(part, x - x0, y - y0, e.ratio());
                }
            }
        });
        push_crop(&ui);
    }));
    g.on_save_edit(on!(|ui| {
        let g = ui.global::<PhotosG>();
        let t = tone(&g);
        let Some(job) = ph(|p| p.edit.as_ref().map(|e| (e.shot.path.clone(), Edit { geo: e.geo, crop: e.crop, tone: t }))) else { return };
        g.set_saving(true);
        SAVES.go(vec![job], How::Each, save, save_done);
    }));
}
