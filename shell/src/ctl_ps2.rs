//! PlayStation 2: ARMSX2 with the interface of a phone, laid out as in the
//! emulator's own phone version. The games, the settings, its files and the
//! menu inside a game are drawn by the shell; the emulator starts straight in
//! the game and only draws that. While it runs it is told what to do over its
//! own local socket (PINE); while the menu is open it stands still.
//!
//! ps2_lib: the files. ps2_set: the settings. ps2_pad: a real controller.

use crate::i18n::{tr, trf};
use crate::ps2_lib::{self as lib, Game, Known, Save, Sort};
use crate::ps2_pad::Nav;
use crate::ps2_set::{self as set, ini_get, ini_set, item, Group, Kind, Row, Setting, View, GROUPS, TABS};
use crate::{AppWindow, Ps2, Ps2Game, Ps2Row, Shell};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Sender};
use std::time::{Duration, SystemTime};

pub const ID: &str = "linux.armsx2-cheip";
/// Places to save in a game
const SLOTS: i32 = 10;
/// Pictures of boxes kept in memory
const COVERS: usize = 80;
/// The keys the emulator is told with what its socket cannot say
const KEYS: [(&str, &str, u32); 4] =
    [("ToggleTurbo", "Keyboard/F5", 63), ("ToggleSlowMotion", "Keyboard/F6", 64), ("Screenshot", "Keyboard/F8", 66), ("OpenPauseMenu", "Keyboard/Escape", 1)];

#[derive(Clone, Debug, PartialEq)]
enum Page {
    Library,
    Settings,
    Manage,
    GameSettings(PathBuf),
    Bios,
    Cards,
    Saves,
    States(PathBuf),
    CheatGames,
    Cheats(PathBuf),
}

/// What the sheet from below shows
#[derive(Clone, Debug, PartialEq)]
enum Sheet {
    More,
    Game(PathBuf),
    /// the choices of a setting
    Pick(&'static Setting),
    Card(u8),
    State(PathBuf, PathBuf),
    Ask(Ask),
}

/// What is asked about before it is done
#[derive(Clone, Debug, PartialEq)]
enum Ask {
    Reset(Option<Group>),
    Overwrite(i32),
    Load(i32),
    Quit,
    Restart,
    Delete(PathBuf),
}

impl PartialEq for Setting {
    fn eq(&self, o: &Setting) -> bool {
        self.id == o.id
    }
}

impl std::fmt::Debug for Setting {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.id)
    }
}

struct State {
    games: Vec<Game>,
    bios: Vec<PathBuf>,
    /// cheat files lying in the storage
    pnach: Vec<PathBuf>,
    known: HashMap<PathBuf, Known>,
    /// a number for each game that stays the same
    ids: HashMap<PathBuf, i32>,
    /// the game to start: its place in the storage and a saved slot
    next: Option<(PathBuf, Option<i32>)>,
    /// the game that runs, and whether it is started again when it ends
    now: Option<Game>,
    again: bool,
    turbo: bool,
    slow: bool,
    /// changes the emulator has not been told yet
    pending: Vec<(String, String, String)>,
    pages: Vec<Page>,
    group: usize,
    menu_tab: usize,
    scope_game: bool,
    query: String,
    sheet: Option<Sheet>,
    /// the pages' choices, kept in the preferences
    prefs: HashMap<&'static str, String>,
    /// decoded pictures of boxes by game, the last used at the end
    covers: Vec<(PathBuf, Image)>,
    wanted: HashSet<PathBuf>,
    /// pictures of saved places, by file and time
    shots: HashMap<(PathBuf, SystemTime), Option<Image>>,
    shown: Rc<VecModel<Ps2Game>>,
    recent: Rc<VecModel<Ps2Game>>,
    rows: Rc<VecModel<Ps2Row>>,
    sheet_rows: Rc<VecModel<Ps2Row>>,
}

impl Default for State {
    fn default() -> State {
        State {
            games: Vec::new(),
            bios: Vec::new(),
            pnach: Vec::new(),
            known: HashMap::new(),
            ids: HashMap::new(),
            next: None,
            now: None,
            again: false,
            turbo: false,
            slow: false,
            pending: Vec::new(),
            pages: vec![Page::Library],
            group: 1,
            menu_tab: 0,
            scope_game: true,
            query: String::new(),
            sheet: None,
            prefs: HashMap::new(),
            covers: Vec::new(),
            wanted: HashSet::new(),
            shots: HashMap::new(),
            shown: Rc::default(),
            recent: Rc::default(),
            rows: Rc::default(),
            sheet_rows: Rc::default(),
        }
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static LOADER: RefCell<Option<Sender<Job>>> = const { RefCell::new(None) };
}

/// Short looks at the state: never held while the interface is called
fn st<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

// ---- where things are ----

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/home/cheip".into())
}

/// The home the emulator sees: its own, with the user's folders in it
fn own_home() -> PathBuf {
    home().join(".local/share/cheip-apps").join(ID)
}

/// The emulator's own folder
fn data() -> PathBuf {
    own_home().join(".config/ARMSX2")
}

/// Its settings file
fn ini() -> PathBuf {
    data().join("inis/PCSX2.ini")
}

/// Inside the emulator's own system the storage is /home
fn inside(p: &Path) -> String {
    Path::new("/home").join(p.strip_prefix(home()).unwrap_or(p)).to_string_lossy().to_string()
}

/// The way back: where a folder from its settings really is
fn outside(p: &str) -> PathBuf {
    match p.strip_prefix("/home/") {
        Some(r) if r.starts_with('.') => own_home().join(r),
        Some(r) => home().join(r),
        None => data().join(p),
    }
}

/// One of the emulator's folders
fn folder(base: &str, key: &str, usual: &str) -> PathBuf {
    outside(&ini_get(base, "Folders", key).filter(|v| !v.is_empty()).unwrap_or_else(|| usual.into()))
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

// ---- the settings files ----

/// What a first start needs: no wizard for a mouse, the controller's buttons
fn first_settings() -> String {
    let mut t = String::from(
        "[UI]\nSettingsVersion = 1\nSetupWizardIncomplete = false\n\n[InputSources]\nKeyboard = true\nMouse = true\nSDL = true\nSDLControllerEnhancedMode = false\n\n\
         [Hotkeys]\nOpenPauseMenu = Keyboard/Escape\n\n[Pad1]\nType = DualShock2\n",
    );
    for (k, v) in [
        ("Up", "DPadUp"),
        ("Right", "DPadRight"),
        ("Down", "DPadDown"),
        ("Left", "DPadLeft"),
        ("Triangle", "FaceNorth"),
        ("Circle", "FaceEast"),
        ("Cross", "FaceSouth"),
        ("Square", "FaceWest"),
        ("Select", "Back"),
        ("Start", "Start"),
        ("L1", "LeftShoulder"),
        ("L2", "+LeftTrigger"),
        ("R1", "RightShoulder"),
        ("R2", "+RightTrigger"),
        ("L3", "LeftStick"),
        ("R3", "RightStick"),
        ("LUp", "-LeftY"),
        ("LRight", "+LeftX"),
        ("LDown", "+LeftY"),
        ("LLeft", "-LeftX"),
        ("RUp", "-RightY"),
        ("RRight", "+RightX"),
        ("RDown", "+RightY"),
        ("RLeft", "-RightX"),
    ] {
        t += &format!("{k} = SDL-0/{v}\n");
    }
    t
}

fn read_ini() -> String {
    std::fs::read_to_string(ini()).ok().filter(|t| ini_get(t, "UI", "SettingsVersion").is_some()).unwrap_or_else(first_settings)
}

fn write(p: &Path, text: &str) {
    if let Err(e) = set::write_whole(p, text) {
        eprintln!("ps2: settings not saved: {e}");
        crate::controller::toast_any("The settings could not be saved");
    }
}

/// The settings for all games changed; nothing is written for nothing
fn edit(f: impl FnOnce(&str) -> String) {
    let old = read_ini();
    let t = f(&old);
    if t != old || !ini().exists() {
        write(&ini(), &t);
    }
}

/// The settings for all games, with what the running emulator will be told
fn base() -> String {
    st(|s| s.pending.iter().fold(read_ini(), |t, (sec, k, v)| ini_set(&t, sec, k, v)))
}

/// The file with a game's own settings. None: its number is not known yet
fn game_ini(g: &Game) -> Option<PathBuf> {
    let crc = st(|s| s.known.get(&g.path).map_or(0, |k| k.crc));
    if g.serial.is_empty() || crc == 0 {
        return None;
    }
    let dir = folder(&read_ini(), "GameSettings", "gamesettings");
    let (new, old) = (dir.join(format!("{}_{crc:08X}.ini", g.serial)), dir.join(format!("{crc:08X}.ini")));
    Some(if !new.exists() && old.exists() { old } else { new })
}

fn game_text(g: &Game) -> String {
    game_ini(g).and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default()
}

fn edit_game(g: &Game, f: impl FnOnce(&str) -> String) {
    let Some(p) = game_ini(g) else { return };
    let old = std::fs::read_to_string(&p).unwrap_or_default();
    let t = f(&old);
    if t != old {
        write(&p, &t);
    }
}

// ---- the preferences of these pages ----

const PREFS: [&str; 8] = ["ps2:list", "ps2:names", "ps2:size", "ps2:sort", "ps2:covers", "ps2:hidden", "ps2:all", "ps2:since"];

/// Read once the preferences are free: they are held while an app opens
fn load_prefs() {
    let Some(shared) = crate::controller::shared() else { return };
    let Ok(s) = shared.try_borrow() else { return };
    let m = PREFS.iter().filter_map(|k| Some((*k, s.store.data.prefs.get(*k)?.clone()))).collect();
    st(|x| x.prefs = m);
}

fn pref(k: &str) -> String {
    st(|s| s.prefs.get(k).cloned().unwrap_or_default())
}

fn keep(k: &'static str, v: String) {
    st(|s| s.prefs.insert(k, v.clone()));
    crate::controller::remember(k, v);
}

fn hidden() -> HashSet<PathBuf> {
    pref("ps2:hidden").lines().map(PathBuf::from).collect()
}

fn sort() -> Sort {
    match pref("ps2:sort").as_str() {
        "recent" => Sort::Recent,
        "played" => Sort::Played,
        "region" => Sort::Region,
        _ => Sort::Title,
    }
}

const SORTS: [(&str, Sort); 4] = [("title", Sort::Title), ("recent", Sort::Recent), ("played", Sort::Played), ("region", Sort::Region)];

fn sort_name(s: Sort) -> String {
    match s {
        Sort::Title => tr("By name"),
        Sort::Recent => tr("Last played first"),
        Sort::Played => tr("Most played first"),
        Sort::Region => tr("By region"),
    }
}

// ---- looking for games ----

fn walk(dir: &Path, deep: u8, each: &mut dyn FnMut(PathBuf, &std::fs::Metadata)) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (p, Ok(m)) = (e.path(), std::fs::metadata(e.path())) else { continue };
        if e.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if m.is_dir() && deep > 0 {
            walk(&p, deep - 1, each);
        } else if m.is_file() {
            each(p, &m);
        }
    }
}

struct Found {
    games: Vec<Game>,
    bios: Vec<PathBuf>,
    pnach: Vec<PathBuf>,
    known: HashMap<PathBuf, Known>,
}

fn known_file() -> PathBuf {
    crate::store::Store::data_dir().join("ps2-games.txt")
}

fn save_known(k: &HashMap<PathBuf, Known>) {
    if let Err(e) = set::write_whole(&known_file(), &lib::known_text(k)) {
        eprintln!("ps2: the list of games was not saved: {e}");
    }
}

