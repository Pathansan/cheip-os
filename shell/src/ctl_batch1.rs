//! Controllers for Batch 1 native phone-first apps (shell/ui/batch1.slint):
//! Reddit Reader, Package/Update Manager, LocalSend LAN Share, Archive Manager.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{AppWindow, ArchiveRow, Archives, LanFile, LanShare, PkgRow, Reddit, RedditPost, Updates};

// ---- Pure helpers (unit tested) ----

pub fn sanitize_subreddit(raw: &str) -> String {
    let s = raw.trim().trim_start_matches("r/").trim_start_matches('/');
    s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect()
}

pub fn is_archive(path: &Path) -> bool {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    [".zip", ".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.zst", ".7z"].iter().any(|ext| name.ends_with(ext))
}

pub fn human_size(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{} KB", bytes / 1024)
    } else {
        format!("{bytes} B")
    }
}

pub fn extract_dir_for(archive: &Path) -> PathBuf {
    let name = archive.file_name().and_then(|s| s.to_str()).unwrap_or("archive");
    let stem = name
        .strip_suffix(".tar.gz")
        .or_else(|| name.strip_suffix(".tar.xz"))
        .or_else(|| name.strip_suffix(".tar.zst"))
        .or_else(|| name.strip_suffix(".tgz"))
        .or_else(|| name.strip_suffix(".txz"))
        .or_else(|| name.strip_suffix(".zip"))
        .or_else(|| name.strip_suffix(".tar"))
        .or_else(|| name.strip_suffix(".7z"))
        .unwrap_or(name);
    archive.parent().unwrap_or_else(|| Path::new(".")).join(stem)
}

// ---- Reddit Reader ----

#[derive(Clone)]
struct RPost {
    title: String,
    sub: String,
    meta: String,
    body: String,
    url: String,
}

thread_local! {
    static R_POSTS: RefCell<Vec<RPost>> = const { RefCell::new(Vec::new()) };
}

fn reddit_to_ui(i: usize, p: &RPost) -> RedditPost {
    RedditPost {
        idx: i as i32,
        title: p.title.clone().into(),
        sub: p.sub.clone().into(),
        meta: p.meta.clone().into(),
        body: p.body.clone().into(),
        url: p.url.clone().into(),
    }
}

fn reddit_fetch(ui: &AppWindow, sub_raw: &str, sort: &str) {
    let sub = sanitize_subreddit(sub_raw);
    if sub.is_empty() {
        ui.global::<Reddit>().set_status("Enter a valid subreddit name.".into());
        return;
    }
    let sort = match sort {
        "new" => "new",
        "top" => "top",
        _ => "hot",
    };
    let g = ui.global::<Reddit>();
    g.set_sub(sub.clone().into());
    g.set_sort(sort.into());
    g.set_loading(true);
    g.set_status(String::new().into());

    #[cfg(feature = "native")]
    {
        let sort_s = sort.to_string();
        std::thread::spawn(move || {
            let url = format!("https://www.reddit.com/r/{sub}/{sort_s}.json?limit=25");
            let agent = ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(12))
                .user_agent("CheipOS-Reddit/1.0")
                .build();
            let res: Result<Vec<RPost>, String> = (|| {
                let v: serde_json::Value = agent.get(&url).call().map_err(|e| e.to_string())?.into_json().map_err(|e| e.to_string())?;
                let mut out = Vec::new();
                if let Some(arr) = v.pointer("/data/children").and_then(|x| x.as_array()) {
                    for item in arr {
                        let Some(d) = item.get("data") else { continue };
                        let title = d.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        if title.is_empty() {
                            continue;
                        }
                        let author = d.get("author").and_then(|x| x.as_str()).unwrap_or("?");
                        let score = d.get("score").and_then(|x| x.as_i64()).unwrap_or(0);
                        let comments = d.get("num_comments").and_then(|x| x.as_i64()).unwrap_or(0);
                        let body = d.get("selftext").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        let link = d.get("url").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        out.push(RPost {
                            title,
                            sub: sub.clone(),
                            meta: format!("u/{author}  ·  {score} pts  ·  {comments} comments"),
                            body,
                            url: link,
                        });
                    }
                }
                Ok(out)
            })();
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = crate::controller::ui_handle() else { return };
                let g = ui.global::<Reddit>();
                g.set_loading(false);
                match res {
                    Ok(list) => {
                        let rows: Vec<RedditPost> = list.iter().enumerate().map(|(i, p)| reddit_to_ui(i, p)).collect();
                        g.set_status(format!("Loaded {} posts", rows.len()).into());
                        g.set_posts(ModelRc::new(VecModel::from(rows)));
                        R_POSTS.with(|r| *r.borrow_mut() = list);
                    }
                    Err(e) => g.set_status(format!("Failed: {e}").into()),
                }
            });
        });
    }
    #[cfg(not(feature = "native"))]
    {
        g.set_loading(false);
    }
}

