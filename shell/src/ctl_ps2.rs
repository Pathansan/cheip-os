//! PlayStation 2: ARMSX2 with the interface of a phone. The games, the
//! settings and the menu inside a game are drawn by the shell; the emulator
//! starts straight in the game and only draws that. While it runs it is told
//! what to do over its own local socket (PINE).

use crate::{AppWindow, Ps2, Ps2Game, Ps2Slot, Shell};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::RefCell;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const ID: &str = "linux.armsx2-cheip";
const SLOTS: u8 = 5;

#[derive(Clone, Debug, PartialEq)]
struct Game {
    path: PathBuf,
    title: String,
    region: &'static str,
    /// the disc's number as the emulator writes it: SLUS-20811
    serial: String,
    size: u64,
}

#[derive(Default)]
struct State {
    games: Vec<Game>,
    /// the game to start: its place in the storage and a saved slot
    next: Option<(PathBuf, Option<u8>)>,
    /// the game that runs
    now: Option<Game>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/home/cheip".into())
}

/// The emulator's own folder
fn data() -> PathBuf {
    home().join(".local/share/cheip-apps").join(ID).join(".config/ARMSX2")
}

/// Its settings file
fn ini() -> PathBuf {
    data().join("inis/PCSX2.ini")
}

// ---- the settings file ----

fn ini_get(text: &str, section: &str, key: &str) -> Option<String> {
    let mut inside = false;
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            inside = l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) == Some(section);
        } else if let Some((k, v)) = l.split_once('=').filter(|_| inside) {
            if k.trim() == key {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// The text with one key set; a section or key that was not there is added
fn ini_set(text: &str, section: &str, key: &str, value: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let (mut inside, mut done) = (false, false);
    let line = format!("{key} = {value}");
    let add = |out: &mut Vec<String>| {
        // above the empty line that ends the section
        let at = out.iter().rposition(|l| !l.trim().is_empty()).map_or(0, |n| n + 1);
        out.insert(at, line.clone());
    };
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            if inside && !done {
                add(&mut out);
                done = true;
            }
            inside = t.strip_prefix('[').and_then(|t| t.strip_suffix(']')) == Some(section);
        } else if inside && t.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
            // (a key there twice, as a list, becomes one)
            if !done {
                out.push(line.clone());
                done = true;
            }
            continue;
        }
        out.push(l.to_string());
    }
    if !done {
        if !inside {
            if out.last().is_some_and(|l| !l.is_empty()) {
                out.push(String::new());
            }
            out.push(format!("[{section}]"));
        }
        add(&mut out);
    }
    out.join("\n") + "\n"
}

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

fn write_ini(text: &str) {
    let p = ini();
    let tmp = p.with_extension("ini.new");
    let _ = p.parent().map(std::fs::create_dir_all);
    if let Err(e) = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &p)) {
        eprintln!("ps2: settings not saved: {e}");
    }
}

/// The settings on the page: name, section, key, and the value of each choice
/// (the first is the emulator's own default)
const CHOICES: [(&str, &str, &str, &[&str]); 6] = [
    ("scale", "EmuCore/GS", "upscale_multiplier", &["1", "2", "3"]),
    ("aspect", "EmuCore/GS", "AspectRatio", &["Auto 4:3/3:2", "16:9", "Stretch"]),
    ("draw", "EmuCore/GS", "Renderer", &["-1", "14", "12", "13"]),
    ("skip", "EmuCore/Speedhacks", "EECycleSkip", &["0", "1", "2"]),
    ("fps", "EmuCore/GS", "OsdShowFPS", &["false", "true"]),
    ("speed", "EmuCore/GS", "OsdShowSpeed", &["false", "true"]),
];

fn choice(text: &str, name: &str) -> i32 {
    let Some((_, s, k, v)) = CHOICES.iter().find(|c| c.0 == name) else { return 0 };
    let now = ini_get(text, s, k).unwrap_or_default();
    v.iter().position(|x| *x == now).unwrap_or(0) as i32
}

// ---- the discs ----