/// The games and the system files (BIOS) in the storage. Slow: on a thread.
/// A disc is only opened when its file is new or changed
fn scan() -> Found {
    let old = std::fs::read_to_string(known_file()).map(|t| lib::known_from(&t)).unwrap_or_default();
    let (mut games, mut bios, mut pnach, mut known) = (Vec::new(), Vec::<PathBuf>::new(), Vec::new(), HashMap::new());
    let base = read_ini();
    let covers = folder(&base, "Covers", "covers");
    let saves = lib::all_saves(&folder(&base, "Savestates", "sstates"));
    let times = std::fs::read_to_string(data().join("inis/playtime.dat")).map(|t| lib::playtimes(&t)).unwrap_or_default();
    for d in crate::ctl_wl::user_folders(&home()) {
        walk(&d, 3, &mut |p, m| {
            let name = name_of(&p);
            let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            let size = m.len();
            match ext.as_str() {
                // a BIOS is 4 MB (8 MB on the late models)
                "bin" if size == 4 << 20 || size == 8 << 20 => {
                    if !bios.iter().any(|b| b.file_name() == p.file_name()) {
                        bios.push(p);
                    }
                    return;
                }
                "pnach" => {
                    pnach.push(p);
                    return;
                }
                "iso" | "iso9660" | "chd" | "zso" => {}
                _ => return,
            }
            let time = m.modified().map(lib::secs).unwrap_or(0);
            let mut k = old.get(&p).filter(|k| k.size == size && k.time == time).cloned().unwrap_or(Known { size, time, ..Known::default() });
            // packed images: what is inside shows only when they start
            if ext.starts_with("iso") && k.serial.is_empty() {
                let Some(s) = lib::disc_serial(&p) else { return };
                k.serial = s;
                k.crc = lib::disc_crc(&p).unwrap_or(0);
            }
            let (title, region) = lib::title_of(&name);
            let (played, last) = times.get(&k.serial).copied().unwrap_or_default();
            games.push(Game {
                region: if region.is_empty() { lib::region_of(&k.serial) } else { region },
                cover: lib::cover_of(&p, &k.serial, &title, &covers),
                saves: saves.get(&k.serial).cloned().unwrap_or_default(),
                last: last.max(k.last),
                serial: k.serial.clone(),
                path: p.clone(),
                title,
                size,
                played,
            });
            known.insert(p, k);
        });
    }
    // the one in use may lie in the emulator's own folder
    let own = folder(&base, "Bios", "bios").join(ini_get(&base, "Filenames", "BIOS").unwrap_or_default());
    if own.is_file() && !bios.iter().any(|b| b.file_name() == own.file_name()) {
        bios.push(own);
    }
    bios.sort();
    pnach.sort();
    if known != old {
        save_known(&known);
    }
    Found { games, bios, pnach, known }
}

/// Look for games again; the page keeps what it shows until the answer
fn refresh(ui: &AppWindow) {
    let g = ui.global::<Ps2>();
    if g.get_loading() {
        return;
    }
    g.set_loading(true);
    std::thread::spawn(|| {
        let f = scan();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = crate::controller::ui_handle() else { return };
            ui.global::<Ps2>().set_loading(false);
            found(&ui, f);
        });
    });
}

fn found(ui: &AppWindow, f: Found) {
    st(|s| {
        s.games = f.games;
        s.bios = f.bios;
        s.pnach = f.pnach;
        s.known = f.known;
        for g in &s.games {
            let n = s.ids.len() as i32;
            s.ids.entry(g.path.clone()).or_insert(n);
        }
    });
    // the BIOS: the one chosen before, else the first there is
    let chosen = ini_get(&read_ini(), "Filenames", "BIOS").unwrap_or_default();
    let bios = st(|s| s.bios.iter().find(|p| name_of(p) == chosen).or(s.bios.first()).cloned());
    if let Some(p) = bios {
        use_bios(&p);
    }
    render(ui);
    // covers the cards already asked for
    let again: Vec<Game> = st(|s| s.games.iter().filter(|g| s.wanted.contains(&g.path)).cloned().collect());
    again.iter().for_each(ask_cover);
}

fn use_bios(p: &Path) {
    let Some(dir) = p.parent() else { return };
    let own = dir.strip_prefix(own_home()).ok().map(|r| Path::new("/home").join(r).to_string_lossy().to_string());
    edit(|t| ini_set(&ini_set(t, "Folders", "Bios", &own.unwrap_or_else(|| inside(dir))), "Filenames", "BIOS", &name_of(p)));
}

// ---- pictures ----

struct Job {
    game: PathBuf,
    cover: Option<PathBuf>,
    /// the number of the disc, when its picture may be fetched
    fetch: Option<String>,
    dir: PathBuf,
}

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

fn small(i: image::DynamicImage, w: u32, h: u32) -> Pixels {
    let i = i.thumbnail(w, h).to_rgba8();
    Pixels::clone_from_slice(i.as_raw(), i.width(), i.height())
}

fn decode(p: &Path) -> Option<Pixels> {
    let i = image::ImageReader::open(p).ok()?.with_guessed_format().ok()?.decode().ok()?;
    Some(small(i, 320, 448))
}

/// The front of a box from the collection ARMSX2 uses too. The address holds
/// the number of the disc and nothing else about the user
fn fetch_cover(serial: &str, dir: &Path) -> Option<PathBuf> {
    let url = format!("https://raw.githubusercontent.com/xlenore/ps2-covers/main/covers/default/{serial}.jpg");
    let r = ureq::get(&url).set("User-Agent", "CheipOS (covers)").timeout(Duration::from_secs(20)).call().ok()?;
    let mut b = Vec::new();
    r.into_reader().take(4 << 20).read_to_end(&mut b).ok()?;
    image::load_from_memory(&b).ok()?;
    let to = dir.join(format!("{serial}.jpg"));
    let half = dir.join(format!("{serial}.part"));
    std::fs::create_dir_all(dir).ok()?;
    std::fs::write(&half, &b).and_then(|_| std::fs::rename(&half, &to)).ok()?;
    Some(to)
}

fn got_cover(game: PathBuf, cover: PathBuf) {
    let Some(px) = decode(&cover) else { return };
    let _ = slint::invoke_from_event_loop(move || {
        let img = Image::from_rgba8(px);
        st(|s| {
            s.wanted.remove(&game);
            if let Some(g) = s.games.iter_mut().find(|g| g.path == game) {
                g.cover = Some(cover);
            }
            s.covers.retain(|(p, _)| *p != game);
            s.covers.push((game.clone(), img));
        });
        paint(&game);
        // the picture not looked at for longest goes
        let old = st(|s| (s.covers.len() > COVERS).then(|| s.covers.remove(0).0));
        old.iter().for_each(|p| paint(p));
    });
}

/// The cards of a game get (or lose) its picture
fn paint(game: &Path) {
    let Some((id, img, lists)) = st(|s| {
        let img = s.covers.iter().find(|(p, _)| p == game).map(|(_, i)| i.clone());
        Some((*s.ids.get(game)?, img, [s.shown.clone(), s.recent.clone()]))
    }) else {
        return;
    };
    for m in lists {
        for n in 0..m.row_count() {
            if let Some(mut r) = m.row_data(n).filter(|r| r.id == id) {
                r.has_cover = img.is_some();
                r.cover = img.clone().unwrap_or_default();
                m.set_row_data(n, r);
            }
        }
    }
}

fn ask_cover(g: &Game) {
    let fetch = (pref("ps2:covers") == "1" && lib::plain_serial(&g.serial) && crate::perms::allowed(ID, "net")).then(|| g.serial.clone());
    if g.cover.is_none() && fetch.is_none() {
        return;
    }
    let job = Job { game: g.path.clone(), cover: g.cover.clone(), fetch, dir: folder(&read_ini(), "Covers", "covers") };
    LOADER.with(|l| {
        let mut l = l.borrow_mut();
        let tx = l.get_or_insert_with(|| {
            let (tx, rx) = channel::<Job>();
            let (net, from) = channel::<Job>();
            // a slow network does not hold up the pictures that are here
            std::thread::spawn(move || {
                let mut tried = HashSet::new();
                for j in from {
                    let Some(serial) = j.fetch.filter(|s| tried.insert(s.clone())) else { continue };
                    if let Some(p) = fetch_cover(&serial, &j.dir) {
                        got_cover(j.game, p);
                    }
                }
            });
            std::thread::spawn(move || {
                for j in rx {
                    match j.cover.clone().filter(|p| p.is_file()) {
                        Some(p) => got_cover(j.game, p),
                        None => {
                            let _ = net.send(j);
                        }
                    }
                }
            });
            tx
        });
        let _ = tx.send(job);
    });
}

/// A card comes near the screen
fn want(id: i32) {
    let g = st(|s| {
        let path = s.ids.iter().find(|(_, n)| **n == id).map(|(p, _)| p.clone())?;
        if let Some(n) = s.covers.iter().position(|(p, _)| *p == path) {
            let c = s.covers.remove(n);
            s.covers.push(c);
            return None;
        }
        if !s.wanted.insert(path.clone()) {
            return None;
        }
        s.games.iter().find(|g| g.path == path).cloned()
    });
    if let Some(g) = g {
        ask_cover(&g);
    }
}

/// The picture inside a saved place (it is a zip)
fn shot_of(p: &Path) -> Option<Pixels> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(p).ok()?).ok()?;
    let mut b = Vec::new();
    z.by_name("Screenshot.png").ok()?.take(16 << 20).read_to_end(&mut b).ok()?;
    Some(small(image::load_from_memory(&b).ok()?, 340, 256))
}

/// The pictures of these saves, read on a thread; the rows are drawn again
/// when they are there
fn want_shots(saves: &[Save]) {
    let new: Vec<(PathBuf, SystemTime)> = st(|s| {
        let v: Vec<_> = saves.iter().map(|x| (x.path.clone(), x.at)).filter(|k| !s.shots.contains_key(k)).collect();
        if !v.is_empty() && s.shots.len() > 40 {
            s.shots.clear();
        }
        v.iter().for_each(|k| {
            s.shots.insert(k.clone(), None);
        });
        v
    });
    if new.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let v: Vec<_> = new.into_iter().filter_map(|k| shot_of(&k.0).map(|px| (k, px))).collect();
        let _ = slint::invoke_from_event_loop(move || {
            st(|s| v.into_iter().for_each(|(k, px)| drop(s.shots.insert(k, Some(Image::from_rgba8(px))))));
            if let Some(ui) = crate::controller::ui_handle() {
                render(&ui);
            }
        });
    });
}

// ---- the running emulator ----

/// One command to the emulator, its answer without the length and the status
fn pine(body: &[u8]) -> std::io::Result<Vec<u8>> {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/run/user/10000".into());
    let mut s = std::os::unix::net::UnixStream::connect(format!("{dir}/pcsx2.sock"))?;
    s.set_read_timeout(Some(Duration::from_secs(4)))?;
    s.set_write_timeout(Some(Duration::from_secs(4)))?;
    s.write_all(&[&(body.len() as u32 + 4).to_le_bytes(), body].concat())?;
    let mut n = [0; 4];
    s.read_exact(&mut n)?;
    let mut a = vec![0; (u32::from_le_bytes(n) as usize).saturating_sub(4).min(450_000)];
    s.read_exact(&mut a)?;
    match a.first() {
        Some(0) => Ok(a.split_off(1)),
        _ => Err(std::io::Error::other("refused")),
    }
}

fn pine_set(section: &str, key: &str, value: &str) -> std::io::Result<Vec<u8>> {
    let mut b = vec![0x12];
    for s in [section, key, value] {
        b.extend((s.len() as u32).to_le_bytes());
        b.extend(s.as_bytes());
    }
    pine(&b)
}

/// The answer to "how is the game" (0 runs, 1 waits, 2 none): none any more
fn over(a: std::io::Result<Vec<u8>>) -> bool {
    a.is_ok_and(|a| a.first() == Some(&2))
}

