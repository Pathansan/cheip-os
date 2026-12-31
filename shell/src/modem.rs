//! Chiamate e SMS tramite ModemManager (mmcli). Tutto passa da qui, così
//! quando il modem dei Lumia funzionerà in mainline la shell è già pronta.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

fn mmcli(args: &[&str]) -> Option<String> {
    let out = Command::new("mmcli").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

/// mmcli -K prints every value through g_strescape: letters outside ASCII come
/// as octal bytes ("caf\303\251" for "café"), and \\ \" \n \r \t \b \f as
/// themselves. Back to the real text (SMS with accents, operator names).
pub fn unescape(s: &str) -> String {
    if !s.contains('\\') {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let c = b[i + 1];
        if (b'0'..=b'7').contains(&c) {
            // up to three octal digits make one byte
            let mut v: u32 = 0;
            let mut n = 0;
            while n < 3 && i + 1 + n < b.len() && (b'0'..=b'7').contains(&b[i + 1 + n]) {
                v = v * 8 + (b[i + 1 + n] - b'0') as u32;
                n += 1;
            }
            out.push((v & 0xff) as u8);
            i += 1 + n;
            continue;
        }
        out.push(match c {
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'b' => 8,
            b'f' => 12,
            other => other,
        });
        i += 2;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Output "chiave : valore" di mmcli -K
pub fn parse_kv(s: &str) -> HashMap<String, String> {
    s.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(" : ")?;
            Some((k.trim().to_string(), unescape(v.trim())))
        })
        .collect()
}

/// Percorsi D-Bus in un elenco di mmcli (Call, SMS, Modem)
pub fn parse_paths(s: &str, kind: &str) -> Vec<String> {
    let needle = format!("/org/freedesktop/ModemManager1/{kind}/");
    s.split_whitespace().filter(|w| w.starts_with(&needle)).map(|w| w.to_string()).collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub present: bool,
    pub operator: String,
    pub signal: i32,
    pub state: String,
    pub tech: String,
    /// what the SIM asks before it works: "sim-pin", "sim-puk" or "" (none)
    pub lock: String,
    /// tries left for that code (-1 unknown)
    pub retries: i32,
    /// D-Bus path of the SIM
    pub sim: String,
    /// why the modem is "failed" ("sim-missing" with no SIM in)
    pub failed: String,
}

/// Airplane mode on: the modem is never switched on by keep_up
pub static AIRPLANE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Called every few seconds with the modem status, on the modem thread.
/// ModemManager leaves the modem off ("disabled") after the PIN and never
/// looks again at a modem it found without a SIM: switch it on once the SIM
/// is ready, and look for a SIM put in while the phone is on
pub fn keep_up(st: &Status) {
    use std::sync::atomic::Ordering::Relaxed;
    use std::sync::Mutex;
    static LAST: Mutex<(u64, u64)> = Mutex::new((0, 0));
    if !st.present {
        return;
    }
    let now = crate::keys::mono_secs();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if st.state == "disabled" && st.lock.is_empty() && !AIRPLANE.load(Relaxed) && now.saturating_sub(last.0) >= 20 {
        last.0 = now;
        let _ = mmcli(&["-m", "any", "-e"]);
    }
    // no SIM: ModemManager probes again (a SIM slid in shows its PIN screen
    // or joins the network within a minute), at most once a minute
    if st.state == "failed" && st.failed == "sim-missing" && now.saturating_sub(last.1) >= 60 {
        last.1 = now;
        crate::system::helper(&["modem", "reprobe"]);
    }
}

pub fn status() -> Status {
    let Some(list) = mmcli(&["-L"]) else { return Status::default() };
    if parse_paths(&list, "Modem").is_empty() {
        return Status::default();
    }
    let kv = mmcli(&["-m", "any", "-K"]).map(|s| parse_kv(&s)).unwrap_or_default();
    status_from(&kv)
}

pub fn status_from(kv: &HashMap<String, String>) -> Status {
    let get = |k: &str| kv.get(k).cloned().filter(|v| v != "--").unwrap_or_default();
    Status {
        present: true,
        operator: get("modem.3gpp.operator-name"),
        signal: get("modem.generic.signal-quality.value").parse().unwrap_or(0),
        state: get("modem.generic.state"),
        tech: get("modem.generic.access-technologies.value[1]"),
        lock: {
            let l = get("modem.generic.unlock-required");
            // PIN2 and PUK2 guard a few extras of the card, not its use: a
            // SIM asking for them is ready
            if matches!(l.as_str(), "none" | "sim-pin2" | "sim-puk2") { String::new() } else { l }
        },
        retries: (1..=6)
            .filter_map(|i| kv.get(&format!("modem.generic.unlock-retries.value[{i}]")))
            .find_map(|v| {
                let l = get("modem.generic.unlock-required");
                let (name, n) = v.split_once(" (")?;
                (name.trim() == l).then(|| n.trim_end_matches(')').parse().ok()).flatten()
            })
            .unwrap_or(-1),
        sim: get("modem.generic.sim"),
        failed: get("modem.generic.state-failed-reason"),
    }
}

/// The SIM PIN: true when the SIM accepted it
pub fn unlock_pin(sim: &str, pin: &str) -> bool {
    if sim.is_empty() || pin.is_empty() || !pin.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    mmcli(&["-i", sim, &format!("--pin={pin}")]).is_some()
}

/// The PUK (after three wrong PINs) and a new PIN
pub fn unlock_puk(sim: &str, puk: &str, new_pin: &str) -> bool {
    if sim.is_empty() || !puk.chars().all(|c| c.is_ascii_digit()) || !new_pin.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    mmcli(&["-i", sim, &format!("--puk={puk}"), &format!("--pin={new_pin}")]).is_some()
}

/// Location is allowed (the switch in the quick settings)
static GPS_ALLOWED: AtomicBool = AtomicBool::new(false);
static GPS_RUNS: AtomicBool = AtomicBool::new(false);
/// When a position was asked for last, `mono_secs`
static GPS_WANTED: AtomicU64 = AtomicU64::new(0);
/// The receiver rests this long after the last question
const GPS_REST_SECS: u64 = 60;

/// The satellite receiver in the modem (QMI location)
fn receiver(on: bool) -> bool {
    if on {
        // by itself a new position only every 30 seconds: no use on the way
        let _ = mmcli(&["-m", "any", "--location-set-gps-refresh-rate=1"]);
        mmcli(&["-m", "any", "--location-enable-gps-nmea", "--location-enable-gps-raw"]).is_some()
    } else {
        mmcli(&["-m", "any", "--location-disable-gps-nmea", "--location-disable-gps-raw"]).is_some()
    }
}

/// Location allowed or not. The receiver itself runs only while somebody asks
/// where the phone is (`location`): left on, it takes power all day and its
/// reports, five a second, wake a sleeping phone. False: no modem yet
pub fn set_location(on: bool) -> bool {
    GPS_ALLOWED.store(on, Ordering::Relaxed);
    GPS_RUNS.store(false, Ordering::Relaxed);
    receiver(false)
}

pub fn location_allowed() -> bool {
    GPS_ALLOWED.load(Ordering::Relaxed)
}

/// Stops the receiver when nobody has asked for a while; called now and then
pub fn rest_location() {
    let idle = crate::keys::mono_secs().saturating_sub(GPS_WANTED.load(Ordering::Relaxed));
    if idle > GPS_REST_SECS && GPS_RUNS.swap(false, Ordering::Relaxed) {
        receiver(false);
    }
}

fn want_location() {
    if !GPS_ALLOWED.load(Ordering::Relaxed) {
        return;
    }
    GPS_WANTED.store(crate::keys::mono_secs(), Ordering::Relaxed);
    if !GPS_RUNS.swap(true, Ordering::Relaxed) && !receiver(true) {
        GPS_RUNS.store(false, Ordering::Relaxed);
    }
}

/// The last fix, if the GPS has one: (latitude, longitude). Through
/// ModemManager when it runs the modem; without a SIM it gives up on the
/// modem, and the GPS is asked directly (cheip-helper modem gps-on)
pub fn location() -> Option<(f64, f64)> {
    want_location();
    let mm = || -> Option<(f64, f64)> {
        let kv = parse_kv(&mmcli(&["-m", "any", "--location-get", "-K"])?);
        let lat: f64 = kv.get("modem.location.gps.latitude")?.parse().ok()?;
        let lon: f64 = kv.get("modem.location.gps.longitude")?.parse().ok()?;
        Some((lat, lon))
    };
    mm().filter(|(a, b)| *a != 0.0 || *b != 0.0).or_else(gnss)
}

/// The GPS without ModemManager: asked to run (again) at most once a
/// minute, the last NMEA line read from what the helper writes
fn gnss() -> Option<(f64, f64)> {
    static ASKED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    {
        let mut a = ASKED.lock().unwrap_or_else(|e| e.into_inner());
        if a.is_none_or(|t| t.elapsed().as_secs() >= 60) {
            *a = Some(std::time::Instant::now());
            std::thread::spawn(|| {
                crate::system::helper(&["modem", "gps-on"]);
            });
        }
    }
    let f = std::path::Path::new("/run/cheip-gnss/nmea");
    // a fix older than half a minute is not where the phone is now
    let fresh = std::fs::metadata(f).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e.as_secs() < 30);
    if !fresh {
        return None;
    }
    nmea_fix(&std::fs::read_to_string(f).ok()?)
}

