//! Linux apps in the Store: a curated set of light GTK apps from Alpine
//! (the same repositories as the system), installed with apk by the helper
//! and opened as Wayland windows like the browser. Each one was checked
//! for armv7 on Alpine edge (02/12/2026). 0.5.9: only light apps made for
//! touch are offered; heavy ones (WebKit, GL) stay known only for removal
//!
//! N9: the list comes from /usr/share/cheip/linux-apps.json (every armv7
//! desktop app of Alpine edge, tools/build-store-catalog-alpine.py). The
//! hand-picked ones are offered when browsing, the rest is found by search.
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use serde::Deserialize;

pub struct Curated {
    pub pkg: &'static str,
    pub name: &'static str,
    pub summary: &'static str,
    pub category: &'static str,
    /// desktop file id (also the Wayland app_id)
    pub desktop: &'static str,
    pub about: &'static str,
    /// still known (to open and remove it if installed) but no longer offered:
    /// its layout does not fit a phone
    pub hidden: bool,
    /// download size in bytes, 0 unknown
    pub size: u64,
}

const CATALOG: &str = "/usr/share/cheip/linux-apps.json";
const ICONS: &str = "/usr/share/cheip/app-icons";

#[derive(Deserialize)]
struct Entry {
    pkg: String,
    name: String,
    summary: String,
    category: String,
    desktop: String,
    about: String,
    size: u64,
    pick: bool,
}

/// Every Linux app the Store knows: read once, kept for the life of the shell
pub fn all() -> &'static [Curated] {
    static ALL: OnceLock<Vec<Curated>> = OnceLock::new();
    ALL.get_or_init(|| {
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        let read = || -> Option<Vec<Entry>> { serde_json::from_slice(&std::fs::read(CATALOG).ok()?).ok() };
        match read() {
            Some(l) if !l.is_empty() => l
                .into_iter()
                .map(|e| Curated {
                    pkg: leak(e.pkg),
                    name: leak(e.name),
                    summary: leak(e.summary),
                    category: leak(e.category),
                    desktop: leak(e.desktop),
                    about: leak(e.about),
                    hidden: !e.pick,
                    size: e.size,
                })
                .collect(),
            // no list on this system: the built-in few
            _ => CURATED.iter().map(|c| Curated { ..*c }).collect(),
        }
    })
}

/// Apps matching a search, best first: the name, then the rest; the
/// hand-picked before the others. Never more than `max` rows
pub fn search(q: &str, max: usize) -> Vec<&'static Curated> {
    let q = q.trim().to_lowercase();
    let mut v: Vec<(u8, &'static Curated)> = all()
        .iter()
        .filter_map(|c| {
            let name = c.name.to_lowercase();
            let rank = if name == q || c.pkg == q {
                0
            } else if name.starts_with(&q) {
                1
            } else if name.contains(&q) || c.pkg.contains(q.as_str()) {
                2
            } else if c.summary.to_lowercase().contains(&q) || c.category.to_lowercase().contains(&q) {
                4
            } else {
                return None;
            };
            Some((rank + u8::from(c.hidden && rank > 0), c))
        })
        .collect();
    v.sort_by_key(|(r, _)| *r);
    v.into_iter().take(max).map(|(_, c)| c).collect()
}

pub const CURATED: &[Curated] = &[
    // N9: Alpine package names (edge armv7); used only without the catalog file
    Curated { pkg: "gnome-text-editor", name: "Text Editor", summary: "Write and edit text files", category: "Tools", desktop: "org.gnome.TextEditor", about: "A simple text editor with tabs, search, dark mode and autosave.", hidden: false, size: 0 },
    Curated { pkg: "gnome-console", name: "Console", summary: "A terminal for the phone", category: "Tools", desktop: "org.gnome.Console", about: "Run commands on the phone, with tabs and a touch keyboard.", hidden: false, size: 0 },
    Curated { pkg: "warp", name: "Warp", summary: "Send files to a computer or phone", category: "Tools", desktop: "app.drey.Warp", about: "Sends files between devices with a short code, over the internet, encrypted end to end.", hidden: false, size: 0 },
    Curated { pkg: "dialect", name: "Dialect", summary: "Translate text between languages", category: "Tools", desktop: "app.drey.Dialect", about: "Translates text with free translation services, with pronunciation and history.", hidden: false, size: 0 },
    Curated { pkg: "amberol", name: "Amberol", summary: "A small, beautiful music player", category: "Music", desktop: "io.bassi.Amberol", about: "Plays your music files with the album colors behind them.", hidden: false, size: 0 },
    Curated { pkg: "tuba", name: "Tuba", summary: "Mastodon and the Fediverse", category: "Social", desktop: "dev.geopjr.Tuba", about: "Follow people on Mastodon and the Fediverse: timelines, replies, notifications, made for phones.", hidden: false, size: 0 },
    Curated { pkg: "dino", name: "Dino", summary: "Chat over XMPP", category: "Social", desktop: "im.dino.Dino", about: "Modern XMPP chat with encryption, group chats and file sharing.", hidden: false, size: 0 },
    Curated { pkg: "gnome-chess", name: "Chess", summary: "Play chess against the phone", category: "Games", desktop: "org.gnome.Chess", about: "Chess against the computer or a friend, at several levels.", hidden: false, size: 0 },
    Curated { pkg: "gnome-mines", name: "Mines", summary: "Clear the field, mind the mines", category: "Games", desktop: "org.gnome.Mines", about: "The puzzle of the hidden mines, in small, medium and large fields.", hidden: false, size: 0 },
    Curated { pkg: "gnome-sudoku", name: "Sudoku", summary: "The classic number puzzle", category: "Games", desktop: "org.gnome.Sudoku", about: "Sudoku at four levels, with hints and notes.", hidden: false, size: 0 },
    Curated { pkg: "loupe", name: "Image Viewer", summary: "Look at photos and pictures", category: "Photos", desktop: "org.gnome.Loupe", about: "Opens photos and pictures fast, with zoom and rotate by touch.", hidden: false, size: 0 },
];

