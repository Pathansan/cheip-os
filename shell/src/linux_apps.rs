//! Linux apps in the Store: the graphical apps of the system's own
//! repositories (Alpine) that work on a phone, installed with apk by the
//! helper and opened as Wayland windows like the browser.
//!
//! The list is system/linux-apps.tsv, made by scripts/linux-apps.py from
//! Alpine's catalogue and kept to the apps that were opened, one by one, in
//! the shell's own window code (scripts/linux-apps-tested.tsv). The helper
//! reads the same file: it installs nothing that is not in it

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

const LIST: &str = include_str!("../../system/linux-apps.tsv");
const DESKTOP_FILES: &str = "/usr/share/applications";

pub struct App {
    /// the package, or package+app when one package brings several
    pub id: String,
    pub pkg: &'static str,
    /// desktop file id (often the Wayland app_id too)
    pub desktop: &'static str,
    /// its id in Alpine's catalogue, where its pictures are found
    pub component: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    /// made for a phone's screen; the others are for a bigger one and are
    /// shown smaller
    pub phone: bool,
    /// still known (to open and remove it) but no longer offered
    pub hidden: bool,
    /// a terminal: Esc, Tab and Ctrl are half of its keyboard
    pub terminal: bool,
    /// a game or emulator: the whole screen, its bars out of the way
    pub full: bool,
    /// to download, MB, on a phone with none of its libraries
    pub mb: u32,
    /// memory it takes when it has just opened, MB
    pub mem: u32,
    /// picture names in the catalogue: the icon, then the screenshots
    pub icon: &'static str,
    pub shots: Vec<&'static str>,
    pub license: &'static str,
    summary: &'static str,
    /// (language, summary)
    summaries: Vec<(&'static str, &'static str)>,
    about: &'static str,
}

impl App {
    /// What it is, a few lines
    pub fn about(&self) -> String {
        self.about.replace("\\n", "\n")
    }

    /// The app's one line, in the phone's language when Alpine has it
    pub fn summary(&self, lang: &str) -> &'static str {
        self.summaries.iter().find(|(l, _)| *l == lang).map(|(_, s)| *s).unwrap_or(self.summary)
    }
}

/// The apps built for `arch` (a letter: a aarch64, 7 armv7, 8 x86, 6 x86_64)
fn parse(list: &'static str, arch: char) -> Vec<App> {
    let mut lines = list.lines();
    let head: Vec<&str> = lines.next().unwrap_or("").split('\t').collect();
    let col = |n: &str| head.iter().position(|h| *h == n).unwrap_or(usize::MAX);
    let (pkg, app, desktop, component, name, category) = (col("package"), col("app"), col("desktop"), col("component"), col("name"), col("category"));
    let (fit, kind, mb, mem, arches) = (col("fit"), col("kind"), col("mb"), col("mem"), col("arches"));
    let (icon, shots, license, summary, about) = (col("icon"), col("shots"), col("license"), col("summary"), col("about"));
    let langs: Vec<(usize, &'static str)> = head.iter().enumerate().filter_map(|(i, h)| h.strip_prefix("summary_").map(|l| (i, l))).collect();
    lines
        .filter_map(|l| {
            let f: Vec<&'static str> = l.split('\t').collect();
            let at = |i: usize| f.get(i).copied().unwrap_or("");
            if at(pkg).is_empty() || at(desktop).is_empty() || !at(arches).contains(arch) {
                return None;
            }
            Some(App {
                id: if at(app).is_empty() { at(pkg).to_string() } else { format!("{}+{}", at(pkg), at(app)) },
                pkg: at(pkg),
                desktop: at(desktop),
                component: at(component),
                name: at(name),
                category: at(category),
                phone: at(fit) == "2",
                hidden: at(fit) == "0",
                terminal: at(kind) == "terminal",
                full: at(kind) == "full",
                mb: at(mb).parse().unwrap_or(0),
                mem: at(mem).parse().unwrap_or(0),
                icon: at(icon),
                shots: at(shots).split(' ').filter(|s| !s.is_empty()).collect(),
                license: at(license),
                summary: at(summary),
                summaries: langs.iter().map(|(i, l)| (*l, at(*i))).filter(|(_, s)| !s.is_empty()).collect(),
                about: at(about),
            })
        })
        .collect()
}

/// Every app known on this kind of processor, in the Store's order
pub fn apps() -> &'static [App] {
    static APPS: OnceLock<Vec<App>> = OnceLock::new();
    APPS.get_or_init(|| {
        parse(
            LIST,
            match std::env::consts::ARCH {
                "arm" => '7',
                "x86" => '8',
                "x86_64" => '6',
                _ => 'a',
            },
        )
    })
}

