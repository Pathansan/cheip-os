//! Memory in the recent apps: how much each app takes, the RAM bar and
//! "X MB freed" when an app is closed.
//!
//! Apps with a process of their own (browser, Linux apps) are measured by
//! the PSS of their process group; Android apps by the PSS of their
//! package's processes. Built-in apps live inside the shell and have no
//! memory of their own to give back (mem = -1, shown as "Built in").

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::controller::{shared, ui_handle, State};
use crate::{AppWindow, Sys};
use slint::ComponentHandle;

thread_local! {
    static MEM: RefCell<HashMap<String, i32>> = RefCell::new(HashMap::new());
}

static BUSY: AtomicBool = AtomicBool::new(false);

thread_local! {
    static KILLED: RefCell<std::collections::HashSet<String>> = RefCell::new(Default::default());
}

/// An app closed by the system (background too long, memory low): its card
/// stays in the recent apps with a red "Killed", opening it starts it again
pub fn mark_killed(id: &str) {
    KILLED.with(|k| k.borrow_mut().insert(id.to_string()));
    MEM.with(|m| m.borrow_mut().remove(id));
    if let (Some(ui), Some(st)) = (ui_handle(), shared()) {
        if let Ok(s) = st.try_borrow() {
            crate::controller::push_recents(&ui, &s);
        }
    }
}

/// The app is opened again
pub fn revived(id: &str) {
    KILLED.with(|k| k.borrow_mut().remove(id));
}

/// A phone with room for more than the app in front (2 GB and up): its apps
/// stay as Android's do, paused, until the memory is needed
pub fn roomy() -> bool {
    static ROOMY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ROOMY.get_or_init(|| is_roomy(meminfo_kb("MemTotal:")))
}

fn is_roomy(total_kb: i64) -> bool {
    total_kb >= 2_000_000
}

/// Is it time to close an app? All in kB. A small phone holds on to the very
/// last (its memory is always nearly full); one with room closes the oldest
/// app before everything slows down
fn short(total: i64, avail: i64, swap_free: i64, swap_total: i64) -> bool {
    let (least, swap_pct) = if is_roomy(total) { (total / 12, 50) } else { (40 * 1024, 15) };
    avail <= least && (swap_total <= 0 || swap_free * 100 / swap_total <= swap_pct)
}

/// Memory really short: the least recent app with memory of its own is
/// closed (never the one in front, nor the player). One per call, called by
/// the hardware poll.
///
/// 0.6.24: "used" above 90% is normal on 1 GB with Android up (it closed
/// Aurora while the swap was empty). Now only when the kernel has little
/// left to give: under 40 MB available and the swap almost full
pub fn pressure(used: i32, total: i32) {
    if total <= 0 || (!roomy() && used * 100 / total < 90) {
        return;
    }
    let (swap_free, swap_total) = swap_kb();
    if !short(meminfo_kb("MemTotal:"), avail_kb(), swap_free, swap_total) {
        return;
    }
    let Some(st) = shared() else { return };
    let Ok(s) = st.try_borrow() else { return };
    if !s.live {
        return;
    }
    #[cfg(feature = "native")]
    {
        let pids = crate::ctl_wl::app_pids();
        let victim = s
            .recents
            .iter()
            .enumerate()
            .rev()
            .filter(|(i, r)| *i > 0 && !matches!(r.id.as_str(), "music" | "radio"))
            .find(|(_, r)| !KILLED.with(|k| k.borrow().contains(&r.id)) && (r.android || pids.iter().any(|(a, _)| a == &r.id)))
            .map(|(_, r)| (r.id.clone(), r.android));
        drop(s);
        if let Some((id, android)) = victim {
            eprintln!("memory: {used}/{total} MB, closing {id}");
            if android {
                crate::ctl_wl::stop_android_apps(vec![id.clone()], false);
            } else {
                crate::ctl_wl::kill_app(&id);
            }
            mark_killed(&id);
        }
    }
}

