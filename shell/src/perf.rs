//! Developer options > Performance overlay: frames per second and frame time
//! as the shell draws them (a game's own when it fills the screen), the
//! processor, the graphics chip, the battery and its temperature.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static ON: AtomicBool = AtomicBool::new(false);
static FRAMES: Mutex<Vec<Instant>> = Mutex::new(Vec::new());
/// Frames shown in the graph, and kept for the 1% low
const GRAPH: usize = 60;
const KEPT: usize = 600;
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

/// The time between frames in ms, pauses left out
fn frame_gaps(f: &[Instant]) -> Vec<f32> {
    f.windows(2).map(|w| w[1] - w[0]).filter(|g| *g < STILL).map(|g| g.as_secs_f32() * 1000.0).collect()
}

/// (frames per second, mean ms between frames, longest ms)
fn frame_figures(f: &[Instant], seconds: f32) -> (f32, Option<(f32, f32)>) {
    let gaps = frame_gaps(f);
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

/// The frame rate the slowest 1% of frames would give
fn low_fps(gaps: &[f32]) -> Option<f32> {
    let mut v = gaps.to_vec();
    v.sort_by(f32::total_cmp);
    let worst = *v.get((v.len() * 99 / 100).min(v.len().checked_sub(1)?))?;
    (worst > 0.0).then(|| 1000.0 / worst)
}

/// The graph's bars, 0..1: a full one is a frame of 50 ms or more
fn bars(gaps: &[f32]) -> Vec<f32> {
    gaps[gaps.len().saturating_sub(GRAPH)..].iter().map(|g| (g / 50.0).clamp(0.04, 1.0)).collect()
}

fn read_num(p: impl AsRef<std::path::Path>) -> Option<i64> {
    std::fs::read_to_string(p).ok()?.trim().parse().ok()
}

fn dirs(path: &str) -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| e.path()).collect();
    v.sort();
    v
}

/// The clock of each group of processor cores now, in MHz
fn cpu_mhz() -> Vec<u32> {
    dirs("/sys/devices/system/cpu/cpufreq").iter().filter_map(|p| read_num(p.join("scaling_cur_freq")).map(|khz| (khz / 1000) as u32)).collect()
}

/// The graphics chip's clock in MHz
fn gpu_mhz() -> Option<u32> {
    dirs("/sys/class/devfreq").iter().find(|d| d.file_name().is_some_and(|n| n.to_string_lossy().contains("gpu"))).and_then(|d| read_num(d.join("cur_freq"))).map(|hz| (hz / 1_000_000) as u32)
}

/// Memory in use and in all, GB
fn memory_gb(meminfo: &str) -> Option<(f32, f32)> {
    let kb = |k: &str| meminfo.lines().find_map(|l| l.strip_prefix(k))?.split_whitespace().next()?.parse::<f32>().ok();
    let (all, free) = (kb("MemTotal:")?, kb("MemAvailable:")?);
    Some(((all - free) / 1048576.0, all / 1048576.0))
}

/// The hottest sensor whose name starts with `what`, °C
fn temp_of(what: &str) -> Option<f32> {
    dirs("/sys/class/thermal")
        .iter()
        .filter(|z| std::fs::read_to_string(z.join("type")).is_ok_and(|t| t.starts_with(what)))
        .filter_map(|z| read_num(z.join("temp")))
        .max()
        .map(|t| t as f32 / 1000.0)
}

/// The battery: temperature (°C, the kernel gives tenths), and the power
/// going in (charging) or out, in watts
fn battery_figures() -> (Option<f32>, Option<(f32, bool)>) {
    let Some(b) = dirs("/sys/class/power_supply").into_iter().find(|p| std::fs::read_to_string(p.join("type")).is_ok_and(|t| t.trim() == "Battery") && p.join("temp").exists()) else {
        return (None, None);
    };
    let watts = read_num(b.join("current_now")).zip(read_num(b.join("voltage_now"))).map(|(ua, uv)| (ua.unsigned_abs() as f32 * uv as f32 / 1e12, std::fs::read_to_string(b.join("status")).is_ok_and(|s| s.trim() == "Charging")));
    (read_num(b.join("temp")).map(|t| t as f32 / 10.0), watts)
}