/// Offered on a phone with `ram_mb` of memory: an app that would take most
/// of it is not (it can still be opened and removed where it is installed)
pub fn offered(a: &App, ram_mb: u64) -> bool {
    !a.hidden && (ram_mb == 0 || a.mem as u64 * 5 <= ram_mb * 2)
}

pub fn shell_id(a: &App) -> String {
    format!("linux.{}", a.id)
}

/// Terminals to type commands in: the ones Developer options > Administrator
/// access in terminals is about. Not CuteCom, which Alpine files under
/// terminals but talks to serial ports; Black Box is one and is not filed so
pub fn command_line(id: &str) -> bool {
    by_id(id).is_some_and(|a| a.pkg == "blackbox-terminal" || (a.terminal && a.pkg != "cutecom"))
}

pub fn by_id(id: &str) -> Option<&'static App> {
    let id = id.strip_prefix("linux.")?;
    apps().iter().find(|a| a.id == id)
}

/// The desktop files on the phone, read again only when their folder changed
fn desktop_files() -> Arc<HashSet<String>> {
    static SEEN: Mutex<Option<(SystemTime, Arc<HashSet<String>>)>> = Mutex::new(None);
    let at = std::fs::metadata(DESKTOP_FILES).and_then(|m| m.modified()).ok();
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let (Some(at), Some((t, v))) = (at, &*seen) {
        if *t == at {
            return v.clone();
        }
    }
    let v: Arc<HashSet<String>> = Arc::new(
        std::fs::read_dir(DESKTOP_FILES)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".desktop")).map(String::from))
            .collect(),
    );
    // a folder changed this very moment may still be changing
    *seen = at.filter(|t| t.elapsed().map(|e| e > Duration::from_secs(2)).unwrap_or(false)).map(|t| (t, v.clone()));
    v
}

/// Packages with several apps (Simon Tatham's 39 puzzles): only the ones
/// chosen in the Store count as installed. One id per line
fn chosen_file() -> PathBuf {
    crate::store::Store::data_dir().join("linux-apps")
}

static CHOSEN: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn with_chosen<R>(f: impl FnOnce(&mut HashSet<String>) -> R) -> R {
    let mut c = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
    f(c.get_or_insert_with(|| std::fs::read_to_string(chosen_file()).unwrap_or_default().lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()))
}

/// Mark one app of a package with several as wanted, or not any more. True
/// when no other app of its package is wanted
pub fn choose(a: &App, on: bool) -> bool {
    if !a.id.contains('+') {
        return true;
    }
    let (text, last) = with_chosen(|c| {
        if on {
            c.insert(a.id.clone());
        } else {
            c.remove(&a.id);
        }
        let mut v: Vec<&str> = c.iter().map(|s| s.as_str()).collect();
        v.sort();
        let of_pkg = format!("{}+", a.pkg);
        (v.join("\n"), !c.iter().any(|x| *x != a.id && x.starts_with(&of_pkg)))
    });
    let f = chosen_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(&f, text + "\n");
    last
}

/// The package is there (for one with several apps: whichever is wanted)
pub fn present(a: &App) -> bool {
    desktop_files().contains(a.desktop)
}

