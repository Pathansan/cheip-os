//! Settings > Network > Hotspot: the phone's internet for other devices, over
//! Wi-Fi or over the cable. NetworkManager and the helper do the work.
use crate::controller::{shared, toast, ui_handle};
use crate::i18n::tr;
use crate::*;
use slint::ComponentHandle;

/// The hotspot runs: the helper left the name of its interface
pub fn on() -> bool {
    std::fs::read_to_string("/run/cheip-hotspot")
        .ok()
        .and_then(|i| std::fs::read_to_string(format!("/sys/class/net/{}/operstate", i.trim())).ok())
        .map(|s| s.trim() == "up")
        .unwrap_or(false)
}

/// The computer on the cable gets the phone's internet
pub fn usb_on() -> bool {
    std::path::Path::new("/run/cheip-tether").exists()
}

/// Devices the phone has heard from on the hotspot
pub fn guests() -> usize {
    let Ok(i) = std::fs::read_to_string("/run/cheip-hotspot") else { return 0 };
    std::fs::read_to_string("/proc/net/arp").map(|t| guests_in(&t, i.trim())).unwrap_or(0)
}

fn guests_in(arp: &str, iface: &str) -> usize {
    arp.lines()
        .skip(1)
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .filter(|f| f.len() >= 6 && f[5] == iface && f[2] != "0x0")
        .count()
}

/// A network name: 1 to 32 bytes on the air
pub fn good_name(t: &str) -> Option<String> {
    let s: String = t.trim().chars().filter(|c| !c.is_control()).collect();
    (!s.is_empty() && s.len() <= 32).then_some(s)
}

/// A WPA password: 8 to 63 plain characters (a backslash means something else
/// in the file NetworkManager reads)
pub fn good_pass(t: &str) -> Option<String> {
    let s = t.trim();
    ((8..=63).contains(&s.len()) && s.chars().all(|c| (' '..='~').contains(&c) && c != '\\')).then(|| s.to_string())
}

/// Ten letters and digits nobody mixes up, from the kernel's random numbers
pub fn new_pass() -> String {
    const SET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut b = [0u8; 10];
    use std::io::Read;
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_err() {
        return String::new();
    }
    b.iter().map(|x| SET[(x % 32) as usize] as char).collect()
}

fn helper(args: &[&str], input: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut c = Command::new("doas")
        .args(["-n", "/usr/libexec/cheip/cheip-helper"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| tr("It did not start"))?;
    if let Some(mut i) = c.stdin.take() {
        let _ = i.write_all(input.as_bytes());
    }
    let o = c.wait_with_output().map_err(|_| tr("It did not start"))?;
    if o.status.success() {
        Ok(())
    } else if String::from_utf8_lossy(&o.stderr).contains("missing") {
        Err(tr("This phone can't share its internet this way"))
    } else {
        Err(tr("It did not start"))
    }
}

/// Does `work` off the interface, then the switches show what really is
fn then_show(key: &'static str, work: impl FnOnce() -> Result<(), String> + Send + 'static) {
    if let Some(ui) = ui_handle() {
        ui.global::<Settings>().set_busy_key(key.into());
    }
    std::thread::spawn(move || {
        let r = work();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = ui_handle() else { return };
            ui.global::<Settings>().set_busy_key("".into());
            if let Err(e) = r {
                toast(&ui, &e);
            }
            sync(&ui);
            crate::ctl_settings::refresh(&ui);
        });
    });
}

/// The hotspot on or off, with the saved name and password
pub fn set(on: bool, name: String, pass: String) {
    then_show("t:hotspot", move || {
        if !on {
            return helper(&["hotspot", "off"], "");
        }
        let bytes: String = name.bytes().map(|b| format!("{b};")).collect();
        helper(&["hotspot", "on"], &format!("{name}\n{bytes}\n{pass}\n"))
    });
}

pub fn set_usb(on: bool) {
    then_show("hs:usb", move || helper(&["tether", if on { "on" } else { "off" }], ""));
}

/// The tile and the switch follow the hotspot (it ends with Wi-Fi or airplane mode)
pub fn sync(ui: &AppWindow) {
    let now = on();
    let Some(st) = shared() else { return };
    let Ok(mut st) = st.try_borrow_mut() else { return };
    if !st.live || ui.global::<Settings>().get_busy_key().as_str() == "t:hotspot" {
        return;
    }
    if let Some(t) = st.toggles.iter_mut().find(|t| t.id == "hotspot") {
        if t.on != now {
            t.on = now;
            crate::controller::push_toggles(ui, &st);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_and_passwords() {
        assert_eq!(good_name(" Lumia "), Some("Lumia".into()));
        assert_eq!(good_name(" "), None);
        assert_eq!(good_name(&"è".repeat(17)), None);
        assert_eq!(good_pass("short"), None);
        assert_eq!(good_pass("back\\slash1"), None);
        assert_eq!(good_pass("perché no"), None);
        assert_eq!(good_pass("eight888"), Some("eight888".into()));
        let p = new_pass();
        assert!(good_pass(&p).is_some() && p != new_pass());
    }
    #[test]
    fn counts_guests() {
        let t = "IP address HW type Flags HW address Mask Device\n10.42.0.5 0x1 0x2 aa:bb * ap0\n10.42.0.6 0x1 0x0 00:00 * ap0\n192.168.1.1 0x1 0x2 cc:dd * wlan0\n";
        assert_eq!(guests_in(t, "ap0"), 1);
    }
}