// ---- Package / Update Manager ----

thread_local! {
    static PKG_ALL: RefCell<Vec<PkgRow>> = const { RefCell::new(Vec::new()) };
}

fn push_pkgs(ui: &AppWindow, query: &str) {
    let q = query.trim().to_ascii_lowercase();
    let rows: Vec<PkgRow> = PKG_ALL.with(|all| {
        all.borrow()
            .iter()
            .filter(|r| q.is_empty() || r.name.to_ascii_lowercase().contains(&q))
            .take(120)
            .cloned()
            .collect()
    });
    ui.global::<Updates>().set_items(ModelRc::new(VecModel::from(rows)));
}

fn updates_refresh(ui: &AppWindow) {
    let g = ui.global::<Updates>();
    g.set_loading(true);
    #[cfg(feature = "native")]
    std::thread::spawn(|| {
        let installed_out = std::process::Command::new("apk").args(["info", "-v"]).output().ok();
        let upgradable_out = std::process::Command::new("apk").args(["list", "-u"]).output().ok();
        let mut installed = Vec::new();
        if let Some(o) = installed_out {
            for l in String::from_utf8_lossy(&o.stdout).lines() {
                if let Some((n, v)) = l.rsplit_once('-') {
                    installed.push(PkgRow { name: n.into(), version: v.into(), detail: "installed".into() });
                }
            }
        }
        installed.sort_by(|a, b| a.name.cmp(&b.name));
        let mut up = Vec::new();
        if let Some(o) = upgradable_out {
            for l in String::from_utf8_lossy(&o.stdout).lines() {
                if let Some(first) = l.split_whitespace().next() {
                    up.push(PkgRow { name: first.into(), version: "update available".into(), detail: String::new().into() });
                }
            }
        }
        let installed_count = installed.len() as i32;
        let up_count = up.len() as i32;
        let mut combined = up;
        combined.extend(installed);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = crate::controller::ui_handle() else { return };
            let g = ui.global::<Updates>();
            g.set_loading(false);
            g.set_installed_count(installed_count);
            g.set_upgradable_count(up_count);
            g.set_summary(if up_count == 0 {
                format!("{installed_count} packages installed · system is up to date").into()
            } else {
                format!("{up_count} update(s) available · {installed_count} installed").into()
            });
            let q = g.get_query().to_string();
            PKG_ALL.with(|all| *all.borrow_mut() = combined);
            push_pkgs(&ui, &q);
        });
    });
    #[cfg(not(feature = "native"))]
    g.set_loading(false);
}

// ---- LocalSend LAN Share ----

thread_local! {
    static LAN_FILES: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

fn lan_refresh(ui: &AppWindow) {
    let mut files = Vec::new();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for sub in ["Downloads", "Pictures"] {
            if let Ok(rd) = fs::read_dir(home.join(sub)) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_file() {
                        files.push(p);
                    }
                }
            }
        }
    }
    files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    let rows: Vec<LanFile> = files
        .iter()
        .enumerate()
        .map(|(i, p)| LanFile {
            idx: i as i32,
            name: p.file_name().and_then(|s| s.to_str()).unwrap_or("?").into(),
            size: human_size(fs::metadata(p).map(|m| m.len()).unwrap_or(0)).into(),
        })
        .collect();
    let g = ui.global::<LanShare>();
    g.set_files(ModelRc::new(VecModel::from(rows)));
    LAN_FILES.with(|lf| *lf.borrow_mut() = files);
    #[cfg(feature = "native")]
    {
        let ip = std::net::UdpSocket::bind("0.0.0.0:0")
            .and_then(|s| {
                s.connect("10.0.0.1:80")?;
                Ok(s.local_addr()?.ip().to_string())
            })
            .unwrap_or_else(|_| "offline".into());
        g.set_host_ip(ip.into());
    }
}