/// A text in an answer: its length, then the text with a zero at its end
fn pine_text(a: &[u8]) -> String {
    String::from_utf8_lossy(a.get(4..).unwrap_or_default()).trim_end_matches('\0').trim().to_string()
}

/// Tells the emulator what was changed while it stood still. What it did not
/// take stays, and is written for it when it is closed
fn tell(list: Vec<(String, String, String)>) -> std::io::Result<()> {
    for c in list {
        pine_set(&c.0, &c.1, &c.2)?;
        let _ = slint::invoke_from_event_loop(move || st(|s| s.pending.retain(|x| *x != c)));
    }
    Ok(())
}

/// The game goes on, and the emulator is told and asked something meanwhile
fn ask(ui: &AppWindow, done: &'static str, work: impl FnOnce() -> std::io::Result<()> + Send + 'static) {
    menu(ui, false);
    let list = st(|s| s.pending.clone());
    std::thread::spawn(move || match tell(list).and_then(|_| work()) {
        Ok(_) => {
            if !done.is_empty() {
                crate::controller::toast_any(done);
            }
        }
        Err(e) => {
            eprintln!("ps2: the emulator did not answer: {e}");
            crate::controller::toast_any("The emulator did not answer");
        }
    });
}

/// Back to the game with everything changed
fn resume(ui: &AppWindow) {
    if st(|s| s.pending.is_empty()) {
        menu(ui, false);
    } else {
        ask(ui, "", || Ok(()));
    }
}

/// Back to the game, and one of its keys pressed when it runs again
fn press(ui: &AppWindow, name: &str) {
    let Some(code) = KEYS.iter().find(|k| k.0 == name).map(|k| k.2) else { return };
    resume(ui);
    slint::Timer::single_shot(Duration::from_millis(350), move || crate::ctl_wl::press(code));
}

/// A packed disc says what it is only while it runs: asked a few times after
/// its start, and remembered
fn learn(path: PathBuf) {
    std::thread::spawn(move || {
        for wait in [6, 6, 12, 24, 48] {
            std::thread::sleep(Duration::from_secs(wait));
            let (Ok(serial), Ok(crc)) = (pine(&[0x0c]), pine(&[0x0d])) else { continue };
            let (serial, crc) = (pine_text(&serial), u32::from_str_radix(&pine_text(&crc), 16).unwrap_or(0));
            if !lib::plain_serial(&serial) || crc == 0 {
                continue;
            }
            let _ = slint::invoke_from_event_loop(move || {
                let known = st(|s| {
                    // (another game was started meanwhile)
                    if s.now.as_ref().is_none_or(|g| g.path != path) {
                        return None;
                    }
                    let k = s.known.get_mut(&path)?;
                    (k.serial, k.crc) = (serial.clone(), crc);
                    if let Some(g) = &mut s.now {
                        g.serial = serial;
                    }
                    Some(s.known.clone())
                });
                if let Some(k) = known {
                    std::thread::spawn(move || save_known(&k));
                }
            });
            return;
        }
    });
}

/// ARMSX2 is opened. True: the games page is shown instead of the program
pub fn takes(ui: &AppWindow, app: &str) -> bool {
    if app != ID || st(|s| s.next.is_some()) || crate::ctl_wl::app_pids().iter().any(|(a, _)| a == ID) {
        if app == ID {
            // back to a game left with its menu open: it goes on
            ui.global::<Ps2>().set_menu(false);
        }
        return false;
    }
    library(ui);
    true
}

fn library(ui: &AppWindow) {
    let (g, p) = (ui.global::<Shell>(), ui.global::<Ps2>());
    g.set_wl_app(false);
    g.set_wl_full(false);
    g.set_wl_has_frame(false);
    g.set_pad_able(false);
    g.set_pad_on(false);
    p.set_playing(false);
    p.set_menu(false);
    // what the emulator could not be told any more
    let left = st(|s| {
        s.now = None;
        s.sheet = None;
        std::mem::take(&mut s.pending)
    });
    if !left.is_empty() {
        edit(|t| left.iter().fold(t.to_string(), |t, (sec, k, v)| ini_set(&t, sec, k, v)));
    }
    // a moment later: the preferences are held while an app opens
    slint::Timer::single_shot(Duration::ZERO, || {
        load_prefs();
        let Some(ui) = crate::controller::ui_handle() else { return };
        go(&ui, vec![Page::Library]);
        refresh(&ui);
    });
}

/// What the program is started with: the chosen game
pub fn args(app: &str) -> Vec<String> {
    if app != ID {
        return Vec::new();
    }
    let Some((p, slot)) = st(|s| s.next.take()) else { return Vec::new() };
    let mut v = vec!["--play".to_string(), inside(&p)];
    v.extend(slot.map(|s| s.to_string()));
    v
}

/// The program is over. True: back to the games, not to the home
pub fn ended(ui: &AppWindow) -> bool {
    let g = ui.global::<Shell>();
    if g.get_app_id().as_str() != ID || !ui.global::<Ps2>().get_playing() {
        return false;
    }
    let again = st(|s| if std::mem::take(&mut s.again) { s.now.clone() } else { None });
    library(ui);
    if let Some(game) = again {
        // the old one is quite gone first
        slint::Timer::single_shot(Duration::from_millis(600), move || {
            if let Some(ui) = crate::controller::ui_handle() {
                play(&ui, &game, None);
            }
        });
    }
    true
}

/// A game runs on the screen
pub fn playing(ui: &AppWindow) -> bool {
    let g = ui.global::<Shell>();
    g.get_app_open() && g.get_wl_app() && g.get_app_id().as_str() == ID && ui.global::<Ps2>().get_playing()
}

/// The game stands still behind its open menu: it is not woken
pub fn waits(app: &str) -> bool {
    app == ID && crate::controller::ui_handle().is_some_and(|ui| ui.global::<Ps2>().get_menu())
}

/// The menu inside a game: it waits behind it
pub fn menu(ui: &AppWindow, open: bool) {
    let p = ui.global::<Ps2>();
    if !playing(ui) || p.get_menu() == open {
        return;
    }
    st(|s| s.sheet = None);
    p.set_sheet(false);
    p.set_peek(false);
    if open {
        st(|s| s.menu_tab = 0);
        now_saves();
        p.set_cur(0);
    }
    p.set_menu(open);
    if open {
        render(ui);
    }
    crate::ctl_wl::pause_app(ID, open);
}

/// The saves of the running game as they are now
fn now_saves() {
    let dir = folder(&read_ini(), "Savestates", "sstates");
    let mut all = lib::all_saves(&dir);
    st(|s| {
        if let Some(g) = &mut s.now {
            g.saves = all.remove(&g.serial).unwrap_or_default();
        }
    });
}

fn play(ui: &AppWindow, game: &Game, slot: Option<i32>) {
    let p = ui.global::<Ps2>();
    if st(|s| s.bios.is_empty()) {
        crate::controller::toast(ui, "Add the BIOS of your PS2 first");
        return;
    }
    // the socket and the keys the menu speaks with, whatever the file said
    edit(|t| {
        let t = ini_set(t, "EmuCore", "EnablePINE", "true");
        // the middle button opens our menu: the emulator, stopped behind it,
        // would find the press when it goes on, and open its own menu too
        let t = lib::ini_list_set(&t, "Hotkeys", "OpenPauseMenu", "SDL-0/Guide", false);
        // the start script sets SDL up for the phone's sound; the emulator's
        // first choice looks for a PulseAudio, which is not there
        let t = if ini_get(&t, "SPU2/Output", "Backend").is_none() { ini_set(&t, "SPU2/Output", "Backend", "SDL") } else { t };
        KEYS.iter().fold(t, |t, (name, key, _)| lib::ini_list_set(&t, "Hotkeys", name, key, true))
    });
    let now = lib::secs(SystemTime::now());
    let unknown = st(|s| {
        s.next = Some((game.path.clone(), slot));
        s.now = Some(game.clone());
        (s.turbo, s.slow, s.sheet) = (false, false, None);
        s.known.get_mut(&game.path).map(|k| k.last = now);
        let k = s.known.clone();
        std::thread::spawn(move || save_known(&k));
        s.known.get(&game.path).is_none_or(|k| k.crc == 0)
    });
    p.set_sheet(false);
    p.set_playing(true);
    if unknown {
        learn(game.path.clone());
    }
    crate::ctl_wl::open(ui, ID, false);
}

/// Asked to end, it saves its memory cards; it is closed if it takes too long
fn quit(ui: &AppWindow, save: bool) {
    let dir = folder(&read_ini(), "Savestates", "sstates");
    let serial = st(|s| s.now.as_ref().map(|g| g.serial.clone()).unwrap_or_default());
    let list = st(|s| s.pending.clone());
    // (a restarted game is another process)
    let pids = || crate::ctl_wl::app_pids().into_iter().filter(|(a, _)| a == ID).collect::<Vec<_>>();
    menu(ui, false);
    std::thread::spawn(move || {
        if let Err(e) = tell(list) {
            eprintln!("ps2: the emulator did not take the settings: {e}");
        }
        // a packed disc closed before its number was learnt: asked now
        let serial = if serial.is_empty() { pine(&[0x0c]).map(|a| pine_text(&a)).unwrap_or_default() } else { serial };
        if save && !save_first(&dir, &serial) {
            // nothing is closed that was not saved
            let _ = slint::invoke_from_event_loop(|| st(|s| s.again = false));
            crate::controller::toast_any("The game could not be saved. It stays open");
            return;
        }
        let _ = slint::invoke_from_event_loop(move || {
            let old = pids();
            crate::ctl_wl::ask_to_quit(ID);
            // The game is over in half a second, saved and all, but the
            // emulator then stands before a question about its lost window:
            // ended once it says that no game runs, or after 8 s
            std::thread::spawn(move || {
                let from = std::time::Instant::now();
                while from.elapsed() < Duration::from_secs(8) && pids() == old {
                    std::thread::sleep(Duration::from_millis(400));
                    if from.elapsed() > Duration::from_secs(1) && over(pine(&[0x0f])) {
                        std::thread::sleep(Duration::from_millis(1200));
                        break;
                    }
                }
                let _ = slint::invoke_from_event_loop(move || {
                    if !old.is_empty() && pids() == old {
                        eprintln!("ps2: the emulator did not end by itself");
                        crate::ctl_wl::kill_app(ID);
                    }
                });
            });
        });
    });
}

/// Saved in the place kept for closing; true when the file is whole
fn save_first(dir: &Path, serial: &str) -> bool {
    let look = || lib::all_saves(dir).remove(serial).unwrap_or_default().into_iter().find(|s| s.slot == 0).map(|s| (s.at, std::fs::metadata(&s.path).map_or(0, |m| m.len())));
    let before = look();
    if pine(&[0x09, 0]).is_err() {
        return false;
    }
    let mut last = None;
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(500));
        let now = look();
        // new, and no longer growing
        if now.is_some() && now != before && now == last && now.is_some_and(|n| n.1 > 0) {
            return true;
        }
        last = now;
    }
    false
}

/// The emulator's picture of the game, copied to where Files and Gallery look
fn photo(ui: &AppWindow) {
    let dir = folder(&read_ini(), "Snapshots", "snaps");
    let files = |d: &Path| -> HashSet<PathBuf> {
        let mut v = HashSet::new();
        walk(d, 2, &mut |p, _| {
            v.insert(p);
        });
        v
    };
    press(ui, "Screenshot");
    std::thread::spawn(move || {
        let old = files(&dir);
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(500));
            if let Some(p) = files(&dir).difference(&old).find(|p| p.extension().is_some_and(|e| ["png", "jpg", "webp"].iter().any(|x| e == *x))) {
                // (still being written)
                std::thread::sleep(Duration::from_millis(700));
                let to = home().join("Pictures/PlayStation 2");
                let to_file = to.join(name_of(p));
                let ok = std::fs::create_dir_all(&to).is_ok() && !to_file.exists() && std::fs::copy(p, to_file).is_ok();
                crate::controller::toast_any(if ok { "Saved in Pictures, PlayStation 2" } else { "Couldn't save the picture" });
                return;
            }
        }
        crate::controller::toast_any("Couldn't save the picture");
    });
}