pub fn installed(a: &App) -> bool {
    present(a) && (!a.id.contains('+') || with_chosen(|c| c.contains(&a.id)))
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
            if let Some(v) = l.strip_prefix(key).and_then(|r| r.trim_start().strip_prefix('=')) {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// The words of a desktop file's Exec line: quoted ones whole, the codes for
/// files and names (%f, %U, %c) left out
fn exec_words(exec: &str) -> Vec<String> {
    let mut out = Vec::new();
    // a backslash is written twice in a desktop file
    let exec = exec.replace("\\\\", "\\");
    let mut c = exec.chars().peekable();
    loop {
        while c.peek().is_some_and(|x| x.is_whitespace()) {
            c.next();
        }
        if c.peek().is_none() {
            return out;
        }
        let (mut word, mut quoted, mut any) = (String::new(), false, false);
        while let Some(x) = c.next() {
            match x {
                '"' => {
                    quoted = !quoted;
                    any = true;
                }
                '\\' if quoted => word.extend(c.next()),
                '%' => match c.next() {
                    Some('%') => word.push('%'),
                    _ => {}
                },
                x if x.is_whitespace() && !quoted => break,
                x => word.push(x),
            }
        }
        if any || !word.is_empty() {
            out.push(word);
        }
    }
}

fn in_path(prog: &str) -> bool {
    if prog.starts_with('/') {
        return Path::new(prog).exists();
    }
    std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin:/usr/sbin:/sbin".into()).split(':').any(|d| Path::new(d).join(prog).exists())
}

/// How an app is started, from its Exec line. `there`: this program exists;
/// `service`: the Exec line of a program the session bus starts
fn start_words(exec: &str, there: impl Fn(&str) -> bool, service: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let mut v = exec_words(exec);
    // "gapplication launch ID": the session bus starts the program, outside
    // the app's own sandbox and without the shell's settings for apps. The
    // program itself first, then the call that brings up its window
    if v.len() == 3 && v[0] == "gapplication" && v[1] == "launch" && v[2].chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
        if let Some(own) = service(&v[2]).map(|e| exec_words(&e)).filter(|w| !w.is_empty()) {
            let id = v.remove(2);
            v = vec!["sh".into(), "-c".into(), format!("\"$@\" & gdbus wait --session --timeout 20 {id} && gapplication launch {id}; wait"), "sh".into()];
            v.extend(own);
        }
        return v;
    }
    // Alpine's puzzles: the files say sgt-pearl, the program is pearl
    if let Some(short) = v.first().and_then(|p| p.strip_prefix("sgt-")).map(String::from) {
        if !there(&v[0]) && there(&short) {
            v[0] = short;
        }
    }
    v
}

/// The command line that starts an app
pub fn command(id: &str) -> Option<Vec<String>> {
    let a = by_id(id)?;
    let text = std::fs::read_to_string(Path::new(DESKTOP_FILES).join(format!("{}.desktop", a.desktop))).ok()?;
    let service = |id: &str| {
        let t = std::fs::read_to_string(format!("/usr/share/dbus-1/services/{id}.service")).ok()?;
        t.lines().find_map(|l| l.trim().strip_prefix("Exec=").map(String::from))
    };
    let v = start_words(&desktop_field(&text, "Exec")?, in_path, service);
    (!v.is_empty()).then_some(v)
}

/// The app's icon on the phone: the biggest PNG, else the SVG
pub fn icon(a: &App) -> Option<PathBuf> {
    // the home asks for every app each time it is drawn up
    static FOUND: Mutex<Vec<(String, PathBuf)>> = Mutex::new(Vec::new());
    let mut found = FOUND.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = found.iter().position(|(id, _)| *id == a.id) {
        if found[i].1.exists() {
            return Some(found[i].1.clone());
        }
        found.swap_remove(i);
    }
    let p = find_icon(a)?;
    found.push((a.id.clone(), p.clone()));
    Some(p)
}

fn find_icon(a: &App) -> Option<PathBuf> {
    let name = std::fs::read_to_string(Path::new(DESKTOP_FILES).join(format!("{}.desktop", a.desktop))).ok().and_then(|t| desktop_field(&t, "Icon")).unwrap_or_else(|| a.desktop.to_string());
    if name.starts_with('/') {
        return Some(PathBuf::from(name)).filter(|p| p.exists() && p.extension().is_some_and(|e| e == "png" || e == "svg"));
    }
    let name = name.strip_suffix(".png").or_else(|| name.strip_suffix(".svg")).unwrap_or(&name);
    for size in ["256x256", "192x192", "128x128", "96x96", "512x512"] {
        let p = PathBuf::from(format!("/usr/share/icons/hicolor/{size}/apps/{name}.png"));
        if p.exists() {
            return Some(p);
        }
    }
    [
        format!("/usr/share/icons/hicolor/scalable/apps/{name}.svg"),
        format!("/usr/share/icons/hicolor/64x64/apps/{name}.png"),
        format!("/usr/share/icons/hicolor/48x48/apps/{name}.png"),
        format!("/usr/share/pixmaps/{name}.svg"),
        format!("/usr/share/pixmaps/{name}.png"),
        format!("/usr/share/icons/breeze/apps/64/{name}.svg"),
        format!("/usr/share/icons/breeze/apps/48/{name}.svg"),
        format!("/usr/share/icons/Adwaita/scalable/apps/{name}.svg"),
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|p| p.exists())
}

/// Installed Linux apps: (package, name), for Settings > Storage. A package
/// with several apps counts once
pub fn installed_pkgs() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = Vec::new();
    for a in installed_apps() {
        if !v.iter().any(|(p, _)| p == a.pkg) {
            v.push((a.pkg.to_string(), a.name.to_string()));
        }
    }
    v
}