fn lan_send(ui: &AppWindow, idx: i32, target: &str) {
    let target = target.trim().to_string();
    if target.is_empty() {
        ui.global::<LanShare>().set_status("Enter receiver IP first.".into());
        return;
    }
    let Some(path) = LAN_FILES.with(|lf| lf.borrow().get(idx as usize).cloned()) else { return };
    ui.global::<LanShare>().set_status(format!("Preparing {}…", path.file_name().and_then(|s| s.to_str()).unwrap_or("file")).into());
    #[cfg(feature = "native")]
    std::thread::spawn(move || {
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file").to_string();
        let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let url = format!("http://{target}:53317/api/localsend/v2/prepare-upload");
        let agent = ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(10)).build();
        let body = serde_json::json!({
            "info": { "alias": "Lumia 950 XL", "deviceModel": "Cityman", "deviceType": "mobile", "fingerprint": "cheip-lumia", "port": 53317, "protocol": "http" },
            "files": { "f1": { "id": "f1", "fileName": name, "size": size, "fileType": "application/octet-stream" } }
        });
        let msg = match agent.post(&url).send_json(body) {
            Ok(resp) => match resp.into_json::<serde_json::Value>() {
                Ok(v) => {
                    let sid = v.get("sessionId").and_then(|x| x.as_str()).unwrap_or("");
                    let tok = v.pointer("/files/f1").and_then(|x| x.as_str()).unwrap_or("");
                    if sid.is_empty() || tok.is_empty() {
                        "Receiver declined or returned no token.".to_string()
                    } else if let Ok(data) = fs::read(&path) {
                        let up_url = format!("http://{target}:53317/api/localsend/v2/upload?sessionId={sid}&fileId=f1&token={tok}");
                        match agent.post(&up_url).set("Content-Type", "application/octet-stream").send_bytes(&data) {
                            Ok(_) => format!("Sent {name} ({})", human_size(size)),
                            Err(e) => format!("Upload failed: {e}"),
                        }
                    } else {
                        "Could not read file.".to_string()
                    }
                }
                Err(e) => format!("Bad reply: {e}"),
            },
            Err(e) => format!("Could not reach {target}:53317 ({e})"),
        };
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = crate::controller::ui_handle() {
                ui.global::<LanShare>().set_status(msg.into());
            }
        });
    });
}

// ---- Archive Manager ----

thread_local! {
    static ARC_FILES: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

fn archives_refresh(ui: &AppWindow) {
    let mut files = Vec::new();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for sub in ["Downloads", "Documents"] {
            if let Ok(rd) = fs::read_dir(home.join(sub)) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_file() && is_archive(&p) {
                        files.push(p);
                    }
                }
            }
        }
    }
    files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    let rows: Vec<ArchiveRow> = files
        .iter()
        .enumerate()
        .map(|(i, p)| ArchiveRow {
            idx: i as i32,
            name: p.file_name().and_then(|s| s.to_str()).unwrap_or("?").into(),
            meta: human_size(fs::metadata(p).map(|m| m.len()).unwrap_or(0)).into(),
        })
        .collect();
    ui.global::<Archives>().set_items(ModelRc::new(VecModel::from(rows)));
    ARC_FILES.with(|a| *a.borrow_mut() = files);
}

fn archives_inspect(ui: &AppWindow, idx: i32) {
    let Some(path) = ARC_FILES.with(|a| a.borrow().get(idx as usize).cloned()) else { return };
    let title = path.file_name().and_then(|s| s.to_str()).unwrap_or("Archive").to_string();
    let g = ui.global::<Archives>();
    g.set_view_title(title.into());
    g.set_viewing(true);
    #[cfg(feature = "native")]
    std::thread::spawn(move || {
        let lower = path.to_string_lossy().to_ascii_lowercase();
        let out = if lower.ends_with(".zip") {
            std::process::Command::new("unzip").args(["-l"]).arg(&path).output().ok()
        } else {
            std::process::Command::new("tar").args(["-tf"]).arg(&path).output().ok()
        };
        let entries: Vec<SharedString> = out
            .map(|o| String::from_utf8_lossy(&o.stdout).lines().take(200).map(|s| s.into()).collect())
            .unwrap_or_else(|| vec!["Could not list archive.".into()]);
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = crate::controller::ui_handle() {
                ui.global::<Archives>().set_entries(ModelRc::new(VecModel::from(entries)));
            }
        });
    });
}

