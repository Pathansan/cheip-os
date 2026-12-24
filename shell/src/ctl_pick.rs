//! The Cheip OS picker: files to upload (a site in the browser) or the
//! folder a download goes to. One sheet in the shell, the same folders as
//! Files; whoever asks gets the answer through a callback.

use crate::files::{self, Kind};
use crate::{AppWindow, Icons, Pick, PickEntry};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

type Answer = Box<dyn FnOnce(Option<Vec<String>>)>;

thread_local! {
    static ASK: RefCell<Option<Answer>> = RefCell::new(None);
    static DIR: RefCell<PathBuf> = RefCell::new(PathBuf::new());
    static CHOSEN: RefCell<Vec<String>> = RefCell::new(Vec::new());
}

const ROOTS: [&str; 4] = ["Downloads", "Pictures", "Music", "Documents"];

fn glyph(ui: &AppWindow, k: Kind) -> slint::SharedString {
    let i = ui.global::<Icons>();
    match k {
        Kind::Dir => i.get_folder_f(),
        Kind::Image => i.get_picture(),
        Kind::Video => i.get_video(),
        Kind::Audio => i.get_music(),
        Kind::Apk => i.get_android_f(),
        _ => i.get_doc(),
    }
}

fn show(ui: &AppWindow, dir: &Path) {
    let p = ui.global::<Pick>();
    let home = files::home();
    let folder_mode = p.get_folder_mode();
    let chosen = CHOSEN.with(|c| c.borrow().clone());
    let mut list: Vec<(bool, String, PathBuf, u64, i64)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let Ok(md) = e.metadata() else { continue };
            if folder_mode && !md.is_dir() {
                continue;
            }
            let modified = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
            list.push((md.is_dir(), name, e.path(), md.len(), modified));
        }
    }
    // folders first, then the newest files on top
    list.sort_by(|a, b| b.0.cmp(&a.0).then(if a.0 { a.1.to_lowercase().cmp(&b.1.to_lowercase()) } else { b.4.cmp(&a.4) }));
    let entries: Vec<PickEntry> = list
        .into_iter()
        .take(400)
        .map(|(is_dir, name, path, size, modified)| {
            let path_s = path.to_string_lossy().to_string();
            let when = chrono::DateTime::from_timestamp(modified, 0)
                .map(|d| d.with_timezone(&chrono::Local).format("%d %b %Y").to_string())
                .unwrap_or_default();
            PickEntry {
                glyph: glyph(ui, files::kind_of(&name, is_dir)),
                detail: if is_dir { "Folder".into() } else { format!("{}, {when}", files::human_size(size)).into() },
                on: chosen.iter().any(|c| *c == path_s),
                name: name.into(),
                path: path_s.into(),
                dir: is_dir,
            }
        })
        .collect();
    p.set_entries(ModelRc::from(Rc::new(VecModel::from(entries))));
    let rel = dir.strip_prefix(&home).map(|r| r.to_string_lossy().to_string()).unwrap_or_else(|_| dir.to_string_lossy().to_string());
    p.set_where(rel.into());
    p.set_can_up(dir != home && ROOTS.iter().all(|r| dir != home.join(r)));
    p.set_chosen(chosen.len() as i32);
    DIR.with(|d| *d.borrow_mut() = dir.to_path_buf());
}

/// Opens the picker. `folder`: choose a folder (true) or files (false).
/// The answer is None when the person closes it without choosing
pub fn ask(ui: &AppWindow, title: &str, folder: bool, multiple: bool, start: &str, answer: impl FnOnce(Option<Vec<String>>) + 'static) {
    // a picker already open is answered "nothing" first
    if let Some(a) = ASK.with(|a| a.borrow_mut().take()) {
        a(None);
    }
    let home = files::home();
    let p = ui.global::<Pick>();
    let roots: Vec<PickEntry> = ROOTS
        .iter()
        .map(|r| {
            let path = home.join(r);
            let _ = std::fs::create_dir_all(&path);
            let k = match *r {
                "Pictures" => Kind::Image,
                "Music" => Kind::Audio,
                "Documents" => Kind::Doc,
                _ => Kind::Dir,
            };
            PickEntry { name: (*r).into(), path: path.to_string_lossy().to_string().into(), dir: true, glyph: if *r == "Downloads" { ui.global::<Icons>().get_download() } else { glyph(ui, k) }, detail: "".into(), on: false }
        })
        .collect();
    p.set_roots(ModelRc::from(Rc::new(VecModel::from(roots))));
    p.set_title(title.into());
    p.set_folder_mode(folder);
    p.set_multiple(multiple);
    CHOSEN.with(|c| c.borrow_mut().clear());
    ASK.with(|a| *a.borrow_mut() = Some(Box::new(answer)));
    let dir = home.join(if ROOTS.contains(&start) { start } else { "Downloads" });
    show(ui, &dir);
    p.set_open(true);
}

