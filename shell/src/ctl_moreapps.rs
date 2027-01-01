//! Controllers for the three native phone-first apps in shell/ui/moreapps.slint:
//! Voice Recorder, Tasks, and System Monitor.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use slint::{ComponentHandle, ModelRc, VecModel};

use crate::{AppWindow, Rec, RecItem, Shell, SysMon, TaskItem, Tasks};

// ---- Pure helpers (unit tested) ----

pub fn format_elapsed(secs: u64) -> String {
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub text: String,
    pub done: bool,
}

pub fn parse_tasks(raw: &str) -> Vec<Task> {
    raw.lines()
        .filter_map(|l| {
            let (flag, text) = l.split_once('\t')?;
            let text = text.trim();
            if text.is_empty() {
                return None;
            }
            Some(Task { text: text.to_string(), done: flag == "1" })
        })
        .collect()
}

pub fn serialize_tasks(tasks: &[Task]) -> String {
    let mut out = String::new();
    for t in tasks {
        let clean = t.text.replace(['\t', '\n', '\r'], " ");
        out.push_str(if t.done { "1\t" } else { "0\t" });
        out.push_str(clean.trim());
        out.push('\n');
    }
    out
}

fn read_trim(p: impl AsRef<Path>) -> Option<String> {
    let s = fs::read_to_string(p).ok()?;
    let t = s.trim();
    if t.is_empty() { None } else { Some(t.to_string()) }
}

// ---- Voice Recorder ----

#[derive(Default)]
struct RecState {
    files: Vec<PathBuf>,
    recording: bool,
    started: Option<Instant>,
    playing: Option<usize>,
    timer: Option<slint::Timer>,
    #[cfg(feature = "native")]
    rec_child: Option<std::process::Child>,
    #[cfg(feature = "native")]
    play_child: Option<std::process::Child>,
}

thread_local! {
    static REC: RefCell<RecState> = RefCell::new(RecState::default());
}

fn rec_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join("Music/Recordings"))
}

fn rec_refresh(ui: &AppWindow) {
    let mut files = Vec::new();
    if let Some(dir) = rec_dir() {
        if let Ok(rd) = fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("wav")) {
                    files.push(p);
                }
            }
        }
    }
    files.sort_by(|a, b| b.cmp(a));
    let playing = REC.with(|r| r.borrow().playing);
    let rows: Vec<RecItem> = files
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("Recording").to_string();
            let kb = fs::metadata(p).map(|m| m.len() / 1024).unwrap_or(0);
            let meta = if kb >= 1024 { format!("{:.1} MB", kb as f64 / 1024.0) } else { format!("{kb} KB") };
            RecItem { idx: i as i32, name: name.into(), meta: meta.into(), playing: playing == Some(i) }
        })
        .collect();
    REC.with(|r| r.borrow_mut().files = files);
    ui.global::<Rec>().set_items(ModelRc::new(VecModel::from(rows)));
}

fn rec_stop_play() {
    REC.with(|r| {
        let mut r = r.borrow_mut();
        r.playing = None;
        #[cfg(feature = "native")]
        if let Some(mut c) = r.play_child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    });
}