/// Installed Linux apps for the home
pub fn installed_apps() -> Vec<&'static App> {
    // one look at the folder for the whole list
    let there = desktop_files();
    apps().iter().filter(|a| there.contains(a.desktop) && installed(a)).collect()
}

/// The Wayland app_id belongs to this Linux app
pub fn matches_app_id(app_id_lower: &str) -> Option<String> {
    if app_id_lower.is_empty() {
        return None;
    }
    let is = |a: &App| installed(a) && app_id_lower == a.desktop.to_lowercase();
    let near = |a: &App| installed(a) && app_id_lower == a.pkg;
    apps().iter().find(|a| is(a)).or_else(|| apps().iter().find(|a| near(a))).map(shell_id)
}

pub fn progress_file(pkg: &str) -> PathBuf {
    Path::new("/run").join(format!("cheip-linux-{pkg}.progress"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_reads_well() {
        let cats = ["Games", "Social", "Internet", "Music & video", "Photos & graphics", "Books & news", "Office", "Tools", "Education", "Developer", "System"];
        let mut ids = HashSet::new();
        for arch in ['a', '7', '8', '6'] {
            let v = parse(LIST, arch);
            assert!(v.len() > 100, "{arch}: {}", v.len());
            for a in &v {
                assert!(cats.contains(&a.category), "{}: category {}", a.id, a.category);
                assert!(!a.name.is_empty() && !a.summary.is_empty() && !a.about.is_empty(), "{} says nothing", a.id);
                assert!(a.mb > 0, "{}: no size", a.id);
                // names that go into commands and addresses
                assert!(a.id.chars().all(|c| c.is_ascii_alphanumeric() || "+._-".contains(c)), "{}", a.id);
                assert!(!a.pkg.starts_with('-') && !a.component.contains("..") && !a.icon.contains('/'), "{}", a.id);
            }
        }
        for a in parse(LIST, 'a') {
            assert!(ids.insert(a.id.clone()), "{} twice", a.id);
        }
        // the ones offered before the big list are still known
        for old in ["amberol", "foliate", "tuba", "dialect", "gnome-console", "gnome-chess", "gnome-text-editor", "loupe", "gnome-weather", "gnome-sudoku", "warp", "flare", "dino", "komikku", "solanum", "gnome-mines"] {
            assert!(ids.contains(old), "{old} is gone");
        }
    }

    #[test]
    fn only_command_lines_get_out_of_the_sandbox() {
        for id in ["linux.gnome-console", "linux.blackbox-terminal", "linux.foot"] {
            assert!(command_line(id), "{id}");
        }
        for id in ["linux.cutecom", "linux.gnome-chess", "linux.nothing", "gnome-console", "browser", ""] {
            assert!(!command_line(id), "{id}");
        }
    }

    #[test]
    fn languages_and_memory() {
        let list = "package\tapp\tdesktop\tcomponent\tname\tcategory\tfit\tkind\tmb\tmem\tarches\textra\ticon\tshots\tlicense\tsummary\tsummary_it\tabout\n\
            warp\t\tapp.drey.Warp\tapp.drey.Warp\tWarp\tTools\t2\t\t19\t90\ta7\t\twarp.png\timage-1_orig.png image-2_orig.png\tGPL\tSend files\tInvia file\tText.\n\
            puz\tone\tone\tone\tOne\tGames\t1\tterminal\t2\t600\ta\t\t\t\t\tPuzzle\t\tText.\n";
        let v = parse(list, 'a');
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].summary("it"), v[0].summary("hu"), v[1].summary("it")), ("Invia file", "Send files", "Puzzle"));
        assert_eq!((v[0].id.as_str(), v[1].id.as_str(), v[0].shots.len()), ("warp", "puz+one", 2));
        assert!(offered(&v[0], 738) && !offered(&v[1], 738) && offered(&v[1], 3000));
        assert_eq!(parse(list, '7').len(), 1);
        assert!(v[0].phone && !v[0].terminal && !v[1].phone && v[1].terminal);
    }

    #[test]
    fn exec_lines() {
        let w = |s: &str| exec_words(s);
        assert_eq!(w("gimp-3.0 %U"), ["gimp-3.0"]);
        assert_eq!(w("env GDK_BACKEND=wayland app --new-window %f"), ["env", "GDK_BACKEND=wayland", "app", "--new-window"]);
        assert_eq!(w(r#""/opt/my app/run" --name="a b" 100%%"#), ["/opt/my app/run", "--name=a b", "100%"]);
        assert_eq!(w(r#"sh -c "echo \"hi\" \$HOME""#), ["sh", "-c", "echo \"hi\" $HOME"]);
        assert_eq!(w("app --title %c -i %i"), ["app", "--title", "-i"]);
        assert!(w("  ").is_empty());
    }

    #[test]
    fn how_apps_start() {
        let none = |_: &str| None;
        assert_eq!(start_words("sgt-pearl", |p| p == "pearl", none), ["pearl"]);
        assert_eq!(start_words("sgt-pearl", |_| true, none), ["sgt-pearl"]);
        let v = start_words("gapplication launch org.gnome.Maps %U", |_| true, |id| (id == "org.gnome.Maps").then(|| "/usr/bin/gnome-maps --gapplication-service".into()));
        assert_eq!(v[0..2], ["sh", "-c"]);
        assert!(v[2].contains("gapplication launch org.gnome.Maps"));
        assert_eq!(v[4..], ["/usr/bin/gnome-maps", "--gapplication-service"]);
        // no service file: as written
        assert_eq!(start_words("gapplication launch org.x", |_| true, none), ["gapplication", "launch", "org.x"]);
    }

    #[test]
    fn desktop_entries() {
        let t = "[Desktop Action New]\nExec=wrong\n[Desktop Entry]\nName=X\nExec = right %u\nIcon=x\n[Other]\nIcon=y\n";
        assert_eq!(desktop_field(t, "Exec").as_deref(), Some("right %u"));
        assert_eq!(desktop_field(t, "Icon").as_deref(), Some("x"));
        assert_eq!(desktop_field(t, "Path"), None);
    }
}
