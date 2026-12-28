//! Pipe on screen: the pages one over the other, the pictures of the lists,
//! the player with its queue, the downloads.
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use slint::{ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, VecModel};

use super::db::{self, Db, Vid};
use super::yt::{self, Item, Kind};
use super::Win;
use crate::{PipeComment, PipeG, PipeRow};

/// What the player tells
pub enum Heard {
    Nothing,
    End,
    Failed(String),
}

/// What the system gives the app
pub struct Host {
    pub tr: fn(&str) -> String,
    pub ui: fn() -> Option<Win>,
    /// the calling thread steps back behind the picture and the sound
    pub behind: fn(),
    pub net_ok: fn() -> bool,
    pub share: fn(&Win, &str, &str),
    pub toast: fn(&Win, &str),
    pub pick_file: fn(&Win, Box<dyn FnOnce(Option<String>)>),
    /// play a file or a playlist from this second on, with its picture or without
    pub play: fn(&Win, &str, u64, bool) -> Result<(), String>,
    pub pause: fn(bool),
    pub stop: fn(&Win),
    pub seek: fn(u64),
    /// seconds, length, filling up
    pub at: fn() -> (u64, u64, bool),
    pub heard: fn() -> Heard,
    /// title, channel, picture, playing: for the lock screen and the shade
    pub now: fn(&Win, &str, &str, Option<Image>, bool),
    pub progress: fn(&Win, u64, u64, bool),
    /// the largest picture this phone plays smoothly (its height)
    pub best: fn() -> u32,
    /// the app is what the user looks at
    pub on_screen: fn(&Win) -> bool,
    pub keep_awake: fn(),
    /// true: sideways
    pub turn: fn(&Win, bool),
    pub open_file: fn(&Win, &Path, &str),
}

pub static HOST: std::sync::OnceLock<Host> = std::sync::OnceLock::new();

fn host() -> &'static Host {
    HOST.get().expect("wired first")
}

fn tr(s: &str) -> String {
    (host().tr)(s)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Page {
    Home,
    Search,
    Channel,
    Playlist,
    Local,
    History,
    Downloads,
    Settings,
    Video,
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Page::Home => "home",
            Page::Search => "search",
            Page::Channel => "channel",
            Page::Playlist => "playlist",
            Page::Local => "local",
            Page::History => "history",
            Page::Downloads => "downloads",
            Page::Settings => "settings",
            Page::Video => "video",
        }
    }
}

struct View {
    uid: u64,
    page: Page,
    id: String,
    title: String,
    sub: String,
    avatar: String,
    items: Vec<Item>,
    more: String,
    /// where `more` is asked
    ep: &'static str,
    tab: i32,
    scroll: f32,
    busy: bool,
    error: String,
}

impl View {
    fn new(page: Page, id: &str, title: &str) -> View {
        View { uid: next_uid(), page, id: id.into(), title: title.into(), sub: String::new(), avatar: String::new(), items: vec![], more: String::new(), ep: "browse", tab: 0, scroll: 0.0, busy: false, error: String::new() }
    }
}

struct Playing {
    v: Vid,
    uid: u64,
    got: Option<yt::Streams>,
    /// no picture: chosen by the user
    sound_only: bool,
    /// what the player has loaded has a picture
    picture: bool,
    paused: bool,
    loaded: bool,
    tries: u32,
    saved: u64,
    /// it broke off here: a new try goes on from it
    from: u64,
    /// ticks since the pause
    idle: u32,
    /// a long pause: the player was let go, at `from` of a video this long
    rest: Option<u64>,
}

/// Half seconds of a pause after which the player is let go: a paused one keeps
/// the sound chip and the video decoder awake, and the phone could never sleep
const REST_AFTER: u32 = 60;

#[derive(Clone)]
struct Load {
    n: u64,
    title: String,
    sound: bool,
    /// 0 to 100, 101 done, -1 failed
    pct: i32,
    note: String,
    file: PathBuf,
}

#[derive(Default)]
struct St {
    db: Db,
    stack: Vec<View>,
    rows: Rc<VecModel<PipeRow>>,
    /// what the rows show, for a tap on one of them
    shown: Vec<Item>,
    art: HashMap<String, Image>,
    art_order: Vec<String>,
    now: Option<Playing>,
    queue: Vec<Vid>,
    at: usize,
    details: yt::Details,
    loads: Vec<Load>,
    feed: Vec<Item>,
    feed_at: i64,
    menu: Option<Item>,
    typed: u64,
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St::default());
    static TICK: slint::Timer = slint::Timer::default();
    static SUGGEST: slint::Timer = slint::Timer::default();
}

fn with<R>(f: impl FnOnce(&mut St) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

static UID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
fn next_uid() -> u64 {
    UID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// A job off the interface thread, its answer back on it
fn work<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&Win, T) + Send + 'static) {
    std::thread::spawn(move || {
        (host().behind)();
        let r = job();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = (host().ui)() {
                done(&ui, r);
            }
        });
    });
}

fn mmss(s: u64) -> String {
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

// ---------------- pictures ----------------

type Wanted = (Vec<(String, u32, u32)>, bool);
static WANT: Mutex<Wanted> = Mutex::new((Vec::new(), false));
static WAKE: Condvar = Condvar::new();
/// No small pictures before this moment: a video is starting and needs the processor
static HOLD: Mutex<Option<std::time::Instant>> = Mutex::new(None);

fn hold_painters(secs: u64) {
    *HOLD.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now() + std::time::Duration::from_secs(secs));
}

fn art_file(url: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    db::cache().join("art").join(format!("{:016x}", h.finish()))
}

fn fetch(url: &str) -> Option<Vec<u8>> {
    use std::io::Read;
    let f = art_file(url);
    if let Ok(b) = std::fs::read(&f) {
        return Some(b);
    }
    let r = yt::agent().get(url).timeout(Duration::from_secs(15)).call().ok()?;
    let mut b = Vec::new();
    r.into_reader().take(3_000_000).read_to_end(&mut b).ok()?;
    let _ = std::fs::create_dir_all(f.parent()?);
    let _ = std::fs::write(&f, &b);
    Some(b)
}

fn decode(b: &[u8], w: u32, h: u32) -> Option<SharedPixelBuffer<Rgb8Pixel>> {
    let i = image::load_from_memory(b).ok()?;
    let i = i.resize_to_fill(w, h, image::imageops::FilterType::Triangle).to_rgb8();
    Some(SharedPixelBuffer::clone_from_slice(i.as_raw(), w, h))
}

/// Two threads fetch the pictures (one where there is one processor), the last
/// ones asked for first
fn start_painters() {
    let mut w = WANT.lock().unwrap_or_else(|e| e.into_inner());
    if std::mem::replace(&mut w.1, true) {
        return;
    }
    let many = std::thread::available_parallelism().map_or(1, |n| n.get().min(2));
    for _ in 0..many {
        std::thread::spawn(|| {
            (host().behind)();
            paint_on()
        });
    }
}

/// How long the small pictures still have to wait for a video
fn held() -> Option<std::time::Duration> {
    let until = *HOLD.lock().unwrap_or_else(|e| e.into_inner());
    until?.checked_duration_since(std::time::Instant::now()).filter(|d| !d.is_zero())
}

fn paint_on() {
    loop {
        let (url, w, h) = {
            let mut q = WANT.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(d) = held() {
                    q = WAKE.wait_timeout(q, d.min(std::time::Duration::from_millis(500))).unwrap_or_else(|e| e.into_inner()).0;
                    continue;
                }
                if let Some(j) = q.0.pop() {
                    break j;
                }
                q = WAKE.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        let Some(px) = fetch(&url).and_then(|b| decode(&b, w, h)) else { continue };
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = (host().ui)() {
                painted(&ui, url, Image::from_rgb8(px));
            }
        });
    }
}

fn paint(url: &str, w: u32, h: u32) {
    if url.is_empty() || DEMO.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let mut q = WANT.lock().unwrap_or_else(|e| e.into_inner());
    q.0.retain(|j| j.0 != url);
    q.0.push((url.into(), w, h));
    let extra = q.0.len().saturating_sub(40);
    q.0.drain(..extra);
    WAKE.notify_one();
}

fn painted(ui: &Win, url: String, img: Image) {
    let g = ui.global::<PipeG>();
    let (rows, hits, avatar, own, card) = with(|s| {
        s.art_order.retain(|u| *u != url);
        s.art_order.push(url.clone());
        s.art.insert(url.clone(), img.clone());
        while s.art_order.len() > 120 {
            let old = s.art_order.remove(0);
            s.art.remove(&old);
        }
        let hits: Vec<usize> = s.shown.iter().enumerate().filter(|(_, i)| i.thumb == url).map(|(k, _)| k).collect();
        let card = s.now.as_ref().filter(|n| yt::video_thumb(&n.v.id) == url).map(|n| (n.v.title.clone(), n.v.by.clone(), !n.paused));
        (s.rows.clone(), hits, s.stack.last().is_some_and(|v| v.avatar == url), s.details.avatar == url, card)
    });
    for k in hits {
        if let Some(mut r) = rows.row_data(k) {
            r.art = img.clone();
            r.has_art = true;
            rows.set_row_data(k, r);
        }
    }
    if avatar {
        g.set_head_art(img.clone());
        g.set_has_head_art(true);
    }
    if own {
        g.set_by_art(img.clone());
        g.set_has_by_art(true);
    }
    if let Some((t, b, on)) = card {
        g.set_poster(img.clone());
        (host().now)(ui, &t, &b, Some(img), on);
    }
}