// ---- drawing ----

/// New rows into a list that is on the screen: what stayed keeps its place,
/// so nothing jumps and a switch slides
fn put<T: Clone + PartialEq + 'static>(m: &VecModel<T>, new: Vec<T>, same: impl Fn(&T, &T) -> bool) {
    let old: Vec<T> = m.iter().collect();
    let front = old.iter().zip(&new).take_while(|(a, b)| same(a, b)).count();
    let back = old[front..].iter().rev().zip(new[front..].iter().rev()).take_while(|(a, b)| same(a, b)).count();
    for _ in front..old.len() - back {
        m.remove(front);
    }
    let end = new.len() - back;
    for (n, r) in new.into_iter().enumerate() {
        if (front..end).contains(&n) {
            m.insert(n, r);
        } else if m.row_data(n).is_some_and(|o| o != r) {
            m.set_row_data(n, r);
        }
    }
}

type Shot = Option<Image>;

fn put_rows(m: &VecModel<Ps2Row>, rows: Vec<(Row, Shot)>) {
    let old: HashMap<SharedString, ModelRc<SharedString>> = m.iter().map(|r| (r.id, r.options)).collect();
    let rows = rows
        .into_iter()
        .map(|(r, shot)| {
            let options: Vec<SharedString> = r.options.iter().map(SharedString::from).collect();
            // the same choices stay the same list: their buttons are not made anew
            let options = match old.get(r.id.as_str()).filter(|o| o.iter().eq(options.iter().cloned())) {
                Some(o) => o.clone(),
                None => ModelRc::new(VecModel::from(options)),
            };
            Ps2Row {
                kind: r.kind,
                id: r.id.into(),
                icon: r.icon.into(),
                title: r.title.into(),
                sub: r.sub.into(),
                value: r.value.into(),
                on: r.on,
                sel: r.sel,
                pos: r.pos,
                options,
                mark: r.mark,
                danger: r.danger,
                has_picture: shot.is_some(),
                picture: shot.unwrap_or_default(),
            }
        })
        .collect();
    put(m, rows, |a, b| a.kind == b.kind && a.id == b.id && a.icon == b.icon && a.has_picture == b.has_picture && (!a.id.is_empty() || a.title == b.title));
}

fn when(t: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(t).format("%d/%m  %H:%M").to_string()
}

fn when_secs(t: u64) -> String {
    when(SystemTime::UNIX_EPOCH + Duration::from_secs(t))
}

fn dots(v: &[&str]) -> String {
    v.iter().filter(|t| !t.is_empty()).copied().collect::<Vec<_>>().join("  ·  ")
}

fn card(s: &State, g: &Game) -> Ps2Game {
    let img = s.covers.iter().find(|(p, _)| *p == g.path).map(|(_, i)| i.clone());
    Ps2Game {
        id: s.ids.get(&g.path).copied().unwrap_or(-1),
        title: g.title.as_str().into(),
        sub: dots(&[&tr(g.region), &g.serial, &crate::files::human_size(g.size)]).into(),
        serial: g.serial.as_str().into(),
        region: g.region.into(),
        played: dots(&[&lib::played(g.played), &if g.last > 0 { when_secs(g.last) } else { String::new() }]).into(),
        saved: g.saves.first().map(|s| when(s.at)).unwrap_or_default().into(),
        letter: g.title.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
        has_cover: img.is_some(),
        cover: img.unwrap_or_default(),
    }
}

fn show_library(ui: &AppWindow) {
    let g = ui.global::<Ps2>();
    let (hide, all, since) = (hidden(), pref("ps2:all") == "1", pref("ps2:since").parse::<u64>().unwrap_or(0));
    let order = sort();
    let (shown, recent, total, lists) = st(|s| {
        let off = |x: &Game| !all && hide.contains(&x.path);
        let shown: Vec<Ps2Game> = lib::ordered(&s.games, order, &s.query, &off).into_iter().map(|n| card(s, &s.games[n])).collect();
        let recent: Vec<Ps2Game> = lib::recent(&s.games, 12, &|x| off(x) || x.last <= since).into_iter().map(|n| card(s, &s.games[n])).collect();
        let total = s.games.iter().filter(|x| !off(x)).count();
        (shown, recent, total, (s.shown.clone(), s.recent.clone()))
    });
    put(&lists.0, shown, |a, b| a.id == b.id);
    put(&lists.1, recent, |a, b| a.id == b.id);
    g.set_total(total as i32);
    g.set_no_bios(!g.get_loading() && st(|s| s.bios.is_empty()));
    g.set_as_list(pref("ps2:list") == "1");
    g.set_names(pref("ps2:names") != "0");
    g.set_card_size(pref("ps2:size").parse().unwrap_or(1));
    g.set_order(sort_name(order).into());
}

fn game_at(p: &Path) -> Option<Game> {
    st(|s| s.games.iter().find(|g| g.path == p).cloned())
}

fn game_of(id: i32) -> Option<Game> {
    st(|s| s.games.iter().find(|g| s.ids.get(&g.path) == Some(&id)).cloned())
}

fn slot_name(slot: i32) -> String {
    match slot {
        0 => tr("Saved when closing"),
        n if n < 0 => tr("Saved by the emulator"),
        n => trf("Place %1", &[&n.to_string()]),
    }
}

/// The saved places of a game. In a game all places are there, to save in
fn slot_rows(g: &Game, in_game: bool) -> Vec<(Row, Shot)> {
    want_shots(&g.saves);
    let shot = |x: &Save| st(|s| s.shots.get(&(x.path.clone(), x.at)).cloned().flatten());
    let row = |slot: i32, save: Option<&Save>| {
        let r = Row {
            kind: set::SLOT,
            id: format!("slot:{slot}"),
            title: slot_name(slot),
            sub: save.map(|s| when(s.at)).unwrap_or_default(),
            value: if save.is_none() {
                tr("Save here")
            } else if in_game {
                tr("Load")
            } else {
                tr("Continue here")
            },
            on: save.is_some(),
            mark: in_game && slot > 0,
            ..Row::default()
        };
        (r, save.and_then(shot))
    };
    if !in_game {
        return g.saves.iter().map(|s| row(s.slot, Some(s))).collect();
    }
    let at = |n: i32| g.saves.iter().find(|s| s.slot == n);
    let mut v: Vec<_> = at(0).map(|s| row(0, Some(s))).into_iter().collect();
    v.extend((1..=SLOTS).map(|n| row(n, at(n))));
    v
}

fn bare(v: Vec<Row>) -> Vec<(Row, Shot)> {
    v.into_iter().map(|r| (r, None)).collect()
}

fn switch(id: &str, icon: &'static str, title: String, sub: String, on: bool) -> Row {
    Row { kind: set::SWITCH, on, ..item(id, icon, title, sub) }
}

fn with_value(r: Row, value: String) -> Row {
    Row { value, ..r }
}

fn touch_pad() -> bool {
    let k = format!("touchpad:{ID}");
    crate::controller::shared().and_then(|s| s.try_borrow().ok().and_then(|s| s.store.data.prefs.get(&k).cloned())).is_none_or(|v| v == "1")
}

/// The rows of a group of settings, with those the shell itself keeps
fn group_rows(group: Group, v: &View) -> Vec<Row> {
    let mut r = set::rows(group, v);
    if group == Group::Controls && (v.game.is_none() || v.running) {
        r.insert(0, set::head(tr("On the screen")));
        r.insert(1, switch("shell:pad", "", tr("Touch controller"), tr("The buttons drawn over the game"), touch_pad()));
    } else if group == Group::Controls {
        r.push(set::note(tr("The controller is the same for all games")));
    }
    r
}

/// The settings a page shows: for all games, or of one
fn settings_rows(game: Option<&Game>, base: &str) -> Vec<Row> {
    let (group, query, own) = st(|s| (s.group, s.query.clone(), s.scope_game));
    let own_text = game.filter(|_| own).map(game_text);
    if own && game.is_some_and(|g| game_ini(g).is_none()) {
        return vec![set::note(tr("Start this game once: the emulator then knows its number, and it can have settings of its own"))];
    }
    let v = View { base, game: own_text.as_deref(), running: false, say: &tr };
    if query.trim().is_empty() { group_rows(GROUPS[group].0, &v) } else { set::search(&query, &v) }
}

fn session_rows(ui: &AppWindow, g: &Game) -> Vec<(Row, Shot)> {
    let (turbo, slow) = st(|s| (s.turbo, s.slow));
    let mut v = bare(vec![
        item("do:resume", "play", tr("Go on playing"), String::new()),
        switch("do:turbo", "fast", tr("Fast forward"), String::new(), turbo),
        switch("do:slow", "slow", tr("Slow motion"), String::new(), slow),
        item("do:photo", "photo", tr("Take a picture"), String::new()),
        set::head(tr("Saved places")),
    ]);
    if g.serial.is_empty() {
        v.extend(bare(vec![set::note(tr("The saved places of this game show when the emulator knows its number: in a minute"))]));
    }
    v.extend(slot_rows(g, true));
    v.extend(bare(vec![
        set::head(tr("More")),
        switch("shell:pad", "pad", tr("Touch controller"), String::new(), ui.global::<Shell>().get_pad_on()),
        item("do:own", "disc", tr("Change the disc"), tr("In the emulator's own menu, with everything else it has")),
        Row { danger: true, ..item("ask:restart", "again", tr("Restart the game"), String::new()) },
        Row { danger: true, ..item("ask:quit", "close", tr("Close the game"), String::new()) },
    ]));
    v
}

fn manage_rows(base: &str) -> Vec<Row> {
    let (bios, saves, games) = st(|s| (s.bios.len(), s.games.iter().map(|g| g.saves.len()).sum::<usize>(), s.games.len()));
    let card = |n: u8| if on(base, n) { card_name(base, n) } else { tr("None") };
    vec![
        set::head(tr("Your console")),
        item("page:bios", "chip", tr("BIOS"), if bios == 0 { tr("None found") } else { ini_get(base, "Filenames", "BIOS").unwrap_or_default() }),
        item("page:cards", "card", tr("Memory cards"), dots(&[&card(1), &card(2)])),
        set::head(tr("Your games")),
        with_value(item("page:saves", "load", tr("Saved places"), tr("Continue from one, or delete it")), if saves > 0 { saves.to_string() } else { String::new() }),
        item("page:cheats", "cheat", tr("Cheats and patches"), tr("Switch the parts of your own .pnach files")),
        switch("lib:covers", "picture", tr("Download covers"), tr("Asks a public collection on github.com, with the number of the disc and nothing else"), pref("ps2:covers") == "1"),
        set::note(trf("%1 games. Images of your own discs are found in every folder of the storage. A picture with the same name beside a game is its cover", &[&games.to_string()])),
    ]
}

fn on(base: &str, n: u8) -> bool {
    set::by_id(if n == 1 { "card1" } else { "card2" }).is_some_and(|s| s.value(base, None) == "true")
}

fn card_name(base: &str, n: u8) -> String {
    ini_get(base, "MemoryCards", &format!("Slot{n}_Filename")).filter(|v| !v.is_empty()).unwrap_or_else(|| format!("Mcd00{n}.ps2"))
}

