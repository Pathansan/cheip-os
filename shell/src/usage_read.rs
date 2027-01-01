//! Reads what Settings > Battery and Data use are worked out from: processor
//! time per app from /proc, the battery from /sys/class/power_supply, the
//! traffic of each network from /sys/class/net, and the traffic of each app
//! from the kernel's own counters.
//!
//! Traffic per app: each app the shell starts gets a control group of its own
//! (/sys/fs/cgroup/cheip/app-<id>, the shell itself is in cheip/shell). A
//! counter in the kernel (system/cheip-netcount, set up once by the helper)
//! adds up the bytes per group and interface; nothing runs for it, and reading
//! it takes a few system calls. A kernel without CONFIG_CGROUP_BPF has no such
//! counters: then there are the totals per network and Android's.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::usage::{Counter, Net, What, ANDROID, SHELL};

/// Kernel ticks per second in /proc (the same on every phone)
const TCK: f64 = 100.0;

fn read(p: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

/// Seconds since the phone started, sleep included
pub fn uptime() -> f64 {
    read("/proc/uptime").and_then(|t| t.split(' ').next()?.parse().ok()).unwrap_or(0.0)
}

/// The name of this start of the phone
pub fn boot() -> String {
    read("/proc/sys/kernel/random/boot_id").filter(|b| !b.is_empty() && !b.contains(' ')).unwrap_or_else(|| "?".into())
}

struct Stat {
    group: u32,
    cpu: f64,
    start: u64,
}

fn stat_of(text: &str) -> Option<Stat> {
    // the name in brackets may hold anything, spaces and brackets too
    let f: Vec<&str> = text.rsplit_once(')')?.1.split_whitespace().collect();
    let n = |i: usize| f.get(i)?.parse::<u64>().ok();
    Some(Stat { group: n(2)? as u32, cpu: (n(11)? + n(12)?) as f64 / TCK, start: n(19)? })
}

/// Processor seconds of the shell itself so far
pub fn own_cpu() -> f64 {
    read("/proc/self/stat").and_then(|t| stat_of(&t)).map(|s| s.cpu).unwrap_or(0.0)
}

/// Processor seconds of all cores so far, without the idle ones
fn all_cpu(text: &str) -> f64 {
    let f: Vec<f64> = text.lines().next().unwrap_or("").split_whitespace().skip(1).filter_map(|v| v.parse().ok()).collect();
    // user nice system (idle iowait) irq softirq steal
    [0, 1, 2, 5, 6, 7].iter().filter_map(|i| f.get(*i)).sum::<f64>() / TCK
}

/// Whose a process is, from its control group: the app of the shell, or
/// Android ("")
fn owner_in(cgroup: &str) -> Option<String> {
    cgroup.lines().find_map(|l| {
        let path = l.splitn(3, ':').nth(2)?;
        if path.contains("waydroid") {
            return Some(String::new());
        }
        path.split('/').find_map(|p| p.strip_prefix("app-")).filter(|_| path.contains("/cheip/")).map(|s| s.to_string())
    })
}

#[derive(Default)]
struct Proc {
    start: u64,
    cpu: f64,
    owner: Option<String>,
}

/// Processor time per app from one reading to the next
#[derive(Default)]
pub struct Cpu {
    procs: HashMap<u32, Proc>,
    all: Option<f64>,
}

impl Cpu {
    /// (seconds per app, seconds of the whole phone) since the call before.
    /// `groups`: apps and their process group; `android`: the packages with a
    /// name of their own in the list, the rest is Android itself. A process
    /// that ended in between is only in the whole
    pub fn step(&mut self, groups: &[(String, u32)], android: &dyn Fn() -> Vec<String>) -> (Vec<(String, f64)>, f64) {
        let all = all_cpu(&read("/proc/stat").unwrap_or_default());
        let first = self.all.is_none();
        let d_all = (all - self.all.replace(all).unwrap_or(all)).max(0.0);
        let mut out: HashMap<String, f64> = HashMap::new();
        let mut now = HashMap::new();
        let mut known: Option<Vec<String>> = None;
        for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            let dir = e.path();
            let Some(s) = read(dir.join("stat")).and_then(|t| stat_of(&t)) else { continue };
            let old = self.procs.remove(&pid).filter(|p| p.start == s.start);
            let owner = match &old {
                Some(p) => p.owner.clone(),
                None => read(dir.join("cgroup")).and_then(|t| owner_in(&t)).or_else(|| groups.iter().find(|g| g.1 == s.group).map(|g| g.0.clone())),
            };
            let d = s.cpu - old.map(|p| p.cpu).unwrap_or(if first { s.cpu } else { 0.0 });
            if let Some(o) = owner.as_ref().filter(|_| d > 0.0) {
                let row = if o.is_empty() {
                    // Android names a process after its package
                    let cmd = std::fs::read(dir.join("cmdline")).unwrap_or_default();
                    let cmd = String::from_utf8_lossy(cmd.split(|b| *b == 0).next().unwrap_or(&[])).to_string();
                    let pkg = cmd.split(':').next().unwrap_or("").to_string();
                    let known = known.get_or_insert_with(android);
                    if known.contains(&pkg) { pkg } else { ANDROID.to_string() }
                } else {
                    o.clone()
                };
                *out.entry(row).or_default() += d;
            }
            now.insert(pid, Proc { start: s.start, cpu: s.cpu, owner });
        }
        self.procs = now;
        (out.into_iter().collect(), d_all)
    }
}