/// The pictures of the rows on screen and a few after them
fn look(from: i32) {
    let list: Vec<(String, u32, u32)> = with(|s| {
        let a = from.max(0) as usize;
        s.shown.iter().skip(a).take(12).filter(|i| !i.thumb.is_empty() && !s.art.contains_key(&i.thumb)).map(|i| if i.kind == Kind::Channel { (i.thumb.clone(), 80, 80) } else { (i.thumb.clone(), 192, 108) }).collect()
    });
    // the last asked goes first: the top row
    for (u, w, h) in list.into_iter().rev() {
        paint(&u, w, h);
    }
}

// ---------------- the page on top ----------------

fn row(s: &St, i: &Item) -> PipeRow {
    let art = s.art.get(&i.thumb).cloned();
    let seen = s.db.seen.iter().find(|x| x.v.id == i.id);
    PipeRow {
        kind: match i.kind {
            Kind::Video => 0,
            Kind::Channel => 1,
            Kind::Playlist => 2,
        },
        id: i.id.clone().into(),
        title: i.title.clone().into(),
        by: i.by.clone().into(),
        sub: i.sub.clone().into(),
        badge: i.badge.clone().into(),
        seen: seen.filter(|x| x.len > 0).map(|x| (x.pos as f32 / x.len as f32).clamp(0.02, 1.0)).unwrap_or(0.0),
        on: s.now.as_ref().is_some_and(|n| n.v.id == i.id) || (i.kind == Kind::Channel && s.db.follows(&i.id)),
        has_art: art.is_some(),
        art: art.unwrap_or_default(),
    }
}

fn plain(kind: i32, id: &str, title: &str, sub: &str) -> PipeRow {
    PipeRow { kind, id: id.into(), title: title.into(), sub: sub.into(), ..Default::default() }
}

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 { tr(one) } else { tr(many).replace("{}", &n.to_string()) }
}

/// The page on top as it is now; `whole`: another page than before
fn show(ui: &Win, whole: bool) {
    let g = ui.global::<PipeG>();
    let rows = with(|s| {
        let Some(v) = s.stack.last() else { return Rc::new(VecModel::default()) };
        let (mut out, mut shown) = (Vec::new(), Vec::new());
        match v.page {
            Page::Home if v.tab == 2 => {
                let n = s.db.seen.len();
                out.push(plain(5, "history", &tr("History"), &count(n, "1 video", "{} videos")));
                out.push(plain(5, "downloads", &tr("Downloads"), &if s.loads.iter().any(|l| (0..101).contains(&l.pct)) { tr("Downloading…") } else { tr("Kept in Videos and Music") }));
                for (k, l) in s.db.lists.iter().enumerate() {
                    out.push(plain(4, &k.to_string(), &l.name, &count(l.v.len(), "1 video", "{} videos")));
                }
                out.push(plain(5, "newlist", &tr("New playlist"), ""));
            }
            Page::Downloads => {
                for l in s.loads.iter().rev() {
                    let mut r = plain(6, &l.n.to_string(), &l.title, &l.note);
                    r.seen = if (0..101).contains(&l.pct) { l.pct as f32 / 100.0 } else { 0.0 };
                    r.on = l.sound;
                    out.push(r);
                }
            }
            _ => {
                shown = v.items.clone();
                out = shown.iter().map(|i| row(s, i)).collect();
            }
        }
        s.shown = shown;
        s.rows = Rc::new(VecModel::from(out));
        s.rows.clone()
    });
    with(|s| {
        let Some(v) = s.stack.last() else { return };
        g.set_title(v.title.clone().into());
        g.set_sub(v.sub.clone().into());
        g.set_tab(v.tab);
        g.set_busy(v.busy);
        g.set_error(v.error.clone().into());
        g.set_has_more(!v.more.is_empty());
        g.set_depth(s.stack.len() as i32);
        g.set_followed(v.page == Page::Channel && s.db.follows(&v.id));
        g.set_follows_any(!s.db.subs.is_empty());
        let a = s.art.get(&v.avatar).cloned();
        g.set_has_head_art(a.is_some());
        g.set_head_art(a.unwrap_or_default());
    });
    g.set_rows(ModelRc::from(rows));
    if whole {
        let (page, scroll) = with(|s| s.stack.last().map(|v| (v.page.name(), v.scroll)).unwrap_or(("home", 0.0)));
        g.set_page(page.into());
        g.set_start_at(scroll);
        g.set_show_gen(g.get_show_gen() + 1);
    }
    look(if whole { with(|s| s.stack.last().map(|v| (v.scroll / 92.0) as i32).unwrap_or(0)) } else { g.get_top_row() });
}

/// The rows as they are, with marks that changed (watched, followed, playing)
fn freshen(ui: &Win) {
    let rows = with(|s| {
        for (k, i) in s.shown.iter().enumerate() {
            let r = row(s, i);
            if s.rows.row_data(k).is_some_and(|o| o.on != r.on || o.seen != r.seen) {
                s.rows.set_row_data(k, r);
            }
        }
        s.stack.last().map(|v| (v.page, v.tab))
    });
    if matches!(rows, Some((Page::Home, 2)) | Some((Page::Downloads, _))) {
        show(ui, false);
    }
}

fn remember_scroll(ui: &Win) {
    let y = ui.global::<PipeG>().get_scrolled();
    with(|s| {
        if let Some(v) = s.stack.last_mut() {
            v.scroll = y;
        }
    });
}

fn push(ui: &Win, v: View) {
    remember_scroll(ui);
    with(|s| {
        // the video page is one: another video takes its place
        if v.page == Page::Video {
            s.stack.retain(|x| x.page != Page::Video);
        }
        s.stack.push(v);
    });
    ui.global::<PipeG>().set_typing(false);
    show(ui, true);
}

/// The system's back: false when there is nothing to go back to
fn back(ui: &Win) -> bool {
    let g = ui.global::<PipeG>();
    if g.get_sheet() > 0 {
        g.set_sheet(0);
        return true;
    }
    if g.get_full() {
        full(ui, false);
        return true;
    }
    if g.get_typing() {
        g.set_typing(false);
        return true;
    }
    if with(|s| s.stack.len() > 1 && s.stack.pop().is_some()) {
        show(ui, true);
        return true;
    }
    if g.get_tab() != 0 {
        home_tab(ui, 0);
        return true;
    }
    false
}

/// Changes the view with this number, wherever it is, and shows it if on top
fn update(ui: &Win, uid: u64, f: impl FnOnce(&mut View)) {
    let top = with(|s| {
        let last = s.stack.last().map(|v| v.uid);
        if let Some(v) = s.stack.iter_mut().find(|v| v.uid == uid) {
            f(v);
        }
        last == Some(uid)
    });
    if top {
        show(ui, false);
    }
}

fn load(ui: &Win, uid: u64, ep: &'static str, job: impl FnOnce() -> Result<yt::Page, String> + Send + 'static) {
    if !(host().net_ok)() {
        let e = tr("The network is switched off for this app");
        update(ui, uid, |v| v.error = e);
        return;
    }
    update(ui, uid, |v| {
        v.busy = true;
        v.error.clear();
    });
    work(job, move |ui, r| {
        update(ui, uid, |v| {
            v.busy = false;
            match r {
                Ok(p) => {
                    v.ep = ep;
                    v.more = p.more;
                    v.items = p.items;
                    if v.items.is_empty() {
                        v.error = tr("Nothing here");
                    }
                }
                Err(e) => v.error = tr(&e),
            }
        });
    });
}

fn more(ui: &Win) {
    let Some((uid, ep, token)) = with(|s| {
        let v = s.stack.last_mut()?;
        if v.busy || v.more.is_empty() || v.page == Page::Video {
            return None;
        }
        v.busy = true;
        Some((v.uid, v.ep, v.more.clone()))
    }) else {
        return;
    };
    ui.global::<PipeG>().set_busy(true);
    work(move || yt::more(ep, &token), move |ui, r| {
        update(ui, uid, |v| {
            v.busy = false;
            match r {
                Ok(p) => {
                    v.more = p.more;
                    let (by, by_id) = if v.page == Page::Channel { (v.title.clone(), v.id.clone()) } else { Default::default() };
                    for mut i in p.items {
                        if v.items.iter().any(|x| x.id == i.id) {
                            continue;
                        }
                        if i.by.is_empty() {
                            i.by = by.clone();
                            i.by_id = by_id.clone();
                        }
                        v.items.push(i);
                    }
                }
                Err(_) => v.more.clear(),
            }
        });
    });
}

// ---------------- the pages ----------------