/// A game's cheat (true) and patch files, by the number in their names
fn pnach_files(g: &Game, base: &str) -> Vec<(PathBuf, bool)> {
    let crc = st(|s| s.known.get(&g.path).map_or(0, |k| k.crc));
    let mut v = Vec::new();
    for (key, usual, cheat) in [("Cheats", "cheats", true), ("Patches", "patches", false)] {
        for e in std::fs::read_dir(folder(base, key, usual)).into_iter().flatten().flatten() {
            if belongs(&name_of(&e.path()), &g.serial, crc) {
                v.push((e.path(), cheat));
            }
        }
    }
    v.sort();
    v
}

fn belongs(file: &str, serial: &str, crc: u32) -> bool {
    let f = file.to_uppercase();
    f.ends_with(".PNACH") && ((!serial.is_empty() && f.starts_with(&format!("{serial}_"))) || (crc != 0 && f.starts_with(&format!("{crc:08X}"))))
}

fn cheat_rows(g: &Game, base: &str) -> Vec<Row> {
    if game_ini(g).is_none() {
        return vec![set::note(tr("Start this game once: the emulator then knows its number, and it can have settings of its own"))];
    }
    let own = game_text(g);
    let files = pnach_files(g, base);
    let mut v = Vec::new();
    for (p, cheat) in &files {
        let sec = if *cheat { "Cheats" } else { "Patches" };
        let now = lib::ini_list(&own, sec, "Enable");
        v.push(set::head(name_of(p)));
        let parts = std::fs::read(p).map(|b| lib::pnach(&String::from_utf8_lossy(&b))).unwrap_or_default();
        if parts.is_empty() {
            v.push(set::note(if *cheat { tr("Without named parts: all of it counts while cheats are on") } else { tr("Without named parts: all of it counts") }));
        }
        v.extend(parts.into_iter().map(|(name, about)| {
            switch(&format!("{}:{name}", if *cheat { "cheat" } else { "patch" }), "", name.replace('\\', ": "), about, now.contains(&name))
        }));
    }
    let crc = st(|s| s.known.get(&g.path).map_or(0, |k| k.crc));
    let new: Vec<PathBuf> = st(|s| s.pnach.clone()).into_iter().filter(|p| belongs(&name_of(p), &g.serial, crc) && !files.iter().any(|(f, _)| f.file_name() == p.file_name())).collect();
    if !new.is_empty() {
        v.push(set::head(tr("Found in your storage")));
        v.extend(new.iter().map(|p| item(&format!("add:{}", p.display()), "plus", name_of(p), tr("Copy it to the cheats of the emulator"))));
    }
    if v.is_empty() {
        v.push(set::note(trf("No cheat file for this game. Put one in the storage, with a name that begins with %1_ and ends with .pnach, then refresh the library", &[&g.serial])));
    } else {
        v.push(set::note(tr("Counts from the next start")));
    }
    v
}

/// The page or the menu that is open, and the sheet over it
fn render(ui: &AppWindow) {
    let g = ui.global::<Ps2>();
    let base = base();
    if g.get_playing() {
        if g.get_menu() {
            render_menu(ui, &base);
        }
        render_sheet(ui, &base);
        return;
    }
    show_library(ui);
    let (page, deep, group, scope) = st(|s| (s.pages.last().cloned().unwrap_or(Page::Library), s.pages.len() > 1, s.group, s.scope_game));
    let mut groups: Vec<SharedString> = Vec::new();
    let (mut scoped, mut about) = (-1, String::new());
    let (heading, rows) = match &page {
        Page::Library => (String::new(), Vec::new()),
        Page::Settings | Page::GameSettings(_) => {
            groups = GROUPS.iter().map(|(_, n)| tr(n).into()).collect();
            let game = if let Page::GameSettings(p) = &page { game_at(p) } else { None };
            if let Some(x) = &game {
                scoped = scope as i32;
                about = match set::own_count(&game_text(x)) {
                    0 => tr("Nothing differs from all games"),
                    n => trf("%1 settings of its own", &[&n.to_string()]),
                };
            }
            let title = game.as_ref().map_or_else(|| tr("Settings"), |x| x.title.clone());
            (title, bare(settings_rows(game.as_ref(), &base)))
        }
        Page::Manage => (tr("Manage"), bare(manage_rows(&base))),
        Page::Bios => {
            let now = ini_get(&base, "Filenames", "BIOS").unwrap_or_default();
            let mut v: Vec<Row> = st(|s| s.bios.clone()).iter().map(|p| Row { on: name_of(p) == now, ..item(&format!("bios:{}", p.display()), "chip", name_of(p), String::new()) }).collect();
            v.push(set::note(tr("The BIOS is copied from your own PS2: a .bin file of 4 MB, anywhere in the storage")));
            (tr("BIOS"), bare(v))
        }
        Page::Cards => {
            let mut v = Vec::new();
            for n in [1u8, 2] {
                v.push(with_value(item(&format!("card:{n}"), "card", trf("Slot %1", &[&n.to_string()]), String::new()), if on(&base, n) { card_name(&base, n) } else { tr("None") }));
            }
            v.push(set::head(tr("All cards")));
            let list = lib::cards(&folder(&base, "MemoryCards", "memcards"));
            v.extend(list.iter().map(|(n, size, at)| {
                let size = if *size == 0 { tr("Folder") } else { crate::files::human_size(*size) };
                set::note(dots(&[n, &size, &when(*at)]))
            }));
            v.push(item("newcard", "plus", tr("New empty card"), tr("8 MB, as the one of the console. A game formats it when it first saves")));
            (tr("Memory cards"), bare(v))
        }
        Page::Saves | Page::CheatGames => {
            let saves = page == Page::Saves;
            let mut v = Vec::new();
            let games = st(|s| s.games.clone());
            for x in games.iter().filter(|x| !saves || !x.saves.is_empty()) {
                let id = st(|s| s.ids.get(&x.path).copied().unwrap_or(-1));
                let r = if saves {
                    with_value(item(&format!("states:{id}"), "load", x.title.clone(), when(x.saves[0].at)), x.saves.len().to_string())
                } else {
                    item(&format!("cheats:{id}"), "cheat", x.title.clone(), dots(&[&tr(x.region), &x.serial]))
                };
                v.push(r);
            }
            if v.is_empty() {
                v.push(set::note(if saves { tr("Nothing is saved yet. The menu over a game has ten places for each") } else { tr("No games yet") }));
            }
            (if saves { tr("Saved places") } else { tr("Cheats and patches") }, bare(v))
        }
        Page::States(p) => {
            let x = game_at(p).unwrap_or_default();
            about = x.title.clone();
            let mut v = slot_rows(&x, false);
            if v.is_empty() {
                v = bare(vec![set::note(tr("Nothing is saved yet. The menu over a game has ten places for each"))]);
            }
            (tr("Saved places"), v)
        }
        Page::Cheats(p) => {
            let x = game_at(p).unwrap_or_default();
            about = x.title.clone();
            (tr("Cheats and patches"), bare(cheat_rows(&x, &base)))
        }
    };
    g.set_heading(heading.into());
    g.set_about(about.into());
    g.set_has_back(deep);
    if g.get_groups().iter().ne(groups.iter().cloned()) {
        g.set_groups(ModelRc::new(VecModel::from(groups)));
    }
    g.set_group(group as i32);
    g.set_scope(scoped);
    g.set_tab(match page {
        Page::Library => 0,
        Page::Settings => 1,
        Page::Manage => 2,
        _ => 3,
    });
    let m = st(|s| s.rows.clone());
    put_rows(&m, rows);
    render_sheet(ui, &base);
}

fn render_menu(ui: &AppWindow, base: &str) {
    let g = ui.global::<Ps2>();
    let Some((game, tab)) = st(|s| s.now.clone().map(|g| (g, s.menu_tab))) else { return };
    let (cover, crc) = st(|s| (s.covers.iter().find(|(p, _)| *p == game.path).map(|(_, i)| i.clone()), s.known.get(&game.path).map_or(0, |k| k.crc)));
    g.set_now(game.title.as_str().into());
    g.set_now_sub(dots(&[&game.serial, &if crc != 0 { format!("{crc:08X}") } else { String::new() }, &lib::played(game.played)]).into());
    g.set_now_has_cover(cover.is_some());
    g.set_now_cover(cover.unwrap_or_default());
    if g.get_tab_names().row_count() == 0 {
        g.set_tab_names(crate::controller::model(TABS.iter().map(|t| tr(t.0).into()).collect()));
        g.set_tab_icons(crate::controller::model(TABS.iter().map(|t| t.1.into()).collect()));
    }
    g.set_menu_tab(tab as i32);
    let rows = match TABS[tab].2 {
        None => session_rows(ui, &game),
        Some(group) => {
            let own = game_text(&game);
            let mut r = group_rows(group, &View { base, game: Some(&own), running: true, say: &tr });
            r.push(set::note(tr("Counts for all games, from the moment you go on playing. What this game has of its own is changed for it alone")));
            bare(r)
        }
    };
    let m = st(|s| s.rows.clone());
    put_rows(&m, rows);
}

/// The game the settings on the screen belong to, if they are its own
fn own_game(ui: &AppWindow) -> Option<Game> {
    if ui.global::<Ps2>().get_playing() {
        return None;
    }
    let p = st(|s| match s.pages.last() {
        Some(Page::GameSettings(p)) if s.scope_game => Some(p.clone()),
        _ => None,
    })?;
    game_at(&p)
}

/// The value a setting has on the page that is open
fn value_of(ui: &AppWindow, s: &Setting, base: &str) -> String {
    let game = if ui.global::<Ps2>().get_playing() { st(|s| s.now.clone()) } else { own_game(ui) };
    s.value(base, game.map(|g| game_text(&g)).as_deref())
}