/// (charge in percent with its fractions when the gauge counts it, current
/// out of the battery in mA), from the kernel
pub fn battery() -> (Option<f64>, Option<f64>) {
    battery_in(Path::new("/sys/class/power_supply"))
}

fn battery_in(dir: &Path) -> (Option<f64>, Option<f64>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let d = e.path();
        // (a mouse or a pen has a battery too, of scope "Device")
        if read(d.join("type")).as_deref() != Some("Battery") || read(d.join("scope")).as_deref() == Some("Device") {
            continue;
        }
        let num = |f: &str| read(d.join(f)).and_then(|v| v.parse::<f64>().ok());
        let pair = |a: &str, b: &str| num(a).zip(num(b)).filter(|(n, full)| *n > 0.0 && *full > 0.0 && n <= full);
        let level = pair("charge_now", "charge_full").or_else(|| pair("energy_now", "energy_full")).map(|(n, full)| n / full * 100.0);
        // which way it flows has no common sign: the caller knows the cable
        return (level, num("current_now").map(|ua| ua.abs() / 1000.0).filter(|ma| *ma > 1.0));
    }
    (None, None)
}

/// What kind of network an interface is
fn net_of(name: &str) -> Option<Net> {
    let is = |v: &[&str]| v.iter().any(|p| name.starts_with(p));
    if is(&["wl"]) {
        Some(Net::Wifi)
    } else if is(&["wwan", "rmnet", "qmapmux", "ppp", "ccmni"]) {
        Some(Net::Mobile)
    } else {
        None
    }
}

/// Its traffic goes on through the Wi-Fi or the modem: a VPN, or the
/// translator for old addresses on a new mobile network (464XLAT)
fn passes_on(name: &str) -> bool {
    ["tun", "tap", "wg", "clat", "ipsec", "xfrm", "nordlynx", "proton"].iter().any(|p| name.starts_with(p))
}

/// The network the phone reaches the internet through: Wi-Fi wins
fn uplink(route4: &str, route6: &str) -> Option<Net> {
    let v4 = route4.lines().skip(1).filter_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.len() > 7 && f[1] == "00000000" && f[7] == "00000000").then(|| f[0])
    });
    let v6 = route6.lines().filter_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.len() > 9 && f[0].bytes().all(|b| b == b'0') && f[1] == "00" && f[9] != "lo").then(|| f[9])
    });
    let nets: Vec<Net> = v4.chain(v6).filter_map(net_of).collect();
    if nets.contains(&Net::Wifi) { Some(Net::Wifi) } else { nets.first().copied() }
}

/// Which of the shell's groups an id is
fn groups() -> HashMap<u64, String> {
    let mut m = HashMap::new();
    #[cfg(unix)]
    if let Some(base) = group_dir() {
        use std::os::unix::fs::MetadataExt;
        for e in std::fs::read_dir(base).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let row = if name == "shell" { SHELL } else { name.strip_prefix("app-").unwrap_or("") };
            if let Some(md) = e.metadata().ok().filter(|md| md.is_dir() && !row.is_empty()) {
                m.insert(md.ino(), row.to_string());
            }
        }
    }
    m
}