fn home_tab(ui: &Win, tab: i32) {
    let uid = with(|s| {
        s.stack.truncate(1);
        if s.stack.is_empty() {
            s.stack.push(View::new(Page::Home, "", ""));
        }
        let v = &mut s.stack[0];
        v.tab = tab;
        v.scroll = 0.0;
        v.items.clear();
        v.more.clear();
        v.error.clear();
        v.busy = false;
        // an answer still on its way was for the tab before
        v.uid = next_uid();
        v.uid
    });
    match tab {
        0 if with(|s| s.db.subs.is_empty()) || ui.global::<PipeG>().get_live() => {
            show(ui, true);
            load(ui, uid, "browse", yt::live_now);
        }
        0 => whats_new(ui, uid, false),
        1 => {
            with(|s| {
                s.stack[0].items = s.db.subs.iter().map(|c| Item { kind: Kind::Channel, id: c.id.clone(), title: c.name.clone(), thumb: c.avatar.clone(), ..Default::default() }).collect();
            });
            show(ui, true);
        }
        _ => show(ui, true),
    }
}

/// The newest videos of the channels followed, from their feeds: asked again
/// after a quarter of an hour, or by hand
fn whats_new(ui: &Win, uid: u64, now: bool) {
    let (subs, fresh) = with(|s| {
        s.stack[0].items = s.feed.clone();
        s.stack[0].busy = true;
        (s.db.subs.clone(), !s.feed.is_empty() && now_secs() - s.feed_at < 900)
    });
    if fresh && !now {
        with(|s| s.stack[0].busy = false);
        show(ui, true);
        return;
    }
    show(ui, true);
    if !(host().net_ok)() {
        let e = tr("The network is switched off for this app");
        update(ui, uid, |v| {
            v.busy = false;
            v.error = e;
        });
        return;
    }
    work(
        move || {
            let ids = Mutex::new(subs.into_iter().map(|c| c.id).collect::<Vec<_>>());
            let all = Mutex::new(Vec::new());
            std::thread::scope(|t| {
                for _ in 0..4 {
                    t.spawn(|| loop {
                        let Some(id) = ids.lock().ok().and_then(|mut l| l.pop()) else { break };
                        let f = yt::feed(&id);
                        if let Ok(mut a) = all.lock() {
                            a.extend(f);
                        }
                    });
                }
            });
            let mut v = all.into_inner().unwrap_or_default();
            v.sort_by_key(|x| -x.0);
            v.truncate(200);
            let t = now_secs();
            v.into_iter()
                .map(|(at, mut i)| {
                    let a = ago(t - at);
                    i.sub = if i.sub.is_empty() { a } else { format!("{}  ·  {a}", i.sub) };
                    i
                })
                .collect::<Vec<Item>>()
        },
        move |ui, v| {
            if !v.is_empty() {
                with(|s| {
                    s.feed = v.clone();
                    s.feed_at = now_secs();
                });
            }
            update(ui, uid, |x| {
                x.busy = false;
                if v.is_empty() {
                    x.error = tr("No connection");
                } else {
                    x.items = v;
                }
            });
        },
    );
}

fn ago(s: i64) -> String {
    let (n, u) = match s {
        i64::MIN..=3599 => (s.max(60) / 60, "minute"),
        3600..=86399 => (s / 3600, "hour"),
        86400..=2591999 => (s / 86400, "day"),
        2592000..=31535999 => (s / 2592000, "month"),
        _ => (s / 31536000, "year"),
    };
    format!("{n} {u}{} ago", if n == 1 { "" } else { "s" })
}

fn search(ui: &Win, q: &str) {
    let q = q.trim().to_string();
    if q.is_empty() {
        return;
    }
    let g = ui.global::<PipeG>();
    g.set_typing(false);
    g.set_suggestions(Default::default());
    // an address typed or pasted opens what it points to
    if let Some((k, id)) = yt::from_url(&q) {
        g.set_query("".into());
        open(ui, &Item { kind: k, id, ..Default::default() });
        return;
    }
    g.set_query(q.clone().into());
    with(|s| {
        s.db.searched(&q);
        s.db.save();
        s.stack.retain(|v| v.page != Page::Search);
    });
    let mut v = View::new(Page::Search, &q, "");
    v.tab = g.get_filter();
    let (uid, what) = (v.uid, v.tab);
    push(ui, v);
    load(ui, uid, "search", move || yt::search(&q, what));
}

fn typed(ui: &Win, q: &str) {
    let q = q.trim().to_string();
    let n = with(|s| {
        s.typed += 1;
        s.typed
    });
    let old: Vec<slint::SharedString> = with(|s| s.db.searches.iter().filter(|x| q.is_empty() || x.to_lowercase().contains(&q.to_lowercase())).take(8).map(|x| x.as_str().into()).collect());
    let g = ui.global::<PipeG>();
    if q.is_empty() || !(host().net_ok)() {
        g.set_suggestions(ModelRc::new(VecModel::from(old)));
        return;
    }
    SUGGEST.with(|t| {
        t.start(slint::TimerMode::SingleShot, Duration::from_millis(350), move || {
            let q = q.clone();
            work(move || yt::suggest(&q), move |ui, l| {
                if with(|s| s.typed) == n && ui.global::<PipeG>().get_typing() {
                    let l: Vec<slint::SharedString> = l.into_iter().map(Into::into).collect();
                    ui.global::<PipeG>().set_suggestions(ModelRc::new(VecModel::from(l)));
                }
            });
        })
    });
}

fn open_channel(ui: &Win, id: &str, name: &str) {
    if id.is_empty() {
        return;
    }
    let mut v = View::new(Page::Channel, id, name);
    v.avatar = with(|s| s.db.subs.iter().find(|c| c.id == id).map(|c| c.avatar.clone())).unwrap_or_default();
    let uid = v.uid;
    push(ui, v);
    channel_tab(ui, uid, id.into(), 0);
}

fn channel_tab(ui: &Win, uid: u64, id: String, tab: i32) {
    update(ui, uid, |v| {
        v.tab = tab;
        v.items.clear();
        v.more.clear();
        v.scroll = 0.0;
    });
    if !(host().net_ok)() {
        return load(ui, uid, "browse", || Err(String::new()));
    }
    update(ui, uid, |v| {
        v.busy = true;
        v.error.clear();
    });
    work(move || yt::channel(&id, tab), move |ui, r| {
        if let Ok(c) = &r {
            paint(&c.avatar, 80, 80);
            // a channel brought in from a file has no picture yet
            with(|s| {
                if let Some(x) = s.db.subs.iter_mut().find(|x| x.id == c.id && x.avatar != c.avatar) {
                    x.avatar = c.avatar.clone();
                    s.db.save();
                }
            });
        }
        update(ui, uid, |v| {
            if v.tab != tab {
                return;
            }
            v.busy = false;
            match r {
                Ok(c) => {
                    v.title = c.name;
                    v.sub = c.sub;
                    v.avatar = c.avatar;
                    v.items = c.page.items;
                    v.more = c.page.more;
                    if v.items.is_empty() {
                        v.error = tr("Nothing here");
                    }
                }
                Err(e) => v.error = tr(&e),
            }
        });
    });
}

fn open_playlist(ui: &Win, i: &Item) {
    let mut v = View::new(Page::Playlist, &i.id, &i.title);
    v.sub = i.by.clone();
    let uid = v.uid;
    let id = i.id.clone();
    push(ui, v);
    load(ui, uid, "browse", move || {
        let (t, by, p) = yt::playlist(&id)?;
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = (host().ui)() {
                update(&ui, uid, |v| {
                    if !t.is_empty() {
                        v.title = t;
                    }
                    if !by.is_empty() {
                        v.sub = by;
                    }
                });
            }
        });
        Ok(p)
    });
}

fn open_local(ui: &Win, k: usize) {
    let Some((name, items)) = with(|s| s.db.lists.get(k).map(|l| (l.name.clone(), l.v.iter().map(Vid::item).collect::<Vec<_>>()))) else { return };
    let mut v = View::new(Page::Local, &k.to_string(), &name);
    v.sub = count(items.len(), "1 video", "{} videos");
    v.items = items;
    push(ui, v);
}

fn open_history(ui: &Win) {
    let mut v = View::new(Page::History, "", &tr("History"));
    v.items = with(|s| {
        s.db.seen
            .iter()
            .map(|x| {
                let mut i = x.v.item();
                i.sub = ago(now_secs() - x.at);
                i
            })
            .collect()
    });
    push(ui, v);
}

fn open(ui: &Win, i: &Item) {
    match i.kind {
        Kind::Channel => open_channel(ui, &i.id, &i.title),
        Kind::Playlist => open_playlist(ui, i),
        Kind::Video => {
            with(|s| {
                s.queue = vec![Vid::of(i)];
                s.at = 0;
            });
            watch(ui, Vid::of(i), false);
        }
    }
}

// ---------------- a video ----------------

/// The page of a video, and the video itself
fn watch(ui: &Win, v: Vid, sound_only: bool) {
    let same = with(|s| s.now.as_ref().is_some_and(|n| n.v.id == v.id && n.sound_only == sound_only));
    let there = with(|s| s.stack.last().is_some_and(|x| x.page == Page::Video && x.id == v.id));
    if !there {
        video_page(ui, &v);
    }
    if !same {
        play(ui, v, sound_only);
    }
}