/// What one second showed
#[derive(Default)]
struct Figures {
    fps: f32,
    low: Option<f32>,
    times: Option<(f32, f32)>,
    cpu: Option<f32>,
    cpu_mhz: Vec<u32>,
    gpu: Option<f32>,
    gpu_mhz: Option<u32>,
    memory: Option<(f32, f32)>,
    cpu_temp: Option<f32>,
    gpu_temp: Option<f32>,
    battery: Option<i32>,
    battery_temp: Option<f32>,
    power: Option<(f32, bool)>,
}

/// What the overlay can show: the settings key, its name, and its bit
pub const ITEMS: [(&str, &str); 10] = [
    ("fps_fps", "Frames per second"),
    ("fps_low", "1% low"),
    ("fps_frame", "Frame time"),
    ("fps_graph", "Frame time graph"),
    ("fps_cpu", "Processor use"),
    ("fps_clock", "Processor and graphics clocks"),
    ("fps_gpu", "Graphics use"),
    ("fps_ram", "Memory"),
    ("fps_temp", "Temperatures"),
    ("fps_batt", "Battery and power"),
];
const FPS: u32 = 1 << 0;
const LOW: u32 = 1 << 1;
const FRAME: u32 = 1 << 2;
const GRAPHED: u32 = 1 << 3;
const CPU: u32 = 1 << 4;
const CLOCK: u32 = 1 << 5;
const GPU: u32 = 1 << 6;
const RAM: u32 = 1 << 7;
const TEMP: u32 = 1 << 8;
const BATTERY: u32 = 1 << 9;

/// The chosen items (a bit each) and whether they sit side by side
static SHOWN: AtomicU32 = AtomicU32::new(u32::MAX);
static ROW: AtomicBool = AtomicBool::new(false);

/// `on` says whether the settings key of an item is switched on
pub fn choose(on: impl Fn(&str) -> bool, row: bool) {
    let bits = ITEMS.iter().enumerate().filter(|(_, (k, _))| on(k)).fold(0, |a, (i, _)| a | 1 << i);
    SHOWN.store(bits, Ordering::Relaxed);
    ROW.store(row, Ordering::Relaxed);
}

fn text(f: &Figures, shown: u32, row: bool) -> String {
    let dash = || "-".to_string();
    let pc = |v: Option<f32>| v.map(|v| format!("{v:.0}%")).unwrap_or_else(dash);
    let degrees = |v: Option<f32>| v.map(|v| format!("{v:.0}°")).unwrap_or_else(dash);
    let has = |b: u32| shown & b != 0;
    // side by side the parts are kept short
    let gap = if row { " " } else { "  " };
    let mut out: Vec<String> = Vec::new();
    let mut first = Vec::new();
    if has(FPS) {
        first.push(format!("FPS {:.0}", f.fps));
    }
    if let (true, Some(l)) = (has(LOW), f.low) {
        first.push(format!("1% low {l:.0}"));
    }
    if !first.is_empty() {
        out.push(first.join(gap));
    }
    if has(FRAME) {
        out.push(format!("Frame {}", f.times.map(|(mean, worst)| format!("{mean:.1} ms (max {worst:.0})")).unwrap_or_else(dash)));
    }
    let clocks = f.cpu_mhz.iter().map(u32::to_string).collect::<Vec<_>>().join("/");
    let mut cpu = Vec::new();
    if has(CPU) {
        cpu.push(pc(f.cpu));
    }
    if has(CLOCK) && !clocks.is_empty() {
        cpu.push(format!("{clocks} MHz"));
    }
    if !cpu.is_empty() {
        out.push(format!("CPU {}", cpu.join(gap)));
    }
    let mut gpu = Vec::new();
    if has(GPU) {
        gpu.push(pc(f.gpu));
    }
    if let (true, Some(m)) = (has(CLOCK), f.gpu_mhz) {
        gpu.push(format!("{m} MHz"));
    }
    if !gpu.is_empty() {
        out.push(format!("GPU {}", gpu.join(gap)));
    }
    if has(RAM) {
        out.push(format!("RAM {}", f.memory.map(|(used, all)| format!("{used:.1} / {all:.1} GB")).unwrap_or_else(dash)));
    }
    if has(TEMP) {
        out.push(format!("Temp CPU {}{gap}GPU {}{gap}batt {}", degrees(f.cpu_temp), degrees(f.gpu_temp), degrees(f.battery_temp)));
    }
    if has(BATTERY) {
        let battery = f.battery.filter(|b| *b >= 0).map(|b| format!("{b}%")).unwrap_or_else(dash);
        let power = f.power.map(|(w, charging)| format!("{gap}{w:.1} W {}", if charging { "in" } else { "used" })).unwrap_or_default();
        out.push(format!("Battery {battery}{power}"));
    }
    out.join(if row { "  ·  " } else { "\n" })
}