/// MB used by an app as last measured: -1 built in, 0 not measured yet
pub fn app_mem(id: &str, android: bool, live: bool) -> i32 {
    if KILLED.with(|k| k.borrow().contains(id)) {
        return -2;
    }
    if let Some(v) = MEM.with(|m| m.borrow().get(id).copied()) {
        return v;
    }
    if !live || (!android && !has_process(id)) {
        return -1;
    }
    0
}

fn has_process(id: &str) -> bool {
    #[cfg(feature = "native")]
    {
        crate::ctl_wl::app_pids().iter().any(|(a, _)| a == id)
    }
    #[cfg(not(feature = "native"))]
    {
        let _ = id;
        false
    }
}

/// SwapFree and SwapTotal in kB
fn swap_kb() -> (i64, i64) {
    let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let get = |k: &str| info.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse().ok()).unwrap_or(0);
    (get("SwapFree:"), get("SwapTotal:"))
}

/// MemAvailable in kB
fn avail_kb() -> i64 {
    meminfo_kb("MemAvailable:")
}

fn meminfo_kb(key: &str) -> i64 {
    let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    info.lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

/// PSS of a process in kB (RSS when smaps can't be read)
fn pss_kb(pid: &str) -> i64 {
    let read = |file: &str, key: &str| -> Option<i64> {
        std::fs::read_to_string(format!("/proc/{pid}/{file}"))
            .ok()?
            .lines()
            .find(|l| l.starts_with(key))?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()
    };
    read("smaps_rollup", "Pss:").or_else(|| read("status", "VmRSS:")).unwrap_or(0)
}

/// Measure the given apps in a thread: (id, android, process group)
fn measure(apps: Vec<(String, bool, Option<u32>)>) -> Vec<(String, i32)> {
    let mut procs: Vec<(String, u32, String, bool)> = Vec::new(); // pid, pgrp, cmdline, in waydroid
    if let Ok(it) = std::fs::read_dir("/proc") {
        for e in it.flatten() {
            let name = e.file_name();
            let Some(pid) = name.to_str() else { continue };
            if !pid.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let stat = std::fs::read_to_string(e.path().join("stat")).unwrap_or_default();
            let pgrp = stat
                .rsplit_once(')')
                .and_then(|(_, rest)| rest.split_whitespace().nth(2))
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let cmd = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
            let cmd = String::from_utf8_lossy(cmd.split(|b| *b == 0).next().unwrap_or(&[])).to_string();
            let wd = std::fs::read_to_string(e.path().join("cgroup")).map(|c| c.contains("waydroid")).unwrap_or(false);
            procs.push((pid.to_string(), pgrp, cmd, wd));
        }
    }
    apps.into_iter()
        .map(|(id, android, pg)| {
            let kb: i64 = procs
                .iter()
                .filter(|(_, pgrp, cmd, wd)| {
                    if android {
                        *wd && (cmd == &id || cmd.starts_with(&format!("{id}:")))
                    } else {
                        pg.map(|g| *pgrp == g).unwrap_or(false)
                    }
                })
                .map(|(pid, ..)| pss_kb(pid))
                .sum();
            (id, ((kb + 512) / 1024) as i32)
        })
        .collect()
}

/// The recent apps are on screen: measure them again (at most one at a time)
pub fn refresh(ui: &AppWindow, st: &State) {
    if !st.live {
        return;
    }
    let used = crate::system::memory();
    crate::controller::set_hw_mem(used.0, used.1);
    let s = ui.global::<Sys>();
    s.set_mem_used(used.0);
    s.set_mem_total(used.1);
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    #[cfg(feature = "native")]
    let pids = crate::ctl_wl::app_pids();
    #[cfg(not(feature = "native"))]
    let pids: Vec<(String, u32)> = Vec::new();
    let apps: Vec<(String, bool, Option<u32>)> = st
        .recents
        .iter()
        .filter_map(|r| {
            let pg = pids.iter().find(|(a, _)| a == &r.id).map(|(_, p)| *p);
            (r.android || pg.is_some()).then(|| (r.id.clone(), r.android, pg))
        })
        .collect();
    std::thread::spawn(move || {
        let out = measure(apps);
        BUSY.store(false, Ordering::SeqCst);
        let _ = slint::invoke_from_event_loop(move || {
            MEM.with(|m| {
                let mut m = m.borrow_mut();
                for (id, mb) in out {
                    m.insert(id, mb);
                }
            });
            if let (Some(ui), Some(st)) = (ui_handle(), shared()) {
                if let Ok(s) = st.try_borrow() {
                    crate::controller::push_recents(&ui, &s);
                }
            }
        });
    });
}

/// Apps are being closed: say how much came back and update the memory
/// readings right away (the RAM widget and the bar don't wait for the
/// next hardware poll)
pub fn closed(ids: &[(String, bool)], live: bool) {
    let known: i32 = ids.iter().map(|(id, a)| app_mem(id, *a, live).max(0)).sum();
    let any_alive = ids.iter().any(|(id, a)| app_mem(id, *a, live) != -2);
    MEM.with(|m| {
        let mut m = m.borrow_mut();
        for (id, _) in ids {
            m.remove(id);
        }
    });
    KILLED.with(|k| {
        let mut k = k.borrow_mut();
        for (id, _) in ids {
            k.remove(id);
        }
    });
    if known > 0 {
        show_freed(known);
    }
    if !live {
        return;
    }
    let before = avail_kb();
    std::thread::spawn(move || {
        let mut best = 0i64;
        for wait in [150u64, 350, 500, 1000, 1500] {
            std::thread::sleep(std::time::Duration::from_millis(wait));
            best = best.max(avail_kb() - before);
            let (used, total) = crate::system::memory();
            crate::controller::set_hw_mem(used, total);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_handle() {
                    let s = ui.global::<Sys>();
                    s.set_mem_used(used);
                    s.set_mem_total(total);
                }
            });
        }
        if known == 0 && any_alive {
            let mb = (best / 1024).max(0);
            let _ = slint::invoke_from_event_loop(move || {
                if mb >= 5 {
                    show_freed(mb as i32);
                }
            });
        }
    });
}