fn video_page(ui: &Win, v: &Vid) {
    let g = ui.global::<PipeG>();
    let view = View::new(Page::Video, &v.id, &v.title);
    let uid = view.uid;
    with(|s| s.details = yt::Details { title: v.title.clone(), by: v.by.clone(), by_id: v.by_id.clone(), ..Default::default() });
    g.set_vtab(0);
    g.set_comments(Default::default());
    g.set_comments_more(false);
    g.set_comments_busy(false);
    push(ui, view);
    show_details(ui);
    if !(host().net_ok)() {
        return;
    }
    update(ui, uid, |v| v.busy = true);
    let id = v.id.clone();
    work(move || yt::details(&id), move |ui, r| {
        let Ok(d) = r else {
            return update(ui, uid, |v| v.busy = false);
        };
        if !with(|s| s.stack.iter().any(|v| v.uid == uid)) {
            return;
        }
        paint(&d.avatar, 80, 80);
        let rel = d.related.clone();
        with(|s| {
            // opened from an address: now it has a name
            if let Some(n) = s.now.as_mut().filter(|n| s.stack.iter().any(|v| v.uid == uid && v.id == n.v.id)) {
                for (own, new) in [(&mut n.v.title, &d.title), (&mut n.v.by, &d.by), (&mut n.v.by_id, &d.by_id)] {
                    if own.is_empty() {
                        *own = new.clone();
                    }
                }
            }
            s.details = d;
        });
        update(ui, uid, |v| {
            v.busy = false;
            v.items = rel;
        });
        show_details(ui);
        card(ui);
    });
}

fn show_details(ui: &Win) {
    let g = ui.global::<PipeG>();
    let d = with(|s| s.details.clone());
    let (fol, art) = with(|s| (s.db.follows(&d.by_id), s.art.get(&d.avatar).cloned()));
    g.set_vtitle(d.title.into());
    g.set_by(d.by.into());
    g.set_by_sub(d.by_sub.into());
    g.set_info([d.views, d.date].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join("  ·  ").into());
    g.set_likes(d.likes.into());
    g.set_about(d.about.into());
    g.set_followed_by(fol);
    g.set_has_by_art(art.is_some());
    g.set_by_art(art.unwrap_or_default());
}

fn load_comments(ui: &Win) {
    let g = ui.global::<PipeG>();
    let token = with(|s| std::mem::take(&mut s.details.comments));
    if token.is_empty() || g.get_comments_busy() {
        return;
    }
    g.set_comments_busy(true);
    let uid = with(|s| s.stack.last().map(|v| v.uid).unwrap_or(0));
    work(move || yt::comments(&token), move |ui, r| {
        if with(|s| s.stack.last().map(|v| v.uid)) != Some(uid) {
            return;
        }
        let g = ui.global::<PipeG>();
        g.set_comments_busy(false);
        let Ok((list, next)) = r else { return };
        g.set_comments_more(!next.is_empty());
        with(|s| s.details.comments = next);
        let mut all: Vec<PipeComment> = g.get_comments().iter().collect();
        all.extend(list.into_iter().map(|c| PipeComment { who: c.who.into(), when: c.when.into(), text: c.text.into(), likes: c.likes.into(), replies: c.replies.into() }));
        g.set_comments(ModelRc::new(VecModel::from(all)));
    });
}

// ---------------- the player ----------------

fn play(ui: &Win, v: Vid, sound_only: bool) {
    keep_place(ui);
    (host().stop)(ui);
    let g = ui.global::<PipeG>();
    let uid = next_uid();
    let id = v.id.clone();
    let poster = with(|s| {
        s.now = Some(Playing { v, uid, got: None, sound_only, picture: false, paused: false, loaded: false, tries: 0, saved: 0, from: 0, idle: 0, rest: None });
        s.art.get(&yt::video_thumb(&id)).cloned()
    });
    if poster.is_none() {
        paint(&yt::video_thumb(&id), 192, 108);
    }
    g.set_poster(poster.unwrap_or_default());
    g.set_has_frame(false);
    g.set_active(true);
    g.set_playing(true);
    g.set_loading(true);
    g.set_play_error("".into());
    g.set_sound_only(sound_only);
    g.set_pos("0:00".into());
    g.set_dur("".into());
    g.set_progress(0.0);
    card(ui);
    freshen(ui);
    push_queue(ui);
    find(ui, uid, id);
    TICK.with(|t| t.start(slint::TimerMode::Repeated, Duration::from_millis(500), tick));
}

fn find(ui: &Win, uid: u64, id: String) {
    if !(host().net_ok)() {
        return fail(ui, &tr("The network is switched off for this app"));
    }
    let t0 = std::time::Instant::now();
    work(
        move || match yt::streams(&id) {
            Ok(s) => Ok(s),
            Err(e) => old_way(&id).ok_or(e),
        },
        move |ui, r| {
            if with(|s| s.now.as_ref().map(|n| n.uid)) != Some(uid) {
                return;
            }
            match r {
                Ok(s) => {
                    eprintln!("pipe: addresses in {} ms, {:?}", t0.elapsed().as_millis(), s.video.iter().map(|v| v.0).collect::<Vec<_>>());
                    with(|st| {
                        if let Some(n) = st.now.as_mut() {
                            n.got = Some(s);
                        }
                    });
                    let at = with(|s| s.now.as_ref().map(|n| if n.from > 0 { n.from } else { s.db.resume(&n.v.id) }).unwrap_or(0));
                    start(ui, at);
                }
                Err(e) => fail(ui, &tr(&e)),
            }
        },
    );
}

/// The phone's yt-dlp helper (n9-video), where there is one: slower, but it
/// keeps up with YouTube's changes by its own updates
fn old_way(id: &str) -> Option<yt::Streams> {
    use std::io::{BufRead, BufReader, Write};
    let p = Path::new(&std::env::var("XDG_RUNTIME_DIR").ok()?).join("n9-video.sock");
    let mut s = std::os::unix::net::UnixStream::connect(p).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(240))).ok()?;
    s.write_all(format!("{}\n", serde_json::json!({"url": format!("https://www.youtube.com/watch?v={id}")})).as_bytes()).ok()?;
    let mut l = String::new();
    BufReader::new(s).read_line(&mut l).ok()?;
    let v: serde_json::Value = serde_json::from_str(&l).ok()?;
    let u = v["stream"].as_str()?.to_string();
    Some(yt::Streams { video: vec![(360, u)], ..Default::default() })
}

/// Hands the player what it is to play now: picture or sound alone
fn start(ui: &Win, at: u64) {
    let seen = (host().on_screen)(ui);
    let Some((what, picture, got_live)) = with(|s| {
        let q = s.db.quality;
        let n = s.now.as_mut()?;
        let g = n.got.as_ref()?;
        let best = g.video.iter().rev().find(|v| v.0 <= q).or(g.video.first());
        let picture = (!n.sound_only && seen && best.is_some()) || g.audio.is_empty();
        let what = if picture { best?.1.clone() } else { g.audio.clone() };
        n.picture = picture;
        n.loaded = true;
        Some((what, picture, g.live))
    }) else {
        return fail(ui, &tr("YouTube gave nothing to play"));
    };
    // the playlist with one picture and one sound is ours: a file
    let uri = if what.starts_with("#EXTM3U") {
        let f = PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into())).join("cheip-pipe.m3u8");
        if std::fs::write(&f, what).is_err() {
            return fail(ui, &tr("No room left on the phone"));
        }
        format!("file://{}", f.display())
    } else {
        what
    };
    let g = ui.global::<PipeG>();
    g.set_loading(true);
    g.set_sound_only(!picture);
    if !picture {
        g.set_has_frame(false);
    }
    if picture {
        hold_painters(8);
    }
    let paused = with(|s| s.now.as_ref().is_some_and(|n| n.paused));
    if let Err(e) = (host().play)(ui, &uri, if got_live { 0 } else { at }, picture) {
        return fail(ui, &e);
    }
    if paused {
        (host().pause)(true);
    }
}

fn fail(ui: &Win, e: &str) {
    let g = ui.global::<PipeG>();
    g.set_loading(false);
    g.set_playing(false);
    g.set_play_error(e.into());
    with(|s| {
        if let Some(n) = s.now.as_mut() {
            n.paused = true;
            n.loaded = false;
        }
    });
    (host().stop)(ui);
    card(ui);
}

/// Title, channel and picture for the lock screen and the shade
fn card(ui: &Win) {
    let Some((t, b, on, img)) = with(|s| {
        let n = s.now.as_ref()?;
        Some((n.v.title.clone(), n.v.by.clone(), !n.paused, s.art.get(&yt::video_thumb(&n.v.id)).cloned()))
    }) else {
        return;
    };
    let g = ui.global::<PipeG>();
    g.set_now_title(t.clone().into());
    g.set_now_by(b.clone().into());
    (host().now)(ui, &t, &b, img, on);
}

/// How far the video got, for the next time
fn keep_place(_ui: &Win) {
    let (pos, len, _) = (host().at)();
    with(|s| {
        let Some(v) = s.now.as_ref().filter(|n| n.loaded && pos > 0).map(|n| n.v.clone()) else { return };
        s.db.watched(v, now_secs(), pos, len);
        s.db.save();
    });
}