/// A disc image's sector (2048 bytes of data)
fn sector(f: &mut std::fs::File, n: u64, len: usize) -> Option<Vec<u8>> {
    let mut b = vec![0; len];
    f.seek(SeekFrom::Start(n * 2048)).ok()?;
    f.read_exact(&mut b).ok()?;
    Some(b)
}

/// The number of a PS2 game from its image. None: not a PS2 game (a PSP's,
/// an installer, a cut-off file)
fn disc_serial(p: &Path) -> Option<String> {
    let mut f = std::fs::File::open(p).ok()?;
    let head = sector(&mut f, 16, 2048)?;
    if &head[1..6] != b"CD001" {
        return None;
    }
    let le = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64;
    let root = sector(&mut f, le(&head[158..162]), (le(&head[166..170]) as usize).min(64 * 1024))?;
    let mut at = 0;
    while at + 33 < root.len() {
        let len = root[at] as usize;
        if len == 0 {
            // a record never crosses a sector: the rest of this one is empty
            at = (at / 2048 + 1) * 2048;
            continue;
        }
        let name = root.get(at + 33..at + 33 + root[at + 32] as usize)?;
        if name.starts_with(b"SYSTEM.CNF") {
            let text = sector(&mut f, le(&root[at + 2..at + 6]), (le(&root[at + 10..at + 14]) as usize).min(4096))?;
            return serial_of(&String::from_utf8_lossy(&text));
        }
        at += len;
    }
    None
}

/// "BOOT2 = cdrom0:\SLUS_208.11;1" is SLUS-20811 (a PS1 disc says BOOT)
fn serial_of(cnf: &str) -> Option<String> {
    let l = cnf.lines().find(|l| l.trim_start().starts_with("BOOT2"))?;
    let file = l.rsplit(['\\', ':', '/']).next()?.split(';').next()?.trim();
    Some(file.replace('_', "-").replace('.', "")).filter(|s| !s.is_empty())
}

/// "Need for Speed - Underground (USA) [!].iso": the name, and where it is from
fn title_of(file: &str) -> (String, &'static str) {
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s).replace('_', " ");
    let cut = stem.find([' ', '(', '[']).and_then(|_| stem.find(['(', '['])).unwrap_or(stem.len());
    let name = stem[..cut].trim();
    let has = |w: &str| stem[cut..].contains(w);
    let region = if has("USA") {
        "USA"
    } else if has("Europe") {
        "Europe"
    } else if has("Japan") {
        "Japan"
    } else {
        ""
    };
    (if name.is_empty() { stem.trim().to_string() } else { name.to_string() }, region)
}

fn walk(dir: &Path, deep: u8, each: &mut dyn FnMut(PathBuf, u64)) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (p, Ok(m)) = (e.path(), std::fs::metadata(e.path())) else { continue };
        if e.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if m.is_dir() && deep > 0 {
            walk(&p, deep - 1, each);
        } else if m.is_file() {
            each(p, m.len());
        }
    }
}

/// The games and the system files (BIOS) in the storage. Slow: on a thread
fn scan() -> (Vec<Game>, Vec<PathBuf>) {
    let (mut games, mut bios) = (Vec::new(), Vec::<PathBuf>::new());
    for d in crate::ctl_wl::user_folders(&home()) {
        walk(&d, 3, &mut |p, size| {
            let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            // a BIOS is 4 MB (8 MB on the late models)
            if ext == "bin" && (size == 4 << 20 || size == 8 << 20) {
                if !bios.iter().any(|b| b.file_name() == p.file_name()) {
                    bios.push(p);
                }
                return;
            }
            let serial = match ext.as_str() {
                "iso" | "iso9660" => match disc_serial(&p) {
                    Some(s) => s,
                    None => return,
                },
                // packed images: what is inside shows only when they start
                "chd" | "zso" => String::new(),
                _ => return,
            };
            let (title, region) = title_of(&name);
            games.push(Game { path: p, title, region, serial, size });
        });
    }
    games.sort_by_key(|g| g.title.to_lowercase());
    bios.sort();
    (games, bios)
}

// ---- saved places ----