fn finish(ui: &AppWindow, v: Option<Vec<String>>) {
    ui.global::<Pick>().set_open(false);
    if let Some(a) = ASK.with(|a| a.borrow_mut().take()) {
        a(v);
    }
}

pub fn wire(ui: &AppWindow) {
    serve();
    let p = ui.global::<Pick>();
    let w = ui.as_weak();
    p.on_enter(move |path| {
        let Some(ui) = w.upgrade() else { return };
        let path = PathBuf::from(path.as_str());
        if path.starts_with(files::home()) {
            show(&ui, &path);
        }
    });
    let w = ui.as_weak();
    p.on_up(move || {
        let Some(ui) = w.upgrade() else { return };
        let dir = DIR.with(|d| d.borrow().clone());
        if let Some(parent) = dir.parent() {
            show(&ui, parent);
        }
    });
    let w = ui.as_weak();
    p.on_toggle(move |path| {
        let Some(ui) = w.upgrade() else { return };
        let multiple = ui.global::<Pick>().get_multiple();
        CHOSEN.with(|c| {
            let mut c = c.borrow_mut();
            if let Some(i) = c.iter().position(|x| x.as_str() == path.as_str()) {
                c.remove(i);
            } else {
                if !multiple {
                    c.clear();
                }
                c.push(path.to_string());
            }
        });
        // one file to choose: the tap is the choice
        if !multiple {
            let v = CHOSEN.with(|c| c.borrow().clone());
            finish(&ui, Some(v));
            return;
        }
        let dir = DIR.with(|d| d.borrow().clone());
        show(&ui, &dir);
    });
    let w = ui.as_weak();
    p.on_done(move || {
        let Some(ui) = w.upgrade() else { return };
        let v = if ui.global::<Pick>().get_folder_mode() {
            vec![DIR.with(|d| d.borrow().to_string_lossy().to_string())]
        } else {
            CHOSEN.with(|c| c.borrow().clone())
        };
        finish(&ui, Some(v));
    });
    let w = ui.as_weak();
    p.on_cancel(move || {
        let Some(ui) = w.upgrade() else { return };
        finish(&ui, None);
    });
}

/// The same picker for Linux apps: the portal helper (cheip-portal) sends
/// one line of JSON {"title", "folder", "multiple", "save"} on
/// $XDG_RUNTIME_DIR/cheip-pick.sock and gets back {"files": [...]} or
/// {"files": null}
pub fn serve() {
    use std::io::{BufRead, BufReader, Write};
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let path = std::path::Path::new(&dir).join("cheip-pick.sock");
    let _ = std::fs::remove_file(&path);
    let Ok(listener) = std::os::unix::net::UnixListener::bind(&path) else { return };
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let Ok(reader) = conn.try_clone() else { continue };
            let mut line = String::new();
            if BufReader::new(reader).read_line(&mut line).is_err() {
                continue;
            }
            let v: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
            // a video to play: an empty address only opens the player ("Loading…")
            if let Some(url) = v.get("play").and_then(|x| x.as_str()) {
                let url = url.to_string();
                let title = v.get("title").and_then(|x| x.as_str()).unwrap_or_default().to_string();
                let mut conn = conn;
                let _ = slint::invoke_from_event_loop(move || {
                    let ok = crate::ctl_files::play_url(&url, &title);
                    let _ = conn.write_all(format!("{}\n", serde_json::json!({ "ok": ok })).as_bytes());
                });
                continue;
            }
            let title = v.get("title").and_then(|x| x.as_str()).unwrap_or("Choose a file").to_string();
            let folder = v.get("folder").and_then(|x| x.as_bool()).unwrap_or(false);
            let multiple = v.get("multiple").and_then(|x| x.as_bool()).unwrap_or(false);
            let mut conn = conn;
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = crate::controller::ui_handle() else { return };
                ask(&ui, &title, folder, multiple, "Downloads", move |files| {
                    let _ = conn.write_all(format!("{}\n", serde_json::json!({ "files": files })).as_bytes());
                });
            });
        }
    });
}