fn tick() {
    let Some(ui) = (host().ui)() else { return };
    let Some((loaded, paused, picture, sound_only, saved)) = with(|s| s.now.as_ref().map(|n| (n.loaded, n.paused, n.picture, n.sound_only, n.saved))) else {
        TICK.with(|t| t.stop());
        return;
    };
    if !loaded {
        return;
    }
    let g = ui.global::<PipeG>();
    let seen = (host().on_screen)(&ui);
    let (pos, len, filling) = (host().at)();
    let long = with(|s| {
        let n = s.now.as_mut()?;
        n.idle = if paused { n.idle + 1 } else { 0 };
        // a live stream has no place to come back to
        Some(n.idle >= REST_AFTER && len > 0)
    });
    if long == Some(true) && !filling {
        return rest(&ui, pos, len);
    }
    match (host().heard)() {
        Heard::End => return ended(&ui),
        Heard::Failed(e) => {
            // an address that expired or a hole in the network: once more, from here
            let again = with(|s| {
                let n = s.now.as_mut()?;
                n.tries += 1;
                n.from = pos;
                (n.tries <= 2).then(|| (n.uid, n.v.id.clone()))
            });
            eprintln!("pipe: {e}");
            keep_place(&ui);
            match again {
                Some((uid, id)) => {
                    with(|s| {
                        if let Some(n) = s.now.as_mut() {
                            n.loaded = false;
                        }
                    });
                    g.set_loading(true);
                    (host().stop)(&ui);
                    find(&ui, uid, id);
                }
                None => fail(&ui, &e),
            }
            return;
        }
        Heard::Nothing => {}
    }
    // out of sight: no picture is decoded for nobody. Back in sight: with it again
    if !paused && picture && !seen {
        let sound = with(|s| s.now.as_ref().and_then(|n| n.got.as_ref()).is_some_and(|x| !x.audio.is_empty()));
        if with(|s| s.db.background) {
            // no address of the sound alone: it goes on as it is
            if !sound {
                (host().progress)(&ui, pos, len, filling);
                return;
            }
            start(&ui, pos);
        } else {
            toggle(&ui);
        }
        return;
    }
    if !picture && !sound_only && seen && with(|s| s.now.as_ref().and_then(|n| n.got.as_ref()).is_some_and(|x| !x.video.is_empty())) {
        start(&ui, pos);
        return;
    }
    if pos > 0 && !filling {
        with(|s| {
            if let Some(n) = s.now.as_mut() {
                n.tries = 0;
            }
        });
    }
    if seen {
        g.set_loading(filling);
        g.set_pos(mmss(pos).into());
        g.set_dur(if len > 0 { mmss(len).into() } else { "".into() });
        g.set_progress(if len > 0 { pos as f32 / len as f32 } else { 0.0 });
        if picture && !paused {
            (host().keep_awake)();
        }
    }
    (host().progress)(&ui, pos, len, filling);
    // written now and then: the battery may go flat
    if !paused && pos > saved + 60 {
        with(|s| {
            if let Some(n) = s.now.as_mut() {
                n.saved = pos;
            }
        });
        keep_place(&ui);
    }
}

/// Lets go of the player in a long pause. The page, the last picture and the
/// controls stay as they are
fn rest(ui: &Win, pos: u64, len: u64) {
    keep_place(ui);
    with(|s| {
        if let Some(n) = s.now.as_mut() {
            n.loaded = false;
            n.from = pos;
            n.idle = 0;
            n.rest = Some(len);
        }
    });
    TICK.with(|t| t.stop());
    (host().stop)(ui);
    card(ui);
    (host().progress)(ui, pos, len, false);
}

/// Where a resting video goes on, after a jump
fn rest_at(to: impl FnOnce(u64, u64) -> u64) -> bool {
    let Some((pos, len)) = with(|s| {
        let n = s.now.as_mut()?;
        let len = n.rest?;
        n.from = to(n.from, len).min(len.saturating_sub(2));
        Some((n.from, len))
    }) else {
        return false;
    };
    if let Some(ui) = (host().ui)() {
        let g = ui.global::<PipeG>();
        g.set_pos(mmss(pos).into());
        g.set_progress(if len > 0 { pos as f32 / len as f32 } else { 0.0 });
        (host().progress)(&ui, pos, len, false);
    }
    true
}

fn ended(ui: &Win) {
    let len = (host().at)().1;
    let next = with(|s| {
        if let Some(v) = s.now.as_ref().map(|n| n.v.clone()) {
            s.db.watched(v, now_secs(), len, len);
            s.db.save();
        }
        s.at + 1 < s.queue.len()
    });
    if next {
        return step(ui, 1);
    }
    // the first related one, if the user wants it to go on by itself
    let rel = with(|s| {
        if !s.db.autoplay {
            return None;
        }
        let id = s.now.as_ref().map(|n| n.v.id.clone())?;
        let mine = s.stack.iter().any(|v| v.page == Page::Video && v.id == id);
        s.details.related.iter().filter(|_| mine).find(|i| i.badge != "LIVE" && !s.queue.iter().any(|q| q.id == i.id)).map(Vid::of)
    });
    if let Some(v) = rel {
        with(|s| s.queue.push(v));
        return step(ui, 1);
    }
    with(|s| {
        if let Some(n) = s.now.as_mut() {
            n.paused = true;
        }
    });
    (host().pause)(true);
    (host().seek)(0);
    ui.global::<PipeG>().set_playing(false);
    card(ui);
    freshen(ui);
}

pub fn step(ui: &Win, by: i32) {
    if by < 0 && rest_at(|_, _| 0) {
        return;
    }
    if by < 0 && (host().at)().0 > 4 {
        (host().seek)(0);
        return;
    }
    let Some((v, sound)) = with(|s| {
        let k = s.at as i32 + by;
        let v = s.queue.get(usize::try_from(k).ok()?)?.clone();
        s.at = k as usize;
        Some((v, s.now.as_ref().is_some_and(|n| n.sound_only)))
    }) else {
        return;
    };
    if with(|s| s.stack.iter().any(|x| x.page == Page::Video)) {
        // the page follows, unless another one is over it
        if with(|s| s.stack.last().is_some_and(|x| x.page == Page::Video)) {
            watch(ui, v, sound);
            return;
        }
        with(|s| s.stack.retain(|x| x.page != Page::Video));
    }
    play(ui, v, sound);
}

pub fn toggle(ui: &Win) {
    let Some((paused, loaded, id, uid)) = with(|s| {
        s.now.as_mut().map(|n| {
            n.paused = !n.paused;
            (n.paused, n.loaded, n.v.id.clone(), n.uid)
        })
    }) else {
        return;
    };
    let g = ui.global::<PipeG>();
    g.set_playing(!paused);
    if loaded {
        (host().pause)(paused);
        if paused {
            keep_place(ui);
        }
    } else if let Some(at) = with(|s| s.now.as_mut().filter(|n| !n.paused && n.got.is_some()).and_then(|n| n.rest.take().map(|_| n.from))) {
        // back from a long pause; addresses that expired are asked for again
        start(ui, at);
        TICK.with(|t| t.start(slint::TimerMode::Repeated, Duration::from_millis(500), tick));
    } else if !paused && !g.get_loading() {
        // it had failed: once more
        g.set_play_error("".into());
        g.set_loading(true);
        find(ui, uid, id);
    }
    card(ui);
}

pub fn seek(f: f32) {
    if rest_at(|_, len| (len as f32 * f.clamp(0.0, 1.0)) as u64) {
        return;
    }
    let (_, len, _) = (host().at)();
    if len > 0 {
        (host().seek)((len as f32 * f.clamp(0.0, 1.0)) as u64);
    }
}

fn skip(by: i32) {
    if rest_at(|pos, _| (pos as i64 + by as i64).max(0) as u64) {
        return;
    }
    let (pos, len, _) = (host().at)();
    let to = (pos as i64 + by as i64).max(0) as u64;
    (host().seek)(if len > 2 { to.min(len - 2) } else { to });
}

pub fn stop(ui: &Win) {
    if with(|s| s.now.is_none()) {
        return;
    }
    keep_place(ui);
    (host().stop)(ui);
    TICK.with(|t| t.stop());
    let video = with(|s| {
        s.now = None;
        s.queue.clear();
        s.at = 0;
        s.stack.last().is_some_and(|v| v.page == Page::Video)
    });
    let g = ui.global::<PipeG>();
    g.set_active(false);
    g.set_playing(false);
    g.set_loading(false);
    g.set_has_frame(false);
    if g.get_full() {
        full(ui, false);
    }
    // the page of a video that no longer plays
    if video {
        back(ui);
    }
    freshen(ui);
}

/// A frame of the video on its way to the screen
pub fn frame(ui: &Win, img: Image) {
    if with(|s| s.now.as_ref().is_some_and(|n| n.picture)) {
        let g = ui.global::<PipeG>();
        g.set_frame(img);
        if !g.get_has_frame() {
            hold_painters(2);
            g.set_has_frame(true);
        }
    }
}

fn full(ui: &Win, on: bool) {
    ui.global::<PipeG>().set_full(on);
    (host().turn)(ui, on);
}

fn push_queue(ui: &Win) {
    let (n, at) = with(|s| (s.queue.len(), s.at));
    let g = ui.global::<PipeG>();
    g.set_queue_text(if n > 1 { format!("{} / {}", at + 1, n) } else { String::new() }.into());
}

// ---------------- downloads ----------------

