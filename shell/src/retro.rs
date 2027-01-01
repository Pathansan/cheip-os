//! Native Retro launcher: console catalog, ROM folder scanner, clean display
//! names, and RetroArch launch arguments. Pure Rust so it is easy to test.

use std::path::{Path, PathBuf};

pub const CORES_DIR: &str = "/usr/lib/libretro";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Console {
    pub folder: &'static str,
    pub name: &'static str,
    pub core: &'static str,
    pub exts: &'static [&'static str],
}

pub const CONSOLES: &[Console] = &[
    Console { folder: "ps1", name: "PS1", core: "pcsx_rearmed_libretro.so", exts: &["chd", "cue", "pbp", "m3u", "iso", "bin"] },
    Console { folder: "snes", name: "SNES", core: "snes9x_libretro.so", exts: &["sfc", "smc", "zip", "7z"] },
    Console { folder: "nes", name: "NES", core: "nestopia_libretro.so", exts: &["nes", "unf", "zip", "7z"] },
    Console { folder: "sega", name: "Sega", core: "genesis_plus_gx_libretro.so", exts: &["md", "gen", "smd", "sms", "gg", "chd", "cue", "zip", "bin"] },
    Console { folder: "gba", name: "GBA", core: "mgba_libretro.so", exts: &["gba", "gbc", "gb", "zip", "7z"] },
    Console { folder: "nds", name: "DS", core: "melonds_libretro.so", exts: &["nds", "zip", "7z"] },
    Console { folder: "dreamcast", name: "Dreamcast", core: "flycast_libretro.so", exts: &["chd", "gdi", "cdi", "cue", "m3u"] },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub title: String,
    pub console: &'static str,
    pub folder: &'static str,
    pub core: &'static str,
    pub path: PathBuf,
}

/// Turn a filename like "Super Mario World (USA) [!].sfc" into "Super Mario World"
pub fn clean_title(path: &Path) -> String {
    let raw = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Game");
    let mut out = String::with_capacity(raw.len());
    let mut paren = 0usize;
    let mut bracket = 0usize;
    for ch in raw.chars() {
        match ch {
            '(' => paren += 1,
            ')' if paren > 0 => paren -= 1,
            '[' => bracket += 1,
            ']' if bracket > 0 => bracket -= 1,
            _ if paren == 0 && bracket == 0 => out.push(if ch == '_' { ' ' } else { ch }),
            _ => {}
        }
    }
    let trimmed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.is_empty() { raw.to_string() } else { trimmed }
}

pub fn roms_root() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join("Roms"))
}

/// Scan `<root>/<console.folder>` for matching ROM files, sorted by title.
pub fn scan(root: &Path) -> Vec<Entry> {
    let mut out = Vec::new();
    for c in CONSOLES {
        let dir = root.join(c.folder);
        let Ok(read) = std::fs::read_dir(&dir) else { continue };
        for e in read.flatten() {
            let p = e.path();
            if !p.is_file() {
                continue;
            }
            let Some(ext) = p.extension().and_then(|s| s.to_str()).map(|s| s.to_ascii_lowercase()) else { continue };
            if !c.exts.contains(&ext.as_str()) {
                continue;
            }
            // Prefer .cue/.m3u/.chd over raw .bin when a cue sheet shares the stem
            if ext == "bin" && p.with_extension("cue").exists() {
                continue;
            }
            out.push(Entry {
                title: clean_title(&p),
                console: c.name,
                folder: c.folder,
                core: c.core,
                path: p,
            });
        }
    }
    out.sort_by(|a, b| a.console.cmp(b.console).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase())));
    out
}

/// RetroArch command-line arguments that jump straight into fullscreen gameplay.
pub fn launch_args(entry: &Entry) -> Vec<String> {
    let core_path = format!("{CORES_DIR}/{}", entry.core);
    vec!["-L".into(), core_path, "-f".into(), entry.path.to_string_lossy().into_owned()]
}

pub fn is_retro_app(app: &str) -> bool {
    matches!(app, "linux.retroarch" | "linux.own.com.libretro.RetroArch")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_title_strips_region_and_dump_tags() {
        assert_eq!(clean_title(Path::new("Super Mario World (USA) [!].sfc")), "Super Mario World");
        assert_eq!(clean_title(Path::new("sonic_the_hedgehog_(World).md")), "sonic the hedgehog");
        assert_eq!(clean_title(Path::new("Final Fantasy VII (Disc 1).chd")), "Final Fantasy VII");
    }

    #[test]
    fn scan_finds_matching_roms_and_skips_bin_with_cue() {
        let base = std::env::temp_dir().join(format!("cheip-retro-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("snes")).unwrap();
        std::fs::create_dir_all(base.join("ps1")).unwrap();
        std::fs::write(base.join("snes/Chrono Trigger (USA).sfc"), b"").unwrap();
        std::fs::write(base.join("snes/readme.txt"), b"").unwrap();
        std::fs::write(base.join("ps1/Game.cue"), b"").unwrap();
        std::fs::write(base.join("ps1/Game.bin"), b"").unwrap();
        let found = scan(&base);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].console, "PS1");
        assert_eq!(found[0].title, "Game");
        assert_eq!(found[1].console, "SNES");
        assert_eq!(found[1].title, "Chrono Trigger");
        let args = launch_args(&found[1]);
        assert_eq!(args[0], "-L");
        assert_eq!(args[1], "/usr/lib/libretro/snes9x_libretro.so");
        assert_eq!(args[2], "-f");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn matches_both_store_and_terminal_retroarch_ids() {
        assert!(is_retro_app("linux.retroarch"));
        assert!(is_retro_app("linux.own.com.libretro.RetroArch"));
        assert!(!is_retro_app("linux.armsx2-cheip"));
    }
}