fn rec_toggle(ui: &AppWindow) {
    let recording = REC.with(|r| r.borrow().recording);
    if recording {
        REC.with(|r| {
            let mut r = r.borrow_mut();
            r.recording = false;
            r.started = None;
            r.timer = None;
            #[cfg(feature = "native")]
            if let Some(mut c) = r.rec_child.take() {
                unsafe { libc::kill(c.id() as libc::pid_t, libc::SIGINT); }
                let _ = c.wait();
            }
        });
        let g = ui.global::<Rec>();
        g.set_recording(false);
        g.set_timer("00:00".into());
        g.set_status("Saved".into());
        rec_refresh(ui);
        return;
    }
    rec_stop_play();
    let Some(dir) = rec_dir() else { return };
    let _ = fs::create_dir_all(&dir);
    let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let path = dir.join(format!("rec-{ts}.wav"));
    #[cfg(feature = "native")]
    let spawned = std::process::Command::new("arecord")
        .args(["-q", "-f", "S16_LE", "-r", "48000", "-c", "1"])
        .arg(&path)
        .spawn();
    #[cfg(not(feature = "native"))]
    let spawned: std::io::Result<()> = { let _ = path; Ok(()) };
    match spawned {
        Ok(_child) => {
            let t = slint::Timer::default();
            t.start(slint::TimerMode::Repeated, Duration::from_millis(500), || {
                let Some(ui) = crate::controller::ui_handle() else { return };
                let secs = REC.with(|r| r.borrow().started.map(|s| s.elapsed().as_secs()).unwrap_or(0));
                ui.global::<Rec>().set_timer(format_elapsed(secs).into());
            });
            REC.with(|r| {
                let mut r = r.borrow_mut();
                r.recording = true;
                r.started = Some(Instant::now());
                r.timer = Some(t);
                #[cfg(feature = "native")]
                { r.rec_child = Some(_child); }
            });
            let g = ui.global::<Rec>();
            g.set_recording(true);
            g.set_timer("00:00".into());
            g.set_status(String::new().into());
        }
        Err(e) => {
            ui.global::<Rec>().set_status(format!("Error: {e}").into());
        }
    }
}

fn rec_toggle_play(ui: &AppWindow, idx: i32) {
    let was = REC.with(|r| r.borrow().playing);
    rec_stop_play();
    if was == Some(idx as usize) {
        rec_refresh(ui);
        return;
    }
    let Some(path) = REC.with(|r| r.borrow().files.get(idx as usize).cloned()) else { return };
    #[cfg(feature = "native")]
    {
        if let Ok(c) = std::process::Command::new("aplay").arg("-q").arg(&path).spawn() {
            REC.with(|r| {
                let mut r = r.borrow_mut();
                r.playing = Some(idx as usize);
                r.play_child = Some(c);
            });
        }
    }
    #[cfg(not(feature = "native"))]
    {
        let _ = path;
        REC.with(|r| r.borrow_mut().playing = Some(idx as usize));
    }
    rec_refresh(ui);
}

// ---- Tasks ----

thread_local! {
    static TASK_LIST: RefCell<Vec<Task>> = const { RefCell::new(Vec::new()) };
}

fn tasks_file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share/cheip/tasks.txt"))
}

fn tasks_save(list: &[Task]) {
    if let Some(p) = tasks_file() {
        if let Some(dir) = p.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(p, serialize_tasks(list));
    }
}

fn tasks_push(ui: &AppWindow) {
    let (rows, pending, done_count) = TASK_LIST.with(|l| {
        let l = l.borrow();
        let pending = l.iter().filter(|t| !t.done).count() as i32;
        let done_count = l.iter().filter(|t| t.done).count() as i32;
        let rows: Vec<TaskItem> = l
            .iter()
            .enumerate()
            .map(|(i, t)| TaskItem { idx: i as i32, text: t.text.clone().into(), done: t.done })
            .collect();
        (rows, pending, done_count)
    });
    let g = ui.global::<Tasks>();
    g.set_pending(pending);
    g.set_done_count(done_count);
    g.set_items(ModelRc::new(VecModel::from(rows)));
}

pub fn load_tasks(ui: &AppWindow) {
    let list = tasks_file().and_then(|p| fs::read_to_string(p).ok()).map(|s| parse_tasks(&s)).unwrap_or_default();
    TASK_LIST.with(|l| *l.borrow_mut() = list);
    tasks_push(ui);
}

// ---- System Monitor ----