/// A name every file system takes
fn file_name(t: &str) -> String {
    let n: String = t.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    let n = n.trim_start_matches(|c: char| c == '.' || c.is_whitespace()).trim_end();
    // 255 bytes with the ending, whatever the alphabet
    let mut end = n.len().min(120);
    while !n.is_char_boundary(end) {
        end -= 1;
    }
    if n[..end].trim().is_empty() { "video".into() } else { n[..end].trim().into() }
}

/// In pieces: YouTube slows down whoever asks for a whole file at once
fn get_file(url: &str, to: &Path, mut done: impl FnMut(u64, u64)) -> Result<(), String> {
    use std::io::{Read, Write};
    const PIECE: u64 = 4 << 20;
    let mut f = std::fs::File::create(to).map_err(|e| e.to_string())?;
    let (mut at, mut total) = (0u64, u64::MAX);
    let mut bad = 0;
    while at < total {
        let r = yt::agent().get(url).set("Range", &format!("bytes={at}-{}", at + PIECE - 1)).call();
        let got = r.map_err(|_| ()).and_then(|r| {
            let t = r.header("Content-Range").and_then(|c| c.rsplit('/').next()).and_then(|t| t.parse().ok()).ok_or(())?;
            let mut b = Vec::new();
            r.into_reader().take(PIECE).read_to_end(&mut b).map_err(|_| ())?;
            if b.is_empty() { Err(()) } else { Ok((b, t)) }
        });
        match got {
            Ok((b, t)) => {
                f.write_all(&b).map_err(|e| e.to_string())?;
                at += b.len() as u64;
                total = t;
                bad = 0;
                done(at, total);
            }
            Err(()) => {
                bad += 1;
                if bad > 4 {
                    return Err("The connection broke off".into());
                }
                std::thread::sleep(Duration::from_secs(bad * 2));
            }
        }
    }
    f.sync_all().map_err(|e| e.to_string())
}

fn download(ui: &Win, v: Vid, sound: bool) {
    let g = ui.global::<PipeG>();
    g.set_sheet(0);
    if !(host().net_ok)() {
        return (host().toast)(ui, "The network is switched off for this app");
    }
    if with(|s| s.loads.iter().any(|l| l.title == v.title && l.sound == sound && (0..101).contains(&l.pct))) {
        return;
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
    let (dir, ext) = if sound { (home.join("Music"), "m4a") } else { (home.join("Videos"), "mp4") };
    let name = file_name(&v.title);
    let mut file = dir.join(format!("{name}.{ext}"));
    let mut k = 2;
    while file.exists() || with(|s| s.loads.iter().any(|l| l.file == file && (0..101).contains(&l.pct))) {
        file = dir.join(format!("{name} ({k}).{ext}"));
        k += 1;
    }
    let n = next_uid();
    let q = with(|s| {
        s.loads.push(Load { n, title: v.title.clone(), sound, pct: 0, note: tr("Starting…"), file: file.clone() });
        s.db.quality
    });
    (host().toast)(ui, "Downloading…");
    freshen(ui);
    let say = move |pct: i32, note: String| {
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = (host().ui)() else { return };
            with(|s| {
                if let Some(l) = s.loads.iter_mut().find(|l| l.n == n) {
                    l.pct = pct;
                    l.note = note;
                }
            });
            freshen(&ui);
        });
    };
    let out = file.clone();
    work(
        move || -> Result<(), String> {
            let _ = std::fs::create_dir_all(&dir);
            let s = yt::streams(&v.id)?;
            let tmp = db::cache().join(format!("load-{n}"));
            std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
            let r = (|| {
                if s.audio_file.is_empty() {
                    return Err("YouTube gives no file for this one".to_string());
                }
                let last = std::cell::Cell::new(-1);
                let step = |from: i32, to: i32, a: u64, t: u64| {
                    let p = from + ((to - from) as f64 * a as f64 / t.max(1) as f64) as i32;
                    if last.replace(p) != p {
                        say(p.min(99), format!("{} % of {:.0} MB", p.min(99), t as f64 / 1e6));
                    }
                };
                let a = tmp.join("a.m4a");
                if sound {
                    get_file(&s.audio_file, &a, |x, t| step(0, 99, x, t))?;
                } else {
                    let mut l = s.video_files.clone();
                    l.sort();
                    let u = l.iter().rev().find(|x| x.0 <= q).or(l.first()).ok_or("YouTube gives no file for this one")?.1.clone();
                    let p = tmp.join("v.mp4");
                    get_file(&u, &p, |x, t| step(0, 80, x, t))?;
                    get_file(&s.audio_file, &a, |x, t| step(80, 97, x, t))?;
                    say(98, "Putting picture and sound together…".into());
                    join(&p, &a, &tmp.join("o.mp4"))?;
                }
                let made = if sound { a } else { tmp.join("o.mp4") };
                // another disk perhaps: copy, then the right name at once
                let part = out.with_extension("part");
                std::fs::rename(&made, &out).or_else(|_| std::fs::copy(&made, &part).and_then(|_| std::fs::rename(&part, &out))).map_err(|e| {
                    let _ = std::fs::remove_file(&part);
                    e.to_string()
                })
            })();
            let _ = std::fs::remove_dir_all(&tmp);
            r
        },
        move |ui, r| {
            let (note, t) = match &r {
                Ok(()) => (tr(if sound { "Saved in Music" } else { "Saved in Videos" }), if sound { "Saved in Music" } else { "Saved in Videos" }),
                Err(e) => (tr(e), "The download failed"),
            };
            with(|s| {
                if let Some(l) = s.loads.iter_mut().find(|l| l.n == n) {
                    l.pct = if r.is_ok() { 101 } else { -1 };
                    l.note = note;
                }
            });
            (host().toast)(ui, t);
            freshen(ui);
        },
    );
}

/// Picture and sound come as two files: into one, nothing converted
fn join(v: &Path, a: &Path, o: &Path) -> Result<(), String> {
    let r = std::process::Command::new("nice").args(["-n", "10", "ffmpeg", "-nostdin", "-loglevel", "error", "-y", "-i"]).arg(v).arg("-i").arg(a).args(["-c", "copy"]).arg(o).output();
    match r {
        Ok(r) if r.status.success() => Ok(()),
        Ok(r) => Err(String::from_utf8_lossy(&r.stderr).lines().last().unwrap_or("ffmpeg").chars().take(90).collect()),
        Err(_) => Err("ffmpeg is missing".into()),
    }
}

// ---------------- taps ----------------

fn tap(ui: &Win, k: usize) {
    let g = ui.global::<PipeG>();
    let Some(r) = g.get_rows().row_data(k) else { return };
    match r.kind {
        4 => open_local(ui, r.id.parse().unwrap_or(usize::MAX)),
        5 => match r.id.as_str() {
            "history" => open_history(ui),
            "downloads" => push(ui, View::new(Page::Downloads, "", &tr("Downloads"))),
            _ => {
                g.set_list_name("".into());
                g.set_sheet(3);
            }
        },
        6 => {
            let l = with(|s| s.loads.iter().find(|l| l.n.to_string() == r.id.as_str() && l.pct == 101).cloned());
            if let Some(l) = l {
                stop(ui);
                (host().open_file)(ui, &l.file, &l.title);
            }
        }
        _ => {
            let Some(i) = with(|s| s.shown.get(k).cloned()) else { return };
            // in a playlist the rest follows
            let list = with(|s| s.stack.last().filter(|v| i.kind == Kind::Video && matches!(v.page, Page::Playlist | Page::Local)).map(|v| v.items.iter().filter(|x| x.kind == Kind::Video).map(Vid::of).collect::<Vec<_>>()));
            match list {
                Some(l) => {
                    with(|s| {
                        s.at = l.iter().position(|v| v.id == i.id).unwrap_or(0);
                        s.queue = l;
                    });
                    watch(ui, Vid::of(&i), false);
                }
                None => open(ui, &i),
            }
        }
    }
}

fn play_all(ui: &Win, sound: bool, mix: bool) {
    let mut l: Vec<Vid> = with(|s| s.shown.iter().filter(|i| i.kind == Kind::Video).map(Vid::of).collect());
    if mix {
        // enough of a shuffle: by a number made from the clock and the place
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(7);
        let mut x = t | 1;
        for k in (1..l.len()).rev() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            l.swap(k, (x % (k as u64 + 1)) as usize);
        }
    }
    let Some(v) = l.first().cloned() else { return };
    with(|s| {
        s.queue = l;
        s.at = 0;
    });
    if sound { play(ui, v, true) } else { watch(ui, v, false) }
}

fn menu(ui: &Win, i: Option<Item>) {
    let Some(i) = i else { return };
    let g = ui.global::<PipeG>();
    g.set_menu_title(i.title.clone().into());
    g.set_menu_kind(if i.kind == Kind::Video { 0 } else { 1 });
    g.set_menu_owned(with(|s| s.stack.last().is_some_and(|v| matches!(v.page, Page::Local | Page::History))));
    with(|s| s.menu = Some(i));
    push_lists(ui);
    g.set_sheet(1);
}

fn push_lists(ui: &Win) {
    let l: Vec<slint::SharedString> = with(|s| s.db.lists.iter().map(|l| l.name.as_str().into()).collect());
    ui.global::<PipeG>().set_lists(ModelRc::new(VecModel::from(l)));
}