/// The counters of all networks, now
#[derive(Default)]
pub struct Nets {
    /// what each interface was when it was last there (a counter outlives it)
    seen: HashMap<u32, Option<Net>>,
}

impl Nets {
    pub fn read(&mut self) -> Vec<Counter> {
        let up = uplink(&read("/proc/net/route").unwrap_or_default(), &read("/proc/net/ipv6_route").unwrap_or_default());
        self.read_in(Path::new("/sys/class/net"), up, read("/run/cheip-hotspot").as_deref(), &app_bytes(), &groups())
    }

    fn read_in(&mut self, dir: &Path, up: Option<Net>, hotspot: Option<&str>, apps: &[(u64, u32, u64)], groups: &HashMap<u64, String>) -> Vec<Counter> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let d = e.path();
            let index = read(d.join("ifindex")).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
            let net = net_of(&name).or(if passes_on(&name) { up } else { None });
            self.seen.insert(index, net);
            let android = name.starts_with("waydroid");
            if net_of(&name).is_none() && !android {
                continue;
            }
            // the modem's link under the one with the address: the same bytes twice
            let under = std::fs::read_dir(&d).into_iter().flatten().flatten().any(|f| f.file_name().to_string_lossy().strip_prefix("upper_").is_some_and(|u| net_of(u) == Some(Net::Mobile)));
            let bytes = |f: &str| read(d.join("statistics").join(f)).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let what = if android {
                up.map(|n| What::Part(ANDROID.into(), n)).unwrap_or(What::Nothing)
            } else if under || hotspot == Some(name.as_str()) {
                What::Nothing
            } else {
                net.map(What::Total).unwrap_or(What::Nothing)
            };
            out.push(Counter { key: format!("i:{name}"), what, value: bytes("rx_bytes") + bytes("tx_bytes") });
        }
        for (group, index, bytes) in apps {
            let what = match (groups.get(group), self.seen.get(index).copied().flatten()) {
                (Some(row), Some(n)) => What::Part(row.clone(), n),
                _ => What::Nothing,
            };
            out.push(Counter { key: format!("b:{group}:{index}"), what, value: *bytes });
        }
        out
    }
}

const MAP: &str = "/run/cheip-bpf/bytes";

/// There are counters per app on this phone
pub fn per_app() -> bool {
    group_dir().is_some() && Path::new(MAP).exists()
}

/// The folder of the shell's control groups, once the helper has made it
fn group_dir() -> Option<PathBuf> {
    ["/sys/fs/cgroup/cheip", "/sys/fs/cgroup/unified/cheip"].iter().map(PathBuf::from).find(|p| p.join("shell").is_dir())
}

/// The helper sets the counters up (once per start of the phone) and puts the
/// shell in its group. On a thread
#[cfg(feature = "native")]
pub fn set_up() {
    if !crate::system::helper(&["usage", "on", &std::process::id().to_string()]) {
        eprintln!("data use: no counters per app on this kernel, totals only");
    }
}

/// An app about to be started goes into its own control group: the sh of
/// `app_command` enters it before it becomes the app
#[cfg(feature = "native")]
pub fn own_group(c: &mut std::process::Command, app: &str) {
    let app = crate::usage::row_of(app);
    if app.is_empty() || !app.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
        return;
    }
    let Some(dir) = group_dir().map(|d| d.join(format!("app-{app}"))) else { return };
    if dir.is_dir() || std::fs::create_dir(&dir).is_ok() {
        c.env("CHEIP_GROUP", dir.join("cgroup.procs"));
    }
}