thread_local! {
    static MON_TIMER: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

pub fn refresh_mon(ui: &AppWindow) {
    let m = ui.global::<SysMon>();
    let bp = Path::new("/sys/class/power_supply/battery");
    let cap = read_trim(bp.join("capacity")).unwrap_or_else(|| "?".into());
    let status = read_trim(bp.join("status")).unwrap_or_default();
    let ma = read_trim(bp.join("current_now")).and_then(|v| v.parse::<f64>().ok()).map(|u| u / 1000.0);
    let volts = read_trim(bp.join("voltage_now")).and_then(|v| v.parse::<f64>().ok()).map(|u| u / 1_000_000.0);
    m.set_bat_main(format!("{cap}% · {status}").into());
    m.set_bat_sub(match (ma, volts) {
        (Some(a), Some(v)) => format!("{:.0} mA · {:.2} V · {:.1} W", a, v, (a.abs() / 1000.0) * v),
        (Some(a), None) => format!("{:.0} mA", a),
        _ => String::new(),
    }.into());

    let p0 = read_trim("/sys/devices/system/cpu/cpufreq/policy0/scaling_cur_freq").and_then(|v| v.parse::<u32>().ok()).map(|k| k / 1000).unwrap_or(0);
    let p4 = read_trim("/sys/devices/system/cpu/cpufreq/policy4/scaling_cur_freq").and_then(|v| v.parse::<u32>().ok()).map(|k| k / 1000).unwrap_or(0);
    let online = read_trim("/sys/devices/system/cpu/online").unwrap_or_else(|| "?".into());
    let c0_pol = read_trim("/sys/class/thermal/thermal_zone2/policy").unwrap_or_default();
    let idle = read_trim("/sys/devices/system/cpu/cpuidle/current_governor").unwrap_or_default();
    m.set_cpu_main(format!("A53 {p0} MHz · A57 {p4} MHz").into());
    m.set_cpu_sub(format!("Online {online} · {c0_pol} · {idle}").into());

    let gp = Path::new("/sys/class/devfreq/fdb00000.gpu");
    let gf = read_trim(gp.join("cur_freq")).and_then(|v| v.parse::<u64>().ok()).map(|h| h / 1_000_000).unwrap_or(0);
    let gm = read_trim(gp.join("max_freq")).and_then(|v| v.parse::<u64>().ok()).map(|h| h / 1_000_000).unwrap_or(0);
    let gpol = read_trim(gp.join("polling_interval")).unwrap_or_else(|| "?".into());
    m.set_gpu_main(format!("{gf} MHz (max {gm} MHz)").into());
    m.set_gpu_sub(format!("simple_ondemand · {gpol} ms polling").into());

    let mut total_mb = 0u64;
    let mut avail_mb = 0u64;
    if let Ok(mi) = fs::read_to_string("/proc/meminfo") {
        for l in mi.lines() {
            if let Some(rest) = l.strip_prefix("MemTotal:") {
                total_mb = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) / 1024;
            } else if let Some(rest) = l.strip_prefix("MemAvailable:") {
                avail_mb = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) / 1024;
            }
        }
    }
    let used_mb = total_mb.saturating_sub(avail_mb);
    let zram_used = fs::read_to_string("/proc/swaps")
        .ok()
        .and_then(|s| s.lines().nth(1).and_then(|l| l.split_whitespace().nth(3)).and_then(|v| v.parse::<u64>().ok()))
        .map(|k| k / 1024)
        .unwrap_or(0);
    m.set_mem_main(format!("{used_mb} / {total_mb} MB used").into());
    m.set_mem_sub(format!("ZRAM {zram_used} MB used").into());

    let pr = read_trim("/sys/class/typec/port0/power_role").unwrap_or_else(|| "unknown".into());
    let dr = read_trim("/sys/class/typec/port0/data_role").unwrap_or_else(|| "unknown".into());
    let ut = read_trim("/sys/class/power_supply/qcom-smbchg-usb/usb_type").unwrap_or_default();
    m.set_usb_main(format!("Power: {pr}").into());
    m.set_usb_sub(format!("Data: {dr} · {ut}").into());

    let mut temps = Vec::new();
    if let Ok(rd) = fs::read_dir("/sys/class/thermal") {
        for e in rd.flatten() {
            let p = e.path();
            if let (Some(t), Some(v)) = (read_trim(p.join("type")), read_trim(p.join("temp")).and_then(|s| s.parse::<i32>().ok())) {
                if matches!(t.as_str(), "cpu0-thermal" | "cpu4-thermal" | "gpu-thermal" | "battery") {
                    let short = t.replace("-thermal", "");
                    temps.push(format!("{short} {}°C", v / 1000));
                }
            }
        }
    }
    temps.sort();
    m.set_therm_line(temps.join("  ·  ").into());
    let k = read_trim("/proc/sys/kernel/osrelease").unwrap_or_default();
    m.set_kernel(k.into());
}