/// For the preview screens: a measured value without a phone
pub fn seed(id: &str, mb: i32) {
    MEM.with(|m| m.borrow_mut().insert(id.to_string(), mb));
}

thread_local! {
    static FREED_TIMER: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

/// "X MB freed": on the RAM bar of the recent apps, a toast elsewhere
fn show_freed(mb: i32) {
    let Some(ui) = ui_handle() else { return };
    let sh = ui.global::<crate::Shell>();
    // only on the RAM bar of the recent apps: no snackbar when an app closes
    if sh.get_screen() != crate::ScreenId::Switcher {
        return;
    }
    sh.set_mem_freed(sh.get_mem_freed() + mb);
    let t = slint::Timer::default();
    t.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(2600), || {
        if let Some(ui) = ui_handle() {
            ui.global::<crate::Shell>().set_mem_freed(0);
        }
    });
    FREED_TIMER.with(|f| *f.borrow_mut() = Some(t));
}

#[cfg(test)]
mod short_tests {
    use super::*;

    #[test]
    fn an_app_is_closed_when_the_memory_is_needed() {
        // 2.8 GB (Lumia 950 XL): apps stay with 400 MB left, or with swap to
        // spare; the oldest goes at 200 MB with half of the swap in use
        let (t, sw) = (2_873_000, 3_145_000);
        assert!(!short(t, 400_000, 100_000, sw));
        assert!(!short(t, 200_000, 2_500_000, sw));
        assert!(short(t, 200_000, 1_400_000, sw));
        assert!(short(t, 200_000, 0, 0));
        // 738 MB (Lumia 735): as before, only at the very end
        let (t, sw) = (755_000, 1_000_000);
        assert!(!short(t, 60_000, 100_000, sw));
        assert!(!short(t, 30_000, 400_000, sw));
        assert!(short(t, 30_000, 100_000, sw));
        assert!(!is_roomy(755_000) && is_roomy(2_873_000));
    }
}