fn render_sheet(ui: &AppWindow, base: &str) {
    let g = ui.global::<Ps2>();
    let Some(sheet) = st(|s| s.sheet.clone()) else {
        g.set_sheet(false);
        return;
    };
    let title: String;
    let (mut text, mut cover) = (String::new(), None);
    let mut v: Vec<Row> = Vec::new();
    let no = || item("no", "back", tr("Cancel"), String::new());
    let yes = |icon, t: String| Row { danger: true, ..item("yes", icon, t, String::new()) };
    match &sheet {
        Sheet::Game(p) => {
            let Some(x) = game_at(p) else { return };
            title = x.title.clone();
            text = dots(&[&tr(x.region), &x.serial, &crate::files::human_size(x.size), &lib::played(x.played)]);
            cover = st(|s| s.covers.iter().find(|(c, _)| c == p).map(|(_, i)| i.clone()));
            if let Some(s) = x.saves.first() {
                v.push(item("do:continue", "play", tr("Continue"), dots(&[&slot_name(s.slot), &when(s.at)])));
                v.push(item("do:play", "again", tr("Start from the beginning"), String::new()));
                v.push(with_value(item("do:states", "load", tr("Saved places"), String::new()), x.saves.len().to_string()));
            } else {
                v.push(item("do:play", "play", tr("Play"), String::new()));
            }
            let own = set::own_count(&game_text(&x));
            v.push(with_value(item("do:settings", "gear", tr("Settings for this game"), String::new()), if own > 0 { own.to_string() } else { String::new() }));
            v.push(item("do:cheats", "cheat", tr("Cheats and patches"), String::new()));
            let off = hidden().contains(p);
            v.push(item("do:hide", "hide", if off { tr("Show in the library") } else { tr("Hide from the library") }, String::new()));
            v.push(set::note(p.strip_prefix(home()).unwrap_or(p).display().to_string()));
        }
        Sheet::More => {
            let page = st(|s| s.pages.last().cloned());
            if page == Some(Page::Library) {
                title = tr("Library");
                v.push(set::head(tr("Order")));
                v.extend(SORTS.iter().map(|(id, s)| Row { on: sort() == *s, ..item(&format!("sort:{id}"), "", sort_name(*s), String::new()) }));
                v.push(set::head(tr("Look")));
                v.push(Row {
                    kind: set::FEW,
                    options: vec![tr("Small"), tr("Medium"), tr("Large")],
                    sel: pref("ps2:size").parse().unwrap_or(1),
                    ..item("lib:size", "", tr("Size of the covers"), String::new())
                });
                v.push(switch("lib:names", "", tr("Names under the covers"), String::new(), pref("ps2:names") != "0"));
                v.push(switch("lib:covers", "", tr("Download covers"), tr("Asks a public collection on github.com, with the number of the disc and nothing else"), pref("ps2:covers") == "1"));
                if !hidden().is_empty() {
                    v.push(switch("lib:all", "", tr("Show hidden games"), String::new(), pref("ps2:all") == "1"));
                }
                if st(|s| s.recent.row_count()) > 0 {
                    v.push(item("lib:clear", "trash", tr("Empty the recent games"), tr("The games and their saves stay")));
                }
            } else {
                title = tr("Settings");
                let name = GROUPS[st(|s| s.group)].1;
                v.push(item("ask:reset-group", "refresh", trf("Reset %1", &[&tr(name)]), String::new()));
                v.push(Row { danger: true, ..item("ask:reset-all", "refresh", if own_game(ui).is_some() { tr("Reset all settings of this game") } else { tr("Reset all settings") }, String::new()) });
            }
        }
        Sheet::Pick(s) => {
            title = tr(s.name);
            text = tr(s.hint);
            let now = s.index(&value_of(ui, s, base));
            if let Kind::Pick(c) = s.kind {
                v.extend(c.iter().enumerate().map(|(n, (_, name))| Row { on: now == Some(n), ..item(&format!("pick:{n}"), "", tr(name), String::new()) }));
            }
        }
        Sheet::Card(n) => {
            title = trf("Slot %1", &[&n.to_string()]);
            let (now, other) = (card_name(base, *n), card_name(base, 3 - n));
            let is_on = on(base, *n);
            v.extend(lib::cards(&folder(base, "MemoryCards", "memcards")).into_iter().map(|(c, ..)| c).filter(|c| *c != other || !on(base, 3 - n)).map(|c| Row { on: is_on && c == now, ..item(&format!("usecard:{c}"), "card", c, String::new()) }));
            v.push(Row { on: !is_on, ..item("nocard", "close", tr("No card"), String::new()) });
        }
        Sheet::State(p, f) => {
            let x = game_at(p).unwrap_or_default();
            title = x.title.clone();
            if let Some(s) = x.saves.iter().find(|s| s.path == *f) {
                text = dots(&[&slot_name(s.slot), &when(s.at)]);
                v.push(item(&format!("slot-play:{}", s.slot), "play", tr("Continue here"), String::new()));
                v.push(Row { danger: true, ..item("ask:delete", "trash", tr("Delete"), String::new()) });
            }
        }
        Sheet::Ask(a) => match a {
            Ask::Reset(group) => {
                title = group.map_or_else(|| tr("Reset all settings?"), |g| trf("Reset %1?", &[&tr(GROUPS.iter().find(|x| x.0 == g).map_or("", |x| x.1))]));
                text = if own_game(ui).is_some() { tr("The game goes back to the settings of all games") } else { tr("Back to the values of the emulator. What games have of their own stays") };
                v = vec![yes("refresh", tr("Reset")), no()];
            }
            Ask::Overwrite(n) => {
                title = tr("Replace this save?");
                text = slot_name(*n);
                v = vec![yes("save", tr("Replace")), no()];
            }
            Ask::Load(n) => {
                title = tr("Load this save?");
                text = trf("%1. What you played since your last save is lost", &[&slot_name(*n)]);
                v = vec![yes("load", tr("Load")), no()];
            }
            Ask::Quit => {
                title = tr("Close the game?");
                text = tr("What a game saved on its memory card stays in any case");
                v = vec![item("quit-save", "save", tr("Save the place and close"), String::new()), yes("close", tr("Close without saving")), no()];
            }
            Ask::Restart => {
                title = tr("Restart the game?");
                text = tr("What you played since your last save is lost");
                v = vec![yes("again", tr("Restart")), no()];
            }
            Ask::Delete(_) => {
                title = tr("Delete this save?");
                text = tr("It cannot be brought back");
                v = vec![yes("trash", tr("Delete")), no()];
            }
        },
    }
    g.set_sheet_title(title.into());
    g.set_sheet_text(text.into());
    g.set_sheet_has_cover(cover.is_some());
    g.set_sheet_cover(cover.unwrap_or_default());
    let m = st(|s| s.sheet_rows.clone());
    put_rows(&m, bare(v));
    if !g.get_sheet() {
        g.set_sheet_cur(first(&m));
    }
    g.set_sheet(true);
}

// ---- what is tapped ----

fn go(ui: &AppWindow, pages: Vec<Page>) {
    let g = ui.global::<Ps2>();
    g.set_searching(false);
    g.set_query("".into());
    g.set_nav(match pages.first() {
        Some(Page::Settings) => 1,
        Some(Page::Manage) => 2,
        _ => 0,
    });
    st(|s| {
        s.pages = pages;
        s.query.clear();
        s.sheet = None;
    });
    render(ui);
    let m = st(|s| s.rows.clone());
    g.set_cur(if g.get_tab() == 0 { 0 } else { first(&m) });
}

fn deeper(ui: &AppWindow, page: Page) {
    if let Page::GameSettings(_) = page {
        st(|s| s.scope_game = true);
    }
    let mut v = st(|s| s.pages.clone());
    v.push(page);
    go(ui, v);
}

fn sheet(ui: &AppWindow, s: Option<Sheet>) {
    st(|x| x.sheet = s);
    ui.global::<Ps2>().set_sheet(false);
    render(ui);
}

/// The back gesture. False: nothing was open
fn back(ui: &AppWindow) -> bool {
    let g = ui.global::<Ps2>();
    if g.get_sheet() {
        sheet(ui, None);
    } else if g.get_playing() {
        if !g.get_menu() {
            return false;
        }
        if g.get_peek() {
            g.set_peek(false);
        } else {
            resume(ui);
        }
    } else if g.get_searching() {
        g.set_searching(false);
        g.set_query("".into());
        st(|s| s.query.clear());
        render(ui);
    } else {
        let mut v = st(|s| s.pages.clone());
        if v == [Page::Library] {
            return false;
        }
        v.pop();
        go(ui, if v.is_empty() { vec![Page::Library] } else { v });
    }
    true
}

/// A setting changed (or taken back), where the page says it belongs
fn change(ui: &AppWindow, s: &Setting, value: Option<String>) {
    if ui.global::<Ps2>().get_playing() {
        let Some(game) = st(|x| x.now.clone()) else { return };
        if s.per_game && s.stored(&game_text(&game)).is_some() {
            edit_game(&game, |t| value.as_ref().map_or_else(|| s.clear(t), |v| s.write(t, v)));
        } else {
            // the emulator writes its own file: it is told, not gone behind
            let v = value.unwrap_or_else(|| s.usual.to_string());
            st(|x| {
                for (k, v) in s.pairs(&v) {
                    x.pending.retain(|c| c.0 != s.section || c.1 != k);
                    x.pending.push((s.section.into(), k.into(), v));
                }
            });
        }
    } else if let Some(game) = own_game(ui) {
        edit_game(&game, |t| value.as_ref().map_or_else(|| s.clear(t), |v| s.write(t, v)));
    } else {
        edit(|t| value.as_ref().map_or_else(|| s.clear(t), |v| s.write(t, v)));
    }
    render(ui);
}

fn setting(id: &str) -> Option<&'static Setting> {
    set::by_id(id.strip_prefix("set:")?)
}

fn page_game() -> Option<Game> {
    let p = st(|s| match s.pages.last() {
        Some(Page::States(p) | Page::Cheats(p) | Page::GameSettings(p)) => Some(p.clone()),
        _ => None,
    })?;
    game_at(&p)
}

fn tap(ui: &AppWindow, id: &str) {
    if let Some(s) = setting(id) {
        match s.kind {
            Kind::Pick(_) => sheet(ui, Some(Sheet::Pick(s))),
            Kind::Switch => {
                let on = value_of(ui, s, &base()) == "true";
                change(ui, s, Some((!on).to_string()));
            }
            Kind::Slide(..) => {}
        }
        return;
    }
    let (what, rest) = id.split_once(':').unwrap_or((id, ""));
    let open = st(|s| s.sheet.clone());
    let game = match &open {
        Some(Sheet::Game(p)) => game_at(p),
        _ => page_game(),
    };
    match (what, rest) {
        ("no", _) => sheet(ui, None),
        ("yes", _) => {
            if let Some(Sheet::Ask(a)) = open {
                yes(ui, a);
            }
        }
        ("quit-save", _) => {
            sheet(ui, None);
            quit(ui, true);
        }
        ("pick", n) => {
            if let (Some(Sheet::Pick(s)), Ok(n)) = (open, n.parse::<usize>()) {
                st(|x| x.sheet = None);
                if let Kind::Pick(c) = s.kind {
                    change(ui, s, c.get(n).map(|c| c.0.to_string()));
                }
            }
        }
        ("sort", s) => {
            keep("ps2:sort", s.into());
            render(ui);
        }
        ("lib", "clear") => {
            keep("ps2:since", lib::secs(SystemTime::now()).to_string());
            sheet(ui, None);
        }
        ("page", p) => deeper(
            ui,
            match p {
                "bios" => Page::Bios,
                "cards" => Page::Cards,
                "saves" => Page::Saves,
                _ => Page::CheatGames,
            },
        ),
        ("states" | "cheats", n) => {
            if let Some(g) = n.parse().ok().and_then(game_of) {
                deeper(ui, if what == "states" { Page::States(g.path) } else { Page::Cheats(g.path) });
            }
        }
        ("bios", p) => {
            use_bios(Path::new(p));
            render(ui);
        }
        ("card", n) => sheet(ui, Some(Sheet::Card(if n == "2" { 2 } else { 1 }))),
        ("usecard" | "nocard", name) => {
            if let Some(Sheet::Card(n)) = open {
                edit(|t| {
                    let t = ini_set(t, "MemoryCards", &format!("Slot{n}_Enable"), if what == "nocard" { "false" } else { "true" });
                    if what == "nocard" { t } else { ini_set(&t, "MemoryCards", &format!("Slot{n}_Filename"), name) }
                });
                sheet(ui, None);
            }
        }
        ("newcard", _) => {
            let dir = folder(&read_ini(), "MemoryCards", "memcards");
            std::thread::spawn(move || {
                let name = (1..100).map(|n| format!("Card {n}.ps2")).find(|n| !dir.join(n).exists());
                let ok = name.is_some_and(|n| lib::new_card(&dir, &n, 8).is_ok());
                crate::controller::toast_any(if ok { "The card is there. Put it in a slot" } else { "Couldn't make the card" });
                let _ = slint::invoke_from_event_loop(|| {
                    if let Some(ui) = crate::controller::ui_handle() {
                        render(&ui);
                    }
                });
            });
        }
        ("add", p) => {
            let (from, dir) = (PathBuf::from(p), folder(&read_ini(), "Cheats", "cheats"));
            let to = dir.join(name_of(&from));
            // never over one that is there
            let ok = !to.exists() && std::fs::create_dir_all(&dir).is_ok() && std::fs::copy(&from, &to).is_ok();
            crate::controller::toast(ui, if ok { "Copied" } else { "Couldn't copy the file" });
            render(ui);
        }
        ("slot", n) => {
            let Ok(n) = n.parse::<i32>() else { return };
            if ui.global::<Ps2>().get_playing() {
                let used = st(|s| s.now.as_ref().is_some_and(|g| g.saves.iter().any(|x| x.slot == n)));
                if used { load(ui, n) } else { save(ui, n) }
            } else if let Some(g) = game {
                if let Some(s) = g.saves.iter().find(|s| s.slot == n) {
                    sheet(ui, Some(Sheet::State(g.path.clone(), s.path.clone())));
                }
            }
        }
        ("slot-play", n) => {
            if let (Some(g), Ok(n)) = (game, n.parse()) {
                play(ui, &g, Some(n));
            }
        }
        ("ask", q) => {
            let a = match q {
                "quit" => Ask::Quit,
                "restart" => Ask::Restart,
                "reset-group" => Ask::Reset(Some(GROUPS[st(|s| s.group)].0)),
                "reset-all" => Ask::Reset(None),
                _ => match open {
                    Some(Sheet::State(_, f)) => Ask::Delete(f),
                    _ => return,
                },
            };
            sheet(ui, Some(Sheet::Ask(a)));
        }
        ("do", what) => act(ui, what, game),
        // the other switches
        _ => {
            let m = st(|s| [s.sheet_rows.clone(), s.rows.clone()]);
            if let Some(r) = m.iter().flat_map(|m| m.iter()).find(|r| r.id == id && r.kind == set::SWITCH) {
                switched(ui, id, !r.on);
            }
        }
    }
}