/// (control group, interface, bytes) from the kernel's table
#[cfg(all(feature = "native", target_os = "linux"))]
fn app_bytes() -> Vec<(u64, u32, u64)> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::sync::OnceLock;
    const GET: libc::c_long = 7;
    const NEXT: libc::c_long = 4;
    const LOOKUP: libc::c_long = 1;
    const RDONLY: u32 = 1 << 3;
    #[repr(C, align(8))]
    struct Open {
        path: u64,
        fd: u32,
        flags: u32,
    }
    #[repr(C, align(8))]
    struct Elem {
        fd: u32,
        pad: u32,
        key: u64,
        value: u64,
        flags: u64,
    }
    fn bpf<T>(cmd: libc::c_long, a: &mut T) -> libc::c_long {
        // SAFETY: `a` is the start of the kernel's union bpf_attr for `cmd`,
        // its size is passed along and its pointers outlive the call
        unsafe { libc::syscall(libc::SYS_bpf, cmd, a as *mut T, std::mem::size_of::<T>()) }
    }
    static FD: OnceLock<OwnedFd> = OnceLock::new();
    if FD.get().is_none() {
        let Ok(path) = std::ffi::CString::new(MAP) else { return vec![] };
        let fd = bpf(GET, &mut Open { path: path.as_ptr() as u64, fd: 0, flags: RDONLY });
        if fd < 0 {
            return vec![];
        }
        // SAFETY: the kernel just gave this descriptor to us
        let _ = FD.set(unsafe { OwnedFd::from_raw_fd(fd as i32) });
    }
    let Some(fd) = FD.get().map(|f| f.as_raw_fd() as u32) else { return vec![] };
    let mut out = Vec::new();
    let mut key: Option<[u64; 2]> = None;
    // (the table has 1024 places; a key gone meanwhile begins it again)
    for _ in 0..2048 {
        let mut next = [0u64; 2];
        let at = key.as_ref().map(|k| k.as_ptr() as u64).unwrap_or(0);
        if bpf(NEXT, &mut Elem { fd, pad: 0, key: at, value: next.as_mut_ptr() as u64, flags: 0 }) < 0 {
            break;
        }
        let mut bytes = 0u64;
        if bpf(LOOKUP, &mut Elem { fd, pad: 0, key: next.as_ptr() as u64, value: &mut bytes as *mut u64 as u64, flags: 0 }) >= 0 {
            out.push((next[0], next[1] as u32, bytes));
        }
        key = Some(next);
    }
    out
}