/// The item the menu is about, or the video on its page
fn subject(s: &St) -> Option<Item> {
    s.menu.clone().or_else(|| s.stack.last().filter(|v| v.page == Page::Video).map(|v| Item { id: v.id.clone(), title: s.details.title.clone(), by: s.details.by.clone(), by_id: s.details.by_id.clone(), ..Default::default() }))
}

fn act(ui: &Win, what: &str) {
    let g = ui.global::<PipeG>();
    let Some(i) = with(|s| subject(s)) else { return };
    g.set_sheet(0);
    match what {
        "sound" => {
            with(|s| {
                s.queue = vec![Vid::of(&i)];
                s.at = 0;
            });
            play(ui, Vid::of(&i), true);
        }
        "queue" => {
            let first = with(|s| {
                let first = s.now.is_none();
                s.queue.push(Vid::of(&i));
                first
            });
            if first {
                with(|s| s.at = s.queue.len() - 1);
                play(ui, Vid::of(&i), false);
            } else {
                push_queue(ui);
                (host().toast)(ui, "Added to the queue");
            }
        }
        "save" => {
            push_lists(ui);
            g.set_sheet(2);
        }
        "video-file" => download(ui, Vid::of(&i), false),
        "sound-file" => download(ui, Vid::of(&i), true),
        "download" => g.set_sheet(4),
        "channel" => open_channel(ui, &i.by_id, &i.by),
        "share" => {
            let u = match i.kind {
                Kind::Video => format!("https://youtu.be/{}", i.id),
                Kind::Channel => format!("https://www.youtube.com/channel/{}", i.id),
                Kind::Playlist => format!("https://www.youtube.com/playlist?list={}", i.id),
            };
            (host().share)(ui, &i.title, &u);
        }
        "remove" => {
            let local = with(|s| {
                let v = s.stack.last_mut()?;
                v.items.retain(|x| x.id != i.id);
                if v.page == Page::Local {
                    let k: usize = v.id.parse().ok()?;
                    v.sub = String::new();
                    let l = s.db.lists.get_mut(k)?;
                    l.v.retain(|x| x.id != i.id);
                    let n = l.v.len();
                    s.db.save();
                    return Some((true, n));
                }
                s.db.seen.retain(|x| x.v.id != i.id);
                s.db.save();
                Some((false, 0))
            });
            if let Some((true, n)) = local {
                let t = count(n, "1 video", "{} videos");
                with(|s| {
                    if let Some(v) = s.stack.last_mut() {
                        v.sub = t;
                    }
                });
            }
            show(ui, false);
        }
        _ => {}
    }
}

fn save_to(ui: &Win, k: i32) {
    let g = ui.global::<PipeG>();
    if k < 0 {
        g.set_list_name("".into());
        g.set_sheet(3);
        return;
    }
    let ok = with(|s| {
        let i = subject(s)?;
        let l = s.db.lists.get_mut(k as usize)?;
        if !l.v.iter().any(|v| v.id == i.id) {
            l.v.push(Vid::of(&i));
        }
        s.db.save();
        Some(())
    });
    g.set_sheet(0);
    if ok.is_some() {
        (host().toast)(ui, "Saved in the playlist");
    }
}

fn new_list(ui: &Win, name: &str) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    let k = with(|s| {
        s.db.lists.push(db::List { name: name.into(), v: vec![] });
        s.db.save();
        s.db.lists.len() as i32 - 1
    });
    if with(|s| s.menu.is_some() || s.stack.last().is_some_and(|v| v.page == Page::Video)) {
        save_to(ui, k);
    } else {
        ui.global::<PipeG>().set_sheet(0);
        show(ui, false);
    }
}

fn follow(ui: &Win) {
    let on = with(|s| {
        let v = s.stack.last()?;
        let (id, name, art) = match v.page {
            Page::Channel => (v.id.clone(), v.title.clone(), v.avatar.clone()),
            Page::Video => (s.details.by_id.clone(), s.details.by.clone(), s.details.avatar.clone()),
            _ => return None,
        };
        let on = s.db.follow(&id, &name, &art);
        s.db.save();
        // the list of new videos is another one now
        s.feed_at = 0;
        Some(on)
    });
    if let Some(on) = on {
        let g = ui.global::<PipeG>();
        g.set_followed(on);
        g.set_followed_by(on);
        g.set_follows_any(with(|s| !s.db.subs.is_empty()));
    }
}

fn push_settings(ui: &Win) {
    let g = ui.global::<PipeG>();
    with(|s| {
        g.set_quality(s.db.quality as i32);
        g.set_best((host().best)() as i32);
        g.set_autoplay(s.db.autoplay);
        g.set_background(s.db.background);
        g.set_history_on(s.db.keep_history);
    });
}

fn setting(ui: &Win, k: &str, v: i32) {
    let g = ui.global::<PipeG>();
    match k {
        "quality" => {
            with(|s| s.db.quality = v as u32);
            let again = with(|s| s.now.as_ref().is_some_and(|n| n.picture && n.loaded));
            if again {
                start(ui, (host().at)().0);
            }
            g.set_sheet(0);
        }
        "autoplay" => with(|s| s.db.autoplay = v != 0),
        "background" => with(|s| s.db.background = v != 0),
        "history" => with(|s| s.db.keep_history = v != 0),
        "forget" => {
            with(|s| {
                s.db.seen.clear();
                s.db.searches.clear();
            });
            (host().toast)(ui, "History deleted");
        }
        "dellist" => {
            let gone = with(|s| {
                let k: usize = s.stack.last().filter(|v| v.page == Page::Local)?.id.parse().ok()?;
                (k < s.db.lists.len()).then(|| s.db.lists.remove(k))
            });
            if gone.is_some() {
                with(|s| s.db.save());
                back(ui);
            }
        }
        "import" => (host().pick_file)(
            ui,
            Box::new(|f| {
                let (Some(f), Some(ui)) = (f, (host().ui)()) else { return };
                let r = std::fs::metadata(&f).ok().filter(|m| m.len() < 20_000_000).and_then(|_| std::fs::read_to_string(&f).ok()).ok_or("This file can't be read").and_then(|t| {
                    with(|s| {
                        let r = s.db.import(&t);
                        s.db.save();
                        s.feed_at = 0;
                        r
                    })
                });
                match r {
                    Ok(n) => (host().toast)(&ui, &count(n, "1 channel added", "{} channels added")),
                    Err(e) => (host().toast)(&ui, e),
                }
            }),
        ),
        "export" => {
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
            let f = home.join("Documents").join("newpipe_subscriptions.json");
            let _ = std::fs::create_dir_all(home.join("Documents"));
            let ok = std::fs::write(&f, with(|s| s.db.export())).is_ok();
            (host().toast)(ui, if ok { "Saved in Documents" } else { "No room left on the phone" });
        }
        _ => {}
    }
    with(|s| s.db.save());
    push_settings(ui);
}

/// The app came on screen
fn opened(ui: &Win) {
    start_painters();
    if with(|s| s.stack.is_empty()) {
        with(|s| s.db = db::load());
        push_settings(ui);
        std::thread::spawn(trim_art);
        home_tab(ui, 0);
    } else {
        show(ui, true);
    }
}

/// The pictures on disk: 60 MB at most, the oldest go first
fn trim_art() {
    let Ok(d) = std::fs::read_dir(db::cache().join("art")) else { return };
    let mut l: Vec<_> = d.flatten().filter_map(|e| e.metadata().ok().map(|m| (m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len(), e.path()))).collect();
    let mut sum: u64 = l.iter().map(|x| x.1).sum();
    l.sort_by_key(|x| x.0);
    for (_, n, p) in l {
        if sum <= 60_000_000 {
            break;
        }
        if std::fs::remove_file(p).is_ok() {
            sum -= n;
        }
    }
}