pub fn shell_id(pkg: &str) -> String {
    format!("linux.{pkg}")
}

pub fn by_id(id: &str) -> Option<&'static Curated> {
    let pkg = id.strip_prefix("linux.")?;
    all().iter().find(|c| c.pkg == pkg)
}

fn desktop_path(c: &Curated) -> PathBuf {
    PathBuf::from(format!("/usr/share/applications/{}.desktop", c.desktop))
}

/// Names in the applications folder, read again only when it changes: the
/// list is long and this is asked for every app each time the home is built
fn desktops() -> HashSet<String> {
    static SEEN: Mutex<Option<(SystemTime, HashSet<String>)>> = Mutex::new(None);
    let dir = Path::new("/usr/share/applications");
    let Ok(at) = std::fs::metadata(dir).and_then(|m| m.modified()) else { return HashSet::new() };
    let mut g = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, s)) = g.as_ref() {
        // a change in the same clock tick as the last read would be missed
        if *t == at && at.elapsed().is_ok_and(|e| e.as_secs() > 3) {
            return s.clone();
        }
    }
    let s: HashSet<String> = std::fs::read_dir(dir)
        .map(|d| d.flatten().filter_map(|e| e.file_name().to_str()?.strip_suffix(".desktop").map(String::from)).collect())
        .unwrap_or_default();
    *g = Some((at, s.clone()));
    s
}

pub fn installed(c: &Curated) -> bool {
    desktop_path(c).exists()
}

/// Every installed app of the list
pub fn installed_all() -> Vec<&'static Curated> {
    let d = desktops();
    all().iter().filter(|c| d.contains(c.desktop)).collect()
}

/// The list's own picture of an app, for before it is installed
pub fn store_icon(c: &Curated) -> Option<PathBuf> {
    Some(PathBuf::from(format!("{ICONS}/{}.png", c.pkg))).filter(|p| p.exists())
}

fn desktop_field(text: &str, key: &str) -> Option<String> {
    let mut in_entry = false;
    for l in text.lines() {
        let l = l.trim();
        if l.starts_with('[') {
            in_entry = l == "[Desktop Entry]";
            continue;
        }
        if in_entry {
            if let Some(v) = l.strip_prefix(key).and_then(|r| r.strip_prefix('=')) {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// The command line from the desktop file, without the %f %U field codes
pub fn command(id: &str) -> Option<Vec<String>> {
    let c = by_id(id)?;
    let text = std::fs::read_to_string(desktop_path(c)).ok()?;
    let exec = desktop_field(&text, "Exec")?;
    let mut argv: Vec<String> = exec.split_whitespace().filter(|a| !a.starts_with('%')).map(|a| a.trim_matches('"').to_string()).collect();
    // a starter of the phone's own for this program wins over the package's
    if let Some(name) = argv.first().and_then(|a| a.strip_prefix("/usr/bin/")) {
        let own = format!("/usr/local/bin/{name}");
        if Path::new(&own).exists() {
            argv[0] = own;
        }
    }
    (!argv.is_empty()).then_some(argv)
}

/// The app's icon from the icon theme: the biggest PNG, else the SVG
pub fn icon(c: &Curated) -> Option<PathBuf> {
    let name = std::fs::read_to_string(desktop_path(c)).ok().and_then(|t| desktop_field(&t, "Icon")).unwrap_or_else(|| c.desktop.to_string());
    if name.starts_with('/') {
        return Some(PathBuf::from(name)).filter(|p| p.exists());
    }
    for size in ["256x256", "128x128", "96x96", "64x64", "48x48"] {
        let p = PathBuf::from(format!("/usr/share/icons/hicolor/{size}/apps/{name}.png"));
        if p.exists() {
            return Some(p);
        }
    }
    let svg = PathBuf::from(format!("/usr/share/icons/hicolor/scalable/apps/{name}.svg"));
    if svg.exists() {
        return Some(svg);
    }
    let pix = PathBuf::from(format!("/usr/share/pixmaps/{name}.png"));
    pix.exists().then_some(pix)
}

/// Installed Linux apps: (package, name), for Settings > Storage
pub fn installed_pkgs() -> Vec<(String, String)> {
    installed_all().into_iter().map(|c| (c.pkg.to_string(), c.name.to_string())).collect()
}

/// Installed Linux apps for the home: (shell id, name, icon)
pub fn installed_apps() -> Vec<(String, String, Option<PathBuf>)> {
    installed_all().into_iter().map(|c| (shell_id(c.pkg), c.name.to_string(), icon(c).or_else(|| store_icon(c)))).collect()
}

/// The Wayland app_id belongs to this Linux app
pub fn matches_app_id(app_id_lower: &str) -> Option<String> {
    let inst = installed_all();
    // the exact id first: with a long list a short package name fits by chance
    let exact = inst.iter().find(|c| app_id_lower == c.desktop.to_lowercase() || app_id_lower == c.pkg);
    let near = || {
        inst.iter().find(|c| {
            let p = c.pkg.strip_prefix("gnome-").unwrap_or(c.pkg);
            p.len() >= 4 && app_id_lower.contains(p)
        })
    };
    exact.or_else(near).map(|c| shell_id(c.pkg))
}

pub fn progress_file(pkg: &str) -> PathBuf {
    Path::new("/run").join(format!("cheip-linux-{pkg}.progress"))
}
