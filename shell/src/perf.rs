//! Developer options > Performance overlay: frames per second and frame time
//! as the shell draws them (a game's own when it fills the screen), the
//! processor, the graphics chip, the battery and its temperature.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static ON: AtomicBool = AtomicBool::new(false);
static FRAMES: Mutex<Vec<Instant>> = Mutex::new(Vec::new());
/// A longer pause than this is a still picture, not a slow frame
const STILL: Duration = Duration::from_millis(250);

/// A frame was drawn
pub fn frame() {
    if ON.load(Ordering::Relaxed) {
        let mut f = FRAMES.lock().unwrap_or_else(|e| e.into_inner());
        if f.len() < 1000 {
            f.push(Instant::now());
        }
    }
}

/// (frames per second, mean ms between frames, longest ms)
fn frame_figures(f: &[Instant], seconds: f32) -> (f32, Option<(f32, f32)>) {
    let gaps: Vec<f32> = f.windows(2).map(|w| w[1] - w[0]).filter(|g| *g < STILL).map(|g| g.as_secs_f32() * 1000.0).collect();
    let fps = if seconds > 0.0 { f.len() as f32 / seconds } else { 0.0 };
    let times = (!gaps.is_empty()).then(|| (gaps.iter().sum::<f32>() / gaps.len() as f32, gaps.iter().fold(0.0, |a: f32, b| a.max(*b))));
    (fps, times)
}

/// (busy, all) from the first line of /proc/stat
fn cpu_times(stat: &str) -> Option<(u64, u64)> {
    let v: Vec<u64> = stat.lines().next()?.split_whitespace().skip(1).take(8).filter_map(|x| x.parse().ok()).collect();
    if v.len() < 5 {
        return None;
    }
    let all: u64 = v.iter().sum();
    Some((all - v[3] - v[4], all))
}

/// One DRM client's fdinfo: (who, nanoseconds its busiest engine ran)
fn gpu_client(info: &str) -> Option<(String, u64)> {
    let (mut id, mut dev, mut ns) = (None, "", None::<u64>);
    for l in info.lines() {
        let Some((k, v)) = l.split_once(':') else { continue };
        let v = v.trim();
        if k == "drm-client-id" {
            id = Some(v);
        } else if k == "drm-pdev" {
            dev = v;
        } else if k.starts_with("drm-engine-") && !k.starts_with("drm-engine-capacity-") {
            if let Some(n) = v.strip_suffix(" ns").and_then(|n| n.parse::<u64>().ok()) {
                ns = Some(ns.unwrap_or(0).max(n));
            }
        }
    }
    Some((format!("{dev}/{}", id?), ns?))
}

/// Every DRM client whose files this user may read
fn gpu_clients() -> HashMap<String, u64> {
    let mut out = HashMap::new();
    for p in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        if !p.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        for fd in std::fs::read_dir(p.path().join("fd")).into_iter().flatten().flatten() {
            if !std::fs::read_link(fd.path()).is_ok_and(|t| t.starts_with("/dev/dri")) {
                continue;
            }
            if let Some((who, ns)) = std::fs::read_to_string(p.path().join("fdinfo").join(fd.file_name())).ok().and_then(|t| gpu_client(&t)) {
                out.insert(who, ns);
            }
        }
    }
    out
}

/// Percent of the graphics chip in use between two readings
fn gpu_percent(before: &HashMap<String, u64>, now: &HashMap<String, u64>, seconds: f32) -> Option<f32> {
    if now.is_empty() || seconds <= 0.0 {
        return None;
    }
    let ran: u64 = now.iter().filter_map(|(k, v)| before.get(k).map(|b| v.saturating_sub(*b))).sum();
    Some((ran as f32 / 1e9 / seconds * 100.0).min(100.0))
}

/// The graphics chip's clock in MHz: shown where the driver counts no busy
/// time (msm on Adreno 4xx reports 0 ns even while it draws)
fn gpu_mhz() -> Option<u32> {
    std::fs::read_dir("/sys/class/devfreq").ok()?.flatten().find_map(|d| {
        d.file_name().to_string_lossy().contains("gpu").then_some(())?;
        std::fs::read_to_string(d.path().join("cur_freq")).ok()?.trim().parse::<u64>().ok().map(|hz| (hz / 1_000_000) as u32)
    })
}

/// "GPU 40%" where the driver counts its time, else its clock
fn gpu_text(percent: Option<f32>, counts: bool, mhz: Option<u32>) -> String {
    match (percent, mhz) {
        (Some(p), _) if counts => format!("GPU {p:.0}%"),
        (_, Some(m)) => format!("GPU {m} MHz"),
        _ => "GPU -".into(),
    }
}