pub fn wire(ui: &AppWindow) {
    rec_refresh(ui);
    load_tasks(ui);
    refresh_mon(ui);

    let r = ui.global::<Rec>();
    r.on_toggle_record(|| {
        if let Some(ui) = crate::controller::ui_handle() {
            rec_toggle(&ui);
        }
    });
    r.on_toggle_play(|idx| {
        if let Some(ui) = crate::controller::ui_handle() {
            rec_toggle_play(&ui, idx);
        }
    });
    r.on_remove(|idx| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        rec_stop_play();
        if let Some(p) = REC.with(|r| r.borrow().files.get(idx as usize).cloned()) {
            let _ = fs::remove_file(p);
        }
        rec_refresh(&ui);
    });
    r.on_refresh(|| {
        if let Some(ui) = crate::controller::ui_handle() {
            rec_refresh(&ui);
        }
    });

    let t = ui.global::<Tasks>();
    t.on_add(|txt| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        let clean = txt.trim();
        if clean.is_empty() {
            return;
        }
        TASK_LIST.with(|l| {
            let mut l = l.borrow_mut();
            l.insert(0, Task { text: clean.to_string(), done: false });
            tasks_save(&l);
        });
        ui.global::<Tasks>().set_draft(String::new().into());
        tasks_push(&ui);
    });
    t.on_toggle(|idx| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        TASK_LIST.with(|l| {
            let mut l = l.borrow_mut();
            if let Some(t) = l.get_mut(idx as usize) {
                t.done = !t.done;
                tasks_save(&l);
            }
        });
        tasks_push(&ui);
    });
    t.on_remove(|idx| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        TASK_LIST.with(|l| {
            let mut l = l.borrow_mut();
            if (idx as usize) < l.len() {
                l.remove(idx as usize);
                tasks_save(&l);
            }
        });
        tasks_push(&ui);
    });
    t.on_clear_done(|| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        TASK_LIST.with(|l| {
            let mut l = l.borrow_mut();
            l.retain(|t| !t.done);
            tasks_save(&l);
        });
        tasks_push(&ui);
    });

    let m = ui.global::<SysMon>();
    m.on_refresh(|| {
        if let Some(ui) = crate::controller::ui_handle() {
            refresh_mon(&ui);
        }
    });

    // Poll every 2 s ONLY while System Monitor is open and the screen is lit
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_secs(2), || {
        let Some(ui) = crate::controller::ui_handle() else { return };
        let sh = ui.global::<Shell>();
        if sh.get_app_open() && !sh.get_screen_off() && sh.get_app_id().as_str() == "sysmon" {
            refresh_mon(&ui);
        }
    });
    MON_TIMER.with(|mt| *mt.borrow_mut() = Some(timer));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_formats_mm_ss() {
        assert_eq!(format_elapsed(0), "00:00");
        assert_eq!(format_elapsed(65), "01:05");
        assert_eq!(format_elapsed(600), "10:00");
    }

    #[test]
    fn tasks_roundtrip_strips_delimiters() {
        let src = vec![
            Task { text: "Buy\tmilk".into(), done: false },
            Task { text: "Call\nfriend".into(), done: true },
        ];
        let parsed = parse_tasks(&serialize_tasks(&src));
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].text, "Buy milk");
        assert!(!parsed[0].done);
        assert_eq!(parsed[1].text, "Call friend");
        assert!(parsed[1].done);
    }
}
