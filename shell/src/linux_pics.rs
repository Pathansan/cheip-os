//! Pictures of the Linux apps in the Store: icons and screenshots from
//! Alpine's own app catalogue, fetched only for what is on the screen and
//! kept in the cache.
//!
//! The address of an app's pictures changes with every new version of the
//! app: a small index (40 KB, read again after two days) says where they are

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::linux_apps::App;

const SITE: &str = "https://appstream.alpinelinux.org";
const REPOS: [&str; 3] = ["main", "community", "testing"];
/// The index is read again after this long
const INDEX_AGE: Duration = Duration::from_secs(2 * 24 * 3600);

/// The cache folder (the Store's)
fn dir() -> PathBuf {
    let d = crate::media::cache_dir().join("store");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn file_name(a: &App, what: &str) -> String {
    format!("linux-{}-{what}.png", a.id)
}

/// Where the app's icon is kept once the Store has shown it
pub fn icon_file(a: &App) -> PathBuf {
    crate::media::cache_dir().join("store").join(file_name(a, "icon"))
}

fn get(url: &str, most: u64) -> Option<Vec<u8>> {
    let r = ureq::get(url).set("User-Agent", "CheipOS (store)").timeout(Duration::from_secs(25)).call().ok()?;
    let mut b = Vec::new();
    r.into_reader().take(most).read_to_end(&mut b).ok()?;
    (!b.is_empty()).then_some(b)
}

/// Whole or not at all: a picture cut short by a lost connection would stay
fn keep(f: &Path, b: &[u8]) -> bool {
    let part = f.with_extension("part");
    std::fs::write(&part, b).is_ok() && std::fs::rename(&part, f).is_ok()
}

fn arch() -> &'static str {
    match std::env::consts::ARCH {
        "arm" => "armv7",
        a => a,
    }
}

/// An app's id in the catalogue -> the folder of its pictures
fn read_index(gz: &[u8]) -> Option<HashMap<String, String>> {
    let mut t = String::new();
    flate2::read::GzDecoder::new(gz).take(4 << 20).read_to_string(&mut t).ok()?;
    let m: HashMap<String, String> = serde_json::from_str(&t).ok()?;
    // it goes into an address: only what such a folder looks like
    Some(m.into_iter().filter(|(_, f)| !f.contains("..") && f.chars().all(|c| c.is_ascii_alphanumeric() || "/._+-".contains(c))).collect())
}

/// The index of all repositories; `again`: a picture was not where it said
fn folders(again: bool) -> Arc<HashMap<String, String>> {
    static KNOWN: Mutex<Option<(Instant, Arc<HashMap<String, String>>)>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, m)) = &*known {
        if at.elapsed() < if again { Duration::from_secs(600) } else { INDEX_AGE } {
            return m.clone();
        }
    }
    let mut all = HashMap::new();
    for repo in REPOS {
        let f = dir().join(format!("linux-index-{repo}.json.gz"));
        let fresh = !again && std::fs::metadata(&f).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e < INDEX_AGE);
        if !fresh {
            if let Some(b) = get(&format!("{SITE}/data/edge/{repo}/CID-Index-{}.json.gz", arch()), 2 << 20).filter(|b| read_index(b).is_some()) {
                keep(&f, &b);
            }
        }
        all.extend(std::fs::read(&f).ok().and_then(|b| read_index(&b)).unwrap_or_default());
    }
    let all = Arc::new(all);
    // nothing at all: no network a moment ago, tried again next time
    *known = (!all.is_empty()).then(|| (Instant::now(), all.clone()));
    all
}

/// One picture of an app, from the cache or the network
fn picture(a: &App, name: &str, f: PathBuf) -> Option<PathBuf> {
    if f.exists() {
        return Some(f);
    }
    if a.component.is_empty() || name.contains('/') {
        return None;
    }
    let mut before = String::new();
    for again in [false, true] {
        let Some(folder) = folders(again).get(a.component).cloned() else { continue };
        if folder == before {
            break;
        }
        let kind = if name.starts_with("image-") { "screenshots" } else { "icons/128x128" };
        if let Some(b) = get(&format!("{SITE}/media/edge/{folder}/{kind}/{name}"), 8 << 20) {
            if b.starts_with(b"\x89PNG") && keep(&f, &b) {
                return Some(f);
            }
        }
        before = folder;
    }
    None
}

/// The app's icon, 128 pixels
pub fn icon(a: &App) -> Option<PathBuf> {
    if a.icon.is_empty() {
        return None;
    }
    picture(a, a.icon, icon_file(a))
}

/// The app's screenshots, one after the other: `each` gets them as they come
pub fn shots(a: &App, mut each: impl FnMut(PathBuf)) {
    for (i, name) in a.shots.iter().enumerate() {
        if let Some(p) = picture(a, name, dir().join(file_name(a, &format!("shot{i}")))) {
            each(p);
        }
    }
}

/// Icons asked for by the rows on the screen, the newest first: `done` gets
/// each one, on a thread of its own. Two at a time, and one that is not to be
/// had is not asked for again
pub fn want_icon(a: &'static App, online: bool, done: fn(&'static App, PathBuf)) {
    static QUEUE: Mutex<(Vec<&'static App>, usize)> = Mutex::new((Vec::new(), 0));
    static MISSING: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let missing = || MISSING.lock().unwrap_or_else(|e| e.into_inner());
    if !icon_file(a).exists() && (!online || missing().contains(&a.id.as_str())) {
        return;
    }
    let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    q.0.retain(|x| x.id != a.id);
    q.0.push(a);
    // scrolled far past: those are not on the screen any more
    if q.0.len() > 40 {
        q.0.remove(0);
    }
    if q.1 >= 2 {
        return;
    }
    q.1 += 1;
    drop(q);
    std::thread::spawn(move || loop {
        let next = {
            let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            let n = q.0.pop();
            if n.is_none() {
                q.1 -= 1;
            }
            n
        };
        let Some(a) = next else { return };
        match icon(a) {
            Some(p) => done(a, p),
            None => MISSING.lock().unwrap_or_else(|e| e.into_inner()).push(a.id.as_str()),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_reads_and_refuses_odd_folders() {
        use std::io::Write;
        let gz = |t: &str| {
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            e.write_all(t.as_bytes()).unwrap();
            e.finish().unwrap()
        };
        let m = read_index(&gz(r#"{"app.drey.Warp": "app/drey/Warp/23f5", "x": "../../etc", "y": "a b", "vkcube.desktop": "v/vk/vkcube.desktop/2099"}"#)).unwrap();
        assert_eq!(m.len(), 2);
        assert_eq!(m["app.drey.Warp"], "app/drey/Warp/23f5");
        assert!(read_index(b"not gzip").is_none());
        assert!(read_index(&gz("[1, 2]")).is_none());
    }
}