/// Battery temperature in °C (the kernel gives tenths)
fn battery_temp() -> Option<f32> {
    std::fs::read_dir("/sys/class/power_supply").ok()?.flatten().find_map(|d| {
        let p = d.path();
        if std::fs::read_to_string(p.join("type")).ok()?.trim() != "Battery" {
            return None;
        }
        std::fs::read_to_string(p.join("temp")).ok()?.trim().parse::<f32>().ok().map(|t| t / 10.0)
    })
}

fn line(fps: f32, times: Option<(f32, f32)>, cpu: Option<f32>, gpu: &str, battery: Option<i32>, temp: Option<f32>) -> String {
    let pc = |v: Option<f32>| v.map(|v| format!("{v:.0}%")).unwrap_or_else(|| "-".into());
    let frame = times.map(|(mean, worst)| format!("{mean:.1} ms (max {worst:.0})")).unwrap_or_else(|| "-".into());
    format!(
        "FPS {fps:.0}\nFrame {frame}\nCPU {}  {gpu}\nBattery {}  {}",
        pc(cpu),
        battery.filter(|b| *b >= 0).map(|b| format!("{b}%")).unwrap_or_else(|| "-".into()),
        temp.map(|t| format!("{t:.1} °C")).unwrap_or_else(|| "-".into()),
    )
}

/// The switch, and the thread that writes the figures once a second while it
/// is on. `show` puts them on the screen
pub fn set(on: bool, show: fn(String)) {
    if ON.swap(on, Ordering::Relaxed) == on || !on {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        static RUNNING: AtomicBool = AtomicBool::new(false);
        if RUNNING.swap(true, Ordering::SeqCst) {
            return;
        }
        std::thread::spawn(move || {
            let read_cpu = || std::fs::read_to_string("/proc/stat").ok().and_then(|t| cpu_times(&t));
            let (mut at, mut cpu, mut gpu) = (Instant::now(), read_cpu(), gpu_clients());
            loop {
                std::thread::sleep(Duration::from_secs(1));
                if !ON.load(Ordering::Relaxed) {
                    FRAMES.lock().unwrap_or_else(|e| e.into_inner()).clear();
                    continue;
                }
                #[cfg(feature = "native")]
                if crate::ctl_wl::standby() {
                    continue;
                }
                let frames = std::mem::take(&mut *FRAMES.lock().unwrap_or_else(|e| e.into_inner()));
                let seconds = at.elapsed().as_secs_f32();
                at = Instant::now();
                let (cpu_now, gpu_now) = (read_cpu(), gpu_clients());
                let busy = match (cpu, cpu_now) {
                    (Some((b0, a0)), Some((b1, a1))) if a1 > a0 => Some(b1.saturating_sub(b0) as f32 / (a1 - a0) as f32 * 100.0),
                    _ => None,
                };
                let (fps, times) = frame_figures(&frames, seconds);
                // a driver that counts has a time above zero for someone
                let counts = gpu_now.values().any(|ns| *ns > 0);
                let chip = gpu_text(gpu_percent(&gpu, &gpu_now, seconds), counts, gpu_mhz());
                show(line(fps, times, busy, &chip, crate::system::battery().map(|b| b.0), battery_temp()));
                (cpu, gpu) = (cpu_now, gpu_now);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_leave_still_pictures_out() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let (fps, times) = frame_figures(&[at(0), at(20), at(60), at(900)], 1.0);
        assert_eq!(fps, 4.0);
        let (mean, worst) = times.unwrap();
        assert!((mean - 30.0).abs() < 0.1 && (worst - 40.0).abs() < 0.1);
        assert!(frame_figures(&[at(0)], 1.0).1.is_none());
    }

    #[test]
    fn processor_and_graphics_figures() {
        assert_eq!(cpu_times("cpu  10 0 10 70 10 0 0 0 0 0\ncpu0 1"), Some((20, 100)));
        let info = "pos:\t0\ndrm-driver:\tmsm\ndrm-client-id:\t7\ndrm-engine-gpu:\t500000000 ns\ndrm-engine-capacity-gpu:\t1\n";
        assert_eq!(gpu_client(info), Some(("/7".into(), 500_000_000)));
        assert_eq!(gpu_client("pos:\t0\n"), None);
        let before = HashMap::from([("/7".to_string(), 0)]);
        let now = HashMap::from([("/7".to_string(), 500_000_000), ("/8".to_string(), 9)]);
        assert_eq!(gpu_percent(&before, &now, 1.0), Some(50.0));
        assert_eq!(gpu_percent(&before, &HashMap::new(), 1.0), None);
    }

    #[test]
    fn unknown_figures_are_a_dash() {
        assert_eq!(line(60.0, None, Some(12.4), "GPU -", Some(-1), Some(31.25)), "FPS 60\nFrame -\nCPU 12%  GPU -\nBattery -  31.2 °C");
        assert_eq!(gpu_text(Some(40.0), true, Some(630)), "GPU 40%");
        assert_eq!(gpu_text(Some(0.0), false, Some(630)), "GPU 630 MHz");
        assert_eq!(gpu_text(None, false, None), "GPU -");
    }
}