/// The slots saved for a game, with when: "SLUS-20811 (1A2B3C4D).03.p2s"
fn saves(serial: &str) -> Vec<(u8, SystemTime)> {
    let mut v: Vec<(u8, SystemTime)> = Vec::new();
    if serial.is_empty() {
        return v;
    }
    for e in std::fs::read_dir(data().join("sstates")).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        let slot = n.strip_prefix(serial).filter(|r| r.starts_with(" (")).and_then(|r| r.strip_suffix(".p2s")).and_then(|r| r.rsplit('.').next()).and_then(|s| s.parse().ok());
        if let (Some(s), Ok(t)) = (slot, e.metadata().and_then(|m| m.modified())) {
            v.push((s, t));
        }
    }
    v.sort_by_key(|s| std::cmp::Reverse(s.1));
    v
}

fn when(t: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(t).format("%d/%m  %H:%M").to_string()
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

// ---- the pages ----

fn show_games(ui: &AppWindow) {
    let g = ui.global::<Ps2>();
    let rows: Vec<Ps2Game> = STATE.with(|s| {
        s.borrow()
            .games
            .iter()
            .map(|x| Ps2Game {
                title: x.title.as_str().into(),
                sub: [x.region.to_string(), crate::files::human_size(x.size)].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("  ·  ").into(),
                letter: x.title.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
                saved: saves(&x.serial).first().map(|s| when(s.1)).unwrap_or_default().into(),
            })
            .collect()
    });
    g.set_games(ModelRc::new(VecModel::from(rows)));
}

fn show_settings(ui: &AppWindow) {
    let g = ui.global::<Ps2>();
    let t = read_ini();
    g.set_scale(choice(&t, "scale"));
    g.set_aspect(choice(&t, "aspect"));
    g.set_draw(choice(&t, "draw"));
    g.set_skip(choice(&t, "skip"));
    g.set_fps(choice(&t, "fps") == 1);
    g.set_speed(choice(&t, "speed") == 1);
}

/// Look for games again; the page keeps what it shows until the answer
fn refresh(ui: &AppWindow) {
    let g = ui.global::<Ps2>();
    if g.get_loading() {
        return;
    }
    g.set_loading(true);
    std::thread::spawn(|| {
        let (games, bios) = scan();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = crate::controller::ui_handle() else { return };
            let g = ui.global::<Ps2>();
            STATE.with(|s| s.borrow_mut().games = games);
            g.set_loading(false);
            show_games(&ui);
            // the BIOS: the one chosen before, else the first there is
            let t = read_ini();
            let chosen = ini_get(&t, "Filenames", "BIOS").unwrap_or_default();
            let name = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let at = bios.iter().position(|p| name(p) == chosen).unwrap_or(0);
            g.set_bios(ModelRc::new(VecModel::from(bios.iter().map(|p| name(p).into()).collect::<Vec<slint::SharedString>>())));
            g.set_bios_now(at as i32);
            BIOS.with(|b| *b.borrow_mut() = bios);
            use_bios(at);
        });
    });
}

thread_local! {
    static BIOS: RefCell<Vec<PathBuf>> = RefCell::default();
}

/// Inside the emulator's own system the storage is /home
fn inside(p: &Path) -> String {
    Path::new("/home").join(p.strip_prefix(home()).unwrap_or(p)).to_string_lossy().to_string()
}

fn use_bios(n: usize) {
    let Some(p) = BIOS.with(|b| b.borrow().get(n).cloned()) else { return };
    let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else { return };
    let old = read_ini();
    let t = ini_set(&old, "Folders", "Bios", &inside(dir));
    let t = ini_set(&t, "Filenames", "BIOS", &name.to_string_lossy());
    if t != old || !ini().exists() {
        write_ini(&t);
    }
}