pub fn wire(ui: &Win) {
    let g = ui.global::<PipeG>();
    let h = || (host().ui)();
    macro_rules! on {
        (|$ui:ident $(, $a:ident)*| $b:expr) => { move |$($a),*| { if let Some($ui) = h() { let $ui = &$ui; $b } } };
    }
    g.on_opened(on!(|ui| opened(ui)));
    g.on_back(move || h().is_some_and(|ui| back(&ui)));
    g.on_pick_tab(on!(|ui, t| {
        ui.global::<PipeG>().set_live(false);
        home_tab(ui, t)
    }));
    g.on_pick_live(on!(|ui, on| {
        ui.global::<PipeG>().set_live(on);
        home_tab(ui, 0)
    }));
    g.on_refresh(on!(|ui| {
        let (page, uid, id, tab) = with(|s| s.stack.last().map(|v| (v.page, v.uid, v.id.clone(), v.tab))).unwrap_or((Page::Home, 0, String::new(), 0));
        match page {
            Page::Home if tab == 0 => {
                with(|s| s.feed_at = 0);
                home_tab(ui, 0)
            }
            Page::Search => load(ui, uid, "search", move || yt::search(&id, tab)),
            Page::Channel => channel_tab(ui, uid, id, tab),
            Page::Playlist => load(ui, uid, "browse", move || yt::playlist(&id).map(|p| p.2)),
            _ => {}
        }
    }));
    g.on_search(on!(|ui, q| search(ui, &q)));
    g.on_typed(on!(|ui, q| typed(ui, &q)));
    g.on_pick_filter(on!(|ui, f| {
        ui.global::<PipeG>().set_filter(f);
        let q = with(|s| s.stack.last().filter(|v| v.page == Page::Search).map(|v| v.id.clone()));
        if let Some(q) = q {
            search(ui, &q);
        }
    }));
    g.on_look(|i| look(i));
    g.on_more(on!(|ui| more(ui)));
    g.on_tap(on!(|ui, k| tap(ui, k.max(0) as usize)));
    g.on_menu(on!(|ui, k| menu(ui, with(|s| s.shown.get(k.max(0) as usize).cloned()))));
    g.on_ask(on!(|ui, what| {
        with(|s| s.menu = None);
        act(ui, &what)
    }));
    g.on_act(on!(|ui, what| act(ui, &what)));
    g.on_save_to(on!(|ui, k| save_to(ui, k)));
    g.on_new_list(on!(|ui, n| new_list(ui, &n)));
    g.on_follow(on!(|ui| follow(ui)));
    g.on_channel_tab(on!(|ui, t| {
        if let Some((uid, id)) = with(|s| s.stack.last().filter(|v| v.page == Page::Channel).map(|v| (v.uid, v.id.clone()))) {
            channel_tab(ui, uid, id, t);
        }
    }));
    g.on_play_all(on!(|ui, sound, mix| play_all(ui, sound, mix)));
    g.on_load_comments(on!(|ui| load_comments(ui)));
    g.on_open_settings(on!(|ui| {
        push(ui, View::new(Page::Settings, "", &tr("Settings")));
        push_settings(ui)
    }));
    g.on_setting(on!(|ui, k, v| setting(ui, &k, v)));
    g.on_toggle(on!(|ui| toggle(ui)));
    g.on_seek(|f| seek(f));
    g.on_skip(|s| skip(s));
    g.on_step(on!(|ui, n| step(ui, n)));
    g.on_stop(on!(|ui| stop(ui)));
    g.on_set_full(on!(|ui, on| full(ui, on)));
    g.on_set_sound(on!(|ui, on| {
        let go = with(|s| s.now.as_mut().map(|n| {
            n.sound_only = on;
            n.loaded
        }));
        ui.global::<PipeG>().set_sound_only(on);
        if go == Some(true) {
            start(ui, (host().at)().0);
        }
    }));
    g.on_show_now(on!(|ui| {
        if let Some(v) = with(|s| s.now.as_ref().map(|n| n.v.clone())) {
            video_page(ui, &v);
        }
    }));
}

/// Uninstalled: nothing stays behind (downloads are the user's files)
pub fn forget() {
    if let Some(ui) = (host().ui)() {
        stop(&ui);
    }
    with(|s| *s = St::default());
    let _ = std::fs::remove_dir_all(db::dir());
    let _ = std::fs::remove_dir_all(db::cache());
}

// ---------------- sample pages for the pictures ----------------

static DEMO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn demo(ui: &Win, mode: &str) {
    DEMO.store(true, std::sync::atomic::Ordering::Relaxed);
    let v = |id: &str, t: &str, by: &str, sub: &str, badge: &str| Item { id: id.into(), title: t.into(), by: by.into(), by_id: "UC1".into(), sub: sub.into(), badge: badge.into(), thumb: id.into(), ..Default::default() };
    let l = vec![
        v("a", "Nokia N9 in 2026: a phone that swiped before the others", "Old Phones, New Tricks", "514K views  ·  2 days ago", "9:37"),
        v("b", "Walking through Helsinki in the first snow", "Northern Streets", "88K views  ·  3 days ago", "1:12:04"),
        v("c", "How a kernel boots, step by step", "Small Computers", "41K views  ·  5 days ago", "24:10"),
        v("d", "Blue Hour (live session)", "Lena Moro", "1.2M views  ·  2 weeks ago", "3:34"),
        v("e", "Repairing a cracked AMOLED screen", "Old Phones, New Tricks", "230K views  ·  1 month ago", "18:22"),
        v("f", "Night radio, live", "Ticino Sound", "1.4K watching", "LIVE"),
    ];
    let g = ui.global::<PipeG>();
    with(|s| {
        s.db = Db::default();
        s.db.subs = ["Lena Moro", "Northern Streets", "Old Phones, New Tricks", "Small Computers"].iter().enumerate().map(|(k, n)| db::Sub { id: format!("UC{k}"), name: n.to_string(), avatar: String::new() }).collect();
        s.db.lists = vec![db::List { name: "Watch later".into(), v: l.iter().map(Vid::of).collect() }, db::List { name: "Music for the train".into(), v: l.iter().take(1).map(Vid::of).collect() }];
        s.db.seen = vec![db::Seen { v: Vid::of(&l[2]), at: now_secs() - 7200, pos: 800, len: 1450 }];
        s.feed = l.clone();
        s.feed_at = now_secs();
        for (k, i) in l.iter().enumerate() {
            let mut b = SharedPixelBuffer::<Rgb8Pixel>::new(192, 108);
            for (n, p) in b.make_mut_slice().iter_mut().enumerate() {
                let (x, y) = ((n % 192) as u32, (n / 192) as u32);
                *p = Rgb8Pixel { r: (40 + k as u32 * 30 + x / 3).min(255) as u8, g: (60 + y).min(255) as u8, b: (170 - k as u32 * 22 + y / 2).min(255) as u8 };
            }
            s.art.insert(i.thumb.clone(), Image::from_rgb8(b));
        }
    });
    push_settings(ui);
    g.set_active(false);
    g.set_sheet(0);
    match mode {
        "channels" => home_tab(ui, 1),
        "library" => home_tab(ui, 2),
        "search" => {
            home_tab(ui, 0);
            g.set_query("nokia n9".into());
            let mut x = View::new(Page::Search, "nokia n9", "");
            x.items = l.clone();
            x.items.insert(1, Item { kind: Kind::Channel, id: "UC2".into(), title: "Old Phones, New Tricks".into(), sub: "120K subscribers".into(), ..Default::default() });
            x.items.insert(3, Item { kind: Kind::Playlist, id: "PL".into(), title: "Swipe: the N9 story".into(), by: "Small Computers".into(), badge: "12 videos".into(), thumb: "c".into(), ..Default::default() });
            push(ui, x);
        }
        "settings" => {
            home_tab(ui, 0);
            push(ui, View::new(Page::Settings, "", "Settings"));
            // the longest row of sizes, the last one chosen
            g.set_best(1080);
            g.set_quality(1080);
        }
        "video" | "full" | "comments" | "menu" => {
            home_tab(ui, 0);
            let mut x = View::new(Page::Video, "a", "");
            x.items = l[1..].to_vec();
            with(|s| {
                s.details = yt::Details { title: l[0].title.clone(), by: l[0].by.clone(), by_id: "UC2".into(), by_sub: "120K subscribers".into(), views: "514,730 views".into(), date: "Dec 22, 2026".into(), likes: "12K".into(), about: "What is it like to use Nokia's last great idea today?\n\n0:00 Swipe\n2:10 The screen\n5:45 Fifteen years on".into(), ..Default::default() };
                s.now = Some(Playing { v: Vid::of(&l[0]), uid: 0, got: None, sound_only: false, picture: true, paused: false, loaded: false, tries: 0, saved: 0, from: 0, idle: 0, rest: None });
            });
            push(ui, x);
            show_details(ui);
            g.set_active(true);
            g.set_playing(true);
            g.set_loading(false);
            g.set_poster(with(|s| s.art["a"].clone()));
            g.set_now_title(l[0].title.clone().into());
            g.set_now_by(l[0].by.clone().into());
            g.set_pos("3:12".into());
            g.set_dur("9:37".into());
            g.set_progress(0.33);
            g.set_full(mode == "full");
            g.set_vtab(if mode == "comments" { 1 } else { 0 });
            let c = |w: &str, t: &str, l: &str| PipeComment { who: w.into(), when: "1 day ago".into(), text: t.into(), likes: l.into(), replies: "3".into() };
            g.set_comments(ModelRc::new(VecModel::from(vec![c("@swipefan", "Still the best looking phone I ever owned.", "412"), c("@meego", "The curved glass was ten years ahead. I kept mine in a drawer and it started at the first try.", "97")])));
            if mode == "menu" {
                menu(ui, Some(l[1].clone()));
            }
        }
        _ => {
            home_tab(ui, 0);
            g.set_active(true);
            g.set_playing(true);
            g.set_poster(with(|s| s.art["d"].clone()));
            g.set_now_title(l[3].title.clone().into());
            g.set_now_by(l[3].by.clone().into());
            g.set_progress(0.4);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_for_files() {
        assert_eq!(file_name("a/b: c?  \"d\""), "a b c d");
        assert_eq!(file_name("../../etc"), "etc");
        assert_eq!(file_name("///"), "video");
        assert!(file_name(&"щ".repeat(300)).len() <= 120);
    }

    #[test]
    fn times() {
        assert_eq!((mmss(65), mmss(3725)), ("1:05".into(), "1:02:05".into()));
        assert_eq!((ago(30), ago(7200), ago(86400 * 3)), ("1 minute ago".into(), "2 hours ago".into(), "3 days ago".into()));
    }
}