#[cfg(not(all(feature = "native", target_os = "linux")))]
fn app_bytes() -> Vec<(u64, u32, u64)> {
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_with_a_strange_name() {
        let s = stat_of("42 (a) b (c) S 1 777 777 0 -1 4194560 1 0 0 0 250 50 0 0 20 0 1 0 98765 1 2").unwrap();
        assert_eq!((s.group, s.cpu, s.start), (777, 3.0, 98765));
        assert!(stat_of("42 (x) S 1").is_none());
        assert_eq!(all_cpu("cpu  100 0 200 9999 50 10 20 0 0 0\ncpu0 1"), 3.3);
    }

    #[test]
    fn whose_process() {
        assert_eq!(owner_in("0::/cheip/app-linux.org.example.Notes").as_deref(), Some("linux.org.example.Notes"));
        assert_eq!(owner_in("0::/cheip/shell"), None);
        assert_eq!(owner_in("0::/lxc.payload.waydroid/uid_10080").as_deref(), Some(""));
        assert_eq!(owner_in("0::/openrc.app-x"), None);
    }

    #[test]
    fn which_way_out() {
        let head = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\n";
        let wlan = "wlan0\t00000000\t0100A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n";
        let clat = "clat\t00000000\t00000000\t0001\t0\t0\t2048\t00000000\t0\t0\t0\n";
        let wwan6 = "00000000000000000000000000000000 00 00000000000000000000000000000000 00 fe80 000002bc 1 0 00000003 wwan0\n";
        assert_eq!(uplink(&format!("{head}{wlan}{clat}"), wwan6), Some(Net::Wifi));
        assert_eq!(uplink(&format!("{head}{clat}"), wwan6), Some(Net::Mobile));
        assert_eq!(uplink(head, ""), None);
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cheip-usage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn interfaces_and_groups() {
        let dir = tmp("net");
        for (name, index, rx, tx, upper) in [
            ("lo", 1, 999, 999, ""),
            ("wlan0", 2, 100, 20, ""),
            ("rmnet_ipa0", 3, 70, 7, "upper_qmapmux0.0"),
            ("qmapmux0.0", 4, 60, 6, ""),
            ("waydroid0", 5, 30, 3, ""),
            ("clat", 6, 50, 5, ""),
            ("usb0", 7, 11, 11, ""),
        ] {
            let d = dir.join(name);
            std::fs::create_dir_all(d.join("statistics")).unwrap();
            std::fs::write(d.join("ifindex"), format!("{index}\n")).unwrap();
            std::fs::write(d.join("statistics/rx_bytes"), format!("{rx}\n")).unwrap();
            std::fs::write(d.join("statistics/tx_bytes"), format!("{tx}\n")).unwrap();
            if !upper.is_empty() {
                std::fs::create_dir_all(d.join(upper)).unwrap();
            }
        }
        let groups = HashMap::from([(10, "browser".to_string()), (11, SHELL.to_string())]);
        let apps = [(10, 2, 80), (10, 6, 40), (10, 7, 9), (11, 4, 5), (99, 2, 1)];
        let mut nets = Nets::default();
        let got = nets.read_in(&dir, Some(Net::Mobile), None, &apps, &groups);
        let what = |k: &str| got.iter().find(|c| c.key == k).map(|c| (c.what.clone(), c.value));
        assert_eq!(what("i:wlan0"), Some((What::Total(Net::Wifi), 120)));
        assert_eq!(what("i:rmnet_ipa0"), Some((What::Nothing, 77)));
        assert_eq!(what("i:qmapmux0.0"), Some((What::Total(Net::Mobile), 66)));
        assert_eq!(what("i:waydroid0"), Some((What::Part(ANDROID.into(), Net::Mobile), 33)));
        assert_eq!(what("i:lo"), None);
        assert_eq!(what("i:clat"), None);
        assert_eq!(what("b:10:2"), Some((What::Part("browser".into(), Net::Wifi), 80)));
        assert_eq!(what("b:10:6"), Some((What::Part("browser".into(), Net::Mobile), 40)));
        // the computer on the cable is not the internet
        assert_eq!(what("b:10:7"), Some((What::Nothing, 9)));
        assert_eq!(what("b:99:2"), Some((What::Nothing, 1)));
        // the modem's interface is gone, what it counted still has its name;
        // and the phone's own hotspot is not its Wi-Fi
        std::fs::remove_dir_all(dir.join("qmapmux0.0")).unwrap();
        let got = nets.read_in(&dir, None, Some("wlan0"), &apps, &groups);
        let what = |k: &str| got.iter().find(|c| c.key == k).map(|c| c.what.clone());
        assert_eq!(what("b:11:4"), Some(What::Part(SHELL.into(), Net::Mobile)));
        assert_eq!(what("i:wlan0"), Some(What::Nothing));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn batteries() {
        let dir = tmp("bat");
        let put = |d: &str, f: &str, v: &str| {
            std::fs::create_dir_all(dir.join(d)).unwrap();
            std::fs::write(dir.join(d).join(f), v).unwrap();
        };
        put("usb", "type", "USB\n");
        put("bat", "type", "Battery\n");
        put("bat", "current_now", "-250000\n");
        assert_eq!(battery_in(&dir), (None, Some(250.0)));
        put("bat", "charge_now", "1500000\n");
        put("bat", "charge_full", "3000000\n");
        assert_eq!(battery_in(&dir), (Some(50.0), Some(250.0)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn this_computer_has_processes() {
        let mut c = Cpu::default();
        assert_eq!(c.step(&[], &Vec::new).1, 0.0);
        assert!(!c.procs.is_empty());
        assert!(uptime() > 0.0);
    }

    /// Where the counters are set up (the workflow does it with the real
    /// helper): bytes of a group really arrive here
    #[cfg(feature = "native")]
    #[test]
    fn the_kernel_counts() {
        if std::env::var_os("CHEIP_NETCOUNT_TEST").is_none() {
            return;
        }
        assert!(per_app());
        let g = groups();
        let id = *g.iter().find(|(_, r)| *r == "test").expect("the test's group").0;
        let bytes: u64 = app_bytes().iter().filter(|b| b.0 == id).map(|b| b.2).sum();
        assert!(bytes > 100_000, "{bytes}");
    }
}