fn archives_extract(ui: &AppWindow, idx: i32) {
    let Some(path) = ARC_FILES.with(|a| a.borrow().get(idx as usize).cloned()) else { return };
    let dest = extract_dir_for(&path);
    ui.global::<Archives>().set_busy(true);
    #[cfg(feature = "native")]
    std::thread::spawn(move || {
        let _ = fs::create_dir_all(&dest);
        let lower = path.to_string_lossy().to_ascii_lowercase();
        let ok = if lower.ends_with(".zip") {
            std::process::Command::new("unzip").args(["-n"]).arg(&path).args(["-d"]).arg(&dest).status().is_ok_and(|s| s.success())
        } else {
            std::process::Command::new("tar").args(["-xf"]).arg(&path).args(["-C"]).arg(&dest).status().is_ok_and(|s| s.success())
        };
        let msg = if ok {
            format!("Extracted to {}", dest.file_name().and_then(|s| s.to_str()).unwrap_or("folder"))
        } else {
            "Extraction failed.".to_string()
        };
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = crate::controller::ui_handle() {
                let g = ui.global::<Archives>();
                g.set_busy(false);
                g.set_status(msg.into());
            }
        });
    });
}

pub fn wire(ui: &AppWindow) {
    lan_refresh(ui);
    archives_refresh(ui);

    let r = ui.global::<Reddit>();
    r.on_fetch(|sub, sort| {
        if let Some(ui) = crate::controller::ui_handle() {
            reddit_fetch(&ui, sub.as_str(), sort.as_str());
        }
    });
    r.on_open_post(|idx| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        if let Some(p) = R_POSTS.with(|r| r.borrow().get(idx as usize).cloned()) {
            let g = ui.global::<Reddit>();
            g.set_current(reddit_to_ui(idx as usize, &p));
            g.set_reading(true);
        }
    });
    r.on_close_post(|| {
        if let Some(ui) = crate::controller::ui_handle() {
            ui.global::<Reddit>().set_reading(false);
        }
    });

    let u = ui.global::<Updates>();
    u.on_refresh(|| {
        if let Some(ui) = crate::controller::ui_handle() {
            updates_refresh(&ui);
        }
    });
    u.on_search(|q| {
        if let Some(ui) = crate::controller::ui_handle() {
            push_pkgs(&ui, q.as_str());
        }
    });

    let l = ui.global::<LanShare>();
    l.on_refresh(|| {
        if let Some(ui) = crate::controller::ui_handle() {
            lan_refresh(&ui);
        }
    });
    l.on_send(|idx, ip| {
        if let Some(ui) = crate::controller::ui_handle() {
            lan_send(&ui, idx, ip.as_str());
        }
    });

    let a = ui.global::<Archives>();
    a.on_refresh(|| {
        if let Some(ui) = crate::controller::ui_handle() {
            archives_refresh(&ui);
        }
    });
    a.on_inspect(|idx| {
        if let Some(ui) = crate::controller::ui_handle() {
            archives_inspect(&ui, idx);
        }
    });
    a.on_extract(|idx| {
        if let Some(ui) = crate::controller::ui_handle() {
            archives_extract(&ui, idx);
        }
    });
    a.on_close_view(|| {
        if let Some(ui) = crate::controller::ui_handle() {
            ui.global::<Archives>().set_viewing(false);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_subreddit_cleans_prefix_and_bad_chars() {
        assert_eq!(sanitize_subreddit("r/postmarketOS"), "postmarketOS");
        assert_eq!(sanitize_subreddit(" /linux! "), "linux");
    }

    #[test]
    fn archive_detection_and_extract_folder() {
        assert!(is_archive(Path::new("game.tar.gz")));
        assert!(is_archive(Path::new("pack.ZIP")));
        assert!(!is_archive(Path::new("photo.jpg")));
        assert_eq!(extract_dir_for(Path::new("/tmp/foo.tar.gz")), PathBuf::from("/tmp/foo"));
        assert_eq!(extract_dir_for(Path::new("/tmp/bar.zip")), PathBuf::from("/tmp/bar"));
    }

    #[test]
    fn human_size_formats_cleanly() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2048), "2 KB");
        assert_eq!(human_size(2_097_152), "2.0 MB");
    }
}
