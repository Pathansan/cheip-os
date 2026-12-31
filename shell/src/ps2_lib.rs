//! The PS2 games of the user and what belongs to them: the number on the disc,
//! the saves, the time played, the pictures of the boxes, cheats, memory
//! cards. Files only: no interface, no other modules.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Game {
    pub path: PathBuf,
    pub title: String,
    pub region: &'static str,
    /// the disc's number as the emulator writes it: SLUS-20811
    pub serial: String,
    pub size: u64,
    /// seconds played, and when last (seconds since 1970; 0 never)
    pub played: u64,
    pub last: u64,
    pub cover: Option<PathBuf>,
    pub saves: Vec<Save>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Save {
    /// 0: saved when closing; -1 and -2: the emulator's own on closing
    pub slot: i32,
    pub at: SystemTime,
    pub path: PathBuf,
}

// ---- the discs ----

/// A disc image's sector (2048 bytes of data)
fn sector(f: &mut std::fs::File, n: u64, len: usize) -> Option<Vec<u8>> {
    let mut b = vec![0; len];
    f.seek(SeekFrom::Start(n * 2048)).ok()?;
    f.read_exact(&mut b).ok()?;
    Some(b)
}

/// The files in the first folder of a disc: name, first sector, size
fn disc_files(f: &mut std::fs::File) -> Option<Vec<(String, u64, u64)>> {
    let head = sector(f, 16, 2048)?;
    if &head[1..6] != b"CD001" {
        return None;
    }
    let le = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64;
    let root = sector(f, le(&head[158..162]), (le(&head[166..170]) as usize).min(64 * 1024))?;
    let (mut at, mut out) = (0, Vec::new());
    while at + 33 < root.len() {
        let len = root[at] as usize;
        if len == 0 {
            // a record never crosses a sector: the rest of this one is empty
            at = (at / 2048 + 1) * 2048;
            continue;
        }
        let Some(name) = root.get(at + 33..at + 33 + root[at + 32] as usize) else { break };
        out.push((String::from_utf8_lossy(name).to_string(), le(&root[at + 2..at + 6]), le(&root[at + 10..at + 14])));
        at += len;
    }
    Some(out)
}

fn system_cnf(f: &mut std::fs::File, files: &[(String, u64, u64)]) -> Option<String> {
    let (_, at, len) = files.iter().find(|(n, ..)| n.starts_with("SYSTEM.CNF"))?;
    Some(String::from_utf8_lossy(&sector(f, *at, (*len as usize).min(4096))?).to_string())
}

/// The number of a PS2 game from its image. None: not a PS2 game (a PSP's,
/// an installer, a cut-off file)
pub fn disc_serial(p: &Path) -> Option<String> {
    let mut f = std::fs::File::open(p).ok()?;
    let files = disc_files(&mut f)?;
    serial_of(&system_cnf(&mut f, &files)?)
}

/// "BOOT2 = cdrom0:\SLUS_208.11;1" starts SLUS_208.11 (a PS1 disc says BOOT)
fn program_of(cnf: &str) -> Option<String> {
    let l = cnf.lines().find(|l| l.trim_start().starts_with("BOOT2"))?;
    Some(l.rsplit(['\\', ':', '/']).next()?.split(';').next()?.trim().to_string()).filter(|s| !s.is_empty())
}

pub fn serial_of(cnf: &str) -> Option<String> {
    program_of(cnf).map(|p| p.replace('_', "-").replace('.', "")).filter(|s| !s.is_empty())
}