/// The switch, and the thread that writes the figures once a second while it
/// is on. `show` puts them on the screen
pub fn set(on: bool, show: fn(String, Vec<f32>)) {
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
            let mut recent: Vec<f32> = Vec::new();
            loop {
                std::thread::sleep(Duration::from_secs(1));
                if !ON.load(Ordering::Relaxed) {
                    FRAMES.lock().unwrap_or_else(|e| e.into_inner()).clear();
                    recent.clear();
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
                recent.extend(frame_gaps(&frames));
                recent.drain(..recent.len().saturating_sub(KEPT));
                let (fps, times) = frame_figures(&frames, seconds);
                // a driver that counts no time for anyone (all 0) gives a dash
                let counts = gpu_now.values().any(|ns| *ns > 0);
                let (battery_temp, power) = battery_figures();
                let figures = Figures {
                    fps,
                    low: low_fps(&recent),
                    times,
                    cpu: busy,
                    cpu_mhz: cpu_mhz(),
                    gpu: gpu_percent(&gpu, &gpu_now, seconds).filter(|_| counts),
                    gpu_mhz: gpu_mhz(),
                    memory: std::fs::read_to_string("/proc/meminfo").ok().and_then(|m| memory_gb(&m)),
                    cpu_temp: temp_of("cpu"),
                    gpu_temp: temp_of("gpu"),
                    battery: crate::system::battery().map(|b| b.0),
                    battery_temp,
                    power,
                };
                let shown = SHOWN.load(Ordering::Relaxed);
                let graph = if shown & GRAPHED != 0 { bars(&recent) } else { Vec::new() };
                show(text(&figures, shown, ROW.load(Ordering::Relaxed)), graph);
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
        let f = Figures { fps: 60.0, cpu: Some(12.4), cpu_mhz: vec![960, 1824], gpu_mhz: Some(630), power: Some((3.14, false)), ..Default::default() };
        assert_eq!(text(&f, u32::MAX, false), "FPS 60\nFrame -\nCPU 12%  960/1824 MHz\nGPU -  630 MHz\nRAM -\nTemp CPU -  GPU -  batt -\nBattery -  3.1 W used");
        assert_eq!(text(&f, FPS | GPU, true), "FPS 60  ·  GPU -");
        assert_eq!(text(&f, CLOCK, false), "CPU 960/1824 MHz\nGPU 630 MHz");
        assert_eq!(text(&f, 0, false), "");
    }

    #[test]
    fn lows_bars_and_memory() {
        assert_eq!(low_fps(&[10.0, 40.0, 20.0]), Some(25.0));
        assert_eq!(low_fps(&[]), None);
        assert_eq!(bars(&[25.0, 100.0]), vec![0.5, 1.0]);
        assert_eq!(bars(&vec![10.0; 100]).len(), GRAPH);
        assert_eq!(memory_gb("MemTotal: 2097152 kB\nMemAvailable: 1048576 kB\n"), Some((1.0, 2.0)));
    }
}