fn act(ui: &AppWindow, what: &str, game: Option<Game>) {
    match (what, game) {
        ("resume", _) => resume(ui),
        ("photo", _) => photo(ui),
        ("own", _) => press(ui, "OpenPauseMenu"),
        ("turbo", _) => switched(ui, "do:turbo", !st(|s| s.turbo)),
        ("slow", _) => switched(ui, "do:slow", !st(|s| s.slow)),
        ("play", Some(g)) => play(ui, &g, None),
        ("continue", Some(g)) => play(ui, &g, g.saves.first().map(|s| s.slot)),
        ("states", Some(g)) => deeper(ui, Page::States(g.path)),
        ("settings", Some(g)) => deeper(ui, Page::GameSettings(g.path)),
        ("cheats", Some(g)) => deeper(ui, Page::Cheats(g.path)),
        ("hide", Some(g)) => {
            let mut h = hidden();
            if !h.remove(&g.path) {
                h.insert(g.path);
            }
            let mut v: Vec<String> = h.iter().map(|p| p.display().to_string()).collect();
            v.sort();
            keep("ps2:hidden", v.join("\n"));
            sheet(ui, None);
        }
        _ => {}
    }
}

/// The question was answered with yes
fn yes(ui: &AppWindow, a: Ask) {
    match a {
        Ask::Reset(group) => {
            match own_game(ui) {
                Some(g) => edit_game(&g, |t| set::cleared(t, group)),
                None => edit(|t| set::cleared(t, group)),
            }
            sheet(ui, None);
        }
        Ask::Overwrite(n) => save_now(ui, n),
        Ask::Load(n) => ask(ui, "", move || pine(&[0x0a, n as u8]).map(drop)),
        Ask::Quit => {
            sheet(ui, None);
            quit(ui, false);
        }
        Ask::Restart => {
            st(|s| s.again = true);
            sheet(ui, None);
            quit(ui, false);
        }
        Ask::Delete(f) => {
            if let Err(e) = std::fs::remove_file(&f) {
                eprintln!("ps2: not deleted: {e}");
                crate::controller::toast(ui, "Couldn't delete it");
            } else {
                st(|s| s.games.iter_mut().for_each(|g| g.saves.retain(|x| x.path != f)));
            }
            sheet(ui, None);
        }
    }
}

fn save_now(ui: &AppWindow, n: i32) {
    ask(ui, "Game saved", move || pine(&[0x09, n as u8]).map(drop));
}

fn save(ui: &AppWindow, n: i32) {
    if st(|s| s.now.as_ref().is_some_and(|g| g.saves.iter().any(|x| x.slot == n))) {
        sheet(ui, Some(Sheet::Ask(Ask::Overwrite(n))));
    } else {
        save_now(ui, n);
    }
}

fn load(ui: &AppWindow, n: i32) {
    if ui.global::<Ps2>().get_playing() {
        sheet(ui, Some(Sheet::Ask(Ask::Load(n))));
    } else if let Some(g) = page_game() {
        play(ui, &g, Some(n));
    }
}

fn switched(ui: &AppWindow, id: &str, on: bool) {
    if let Some(s) = setting(id) {
        change(ui, s, Some(on.to_string()));
        return;
    }
    let flag = || if on { "1" } else { "0" }.to_string();
    match id.split_once(':').unwrap_or((id, "")) {
        ("do", "turbo") => {
            st(|s| s.turbo = on);
            press(ui, "ToggleTurbo");
        }
        ("do", "slow") => {
            st(|s| s.slow = on);
            press(ui, "ToggleSlowMotion");
        }
        ("shell", _) => {
            if ui.global::<Ps2>().get_playing() {
                ui.global::<Shell>().invoke_pad_toggle();
            } else {
                crate::controller::remember(&format!("touchpad:{ID}"), flag());
            }
            render(ui);
        }
        ("lib", "names") => {
            keep("ps2:names", flag());
            render(ui);
        }
        ("lib", "all") => {
            keep("ps2:all", flag());
            render(ui);
        }
        ("lib", "covers") => {
            keep("ps2:covers", flag());
            render(ui);
            if on {
                let v: Vec<Game> = st(|s| s.games.iter().filter(|g| g.cover.is_none() && s.wanted.contains(&g.path)).cloned().collect());
                v.iter().for_each(ask_cover);
            }
        }
        (what @ ("cheat" | "patch"), name) => {
            let Some(g) = page_game() else { return };
            edit_game(&g, |t| {
                let t = lib::ini_list_set(t, if what == "cheat" { "Cheats" } else { "Patches" }, "Enable", name, on);
                // without this the emulator looks at none of them
                if what == "cheat" && on { ini_set(&t, "EmuCore", "EnableCheats", "true") } else { t }
            });
            render(ui);
        }
        _ => {}
    }
}

fn picked(ui: &AppWindow, id: &str, n: i32) {
    if let Some((s, Kind::Pick(c))) = setting(id).map(|s| (s, &s.kind)) {
        change(ui, s, c.get(n.max(0) as usize).map(|c| c.0.to_string()));
    } else if id == "lib:size" {
        keep("ps2:size", n.to_string());
        render(ui);
    }
}

fn pick_group(ui: &AppWindow, n: i32) {
    let g = ui.global::<Ps2>();
    if g.get_playing() {
        st(|s| s.menu_tab = n.rem_euclid(TABS.len() as i32) as usize);
    } else {
        g.set_searching(false);
        g.set_query("".into());
        st(|s| {
            s.group = n.rem_euclid(GROUPS.len() as i32) as usize;
            s.query.clear();
        });
    }
    render(ui);
    let m = st(|s| s.rows.clone());
    g.set_cur(first(&m));
}

// ---- with a controller ----

fn stops(r: &Ps2Row) -> bool {
    r.kind != set::HEAD && r.kind != set::NOTE
}

fn first(m: &VecModel<Ps2Row>) -> i32 {
    m.iter().position(|r| stops(&r)).unwrap_or(0) as i32
}

/// The next row the ring can stand on; at an end it stays
fn along(m: &VecModel<Ps2Row>, cur: i32, by: i32) -> i32 {
    let mut n = cur + by;
    while let Some(r) = usize::try_from(n).ok().and_then(|n| m.row_data(n)) {
        if stops(&r) {
            return n;
        }
        n += by;
    }
    cur
}

/// Where the ring goes in the library. The recent games count down from -2
fn step(cur: i32, games: i32, recent: i32, cols: i32, nav: Nav) -> i32 {
    let cols = cols.max(1);
    if cur < -1 {
        let at = -2 - cur;
        return match nav {
            Nav::Left => -2 - (at - 1).max(0),
            Nav::Right => -2 - (at + 1).min(recent - 1),
            Nav::Down if games > 0 => 0,
            _ => cur,
        };
    }
    match nav {
        Nav::Left => (cur - 1).max(0),
        Nav::Right => (cur + 1).min(games - 1).max(0),
        Nav::Up if cur >= cols => cur - cols,
        Nav::Up if recent > 0 => -2,
        Nav::Down if cur + cols < games => cur + cols,
        // the last row may be shorter
        Nav::Down if cur / cols < (games - 1).max(0) / cols => games - 1,
        _ => cur,
    }
}

fn nav(n: Nav) {
    let Some(ui) = crate::controller::ui_handle() else { return };
    let ui = &ui;
    let g = ui.global::<Ps2>();
    if n == Nav::Menu {
        if playing(ui) {
            if g.get_menu() { resume(ui) } else { menu(ui, true) }
            g.set_ring(true);
        }
        return;
    }
    if g.get_playing() && !g.get_menu() {
        return;
    }
    // the first press only shows where the ring is
    if !g.get_ring() && matches!(n, Nav::Up | Nav::Down | Nav::Left | Nav::Right) {
        g.set_ring(true);
        return;
    }
    g.set_ring(true);
    if g.get_peek() {
        g.set_peek(false);
        return;
    }
    let in_sheet = g.get_sheet();
    if n == Nav::Back {
        back(ui);
        return;
    }
    if !in_sheet && !g.get_playing() && g.get_tab() == 0 {
        let (games, recent) = st(|s| (s.shown.clone(), s.recent.clone()));
        let cur = g.get_cur();
        let at = if cur < -1 { recent.row_data((-2 - cur) as usize) } else { games.row_data(cur.max(0) as usize) };
        match (n, at) {
            (Nav::Ok, Some(x)) => tap_game(ui, x.id),
            (Nav::More, Some(x)) => sheet(ui, game_of(x.id).map(|g| Sheet::Game(g.path))),
            (Nav::Start, _) => sheet(ui, Some(Sheet::More)),
            (Nav::Next, _) => go(ui, vec![Page::Settings]),
            (Nav::Prev, _) => go(ui, vec![Page::Manage]),
            (Nav::Up | Nav::Down | Nav::Left | Nav::Right, _) => {
                let recent = if g.get_query().is_empty() { recent.row_count() as i32 } else { 0 };
                g.set_cur(step(cur, games.row_count() as i32, recent, g.get_cols(), n));
            }
            _ => {}
        }
        return;
    }
    let m = st(|s| if in_sheet { s.sheet_rows.clone() } else { s.rows.clone() });
    let cur = if in_sheet { g.get_sheet_cur() } else { g.get_cur() };
    let row = m.row_data(cur.max(0) as usize);
    match n {
        Nav::Up | Nav::Down => {
            let to = along(&m, cur, if n == Nav::Up { -1 } else { 1 });
            if in_sheet { g.set_sheet_cur(to) } else { g.set_cur(to) }
        }
        Nav::Left | Nav::Right => {
            let by = if n == Nav::Left { -1 } else { 1 };
            let Some(r) = row else { return };
            if let Some(s) = setting(&r.id) {
                let v = s.step(&value_of(ui, s, &base()), by);
                change(ui, s, Some(v));
            } else if r.kind == set::FEW {
                picked(ui, &r.id, (r.sel + by).clamp(0, r.options.row_count() as i32 - 1));
            } else if r.kind == set::SWITCH && r.on != (by > 0) {
                switched(ui, &r.id, by > 0);
            }
        }
        Nav::Ok => {
            if let Some(r) = row.filter(|r| r.kind != set::FEW && r.kind != set::SLIDER) {
                tap(ui, &r.id);
            }
        }
        // X or Y: save over the place, or the setting back to what it was
        Nav::More => {
            if let Some(r) = row.filter(|r| r.mark) {
                match r.id.strip_prefix("slot:").and_then(|n| n.parse().ok()) {
                    Some(n) => save(ui, n),
                    None => reset(ui, &r.id),
                }
            }
        }
        Nav::Prev | Nav::Next if !in_sheet => {
            let by = if n == Nav::Prev { -1 } else { 1 };
            if g.get_playing() {
                pick_group(ui, g.get_menu_tab() + by);
            } else if g.get_groups().row_count() > 0 {
                pick_group(ui, g.get_group() + by);
            } else if g.get_tab() == 2 {
                go(ui, vec![if by < 0 { Page::Settings } else { Page::Library }]);
            }
        }
        Nav::Start if g.get_playing() => resume(ui),
        Nav::Start if !in_sheet && g.get_groups().row_count() > 0 => sheet(ui, Some(Sheet::More)),
        _ => {}
    }
}