/// The checksum the emulator names a game's files with: all the words of its
/// program put together with XOR
pub fn disc_crc(p: &Path) -> Option<u32> {
    let mut f = std::fs::File::open(p).ok()?;
    let files = disc_files(&mut f)?;
    let prog = program_of(&system_cnf(&mut f, &files)?)?.to_uppercase();
    let (_, at, len) = files.iter().find(|(n, ..)| n.to_uppercase().split(';').next() == Some(prog.as_str()))?;
    f.seek(SeekFrom::Start(at * 2048)).ok()?;
    let mut left = (*len).min(64 << 20) / 4 * 4;
    let (mut crc, mut buf) = (0u32, vec![0u8; 64 * 1024]);
    while left > 0 {
        let n = left.min(buf.len() as u64) as usize;
        f.read_exact(&mut buf[..n]).ok()?;
        crc = buf[..n].chunks_exact(4).fold(crc, |c, w| c ^ u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
        left -= n as u64;
    }
    Some(crc).filter(|c| *c != 0)
}

/// Where a game is from by its number, when the name of the file does not say
pub fn region_of(serial: &str) -> &'static str {
    match serial.get(..4).unwrap_or("") {
        "SLUS" | "SCUS" => "USA",
        "SLES" | "SCES" => "Europe",
        "SLPS" | "SLPM" | "SCPS" | "SCPM" => "Japan",
        "SLKA" | "SCKA" => "Korea",
        "SCAJ" | "SLAJ" => "Asia",
        "SCCS" => "China",
        _ => "",
    }
}

/// "Need for Speed - Underground (USA) [!].iso": the name, and where it is from
pub fn title_of(file: &str) -> (String, &'static str) {
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s).replace('_', " ");
    let cut = stem.find(['(', '[']).unwrap_or(stem.len());
    let name = stem[..cut].trim();
    let region = ["USA", "Europe", "Japan", "Korea", "Asia", "China"].into_iter().find(|r| stem[cut..].contains(r)).unwrap_or("");
    (if name.is_empty() { stem.trim().to_string() } else { name.to_string() }, region)
}

// ---- what is remembered about the files ----

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Known {
    pub size: u64,
    pub time: u64,
    pub serial: String,
    pub crc: u32,
    pub last: u64,
}

/// One line for each file, its path last
pub fn known_text(k: &HashMap<PathBuf, Known>) -> String {
    let mut v: Vec<String> = k.iter().map(|(p, k)| format!("{}\t{}\t{}\t{:08X}\t{}\t{}", k.size, k.time, k.serial, k.crc, k.last, p.display())).collect();
    v.sort();
    v.join("\n") + "\n"
}

pub fn known_from(t: &str) -> HashMap<PathBuf, Known> {
    t.lines()
        .filter_map(|l| {
            let v: Vec<&str> = l.splitn(6, '\t').collect();
            let [size, time, serial, crc, last, path] = v[..] else { return None };
            Some((path.into(), Known { size: size.parse().ok()?, time: time.parse().ok()?, serial: serial.into(), crc: u32::from_str_radix(crc, 16).ok()?, last: last.parse().ok()? }))
        })
        .collect()
}

pub fn secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO).as_secs()
}

// ---- saved places ----

/// "SLUS-20811 (1A2B3C4D).03.p2s": the game and the place
pub fn save_name(n: &str) -> Option<(&str, i32)> {
    let (serial, rest) = n.strip_suffix(".p2s")?.split_once(" (")?;
    let slot = match rest.split_once(").")?.1 {
        "resume" => -1,
        "autosave" => -2,
        s => s.parse().ok().filter(|s| *s >= 0)?,
    };
    Some((serial, slot))
}

/// All saves in the folder, by game, the newest first
pub fn all_saves(dir: &Path) -> HashMap<String, Vec<Save>> {
    let mut m: HashMap<String, Vec<Save>> = HashMap::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if let (Some((serial, slot)), Ok(at)) = (save_name(&n), e.metadata().and_then(|m| m.modified())) {
            m.entry(serial.to_string()).or_default().push(Save { slot, at, path: e.path() });
        }
    }
    for v in m.values_mut() {
        v.sort_by_key(|s| std::cmp::Reverse(s.at));
    }
    m
}

// ---- time played ----

/// The emulator's playtime.dat: number, seconds in all, last time
pub fn playtimes(t: &str) -> HashMap<String, (u64, u64)> {
    t.lines()
        .filter_map(|l| {
            let v: Vec<&str> = l.split_whitespace().collect();
            let [name @ .., all, last] = &v[..] else { return None };
            Some((name.join(" "), (all.parse().ok()?, last.parse().ok()?))).filter(|(n, _)| !n.is_empty())
        })
        .collect()
}

/// "3 h 05 min"; empty for less than a minute
pub fn played(s: u64) -> String {
    match (s / 3600, s / 60 % 60) {
        (0, 0) => String::new(),
        (0, m) => format!("{m} min"),
        (h, m) => format!("{h} h {m:02} min"),
    }
}