/// latitude and longitude of a GGA (with a fix) or RMC (valid) sentence
pub fn nmea_fix(line: &str) -> Option<(f64, f64)> {
    let p: Vec<&str> = line.trim().split(',').collect();
    let (lat, ns, lon, ew) = if p.first()?.ends_with("GGA") {
        if p.get(6)?.parse::<u32>().unwrap_or(0) == 0 {
            return None;
        }
        (p.get(2)?, p.get(3)?, p.get(4)?, p.get(5)?)
    } else if p.first()?.ends_with("RMC") {
        if *p.get(2)? != "A" {
            return None;
        }
        (p.get(3)?, p.get(4)?, p.get(5)?, p.get(6)?)
    } else {
        return None;
    };
    let deg = |v: &str, d: usize| -> Option<f64> {
        let whole: f64 = v.get(..d)?.parse().ok()?;
        let min: f64 = v.get(d..)?.parse().ok()?;
        Some(whole + min / 60.0)
    };
    let mut la = deg(lat, 2)?;
    let mut lo = deg(lon, 3)?;
    if *ns == "S" {
        la = -la;
    }
    if *ew == "W" {
        lo = -lo;
    }
    Some((la, lo))
}

#[cfg(test)]
mod gnss_tests {
    #[test]
    fn reads_a_fix() {
        let (la, lo) = super::nmea_fix("$GPGGA,123519,4543.530,N,00837.740,E,1,08,0.9,545.4,M,46.9,M,,*47").unwrap();
        assert!((la - 45.7255).abs() < 1e-3 && (lo - 8.629).abs() < 1e-3);
        assert!(super::nmea_fix("$GPGGA,,,,,,0,,,,,,,,*66").is_none());
        assert!(super::nmea_fix("$GPRMC,,V,,,,,,,,,,N*53").is_none());
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub path: String,
    pub number: String,
    pub incoming: bool,
    pub state: String,
}

pub fn call_from(path: &str, kv: &HashMap<String, String>) -> Call {
    let get = |k: &str| kv.get(k).cloned().unwrap_or_default();
    Call {
        path: path.to_string(),
        number: get("call.properties.number"),
        incoming: get("call.properties.direction") == "incoming",
        state: get("call.properties.state"),
    }
}

/// The modem's announcements are being listened to
static EAR: AtomicBool = AtomicBool::new(false);
/// Something about a call, or about a message, was announced
pub static CALL_NEWS: AtomicBool = AtomicBool::new(false);
pub static SMS_NEWS: AtomicBool = AtomicBool::new(false);

/// Listens to ModemManager's announcements of calls and messages. Asking with
/// `mmcli` instead starts a program every second, which keeps the CPU awake
pub fn listen() {
    let _ = std::thread::Builder::new().name("modem-ear".into()).spawn(|| loop {
        let child = Command::new("gdbus")
            .args(["monitor", "--system", "--dest", "org.freedesktop.ModemManager1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = child {
            for line in child.stdout.take().into_iter().flat_map(|o| BufReader::new(o).lines()).map_while(Result::ok) {
                // its first lines say whether ModemManager is there
                if line.contains(" is owned by ") {
                    EAR.store(true, Ordering::Relaxed);
                } else if line.contains("does not have an owner") {
                    EAR.store(false, Ordering::Relaxed);
                }
                let (call, sms) = news_in(&line);
                if call {
                    CALL_NEWS.store(true, Ordering::Relaxed);
                }
                if sms {
                    SMS_NEWS.store(true, Ordering::Relaxed);
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        EAR.store(false, Ordering::Relaxed);
        std::thread::sleep(std::time::Duration::from_secs(20));
    });
}

/// (about a call, about a message). A new owner of the name counts for both:
/// ModemManager was started again
fn news_in(line: &str) -> (bool, bool) {
    let owner = line.contains(" is owned by ");
    (owner || line.contains("/Call/"), owner || line.contains("/SMS/"))
}

pub fn listening() -> bool {
    EAR.load(Ordering::Relaxed)
}

pub fn calls() -> Vec<Call> {
    let Some(list) = mmcli(&["-m", "any", "--voice-list-calls"]) else { return vec![] };
    parse_paths(&list, "Call")
        .into_iter()
        .filter_map(|p| mmcli(&["-o", &p, "-K"]).map(|s| call_from(&p, &parse_kv(&s))))
        .collect()
}

/// Avvia una chiamata, restituisce il percorso D-Bus
pub fn dial(number: &str) -> Option<String> {
    let clean: String = number.chars().filter(|c| c.is_ascii_digit() || *c == '+' || *c == '*' || *c == '#').collect();
    if clean.is_empty() {
        return None;
    }
    let out = mmcli(&["-m", "any", &format!("--voice-create-call=number={clean}")])?;
    let path = parse_paths(&out, "Call").into_iter().next()?;
    mmcli(&["-o", &path, "--start"])?;
    Some(path)
}

pub fn accept(path: &str) -> bool {
    mmcli(&["-o", path, "--accept"]).is_some()
}

/// A keypad tone during the call (IVR menus)
pub fn dtmf(path: &str, tone: &str) -> bool {
    mmcli(&["-o", path, &format!("--send-dtmf={tone}")]).is_some()
}

/// Puts the active call on hold, or brings the held one back
/// (ModemManager: hold the active calls, take the held or waiting one)
pub fn hold_swap() {
    let _ = mmcli(&["-m", "any", "--voice-hold-and-accept"]);
}

/// Microphone off during a call
pub fn set_mic_mute(on: bool) {
    crate::voice::mute(on);
}

/// Loudspeaker or earpiece during a call
pub fn set_speaker(on: bool) {
    crate::voice::route(on);
}

pub fn hangup(path: &str) -> bool {
    mmcli(&["-o", path, "--hangup"]).is_some()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sms {
    pub path: String,
    pub number: String,
    pub text: String,
    /// RFC 3339 dal modem
    pub timestamp: String,
    pub outgoing: bool,
}

pub fn sms_from(path: &str, kv: &HashMap<String, String>) -> Sms {
    let get = |k: &str| kv.get(k).cloned().unwrap_or_default();
    Sms {
        path: path.to_string(),
        number: get("sms.content.number"),
        text: get("sms.content.text"),
        timestamp: get("sms.properties.timestamp"),
        outgoing: get("sms.properties.pdu-type") == "submit",
    }
}

/// SMS ricevuti completi presenti nel modem
pub fn received_sms() -> Vec<Sms> {
    let Some(list) = mmcli(&["-m", "any", "--messaging-list-sms"]) else { return vec![] };
    parse_paths(&list, "SMS")
        .into_iter()
        .filter_map(|p| {
            let kv = parse_kv(&mmcli(&["-s", &p, "-K"])?);
            (kv.get("sms.properties.state").map(String::as_str) == Some("received")).then(|| sms_from(&p, &kv))
        })
        .collect()
}

pub fn delete_sms(path: &str) {
    mmcli(&["-m", "any", &format!("--messaging-delete-sms={path}")]);
}

/// mmcli separa i campi con la virgola e usa gli apici per i valori:
/// gli apici nel testo diventano apostrofi tipografici
pub fn sms_create_arg(number: &str, text: &str) -> String {
    let text = text.replace('\'', "\u{2019}");
    let number: String = number.chars().filter(|c| c.is_ascii_digit() || *c == '+').collect();
    format!("--messaging-create-sms=text='{text}',number='{number}'")
}

pub fn send_sms(number: &str, text: &str) -> bool {
    send_sms_retry(number, text, 1, std::time::Duration::ZERO)
}

/// Sends an SMS; when that fails (a network that drops the phone every minute
/// or two) the same message goes out again after a pause, up to `tries` times.
/// One SMS object is made and reused; it is deleted if every try fails.
pub fn send_sms_retry(number: &str, text: &str, tries: u32, pause: std::time::Duration) -> bool {
    let Some(out) = mmcli(&["-m", "any", &sms_create_arg(number, text)]) else { return false };
    let Some(path) = parse_paths(&out, "SMS").into_iter().next() else { return false };
    for i in 0..tries.max(1) {
        if i > 0 {
            std::thread::sleep(pause);
        }
        if mmcli(&["-s", &path, "--send"]).is_some() {
            return true;
        }
    }
    delete_sms(&path);
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODEM: &str = "modem.generic.state                          : registered
modem.generic.signal-quality.value           : 67
modem.generic.access-technologies.value[1]   : lte
modem.3gpp.operator-name                     : TIM";

    #[test]
    fn a_second_pin_is_no_lock() {
        let lock = |l: &str| status_from(&parse_kv(&format!("modem.generic.unlock-required : {l}\n"))).lock;
        assert_eq!(lock("sim-pin2"), "");
        assert_eq!(lock("sim-pin"), "sim-pin");
    }

    #[test]
    fn announcements_are_told_apart() {
        let added = "/org/freedesktop/ModemManager1/Modem/0: org.freedesktop.ModemManager1.Modem.Voice.CallAdded (objectpath '/org/freedesktop/ModemManager1/Call/2',)";
        let text = "/org/freedesktop/ModemManager1/Modem/0: org.freedesktop.ModemManager1.Modem.Messaging.Added (objectpath '/org/freedesktop/ModemManager1/SMS/7', true)";
        let signal = "/org/freedesktop/ModemManager1/Modem/0: org.freedesktop.DBus.Properties.PropertiesChanged ('org.freedesktop.ModemManager1.Modem', {'SignalQuality': <(uint32 53, true)>}, @as [])";
        assert_eq!(news_in(added), (true, false));
        assert_eq!(news_in(text), (false, true));
        assert_eq!(news_in(signal), (false, false));
        assert_eq!(news_in("The name org.freedesktop.ModemManager1 is owned by :1.12"), (true, true));
    }

    #[test]
    fn modem_status() {
        let s = status_from(&parse_kv(MODEM));
        assert_eq!(s.operator, "TIM");
        assert_eq!(s.signal, 67);
        assert_eq!(s.state, "registered");
        assert_eq!(s.tech, "lte");
    }

    #[test]
    fn call_and_paths() {
        let list = "    /org/freedesktop/ModemManager1/Call/3 incoming (ringing-in)\n";
        assert_eq!(parse_paths(list, "Call"), vec!["/org/freedesktop/ModemManager1/Call/3"]);
        let kv = parse_kv("call.properties.number    : +393331234567\ncall.properties.direction : incoming\ncall.properties.state     : ringing-in");
        let c = call_from("/x", &kv);
        assert!(c.incoming);
        assert_eq!(c.state, "ringing-in");
        assert_eq!(c.number, "+393331234567");
    }

    #[test]
    fn sms_parse_and_escape() {
        let kv = parse_kv("sms.content.number : +39333\nsms.content.text : Ci vediamo alle 8 : ok\nsms.properties.pdu-type : deliver\nsms.properties.timestamp : 2026-11-25T22:47:00+01:00");
        let s = sms_from("/s", &kv);
        assert_eq!(s.text, "Ci vediamo alle 8 : ok");
        assert!(!s.outgoing);
        assert_eq!(sms_create_arg("+39 333-1", "l'ora"), "--messaging-create-sms=text='l\u{2019}ora',number='+393331'");
    }

    #[test]
    fn sms_accents_come_back() {
        // what mmcli -K prints for "café à ü ñ, 5 € "ok"\n" (the euro sign is three bytes)
        let kv = parse_kv("sms.content.text : caf\\303\\251 \\303\\240 \\303\\274 \\303\\261, 5 \\342\\202\\254 \\\"ok\\\"\\nline2 back\\\\slash");
        assert_eq!(kv["sms.content.text"], "café à ü ñ, 5 € \"ok\"\nline2 back\\slash");
        assert_eq!(unescape("plain text"), "plain text");
        assert_eq!(unescape("end\\"), "end\\");
        // an octal escape followed by a digit: \0401 is a space then "1"
        assert_eq!(unescape("a\\0401"), "a 1");
    }
}

/// Mobile data: NetworkManager needs a mobile connection with the operator's
/// APN. Made once, from the operator code of the SIM and the public list of
/// APNs (mobile-broadband-provider-info): nothing to type for the owner
pub fn ensure_data_connection() -> bool {
    let have = Command::new("nmcli")
        .args(["-t", "-f", "NAME", "connection", "show"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.trim() == "Mobile data"))
        .unwrap_or(false);
    if have {
        return true;
    }
    let kv = mmcli(&["-m", "any", "-K"]).map(|s| parse_kv(&s)).unwrap_or_default();
    let code = kv.get("modem.3gpp.operator-code").cloned().unwrap_or_default();
    let apn = apn_for(&code).unwrap_or_default();
    let mut args = vec!["connection", "add", "type", "gsm", "ifname", "*", "con-name", "Mobile data", "connection.autoconnect", "yes"];
    if !apn.is_empty() {
        args.push("apn");
        args.push(&apn);
    }
    Command::new("nmcli").args(&args).output().map(|o| o.status.success()).unwrap_or(false)
}

/// The internet APN of an operator (MCC+MNC, "22201") from
/// serviceproviders.xml; the first one marked for internet, or the first one
pub fn apn_for(code: &str) -> Option<String> {
    if code.len() < 5 {
        return None;
    }
    let (mcc, mnc) = code.split_at(3);
    let xml = std::fs::read_to_string("/usr/share/mobile-broadband-provider-info/serviceproviders.xml").ok()?;
    apn_in(&xml, mcc, mnc)
}

pub fn apn_in(xml: &str, mcc: &str, mnc: &str) -> Option<String> {
    let mnc_alt = mnc.trim_start_matches('0');
    for prov in xml.split("<provider").skip(1) {
        let prov = prov.split("</provider>").next().unwrap_or("");
        let Some(gsm) = prov.split("<gsm>").nth(1).and_then(|s| s.split("</gsm>").next()) else { continue };
        let matches = gsm.split("<network-id").skip(1).any(|n| {
            let get = |k: &str| n.split(&format!("{k}=\"")).nth(1).and_then(|v| v.split('"').next()).unwrap_or("");
            get("mcc") == mcc && (get("mnc") == mnc || get("mnc").trim_start_matches('0') == mnc_alt)
        });
        if !matches {
            continue;
        }
        let apns: Vec<&str> = gsm.split("<apn ").skip(1).collect();
        let pick = apns.iter().find(|a| a.contains("<usage type=\"internet\"")).or(apns.first())?;
        return pick.split("value=\"").nth(1).and_then(|v| v.split('"').next()).map(|v| v.to_string());
    }
    None
}

#[cfg(test)]
mod apn_tests {
    #[test]
    fn finds_internet_apn() {
        let xml = r#"<serviceproviders><country code="it">
            <provider><name>CDMA Only</name><cdma><sid value="1"/></cdma></provider>
            <provider><name>TIM</name><gsm>
            <network-id mcc="222" mnc="01"/>
            <apn value="wap.tim.it"><usage type="wap"/></apn>
            <apn value="ibox.tim.it"><usage type="internet"/></apn></gsm></provider>
            <provider><name>Iliad</name><gsm><network-id mcc="222" mnc="50"/><apn value="iliad"><usage type="internet"/></apn></gsm></provider>
            </country></serviceproviders>"#;
        assert_eq!(super::apn_in(xml, "222", "01").as_deref(), Some("ibox.tim.it"));
        assert_eq!(super::apn_in(xml, "222", "50").as_deref(), Some("iliad"));
        assert_eq!(super::apn_in(xml, "222", "99"), None);
    }
}