fn from_pad(n: Nav) {
    let _ = slint::invoke_from_event_loop(move || nav(n));
}

fn reset(ui: &AppWindow, id: &str) {
    if let Some(s) = setting(id) {
        change(ui, s, None);
    }
}

/// A tap on a game: it starts, as in the phone version; with something saved
/// it is asked where from
fn tap_game(ui: &AppWindow, id: i32) {
    let Some(g) = game_of(id) else { return };
    if g.saves.is_empty() {
        play(ui, &g, None);
    } else {
        sheet(ui, Some(Sheet::Game(g.path)));
    }
}

pub fn wire(ui: &AppWindow) {
    let g = ui.global::<Ps2>();
    st(|s| {
        g.set_games(s.shown.clone().into());
        g.set_recent(s.recent.clone().into());
        g.set_rows(s.rows.clone().into());
        g.set_sheet_rows(s.sheet_rows.clone().into());
    });
    // a finger: the ring of the controller goes
    macro_rules! on {
        ($set:ident, |$ui:ident $(, $a:ident)*| $body:expr) => {{
            let w = ui.as_weak();
            g.$set(move |$($a),*| {
                let Some($ui) = w.upgrade() else { return Default::default() };
                let $ui = &$ui;
                $ui.global::<Ps2>().set_ring(false);
                $body
            });
        }};
    }
    on!(on_go, |ui, n| go(ui, vec![[Page::Library, Page::Settings, Page::Manage][n.clamp(0, 2) as usize].clone()]));
    on!(on_back, |ui| back(ui));
    on!(on_refresh, |ui| refresh(ui));
    on!(on_tap_game, |ui, n| tap_game(ui, n));
    on!(on_hold_game, |ui, n| sheet(ui, game_of(n).map(|g| Sheet::Game(g.path))));
    on!(on_more, |ui| sheet(ui, Some(Sheet::More)));
    on!(on_flip_list, |ui| {
        keep("ps2:list", if pref("ps2:list") == "1" { "0" } else { "1" }.into());
        render(ui);
    });
    on!(on_search, |ui, t| {
        st(|s| s.query = t.to_string());
        render(ui);
    });
    on!(on_pick_group, |ui, n| pick_group(ui, n));
    on!(on_pick_tab, |ui, n| pick_group(ui, n));
    on!(on_pick_scope, |ui, n| {
        st(|s| s.scope_game = n == 1);
        render(ui);
    });
    on!(on_tap, |ui, id| tap(ui, &id));
    on!(on_switched, |ui, id, v| switched(ui, &id, v));
    on!(on_picked, |ui, id, n| picked(ui, &id, n));
    on!(on_slid, |ui, id, v| {
        if let Some(s) = setting(&id) {
            change(ui, s, Some(s.at(v)));
        }
    });
    on!(on_reset, |ui, id| reset(ui, &id));
    on!(on_save, |ui, id| if let Some(n) = id.strip_prefix("slot:").and_then(|n| n.parse().ok()) {
        save(ui, n);
    });
    on!(on_load, |ui, id| if let Some(n) = id.strip_prefix("slot:").and_then(|n| n.parse().ok()) {
        load(ui, n);
    });
    on!(on_close_sheet, |ui| sheet(ui, None));
    on!(on_open_menu, |ui| menu(ui, true));
    on!(on_resume, |ui| resume(ui));
    g.on_slide_text(|id, v| setting(&id).map(|s| s.shown(&s.at(v))).unwrap_or_default().into());
    g.on_want(want);
    g.on_pads(|mode| crate::ps2_pad::listen(mode, from_pad));
}

/// Screenshots: made-up games, nothing read from a disc or the network.
/// Every call shows another page of them
pub fn demo(ui: &AppWindow, what: &str) {
    let g = ui.global::<Ps2>();
    let (step, arg) = what.split_once(' ').unwrap_or((what, ""));
    match step {
        "games" => {
            let names = ["Moon Racer", "Quiet Harbour: The Long Way Home", "Tin Soldiers", "Garden Golf", "Paper Planes", "Copper Valley", "Night Tram", "Silver Whale", "Winter Circuit"];
            let day = 1_798_700_000;
            let mut f = Found { games: Vec::new(), bios: Vec::new(), pnach: Vec::new(), known: HashMap::new() };
            for (n, t) in names.iter().enumerate() {
                let path = home().join(format!("Games/{t} (Europe).iso"));
                let serial = format!("SLES-900{:02}", n + 10);
                let at = SystemTime::UNIX_EPOCH + Duration::from_secs(day);
                let saves = if n == 1 { vec![Save { slot: 2, at, path: "/a".into() }, Save { slot: 1, at, path: "/b".into() }] } else { Vec::new() };
                f.known.insert(path.clone(), Known { serial: serial.clone(), crc: 0x1A2B_3C40 + n as u32, ..Known::default() });
                f.games.push(Game { title: t.to_string(), region: "Europe", serial, size: (1900 + n as u64 * 170) << 20, played: if n < 4 { 4000 * n as u64 + 1500 } else { 0 }, last: if n < 4 { day - n as u64 * 90_000 } else { 0 }, cover: None, saves, path });
            }
            found(ui, f);
            // boxes drawn here, for some of them
            for (n, t) in names.iter().enumerate().filter(|(n, _)| n % 3 != 2) {
                let mut px = Pixels::new(300, 420);
                for (i, p) in px.make_mut_slice().iter_mut().enumerate() {
                    let (x, y) = ((i % 300) as f32, (i / 300) as f32);
                    let sun = (x - 150.0).hypot(y - 150.0 - 12.0 * n as f32) < 70.0;
                    let k = (y / 420.0 * 110.0) as u8;
                    let c = [[200 - k, 90, 60 + k], [40, 150 - k, 170], [120, 60 + k, 190 - k]][n % 3];
                    *p = if sun { Rgba8Pixel::new(250, 214, 130, 255) } else { Rgba8Pixel::new(c[0], c[1], c[2], 255) };
                }
                let path = home().join(format!("Games/{t} (Europe).iso"));
                st(|s| s.covers.push((path.clone(), Image::from_rgba8(px))));
                paint(&path);
            }
        }
        "bios" => {
            st(|s| s.bios = vec![home().join("scph10000.bin"), home().join("scph39001.bin")]);
            use_bios(&home().join("scph39001.bin"));
        }
        "page" => {
            let game = st(|s| s.games[1].path.clone());
            let v = match arg {
                "settings" => vec![Page::Settings],
                "manage" => vec![Page::Manage],
                "bios" => vec![Page::Manage, Page::Bios],
                "states" => vec![Page::Library, Page::States(game)],
                "game" => {
                    edit(|t| ini_set(t, "EmuCore/GS", "upscale_multiplier", "2"));
                    let g = game_at(&game).unwrap_or_default();
                    edit_game(&g, |t| ini_set(&ini_set(t, "EmuCore/GS", "upscale_multiplier", "3"), "EmuCore/GS", "fxaa", "true"));
                    vec![Page::Library, Page::GameSettings(game)]
                }
                _ => vec![Page::Library],
            };
            go(ui, v);
        }
        "group" => pick_group(ui, arg.parse().unwrap_or(0)),
        "tap" => tap(ui, arg),
        "play" => {
            // two saves, a picture in one of them
            let dir = folder(&read_ini(), "Savestates", "sstates");
            let _ = std::fs::create_dir_all(&dir);
            for n in [1, 3] {
                let _ = std::fs::write(dir.join(format!("SLES-90011 (1A2B3C41).{n:02}.p2s")), b"");
            }
            let img = st(|s| s.covers.iter().map(|(_, i)| i.clone()).next());
            for x in lib::all_saves(&dir).remove("SLES-90011").unwrap_or_default().into_iter().filter(|x| x.slot == 1) {
                st(|s| s.shots.insert((x.path, x.at), img.clone()));
            }
            st(|s| s.now = s.games.get(1).cloned());
            g.set_playing(true);
        }
        "ring" => g.set_ring(arg == "1"),
        _ => {}
    }
    if step == "bios" {
        render(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_settings_have_a_controller() {
        let t = first_settings();
        assert!(ini_get(&t, "Pad1", "RLeft").is_some());
        // the keys are added once, however often a game starts
        let add = |t: &str| KEYS.iter().fold(t.to_string(), |t, (n, k, _)| lib::ini_list_set(&t, "Hotkeys", n, k, true));
        let t = add(&t);
        assert_eq!(add(&t), t);
        assert_eq!(lib::ini_list(&t, "Hotkeys", "ToggleTurbo"), ["Keyboard/F5"]);
        // and the middle button of a controller is taken from the emulator
        let t = lib::ini_list_set(&t, "Hotkeys", "OpenPauseMenu", "SDL-0/Guide", true);
        let t = lib::ini_list_set(&t, "Hotkeys", "OpenPauseMenu", "SDL-0/Guide", false);
        assert_eq!(lib::ini_list(&t, "Hotkeys", "OpenPauseMenu"), ["Keyboard/Escape"]);
    }

    #[test]
    fn there_and_back() {
        assert_eq!(outside("sstates"), data().join("sstates"));
        assert_eq!(outside("/home/Games/a"), home().join("Games/a"));
        assert_eq!(outside("/home/.config/ARMSX2/bios"), data().join("bios"));
        assert_eq!(outside(&inside(&home().join("Games/x.iso"))), home().join("Games/x.iso"));
    }

    #[test]
    fn a_ring_over_the_games() {
        // 8 games in rows of 3, two recent ones above
        assert_eq!(step(0, 8, 2, 3, Nav::Up), -2);
        assert_eq!(step(-2, 8, 2, 3, Nav::Right), -3);
        assert_eq!(step(-3, 8, 2, 3, Nav::Right), -3);
        assert_eq!(step(-3, 8, 2, 3, Nav::Down), 0);
        assert_eq!(step(4, 8, 2, 3, Nav::Down), 7);
        assert_eq!(step(5, 8, 2, 3, Nav::Down), 7);
        assert_eq!(step(7, 8, 2, 3, Nav::Down), 7);
        assert_eq!(step(1, 8, 0, 3, Nav::Up), 1);
        assert_eq!(step(0, 0, 0, 3, Nav::Right), 0);
    }

    #[test]
    fn rows_that_stay_are_not_made_anew() {
        let m = VecModel::from(vec![1, 20, 30, 40]);
        put(&m, vec![1, 21, 50, 40], |a, b| a / 10 == b / 10);
        assert_eq!(m.iter().collect::<Vec<_>>(), [1, 21, 50, 40]);
        put(&m, vec![], |a, b| a == b);
        put(&m, vec![7, 8], |a, b| a == b);
        put(&m, vec![7, 9, 8], |a, b| a == b);
        assert_eq!(m.iter().collect::<Vec<_>>(), [7, 9, 8]);
    }

    #[test]
    fn answers_and_cheat_files() {
        assert_eq!(pine_text(&[4, 0, 0, 0, b'a', b'b', b'c', 0]), "abc");
        assert_eq!(pine_text(&[1]), "");
        assert!(belongs("SLES-90010_1A2B3C40.pnach", "SLES-90010", 0));
        assert!(belongs("1a2b3c40.pnach", "", 0x1A2B_3C40));
        assert!(!belongs("SLES-90010.txt", "SLES-90010", 1) && !belongs("x.pnach", "", 0));
    }
}