// ---- the library ----

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sort {
    Title,
    Recent,
    Played,
    Region,
}

/// The places in `games` to show, in order
pub fn ordered(games: &[Game], sort: Sort, query: &str, hidden: &dyn Fn(&Game) -> bool) -> Vec<usize> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_string).collect();
    let mut v: Vec<usize> = (0..games.len())
        .filter(|n| {
            let g = &games[*n];
            let t = format!("{} {} {}", g.title, g.serial, g.region).to_lowercase();
            !hidden(g) && words.iter().all(|w| t.contains(w))
        })
        .collect();
    v.sort_by(|a, b| {
        let (a, b) = (&games[*a], &games[*b]);
        let title = || a.title.to_lowercase().cmp(&b.title.to_lowercase());
        match sort {
            Sort::Title => title(),
            Sort::Recent => b.last.cmp(&a.last).then_with(title),
            Sort::Played => b.played.cmp(&a.played).then_with(title),
            Sort::Region => a.region.cmp(b.region).then_with(title),
        }
    });
    v
}

/// The games played last, newest first
pub fn recent(games: &[Game], most: usize, hidden: &dyn Fn(&Game) -> bool) -> Vec<usize> {
    let mut v: Vec<usize> = (0..games.len()).filter(|n| games[*n].last > 0 && !hidden(&games[*n])).collect();
    v.sort_by_key(|n| std::cmp::Reverse(games[*n].last));
    v.truncate(most);
    v
}

/// The picture of the box: beside the game, or in the emulator's folder by the
/// name of the file, the number or the title
pub fn cover_of(game: &Path, serial: &str, title: &str, covers: &Path) -> Option<PathBuf> {
    const EXT: [&str; 4] = ["jpg", "jpeg", "png", "webp"];
    let stem = game.file_stem()?.to_string_lossy().to_string();
    let beside = game.parent()?;
    let places = [(beside, stem.as_str()), (covers, stem.as_str()), (covers, serial), (covers, title)];
    places.iter().filter(|(_, n)| !n.is_empty() && !n.contains('/')).flat_map(|(d, n)| EXT.iter().map(move |e| d.join(format!("{n}.{e}")))).find(|p| p.is_file())
}

/// A disc's number and nothing else may go into an address
pub fn plain_serial(s: &str) -> bool {
    (8..=12).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-')
}

// ---- cheats and patches ----

/// The named parts of a .pnach file: name and explanation
pub fn pnach(t: &str) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = Vec::new();
    for l in t.lines().map(str::trim) {
        if let Some(n) = l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            if !n.is_empty() && !v.iter().any(|(x, _)| x == n) {
                v.push((n.to_string(), String::new()));
            }
        } else if let (Some((k, x)), Some(last)) = (l.split_once('='), v.last_mut()) {
            let k = k.trim().to_ascii_lowercase();
            if k == "description" || (k == "comment" && last.1.is_empty()) {
                last.1 = x.trim().to_string();
            }
        }
    }
    v
}

/// The values of a key that is there once for each of them
pub fn ini_list(text: &str, section: &str, key: &str) -> Vec<String> {
    let mut inside = false;
    let mut v = Vec::new();
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            inside = l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) == Some(section);
        } else if let Some((k, x)) = l.split_once('=').filter(|(k, _)| inside && k.trim() == key) {
            let _ = k;
            v.push(x.trim().to_string());
        }
    }
    v
}

/// One value of such a key added or taken out; the others stay
pub fn ini_list_set(text: &str, section: &str, key: &str, value: &str, on: bool) -> String {
    let mut out: Vec<String> = Vec::new();
    let (mut inside, mut seen) = (false, None);
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            inside = t.strip_prefix('[').and_then(|t| t.strip_suffix(']')) == Some(section);
        } else if inside && t.split_once('=').is_some_and(|(k, v)| k.trim() == key && v.trim() == value) {
            continue;
        }
        out.push(l.to_string());
        if inside && !t.is_empty() {
            seen = Some(out.len());
        }
    }
    if on {
        let line = format!("{key} = {value}");
        match seen {
            Some(n) => out.insert(n, line),
            None => {
                if out.last().is_some_and(|l| !l.is_empty()) {
                    out.push(String::new());
                }
                out.push(format!("[{section}]"));
                out.push(line);
            }
        }
    }
    if out.is_empty() { String::new() } else { out.join("\n") + "\n" }
}