/// ARMSX2 is opened. True: the games page is shown instead of the program
pub fn takes(ui: &AppWindow, app: &str) -> bool {
    if app != ID || STATE.with(|s| s.borrow().next.is_some()) || crate::ctl_wl::app_pids().iter().any(|(a, _)| a == ID) {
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
    p.set_chosen(-1);
    STATE.with(|s| s.borrow_mut().now = None);
    show_settings(ui);
    refresh(ui);
}

/// What the program is started with: the chosen game
pub fn args(app: &str) -> Vec<String> {
    if app != ID {
        return Vec::new();
    }
    let Some((p, slot)) = STATE.with(|s| s.borrow_mut().next.take()) else { return Vec::new() };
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
    library(ui);
    true
}

/// A game runs on the screen
pub fn playing(ui: &AppWindow) -> bool {
    let g = ui.global::<Shell>();
    g.get_app_open() && g.get_wl_app() && g.get_app_id().as_str() == ID && ui.global::<Ps2>().get_playing()
}

/// The menu inside a game: it waits behind it
pub fn menu(ui: &AppWindow, open: bool) {
    let p = ui.global::<Ps2>();
    if !playing(ui) || p.get_menu() == open {
        return;
    }
    if open {
        let (title, serial) = STATE.with(|s| s.borrow().now.as_ref().map(|g| (g.title.clone(), g.serial.clone())).unwrap_or_default());
        p.set_now(title.into());
        let old = saves(&serial);
        let rows: Vec<Ps2Slot> = (1..=SLOTS)
            .map(|n| {
                let at = old.iter().find(|s| s.0 == n).map(|s| when(s.1));
                Ps2Slot { slot: n as i32, used: at.is_some(), when: at.unwrap_or_default().into() }
            })
            .collect();
        p.set_slots(ModelRc::new(VecModel::from(rows)));
        show_settings(ui);
    }
    p.set_menu(open);
    crate::ctl_wl::pause_app(ID, open);
}

/// The game goes on, and the emulator is asked something meanwhile
fn ask(ui: &AppWindow, done: &'static str, work: impl FnOnce() -> std::io::Result<Vec<u8>> + Send + 'static) {
    menu(ui, false);
    std::thread::spawn(move || match work() {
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

fn play(ui: &AppWindow, n: i32, resume: bool) {
    let Some(game) = STATE.with(|s| s.borrow().games.get(n.max(0) as usize).cloned()) else { return };
    let p = ui.global::<Ps2>();
    if p.get_bios().row_count() == 0 {
        crate::controller::toast(ui, "Add the BIOS of your PS2 first");
        return;
    }
    // the socket the menu speaks to, whatever the file said
    let old = read_ini();
    let t = ini_set(&old, "EmuCore", "EnablePINE", "true");
    if t != old || !ini().exists() {
        write_ini(&t);
    }
    let slot = if resume { saves(&game.serial).first().map(|s| s.0) } else { None };
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.next = Some((game.path.clone(), slot));
        s.now = Some(game);
    });
    p.set_chosen(-1);
    p.set_playing(true);
    crate::ctl_wl::open(ui, ID, false);
}

/// Asked to end, it saves its memory cards; it is closed if it takes too long
fn quit(ui: &AppWindow) {
    menu(ui, false);
    crate::ctl_wl::ask_to_quit(ID);
    slint::Timer::single_shot(Duration::from_secs(8), || {
        let Some(ui) = crate::controller::ui_handle() else { return };
        if ui.global::<Ps2>().get_playing() && crate::ctl_wl::app_pids().iter().any(|(a, _)| a == ID) {
            eprintln!("ps2: the emulator did not end by itself");
            crate::ctl_wl::kill_app(ID);
        }
    });
}

pub fn wire(ui: &AppWindow) {
    let g = ui.global::<Ps2>();
    let on = |f: fn(&AppWindow)| {
        let w = ui.as_weak();
        move || {
            if let Some(ui) = w.upgrade() {
                f(&ui);
            }
        }
    };
    g.on_refresh(on(refresh));
    g.on_quit(on(quit));
    g.on_resume(on(|ui| menu(ui, false)));
    g.on_open_menu(on(|ui| menu(ui, true)));
    let w = ui.as_weak();
    g.on_play(move |n, resume| {
        if let Some(ui) = w.upgrade() {
            play(&ui, n, resume);
        }
    });
    let w = ui.as_weak();
    g.on_save(move |n| {
        if let Some(ui) = w.upgrade() {
            ask(&ui, "Game saved", move || pine(&[0x09, n as u8]));
        }
    });
    let w = ui.as_weak();
    g.on_load(move |n| {
        if let Some(ui) = w.upgrade() {
            ask(&ui, "", move || pine(&[0x0a, n as u8]));
        }
    });
    let w = ui.as_weak();
    g.on_pick_bios(move |n| {
        if let Some(ui) = w.upgrade() {
            ui.global::<Ps2>().set_bios_now(n);
            use_bios(n.max(0) as usize);
        }
    });
    let w = ui.as_weak();
    g.on_set(move |name, n| {
        let Some(ui) = w.upgrade() else { return };
        let Some((_, section, key, v)) = CHOICES.iter().find(|c| c.0 == name.as_str()) else { return };
        let Some(v) = v.get(n.max(0) as usize) else { return };
        if playing(&ui) {
            // the emulator writes its own file: it is asked, not gone behind
            ask(&ui, "", move || pine_set(section, key, v));
        } else {
            write_ini(&ini_set(&read_ini(), section, key, v));
            show_settings(&ui);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_changed_in_place() {
        let t = "[UI]\nSettingsVersion = 1\n\n[EmuCore/GS]\nRenderer = -1\n\n[Pad1]\nUp = SDL-0/DPadUp\n";
        let a = ini_set(t, "EmuCore/GS", "Renderer", "14");
        assert_eq!(a, t.replace("Renderer = -1", "Renderer = 14"));
        let b = ini_set(t, "EmuCore/GS", "upscale_multiplier", "2");
        assert!(b.contains("Renderer = -1\nupscale_multiplier = 2\n\n[Pad1]"), "{b}");
        let c = ini_set(t, "Filenames", "BIOS", "a.bin");
        assert!(c.ends_with("Up = SDL-0/DPadUp\n\n[Filenames]\nBIOS = a.bin\n"), "{c}");
        assert_eq!(ini_get(&c, "Filenames", "BIOS").as_deref(), Some("a.bin"));
        assert_eq!(ini_get(&c, "UI", "BIOS"), None);
        assert_eq!(ini_set("", "A", "b", "c"), "[A]\nb = c\n");
        assert_eq!(ini_set("[A]\nb = 1\nb = 2\n", "A", "b", "3"), "[A]\nb = 3\n");
        assert_eq!(choice(&a, "draw"), 1);
        assert!(ini_get(&first_settings(), "Pad1", "RLeft").is_some());
    }

    #[test]
    fn names_and_numbers() {
        assert_eq!(title_of("Need for Speed - Underground (USA).iso"), ("Need for Speed - Underground".into(), "USA"));
        assert_eq!(title_of("Dark_Cloud_(Europe)_(En,Fr).iso9660"), ("Dark Cloud".into(), "Europe"));
        assert_eq!(title_of("(demo).iso"), ("(demo)".into(), ""));
        assert_eq!(serial_of("BOOT2 = cdrom0:\\SLUS_208.11;1\r\nVER = 1.00\r\n").as_deref(), Some("SLUS-20811"));
        assert_eq!(serial_of("BOOT = cdrom:\\SLUS_005.94;1"), None);
    }

    #[test]
    fn a_disc_is_known_by_what_is_on_it() {
        let mut d = vec![0u8; 2048 * 20];
        d[16 * 2048 + 1..16 * 2048 + 6].copy_from_slice(b"CD001");
        d[16 * 2048 + 158] = 18;
        d[16 * 2048 + 167] = 8;
        let r = 18 * 2048;
        d[r] = 46;
        d[r + 2] = 19;
        d[r + 10] = 40;
        d[r + 32] = 12;
        d[r + 33..r + 45].copy_from_slice(b"SYSTEM.CNF;1");
        d[19 * 2048..19 * 2048 + 29].copy_from_slice(b"BOOT2 = cdrom0:\\SLES_515.94;1");
        let p = std::env::temp_dir().join(format!("cheip-ps2-{}.iso", std::process::id()));
        std::fs::write(&p, &d).unwrap();
        assert_eq!(disc_serial(&p).as_deref(), Some("SLES-51594"));
        // cut off: not a game
        std::fs::write(&p, &d[..17 * 2048]).unwrap();
        assert_eq!(disc_serial(&p), None);
        std::fs::remove_file(&p).unwrap();
    }
}