/// The memory cards in the folder: name, size (0: a folder card), changed
pub fn cards(dir: &Path) -> Vec<(String, u64, SystemTime)> {
    let mut v: Vec<(String, u64, SystemTime)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            let m = std::fs::metadata(e.path()).ok().filter(|_| n.to_lowercase().ends_with(".ps2"))?;
            Some((n, if m.is_dir() { 0 } else { m.len() }, m.modified().ok()?))
        })
        .collect();
    v.sort();
    v
}

/// An empty card as a new one from the shop: the console formats it
pub fn new_card(dir: &Path, name: &str, mb: u64) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    // 16 more bytes for each 512, as on a real card; never over an old one
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(name))?;
    let block = vec![0xffu8; 528 * 128];
    for _ in 0..mb * 16 {
        f.write_all(&block)?;
    }
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_numbers() {
        assert_eq!(title_of("Need for Speed - Underground (USA).iso"), ("Need for Speed - Underground".into(), "USA"));
        assert_eq!(title_of("Dark_Cloud_(Europe)_(En,Fr).iso9660"), ("Dark Cloud".into(), "Europe"));
        assert_eq!(title_of("(demo).iso"), ("(demo)".into(), ""));
        assert_eq!(title_of("Plain.chd"), ("Plain".into(), ""));
        assert_eq!(serial_of("BOOT2 = cdrom0:\\SLUS_208.11;1\r\nVER = 1.00\r\n").as_deref(), Some("SLUS-20811"));
        assert_eq!(serial_of("BOOT = cdrom:\\SLUS_005.94;1"), None);
        assert_eq!((region_of("SLES-51594"), region_of("SLPM-1"), region_of("é"), region_of("")), ("Europe", "Japan", "", ""));
        assert!(plain_serial("SLUS-20811") && !plain_serial("SLUS-20811/../x") && !plain_serial("") && !plain_serial("a b"));
    }

    #[test]
    fn a_disc_is_known_by_what_is_on_it() {
        let mut d = vec![0u8; 2048 * 22];
        d[16 * 2048 + 1..16 * 2048 + 6].copy_from_slice(b"CD001");
        d[16 * 2048 + 158] = 18;
        d[16 * 2048 + 167] = 8;
        let r = 18 * 2048;
        d[r] = 46;
        d[r + 2] = 19;
        d[r + 10] = 40;
        d[r + 32] = 12;
        d[r + 33..r + 45].copy_from_slice(b"SYSTEM.CNF;1");
        let r = r + 46;
        d[r] = 46;
        d[r + 2] = 20;
        d[r + 10] = 10;
        d[r + 32] = 13;
        d[r + 33..r + 46].copy_from_slice(b"SLES_515.94;1");
        d[19 * 2048..19 * 2048 + 29].copy_from_slice(b"BOOT2 = cdrom0:\\SLES_515.94;1");
        // two whole words and two bytes that do not count
        d[20 * 2048..20 * 2048 + 10].copy_from_slice(&[1, 0, 0, 0x80, 3, 0, 0, 0, 9, 9]);
        let p = std::env::temp_dir().join(format!("cheip-ps2-{}.iso", std::process::id()));
        std::fs::write(&p, &d).unwrap();
        assert_eq!(disc_serial(&p).as_deref(), Some("SLES-51594"));
        assert_eq!(disc_crc(&p), Some(0x8000_0002));
        // cut off: not a game
        std::fs::write(&p, &d[..17 * 2048]).unwrap();
        assert_eq!((disc_serial(&p), disc_crc(&p)), (None, None));
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn saves_and_times() {
        assert_eq!(save_name("SLUS-20811 (1A2B3C4D).03.p2s"), Some(("SLUS-20811", 3)));
        assert_eq!(save_name("SLUS-20811 (1A2B3C4D).resume.p2s"), Some(("SLUS-20811", -1)));
        assert_eq!(save_name("SLUS-20811 (1A2B3C4D).03.p2s.backup"), None);
        assert_eq!(save_name("notes.p2s"), None);
        let t = playtimes("SLUS-20811                       3725                 1767200000          \nbroken\n x 1\nA B 60 5\n");
        assert_eq!(t.get("SLUS-20811"), Some(&(3725, 1767200000)));
        assert_eq!(t.get("A B"), Some(&(60, 5)));
        assert_eq!((played(30), played(1500), played(3725)), (String::new(), "25 min".into(), "1 h 02 min".into()));
    }

    #[test]
    fn what_was_found_is_remembered() {
        let mut k = HashMap::new();
        k.insert(PathBuf::from("/home/a/My game\u{e8}.chd"), Known { size: 5, time: 6, serial: String::new(), crc: 0, last: 9 });
        k.insert(PathBuf::from("/b.iso"), Known { size: 1, time: 2, serial: "SLUS-20811".into(), crc: 0xABCD, last: 0 });
        assert_eq!(known_from(&known_text(&k)), k);
        assert!(known_from("x\ty\n\n").is_empty());
    }

    #[test]
    fn games_in_order() {
        let g = |t: &str, region, last, played| Game { title: t.into(), region, last, played, path: t.into(), ..Game::default() };
        let v = [g("beta", "USA", 5, 10), g("Alpha", "USA", 0, 0), g("gamma", "Europe", 9, 3)];
        let none = |_: &Game| false;
        assert_eq!(ordered(&v, Sort::Title, "", &none), [1, 0, 2]);
        assert_eq!(ordered(&v, Sort::Recent, "", &none), [2, 0, 1]);
        assert_eq!(ordered(&v, Sort::Played, "", &none), [0, 2, 1]);
        assert_eq!(ordered(&v, Sort::Region, "", &none), [2, 1, 0]);
        assert_eq!(ordered(&v, Sort::Title, "usa  BE", &none), [0]);
        assert_eq!(recent(&v, 5, &none), [2, 0]);
        assert_eq!(recent(&v, 5, &|g| g.title == "gamma"), [0]);
    }

    #[test]
    fn covers_are_found_where_they_may_be() {
        let d = std::env::temp_dir().join(format!("cheip-ps2-covers-{}", std::process::id()));
        std::fs::create_dir_all(d.join("covers")).unwrap();
        let game = d.join("Moon (USA).iso");
        let c = d.join("covers");
        assert_eq!(cover_of(&game, "SLUS-20811", "Moon", &c), None);
        std::fs::write(c.join("SLUS-20811.jpg"), b"x").unwrap();
        assert_eq!(cover_of(&game, "SLUS-20811", "Moon", &c), Some(c.join("SLUS-20811.jpg")));
        std::fs::write(d.join("Moon (USA).png"), b"x").unwrap();
        assert_eq!(cover_of(&game, "SLUS-20811", "Moon", &c), Some(d.join("Moon (USA).png")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn cheats_are_switched_one_by_one() {
        let v = pnach("gametitle=Moon\n[Speed\\Fast]\nauthor=x\ncomment=Goes fast\npatch=1,EE,0,word,0\n[Lives]\n[Lives]\n");
        assert_eq!(v, [("Speed\\Fast".into(), "Goes fast".into()), ("Lives".into(), String::new())]);
        let a = ini_list_set("[A]\nb = 1\n", "Cheats", "Enable", "Lives", true);
        assert_eq!(a, "[A]\nb = 1\n\n[Cheats]\nEnable = Lives\n");
        let b = ini_list_set(&a, "Cheats", "Enable", "Speed\\Fast", true);
        assert_eq!(ini_list(&b, "Cheats", "Enable"), ["Lives", "Speed\\Fast"]);
        assert_eq!(ini_list_set(&b, "Cheats", "Enable", "Speed\\Fast", false), a);
        assert_eq!(ini_list_set(&b, "Cheats", "Enable", "Lives", true).matches("Lives").count(), 1);
        assert!(ini_list(&b, "A", "Enable").is_empty());
    }

    #[test]
    fn a_new_card_never_replaces_one() {
        let d = std::env::temp_dir().join(format!("cheip-ps2-cards-{}", std::process::id()));
        new_card(&d, "Mine.ps2", 8).unwrap();
        assert!(new_card(&d, "Mine.ps2", 8).is_err());
        let c = cards(&d);
        assert_eq!((c.len(), c[0].1), (1, 8650752));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
