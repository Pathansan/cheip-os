//! The settings of ARMSX2, as its phone version groups them: which there are,
//! where each one is kept in the emulator's files, and the rows of a page.
//! Only what the Linux build reads is here. No interface, no other modules.

use std::path::Path;

/// Marks a text for the translators; it is translated where it is shown
const fn tr(s: &'static str) -> &'static str {
    s
}

// ---- the settings file ----

pub fn ini_get(text: &str, section: &str, key: &str) -> Option<String> {
    let mut inside = false;
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            inside = l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) == Some(section);
        } else if let Some((k, v)) = l.split_once('=').filter(|_| inside) {
            if k.trim() == key {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// The text with one key set; a section or key that was not there is added
pub fn ini_set(text: &str, section: &str, key: &str, value: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let (mut inside, mut done) = (false, false);
    let line = format!("{key} = {value}");
    let add = |out: &mut Vec<String>| {
        // above the empty line that ends the section
        let at = out.iter().rposition(|l| !l.trim().is_empty()).map_or(0, |n| n + 1);
        out.insert(at, line.clone());
    };
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            if inside && !done {
                add(&mut out);
                done = true;
            }
            inside = t.strip_prefix('[').and_then(|t| t.strip_suffix(']')) == Some(section);
        } else if inside && t.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
            // (a key there twice, as a list, becomes one)
            if !done {
                out.push(line.clone());
                done = true;
            }
            continue;
        }
        out.push(l.to_string());
    }
    if !done {
        if !inside {
            if out.last().is_some_and(|l| !l.is_empty()) {
                out.push(String::new());
            }
            out.push(format!("[{section}]"));
        }
        add(&mut out);
    }
    out.join("\n") + "\n"
}

/// The text without one key; everything else stays as it is
pub fn ini_unset(text: &str, section: &str, key: &str) -> String {
    let mut inside = false;
    let mut out = String::new();
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            inside = t.strip_prefix('[').and_then(|t| t.strip_suffix(']')) == Some(section);
        } else if inside && t.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
            continue;
        }
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// Written beside it first and then put in its place: never half a file
pub fn write_whole(p: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = p.with_extension("ini.new");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, p)
}

// ---- what can be set ----

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Group {
    Graphics,
    Performance,
    Audio,
    Controls,
    Overlay,
    Fixes,
    General,
}

/// The groups in the order of the page, with their names
pub const GROUPS: [(Group, &str); 7] = [
    (Group::General, tr("General")),
    (Group::Graphics, tr("Graphics")),
    (Group::Performance, tr("Performance")),
    (Group::Audio, tr("Audio")),
    (Group::Overlay, tr("Overlay")),
    (Group::Controls, tr("Controls")),
    (Group::Fixes, tr("Fixes")),
];

/// The pages of the menu over a game, with their signs: the first has the
/// saves, the others are groups of settings
pub const TABS: [(&str, &str, Option<Group>); 7] = [
    (tr("Session"), "play", None),
    (tr("Graphics"), "picture", Some(Group::Graphics)),
    (tr("Speed"), "speed", Some(Group::Performance)),
    (tr("Sound"), "sound", Some(Group::Audio)),
    (tr("Overlay"), "text", Some(Group::Overlay)),
    (tr("Controls"), "pad", Some(Group::Controls)),
    (tr("Fixes"), "fix", Some(Group::Fixes)),
];

pub enum Kind {
    Switch,
    /// the values and their names (a value of several keys: with commas)
    Pick(&'static [(&'static str, &'static str)]),
    /// from, to, step, what the number is multiplied with to be shown, its unit
    Slide(f32, f32, f32, f32, &'static str),
}

pub struct Setting {
    pub id: &'static str,
    pub group: Group,
    pub part: &'static str,
    pub name: &'static str,
    pub hint: &'static str,
    pub section: &'static str,
    pub keys: &'static [&'static str],
    /// the emulator's own value when the file says nothing
    pub usual: &'static str,
    pub kind: Kind,
    /// shown only while another setting has one of these values
    pub needs: Option<(&'static str, &'static [&'static str])>,
    /// read only when a game starts
    pub at_start: bool,
    /// can differ from game to game
    pub per_game: bool,
}

const GS: &str = "EmuCore/GS";
const HACKS: &str = "EmuCore/Speedhacks";
const GAMEFIX: &str = "EmuCore/Gamefixes";
const REC: &str = "EmuCore/CPU/Recompiler";
const CPU: &str = "EmuCore/CPU";
const AUTO3: Kind = Kind::Pick(&[("0", tr("Automatic")), ("1", tr("On")), ("2", tr("Off"))]);
const ROUND: Kind = Kind::Pick(&[("0", tr("Nearest")), ("1", tr("Down")), ("2", tr("Up")), ("3", tr("Towards zero"))]);
const MANUAL: Option<(&str, &[&str])> = Some(("manual", &["true"]));

const fn set(id: &'static str, group: Group, part: &'static str, name: &'static str, hint: &'static str, section: &'static str, keys: &'static [&'static str], usual: &'static str, kind: Kind) -> Setting {
    Setting { id, group, part, name, hint, section, keys, usual, kind, needs: None, at_start: false, per_game: true }
}

const fn sw(id: &'static str, group: Group, part: &'static str, name: &'static str, hint: &'static str, section: &'static str, keys: &'static [&'static str], on: bool) -> Setting {
    set(id, group, part, name, hint, section, keys, if on { "true" } else { "false" }, Kind::Switch)
}

/// Read when a game starts, not while it runs
const fn late(mut s: Setting) -> Setting {
    s.at_start = true;
    s
}

/// The same for all games
const fn all(mut s: Setting) -> Setting {
    s.per_game = false;
    s
}

const fn with(mut s: Setting, needs: Option<(&'static str, &'static [&'static str])>) -> Setting {
    s.needs = needs;
    s
}

use Group::*;
use Kind::*;

const P_GAME: &str = tr("Starting and closing");
const P_CARD: &str = tr("Memory cards");
const P_SHOW: &str = tr("Display and resolution");
const P_TEX: &str = tr("Textures and filtering");
const P_LOOK: &str = tr("Display effects");
const P_BLEND: &str = tr("Blending and advanced");
const P_SPEED: &str = tr("Emulation speed");
const P_CORE: &str = tr("Processor");
const P_THREAD: &str = tr("Threads");
const P_HACK: &str = tr("Advanced speed hacks");
const P_SOUND: &str = tr("Sound");
const P_OSD: &str = tr("Shown over the game");
const P_OSDLOOK: &str = tr("Size and place");
const P_STICK: &str = tr("Sticks and triggers");
const P_RUMBLE: &str = tr("Vibration");
const P_PCRTC: &str = tr("Display fixes");
const P_UP: &str = tr("Upscaling fixes");
const P_HW: &str = tr("Hardware fixes");
const P_GAMEFIX: &str = tr("Game fixes");
const P_CLAMP: &str = tr("Rounding and clamping");
const P_REC: &str = tr("Recompilers");

pub static SETTINGS: &[Setting] = &[
    // General
    late(sw("fastboot", General, P_GAME, tr("Fast boot"), tr("Skips the start picture of the console"), "EmuCore", &["EnableFastBoot"], true)),
    late(sw("bootff", General, P_GAME, tr("Start at full speed"), tr("Fast forward until the game itself starts"), "EmuCore", &["EnableFastBootFastForward"], false)),
    late(sw("precache", General, P_GAME, tr("Read the disc into memory first"), tr("Needs as much memory as the game is big: too much for most phones"), "EmuCore", &["CdvdPrecache"], false)),
    sw("statebackup", General, P_GAME, tr("Keep a copy of a replaced save"), "", "EmuCore", &["BackupSavestate"], true),
    sw("cheats", General, P_GAME, tr("Cheats"), tr("Uses the cheat files you put in the cheats folder"), "EmuCore", &["EnableCheats"], false),
    late(sw("card1", General, P_CARD, tr("Memory card 1"), "", "MemoryCards", &["Slot1_Enable"], true)),
    late(sw("card2", General, P_CARD, tr("Memory card 2"), "", "MemoryCards", &["Slot2_Enable"], true)),
    // Graphics
    late(set("draw", Graphics, P_SHOW, tr("Graphics driver"), tr("Automatic is right for most phones. The processor is slow but exact"), GS, &["Renderer"], "-1", Pick(&[("-1", tr("Automatic")), ("14", "Vulkan"), ("12", "OpenGL"), ("13", tr("Processor"))]))),
    set("scale", Graphics, P_SHOW, tr("Resolution"), tr("Higher is sharper and needs a faster phone"), GS, &["upscale_multiplier"], "1", Pick(&[("0.5", "0.5×"), ("0.75", "0.75×"), ("1", tr("Original")), ("1.25", "1.25×"), ("1.5", "1.5×"), ("1.75", "1.75×"), ("2", "2×"), ("2.5", "2.5×"), ("3", "3×"), ("4", "4×")])),
    set("aspect", Graphics, P_SHOW, tr("Shape of the picture"), "", GS, &["AspectRatio"], "Auto 4:3/3:2", Pick(&[("Auto 4:3/3:2", tr("Automatic")), ("4:3", "4:3"), ("16:9", "16:9"), ("10:7", "10:7"), ("19.5:9", "19.5:9"), ("20:9", "20:9"), ("21:9", "21:9"), ("Stretch", tr("Fill the screen"))])),
    set("fmv", Graphics, P_SHOW, tr("Shape of films"), tr("While a film plays inside a game"), GS, &["FMVAspectRatioSwitch"], "Off", Pick(&[("Off", tr("As the game")), ("Auto 4:3/3:2", tr("Automatic")), ("4:3", "4:3"), ("16:9", "16:9"), ("10:7", "10:7")])),
    set("stretchy", Graphics, P_SHOW, tr("Vertical stretch"), "", GS, &["StretchY"], "100", Slide(50.0, 150.0, 1.0, 1.0, "%")),
    all(sw("wide", Graphics, P_SHOW, tr("Widescreen patches"), tr("Real 16:9 in games that have a patch for it"), "EmuCore", &["EnableWideScreenPatches"], false)),
    all(sw("nointpatch", Graphics, P_SHOW, tr("Patches against interlacing"), tr("Whole pictures in games that have a patch for it"), "EmuCore", &["EnableNoInterlacingPatches"], false)),
    set("deint", Graphics, P_SHOW, tr("Deinterlacing"), tr("How a picture of half lines is put together. Automatic is safest"), GS, &["deinterlace_mode"], "0", Pick(&[("0", tr("Automatic")), ("1", tr("Off")), ("2", "Weave TFF"), ("3", "Weave BFF"), ("4", "Bob TFF"), ("5", "Bob BFF"), ("6", "Blend TFF"), ("7", "Blend BFF"), ("8", "Adaptive TFF"), ("9", "Adaptive BFF")])),
    set("filter", Graphics, P_TEX, tr("Texture filtering"), tr("As the PS2 is safest; the others smooth more"), GS, &["filter"], "2", Pick(&[("0", tr("Nearest")), ("2", tr("As the PS2")), ("3", tr("All but sprites")), ("1", tr("Everything"))])),
    set("preload", Graphics, P_TEX, tr("Load textures ahead"), "", GS, &["texture_preloading"], "2", Pick(&[("0", tr("Off")), ("1", tr("Some")), ("2", tr("All"))])),
    set("readback", Graphics, P_TEX, tr("Reading the picture back"), tr("Some effects need it. The faster choices can break them"), GS, &["HWDownloadMode"], "0", Pick(&[("0", tr("Exact")), ("1", tr("Exact, everything")), ("5", tr("Without waiting (experimental)")), ("3", tr("Not in step")), ("2", tr("No reading back")), ("4", tr("Off"))])),
    set("texup", Graphics, P_TEX, tr("Sharpen textures"), tr("Larger copies are made by the processor in the background"), GS, &["TextureUpscale"], "0", Pick(&[("0", tr("Off")), ("1", "2×"), ("2", "4×")])),
    sw("packs", Graphics, P_TEX, tr("Use texture packs"), tr("From the textures folder of the emulator"), GS, &["LoadTextureReplacements"], false),
    with(sw("packasync", Graphics, P_TEX, tr("Load packs in the background"), "", GS, &["LoadTextureReplacementsAsync"], true), Some(("packs", &["true"]))),
    set("present", Graphics, P_LOOK, tr("Fitting to the screen"), "", GS, &["linear_present_mode"], "1", Pick(&[("0", tr("Raw pixels")), ("1", tr("Smooth")), ("2", tr("Sharp"))])),
    set("tv", Graphics, P_LOOK, tr("Old television"), "", GS, &["TVShader"], "0", Pick(&[("0", tr("Off")), ("1", tr("Lines")), ("2", tr("Diagonal")), ("3", tr("Triangles")), ("4", tr("Waves")), ("5", "Lottes CRT"), ("6", "4xRGSS"), ("7", "NxAGSS")])),
    sw("fxaa", Graphics, P_LOOK, tr("Smooth edges (FXAA)"), tr("A light blur over jagged edges"), GS, &["fxaa"], false),
    set("cas", Graphics, P_LOOK, tr("Sharpening (CAS)"), "", GS, &["CASMode"], "0", Pick(&[("0", tr("Off")), ("1", tr("Sharpen")), ("2", tr("Sharpen and resize"))])),
    with(set("casn", Graphics, P_LOOK, tr("Strength of the sharpening"), "", GS, &["CASSharpness"], "50", Slide(0.0, 100.0, 1.0, 1.0, "%")), Some(("cas", &["1", "2"]))),
    sw("shade", Graphics, P_LOOK, tr("Change the colours"), "", GS, &["ShadeBoost"], false),
    with(set("bright", Graphics, P_LOOK, tr("Brightness"), tr("50 is normal"), GS, &["ShadeBoost_Brightness"], "50", Slide(1.0, 100.0, 1.0, 1.0, "")), Some(("shade", &["true"]))),
    with(set("contrast", Graphics, P_LOOK, tr("Contrast"), tr("50 is normal"), GS, &["ShadeBoost_Contrast"], "50", Slide(1.0, 100.0, 1.0, 1.0, "")), Some(("shade", &["true"]))),
    with(set("satur", Graphics, P_LOOK, tr("Saturation"), tr("50 is normal"), GS, &["ShadeBoost_Saturation"], "50", Slide(1.0, 100.0, 1.0, 1.0, "")), Some(("shade", &["true"]))),
    with(set("gamma", Graphics, P_LOOK, tr("Gamma"), tr("50 is normal"), GS, &["ShadeBoost_Gamma"], "50", Slide(1.0, 100.0, 1.0, 1.0, "")), Some(("shade", &["true"]))),
    set("blend", Graphics, P_BLEND, tr("Exactness of blending"), tr("Higher repairs effects and costs speed"), GS, &["accurate_blending_unit"], "1", Pick(&[("0", tr("Lowest")), ("1", tr("Basic")), ("2", tr("Medium")), ("3", tr("High")), ("4", tr("Full")), ("5", tr("Highest"))])),
    set("trifilter", Graphics, P_BLEND, tr("Trilinear filtering"), "", GS, &["TriFilter"], "-1", Pick(&[("-1", tr("Automatic")), ("0", tr("Off")), ("1", tr("As the PS2")), ("2", tr("Always"))])),
    set("aniso", Graphics, P_BLEND, tr("Anisotropic filtering"), tr("Sharper textures seen at an angle"), GS, &["MaxAnisotropy"], "0", Pick(&[("0", tr("Off")), ("2", "2×"), ("4", "4×"), ("8", "8×"), ("16", "16×")])),
    set("dither", Graphics, P_BLEND, tr("Dithering"), tr("Fewer bands in colour gradients"), GS, &["dithering_ps2"], "2", Pick(&[("0", tr("Off")), ("1", tr("Scaled")), ("2", tr("As the PS2")), ("3", tr("32 bit colours"))])),
    sw("mipmap", Graphics, P_BLEND, tr("Mipmaps"), tr("Against shimmering textures"), GS, &["hw_mipmap"], true),
    late(sw("aa1", Graphics, P_BLEND, tr("Edges as the PS2 draws them (AA1)"), "", GS, &["HWAA1"], false)),
    // Performance
    set("speed", Performance, P_SPEED, tr("Normal speed"), tr("Of the whole game, sound included"), "Framerate", &["NominalScalar"], "1", Slide(0.5, 2.0, 0.05, 100.0, "%")),
    set("turbo", Performance, P_SPEED, tr("Fast forward speed"), "", "Framerate", &["TurboScalar"], "2", Slide(1.25, 5.0, 0.25, 100.0, "%")),
    set("slomo", Performance, P_SPEED, tr("Slow motion speed"), "", "Framerate", &["SlomoScalar"], "0.5", Slide(0.1, 0.9, 0.05, 100.0, "%")),
    set("ffres", Performance, P_SPEED, tr("Resolution in fast forward"), "", GS, &["FastForwardResolution"], "0", Pick(&[("0", tr("Automatic")), ("1", tr("Keep")), ("2", tr("Original"))])),
    sw("vsync", Performance, P_SPEED, tr("In step with the screen"), tr("No torn pictures, a little more delay"), GS, &["VsyncEnable"], false),
    sw("skipdup", Performance, P_SPEED, tr("Skip repeated pictures"), tr("Saves battery"), GS, &["SkipDuplicateFrames"], true),
    set("rate", Performance, P_CORE, tr("Speed of the PS2 processor"), tr("Lower helps a slow phone, higher helps a slow game"), HACKS, &["EECycleRate"], "0", Pick(&[("-3", "50%"), ("-2", "60%"), ("-1", "75%"), ("0", "100%"), ("1", "130%"), ("2", "180%"), ("3", "300%")])),
    set("skip", Performance, P_CORE, tr("Skip work when a game is slow"), tr("Can make a game stutter"), HACKS, &["EECycleSkip"], "0", Pick(&[("0", tr("Off")), ("1", tr("A little")), ("2", tr("More")), ("3", tr("Most"))])),
    set("vu1thread", Performance, P_THREAD, tr("Own thread for VU1"), tr("Automatic lets the emulator choose for each game"), HACKS, &["VU1ThreadChoice"], "0", AUTO3),
    set("iopthread", Performance, P_THREAD, tr("Own thread for sound and disc"), "", HACKS, &["IOPThreadChoice"], "0", AUTO3),
    set("gssplit", Performance, P_THREAD, tr("Two threads for drawing"), "", GS, &["GSSplitChoice"], "0", AUTO3),
    sw("vuaot", Performance, P_THREAD, tr("Improve VU1 programs in the background"), tr("Keeps them, so the next start is smoother"), REC, &["EnableVUAot"], true),
    sw("instvu1", Performance, P_HACK, tr("Instant VU1"), tr("A large gain, rarely a small fault"), HACKS, &["vu1Instant"], true),
    sw("vuflag", Performance, P_HACK, tr("VU flag hack"), tr("Safe for almost all games"), HACKS, &["vuFlagHack"], true),
    sw("intc", Performance, P_HACK, tr("INTC detection"), tr("Safe for almost all games"), HACKS, &["IntcStat"], true),
    sw("wait", Performance, P_HACK, tr("Wait loop detection"), tr("Safe for most games"), HACKS, &["WaitLoop"], true),
    sw("fastcd", Performance, P_HACK, tr("Fast disc"), tr("Shorter loading; a few games break"), HACKS, &["fastCDVD"], false),
    // Audio
    set("volume", Audio, P_SOUND, tr("Volume"), "", "SPU2/Output", &["StandardVolume"], "100", Slide(0.0, 200.0, 1.0, 1.0, "%")),
    set("ffvolume", Audio, P_SOUND, tr("Volume in fast forward"), "", "SPU2/Output", &["FastForwardVolume"], "100", Slide(0.0, 200.0, 1.0, 1.0, "%")),
    sw("mute", Audio, P_SOUND, tr("Mute"), "", "SPU2/Output", &["OutputMuted"], false),
    set("sync", Audio, P_SOUND, tr("When a game is too slow"), tr("Stretching keeps the sound clean"), "SPU2/Output", &["SyncMode"], "TimeStretch", Pick(&[("TimeStretch", tr("Stretch the sound")), ("Disabled", tr("Leave gaps"))])),
    set("buffer", Audio, P_SOUND, tr("Sound kept ready"), tr("More is steadier, less follows the game closer"), "SPU2/Output", &["BufferMS"], "50", Slide(15.0, 200.0, 5.0, 1.0, " ms")),
    sw("light", Audio, P_SOUND, tr("Lighter sound"), tr("Leaves out some effects to save work"), "SPU2/Output", &["LightweightMode"], false),
    // Overlay
    sw("fps", Overlay, P_OSD, tr("Pictures per second"), "", GS, &["OsdShowFPS"], false),
    sw("vps", Overlay, P_OSD, tr("Screen changes per second"), "", GS, &["OsdShowVPS"], false),
    sw("showspeed", Overlay, P_OSD, tr("Speed of the game"), "", GS, &["OsdShowSpeed"], false),
    sw("showres", Overlay, P_OSD, tr("Resolution"), "", GS, &["OsdShowResolution"], false),
    sw("showcpu", Overlay, P_OSD, tr("Load of the processor"), "", GS, &["OsdShowCPU"], false),
    sw("showgpu", Overlay, P_OSD, tr("Load of the graphics"), "", GS, &["OsdShowGPU"], false),
    sw("showgs", Overlay, P_OSD, tr("Drawing statistics"), "", GS, &["OsdShowGSStats"], false),
    sw("showframes", Overlay, P_OSD, tr("Curve of picture times"), "", GS, &["OsdShowFrameTimes"], false),
    sw("showhw", Overlay, P_OSD, tr("Names of processor and graphics"), "", GS, &["OsdShowHardwareInfo"], false),
    sw("showver", Overlay, P_OSD, tr("Version of the emulator"), "", GS, &["OsdShowVersion"], false),
    sw("showset", Overlay, P_OSD, tr("Settings in use"), "", GS, &["OsdShowSettings"], false),
    sw("showpad", Overlay, P_OSD, tr("Buttons pressed"), "", GS, &["OsdShowInputs"], false),
    sw("showind", Overlay, P_OSD, tr("Signs for fast forward and pause"), "", GS, &["OsdShowIndicators"], true),
    set("osdsize", Overlay, P_OSDLOOK, tr("Size of the text"), "", GS, &["OsdScale"], "100", Slide(50.0, 300.0, 10.0, 1.0, "%")),
    set("osdplace", Overlay, P_OSDLOOK, tr("Place of the numbers"), "", GS, &["OsdPerformancePos"], "3", PLACE),
    set("osdnews", Overlay, P_OSDLOOK, tr("Place of the messages"), "", GS, &["OsdMessagesPos"], "1", PLACE),
    // Controls
    all(set("invertl", Controls, P_STICK, tr("Turn round the left stick"), "", "Pad1", &["InvertL"], "0", INVERT)),
    all(set("invertr", Controls, P_STICK, tr("Turn round the right stick"), "", "Pad1", &["InvertR"], "0", INVERT)),
    all(set("dead", Controls, P_STICK, tr("Dead zone of the sticks"), tr("Movement near the middle that does not count"), "Pad1", &["Deadzone"], "0", Slide(0.0, 0.5, 0.01, 100.0, "%"))),
    all(set("axis", Controls, P_STICK, tr("Reach of the sticks"), "", "Pad1", &["AxisScale"], "1.33", Slide(0.5, 2.0, 0.01, 100.0, "%"))),
    all(set("btndead", Controls, P_STICK, tr("Dead zone of the triggers"), "", "Pad1", &["ButtonDeadzone"], "0", Slide(0.0, 0.9, 0.01, 100.0, "%"))),
    all(set("bigmotor", Controls, P_RUMBLE, tr("Strong motor"), "", "Pad1", &["LargeMotorScale"], "1", Slide(0.0, 2.0, 0.05, 100.0, "%"))),
    all(set("smallmotor", Controls, P_RUMBLE, tr("Light motor"), "", "Pad1", &["SmallMotorScale"], "1", Slide(0.0, 2.0, 0.05, 100.0, "%"))),
    // Fixes
    sw("gamefixes", Fixes, P_PCRTC, tr("Known fixes for each game"), tr("From the emulator's own list. Leave it on"), "EmuCore", &["EnableGameFixes"], true),
    sw("antiblur", Fixes, P_PCRTC, tr("Against blur"), "", GS, &["pcrtc_antiblur"], true),
    sw("offsets", Fixes, P_PCRTC, tr("Offsets of the screen"), tr("Places the picture as a television does"), GS, &["pcrtc_offsets"], false),
    sw("overscan", Fixes, P_PCRTC, tr("Show the edges"), tr("Parts a television hid"), GS, &["pcrtc_overscan"], false),
    sw("nointer", Fixes, P_PCRTC, tr("No offset between half pictures"), tr("Can stop a shaking picture"), GS, &["disable_interlace_offset"], false),
    sw("integer", Fixes, P_PCRTC, tr("Whole steps of size only"), tr("Even pixels, with a border"), GS, &["IntegerScaling"], false),
    sw("alpha", Fixes, P_PCRTC, tr("Exact transparency test"), tr("Repairs holes and edges, costs speed"), GS, &["HWAccurateAlphaTest"], false),
    sw("manual", Fixes, P_UP, tr("Fixes by hand"), tr("Turns off the automatic picture fixes: the ones below count instead"), GS, &["UserHacks"], false),
    with(set("halfpixel", Fixes, P_UP, tr("Half pixel offset"), tr("Against blur and doubled edges in higher resolutions"), GS, &["UserHacks_HalfPixelOffset"], "0", Pick(&[("0", tr("Off")), ("1", tr("Normal")), ("2", tr("Special")), ("3", tr("Special, strong")), ("4", tr("Original")), ("5", tr("Original, with textures"))])), MANUAL),
    with(set("round", Fixes, P_UP, tr("Round sprites"), tr("Against lines in flat pictures"), GS, &["UserHacks_round_sprite_offset"], "0", Pick(&[("0", tr("Off")), ("1", tr("Half")), ("2", tr("Full"))])), MANUAL),
    with(set("natscale", Fixes, P_UP, tr("Effects in the original size"), "", GS, &["UserHacks_native_scaling"], "0", Pick(&[("0", tr("Off")), ("1", tr("Normal")), ("2", tr("Strong")), ("3", tr("Normal, enlarged")), ("4", tr("Strong, enlarged"))])), MANUAL),
    with(set("bilinear", Fixes, P_UP, tr("Filtering of enlarged pictures"), "", GS, &["UserHacks_BilinearHack"], "0", Pick(&[("0", tr("Automatic")), ("1", tr("Smooth")), ("2", tr("Raw pixels"))])), MANUAL),
    with(sw("align", Fixes, P_UP, tr("Align sprites"), tr("Against upright lines"), GS, &["UserHacks_align_sprite_X"], false), MANUAL),
    with(sw("merge", Fixes, P_UP, tr("Join sprites"), "", GS, &["UserHacks_merge_pp_sprite"], false), MANUAL),
    with(sw("even", Fixes, P_UP, tr("Sprites on even places"), "", GS, &["UserHacks_ForceEvenSpritePosition"], false), MANUAL),
    with(sw("palette", Fixes, P_UP, tr("Palettes in the original size"), "", GS, &["UserHacks_NativePaletteDraw"], false), MANUAL),
    with(set("autoflush", Fixes, P_HW, tr("Automatic flush"), tr("Repairs some light effects, costs speed"), GS, &["UserHacks_AutoFlushLevel"], "0", Pick(&[("0", tr("Off")), ("1", tr("Sprites only")), ("2", tr("Everything"))])), MANUAL),
    with(set("insidert", Fixes, P_HW, tr("Textures from the picture"), "", GS, &["UserHacks_TextureInsideRt"], "0", Pick(&[("0", tr("Off")), ("1", tr("Inside")), ("2", tr("Joined"))])), MANUAL),
    with(set("clut", Fixes, P_HW, tr("Palettes from the graphics"), "", GS, &["UserHacks_GPUTargetCLUTMode"], "0", Pick(&[("0", tr("Off")), ("1", tr("Exact")), ("2", tr("Inside"))])), MANUAL),
    with(set("depth24", Fixes, P_HW, tr("Limit the depth to 24 bit"), "", GS, &["UserHacks_Limit24BitDepth"], "0", Pick(&[("0", tr("Off")), ("1", tr("Upper part")), ("2", tr("Lower part"))])), MANUAL),
    with(sw("paltex", Fixes, P_HW, tr("Palettes made by the graphics"), "", GS, &["paltex"], false), MANUAL),
    with(sw("fbconv", Fixes, P_HW, tr("Convert pictures with the processor"), "", GS, &["UserHacks_CPU_FB_Conversion"], false), MANUAL),
    with(sw("readclose", Fixes, P_HW, tr("Read pictures when they close"), "", GS, &["UserHacks_ReadTCOnClose"], false), MANUAL),
    with(sw("predata", Fixes, P_HW, tr("Load the last picture first"), "", GS, &["preload_frame_with_gs_data"], false), MANUAL),
    with(sw("region", Fixes, P_HW, tr("Estimate the part of a texture"), "", GS, &["UserHacks_EstimateTextureRegion"], false), MANUAL),
    with(sw("nopartial", Fixes, P_HW, tr("No partial renewal"), "", GS, &["UserHacks_DisablePartialInvalidation"], false), MANUAL),
    with(sw("nodepth", Fixes, P_HW, tr("No depth"), tr("Faster, but most games break"), GS, &["UserHacks_DisableDepthSupport"], false), MANUAL),
    sw("fmvsoft", Fixes, P_GAMEFIX, tr("Films drawn by the processor"), "", GAMEFIX, &["SoftwareRendererFMVHack"], false),
    sw("skipmpeg", Fixes, P_GAMEFIX, tr("Skip films"), tr("For a game that hangs in them"), GAMEFIX, &["SkipMPEGHack"], false),
    sw("eetiming", Fixes, P_GAMEFIX, tr("Processor timing"), "", GAMEFIX, &["EETimingHack"], false),
    sw("instdma", Fixes, P_GAMEFIX, tr("Instant DMA"), "", GAMEFIX, &["InstantDMAHack"], false),
    sw("vusync", Fixes, P_GAMEFIX, tr("VU in step"), "", GAMEFIX, &["VUSyncHack"], false),
    sw("vuadd", Fixes, P_GAMEFIX, tr("VU addition"), "", GAMEFIX, &["VuAddSubHack"], false),
    sw("fpumul", Fixes, P_GAMEFIX, tr("FPU multiplication"), "", GAMEFIX, &["FpuMulHack"], false),
    sw("xgkick", Fixes, P_GAMEFIX, tr("XGKick timing"), "", GAMEFIX, &["XgKickHack"], false),
    sw("ophflag", Fixes, P_GAMEFIX, tr("OPH flag"), "", GAMEFIX, &["OPHFlagHack"], false),
    sw("dmabusy", Fixes, P_GAMEFIX, tr("DMA busy"), "", GAMEFIX, &["DMABusyHack"], false),
    sw("blitfps", Fixes, P_GAMEFIX, tr("Count pictures by copies"), "", GAMEFIX, &["BlitInternalFPSHack"], false),
    late(set("eeclamp", Fixes, P_CLAMP, tr("Clamping, main processor"), "", REC, &["fpuOverflow", "fpuExtraOverflow", "fpuFullMode"], "true,false,false", Pick(&[("false,false,false", tr("Off")), ("true,false,false", tr("Normal")), ("true,true,false", tr("Extra")), ("true,true,true", tr("Full"))]))),
    late(set("vu0clamp", Fixes, P_CLAMP, tr("Clamping, VU0"), "", REC, &["vu0Overflow", "vu0ExtraOverflow", "vu0SignOverflow"], "true,false,false", VUCLAMP)),
    late(set("vu1clamp", Fixes, P_CLAMP, tr("Clamping, VU1"), "", REC, &["vu1Overflow", "vu1ExtraOverflow", "vu1SignOverflow"], "true,false,false", VUCLAMP)),
    late(set("eeround", Fixes, P_CLAMP, tr("Rounding, main processor"), "", CPU, &["FPU.Roundmode"], "3", ROUND)),
    late(set("vu0round", Fixes, P_CLAMP, tr("Rounding, VU0"), "", CPU, &["VU0.Roundmode"], "3", ROUND)),
    late(set("vu1round", Fixes, P_CLAMP, tr("Rounding, VU1"), "", CPU, &["VU1.Roundmode"], "3", ROUND)),
    late(sw("recee", Fixes, P_REC, tr("Main processor"), tr("Off is very slow: only to find a fault"), REC, &["EnableEE"], true)),
    late(sw("reciop", Fixes, P_REC, tr("Sound and disc processor"), "", REC, &["EnableIOP"], true)),
    late(sw("recvu0", Fixes, P_REC, "VU0", "", REC, &["EnableVU0"], true)),
    late(sw("recvu1", Fixes, P_REC, "VU1", "", REC, &["EnableVU1"], true)),
    late(sw("fastmem", Fixes, P_REC, tr("Fast memory"), "", REC, &["EnableFastmem"], true)),
];

const PLACE: Kind = Pick(&[("0", tr("Hidden")), ("1", tr("Top left")), ("2", tr("Top middle")), ("3", tr("Top right")), ("4", tr("Middle left")), ("5", tr("Middle")), ("6", tr("Middle right")), ("7", tr("Bottom left")), ("8", tr("Bottom middle")), ("9", tr("Bottom right"))]);
const INVERT: Kind = Pick(&[("0", tr("Off")), ("1", tr("Left and right")), ("2", tr("Up and down")), ("3", tr("Both"))]);
const VUCLAMP: Kind = Pick(&[("false,false,false", tr("Off")), ("true,false,false", tr("Normal")), ("true,true,false", tr("Extra")), ("true,true,true", tr("Extra, with signs"))]);

pub fn by_id(id: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.id == id)
}

impl Setting {
    /// What a file says; None when it says nothing about it
    pub fn stored(&self, text: &str) -> Option<String> {
        let v: Vec<Option<String>> = self.keys.iter().map(|k| ini_get(text, self.section, k)).collect();
        if v.iter().all(Option::is_none) {
            return None;
        }
        let usual: Vec<&str> = self.usual.split(',').collect();
        Some(v.into_iter().enumerate().map(|(n, v)| v.unwrap_or_else(|| usual.get(n).copied().unwrap_or(self.usual).to_string())).collect::<Vec<_>>().join(","))
    }

    /// The value in use: of the game's file, else of the file for all games
    pub fn value(&self, base: &str, game: Option<&str>) -> String {
        game.filter(|_| self.per_game).and_then(|g| self.stored(g)).or_else(|| self.stored(base)).unwrap_or_else(|| self.usual.to_string())
    }

    pub fn same(&self, a: &str, b: &str) -> bool {
        if a.eq_ignore_ascii_case(b) {
            return true;
        }
        match self.kind {
            Kind::Switch => yes(a) == yes(b),
            _ => matches!((a.parse::<f32>(), b.parse::<f32>()), (Ok(a), Ok(b)) if (a - b).abs() < 0.0005),
        }
    }

    /// Which of the choices a value is
    pub fn index(&self, value: &str) -> Option<usize> {
        match self.kind {
            Kind::Pick(v) => v.iter().position(|(x, _)| self.same(x, value)),
            _ => None,
        }
    }

    /// The value as it is shown (its words are translated later)
    pub fn shown(&self, value: &str) -> String {
        match self.kind {
            Kind::Switch => if yes(value) { tr("On") } else { tr("Off") }.into(),
            Kind::Pick(v) => self.index(value).map_or_else(|| value.to_string(), |n| v[n].1.to_string()),
            Kind::Slide(_, _, _, times, unit) => format!("{}{unit}", (value.parse::<f32>().unwrap_or(0.0) * times).round()),
        }
    }

    /// Where a value is on the slider, 0 to 1
    pub fn place(&self, value: &str) -> f32 {
        match self.kind {
            Kind::Slide(from, to, ..) => ((value.parse::<f32>().unwrap_or(from) - from) / (to - from)).clamp(0.0, 1.0),
            _ => 0.0,
        }
    }

    /// The value at a place of the slider, on one of its steps
    pub fn at(&self, place: f32) -> String {
        let Kind::Slide(from, to, step, ..) = self.kind else { return self.usual.to_string() };
        let v = (((to - from) * place.clamp(0.0, 1.0)) / step).round() * step + from;
        short(v.clamp(from, to))
    }

    /// One step to the left or right: of the slider, the choices or the switch
    pub fn step(&self, value: &str, by: i32) -> String {
        match self.kind {
            Kind::Switch => if by > 0 { "true" } else { "false" }.into(),
            Kind::Pick(v) => {
                let n = self.index(value).unwrap_or(0) as i32;
                v[(n + by).clamp(0, v.len() as i32 - 1) as usize].0.to_string()
            }
            Kind::Slide(from, to, step, ..) => short((value.parse::<f32>().unwrap_or(from) + step * by as f32).clamp(from, to)),
        }
    }

    pub fn write(&self, text: &str, value: &str) -> String {
        self.pairs(value).into_iter().fold(text.to_string(), |t, (k, v)| ini_set(&t, self.section, k, &v))
    }

    pub fn clear(&self, text: &str) -> String {
        self.keys.iter().fold(text.to_string(), |t, k| ini_unset(&t, self.section, k))
    }

    pub fn pairs(&self, value: &str) -> Vec<(&'static str, String)> {
        if self.keys.len() == 1 {
            return vec![(self.keys[0], value.to_string())];
        }
        self.keys.iter().copied().zip(value.split(',').map(str::to_string)).collect()
    }
}

fn yes(v: &str) -> bool {
    matches!(v.to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "on")
}

fn short(v: f32) -> String {
    let t = format!("{v:.2}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

// ---- the rows of a page ----

/// What a row is on the page
pub const HEAD: i32 = 0;
pub const SWITCH: i32 = 1;
pub const FEW: i32 = 2;
pub const SLIDER: i32 = 3;
pub const ITEM: i32 = 4;
pub const NOTE: i32 = 5;
pub const SLOT: i32 = 6;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub kind: i32,
    pub id: String,
    pub icon: &'static str,
    pub title: String,
    pub sub: String,
    pub value: String,
    pub on: bool,
    pub sel: i32,
    pub pos: f32,
    pub options: Vec<String>,
    /// differs: from all games (a game's page) or from the usual value
    pub mark: bool,
    pub danger: bool,
}

pub fn head(title: String) -> Row {
    Row { kind: HEAD, title, ..Row::default() }
}

pub fn note(title: String) -> Row {
    Row { kind: NOTE, title, ..Row::default() }
}

/// A row that does something when it is tapped
pub fn item(id: &str, icon: &'static str, title: String, sub: String) -> Row {
    Row { kind: ITEM, id: id.into(), icon, title, sub, ..Row::default() }
}

pub struct View<'a> {
    /// the file for all games, and the one of the game whose page this is
    pub base: &'a str,
    pub game: Option<&'a str>,
    /// a game runs behind the page
    pub running: bool,
    pub say: &'a dyn Fn(&str) -> String,
}

fn row(s: &Setting, v: &View) -> Row {
    let say = v.say;
    let value = s.value(v.base, v.game);
    let own = v.game.is_some_and(|g| s.stored(g).is_some());
    let mark = if v.game.is_some() { own } else { !s.same(&value, s.usual) };
    let mut sub = say(s.hint);
    let mut more = |t: String| {
        if !sub.is_empty() {
            sub.push_str(". ");
        }
        sub.push_str(&t);
    };
    if own {
        let all = say(&s.shown(&s.value(v.base, None)));
        more(say("All games: %1").replace("%1", &all));
    }
    if v.running && (s.at_start || own) {
        more(say("Counts from the next start"));
    }
    let mut r = Row { id: format!("set:{}", s.id), title: say(s.name), sub, value: say(&s.shown(&value)), mark, ..Row::default() };
    match s.kind {
        Kind::Switch => {
            r.kind = SWITCH;
            r.on = yes(&value);
        }
        Kind::Pick(c) => {
            r.options = c.iter().map(|(_, n)| say(n)).collect();
            // a few short words fit side by side; more open a list
            r.kind = if c.len() <= 3 && r.options.iter().all(|o| o.chars().count() <= 12) { FEW } else { ITEM };
            r.sel = s.index(&value).map_or(-1, |n| n as i32);
        }
        Kind::Slide(..) => {
            r.kind = SLIDER;
            r.pos = s.place(&value);
        }
    }
    r
}

fn visible(s: &Setting, v: &View) -> bool {
    (s.per_game || v.game.is_none())
        && s.needs.is_none_or(|(id, values)| by_id(id).is_some_and(|o| values.iter().any(|x| o.same(x, &o.value(v.base, v.game)))))
}

/// The rows of one group, with their headings
pub fn rows(group: Group, v: &View) -> Vec<Row> {
    let mut out = Vec::new();
    let mut part = "";
    for s in SETTINGS.iter().filter(|s| s.group == group && visible(s, v)) {
        if s.part != part {
            part = s.part;
            out.push(head((v.say)(part)));
        }
        out.push(row(s, v));
    }
    out
}

/// The rows a search finds, under the names of their groups. Every word has to
/// be in the name, the explanation, the heading, the choices or the key
pub fn search(query: &str, v: &View) -> Vec<Row> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_string).collect();
    let mut out = Vec::new();
    if words.is_empty() {
        return out;
    }
    for (g, name) in GROUPS {
        let mut first = true;
        for s in SETTINGS.iter().filter(|s| s.group == g && visible(s, v)) {
            let mut t = [s.name, s.hint, s.part, name].iter().map(|t| format!("{} {t}", (v.say)(t))).collect::<Vec<_>>().join(" ");
            t.push_str(&format!(" {} {}", s.keys.join(" "), s.id));
            if let Kind::Pick(c) = s.kind {
                c.iter().for_each(|(_, n)| t.push_str(&format!(" {} {n}", (v.say)(n))));
            }
            let t = t.to_lowercase();
            if words.iter().all(|w| t.contains(w)) {
                if std::mem::take(&mut first) {
                    out.push(head((v.say)(name)));
                }
                out.push(row(s, v));
            }
        }
    }
    out
}

/// How many settings a game has of its own
pub fn own_count(game: &str) -> usize {
    SETTINGS.iter().filter(|s| s.per_game && s.stored(game).is_some()).count()
}

/// The text without the settings of a group (or of all groups)
pub fn cleared(text: &str, group: Option<Group>) -> String {
    SETTINGS.iter().filter(|s| group.is_none_or(|g| g == s.group)).fold(text.to_string(), |t, s| if s.stored(&t).is_some() { s.clear(&t) } else { t })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(s: &str) -> String {
        s.to_string()
    }

    #[test]
    fn settings_are_changed_in_place() {
        let t = "[UI]\nSettingsVersion = 1\n\n[EmuCore/GS]\nRenderer = -1\n\n[Pad1]\nUp = SDL-0/DPadUp\n";
        let a = ini_set(t, "EmuCore/GS", "Renderer", "14");
        assert_eq!(a, t.replace("Renderer = -1", "Renderer = 14"));
        let b = ini_set(t, "EmuCore/GS", "upscale_multiplier", "2");
        assert!(b.contains("Renderer = -1\nupscale_multiplier = 2\n\n[Pad1]"), "{b}");
        let c = ini_set(t, "Filenames", "BIOS", "a.bin");
        assert!(c.ends_with("Up = SDL-0/DPadUp\n\n[Filenames]\nBIOS = a.bin\n"), "{c}");
        assert_eq!(ini_get(&c, "Filenames", "BIOS").as_deref(), Some("a.bin"));
        assert_eq!(ini_get(&c, "UI", "BIOS"), None);
        assert_eq!(ini_set("", "A", "b", "c"), "[A]\nb = c\n");
        assert_eq!(ini_set("[A]\nb = 1\nb = 2\n", "A", "b", "3"), "[A]\nb = 3\n");
        // taken out again, nothing else is touched
        assert_eq!(ini_unset(&b, "EmuCore/GS", "upscale_multiplier"), t);
        assert_eq!(ini_unset(t, "UI", "Renderer"), t);
    }

    #[test]
    fn every_setting_is_whole() {
        for (n, s) in SETTINGS.iter().enumerate() {
            assert!(SETTINGS[..n].iter().all(|o| o.id != s.id && (o.section != s.section || o.keys != s.keys)), "{} twice", s.id);
            assert_eq!(s.usual.split(',').count(), s.keys.len(), "{}", s.id);
            assert!(GROUPS.iter().any(|(g, _)| *g == s.group));
            if let Some((id, v)) = s.needs {
                let o = by_id(id).unwrap();
                assert!(!v.is_empty() && !o.same(o.usual, v[0]), "{}", s.id);
            }
            match s.kind {
                Kind::Pick(c) => {
                    assert!(s.index(s.usual).is_some(), "{}", s.id);
                    c.iter().for_each(|(v, _)| assert_eq!(v.split(',').count(), s.keys.len(), "{}", s.id));
                }
                Kind::Slide(from, to, step, ..) => {
                    let u: f32 = s.usual.parse().unwrap();
                    assert!(from < to && step > 0.0 && u >= from && u <= to, "{}", s.id);
                    assert_eq!(s.at(0.0), short(from));
                    assert!(s.same(&s.at(s.place(s.usual)), s.usual), "{} {}", s.id, s.at(s.place(s.usual)));
                }
                Kind::Switch => assert!(s.usual == "true" || s.usual == "false"),
            }
        }
        // the headings of a group are not scattered
        for (g, _) in GROUPS {
            let mut parts: Vec<&str> = SETTINGS.iter().filter(|s| s.group == g).map(|s| s.part).collect();
            assert!(!parts.is_empty());
            parts.dedup();
            let n = parts.len();
            parts.sort();
            parts.dedup();
            assert_eq!(n, parts.len(), "{g:?}");
        }
    }

    #[test]
    fn a_game_differs_and_goes_back() {
        let s = by_id("scale").unwrap();
        let base = s.write("[UI]\nX = 1\n", "2");
        let game = s.write("", "3");
        assert_eq!(game, "[EmuCore/GS]\nupscale_multiplier = 3\n");
        assert_eq!((s.value(&base, None), s.value(&base, Some(&game)), s.value(&base, Some(""))), ("2".into(), "3".into(), "2".into()));
        let v = View { base: &base, game: Some(&game), running: false, say: &plain };
        let r = rows(Group::Graphics, &v).into_iter().find(|r| r.id == "set:scale").unwrap();
        assert!(r.mark && r.value == "3×" && r.sub.ends_with("All games: 2×"), "{r:?}");
        assert_eq!(own_count(&game), 1);
        assert_eq!(own_count(&cleared(&game, None)), 0);
        assert_eq!(cleared(&game, Some(Group::Audio)), game);
        // what belongs to the controller is the same for all games
        assert!(rows(Group::Controls, &v).is_empty());
        // the emulator writes 2.000000: still the same choice
        assert_eq!(s.index("2.000000"), Some(6));
        // a value the page does not know is shown as it is
        assert_eq!(s.shown("7"), "7");
    }

    #[test]
    fn several_keys_are_one_choice() {
        let s = by_id("eeclamp").unwrap();
        assert_eq!(s.value("", None), "true,false,false");
        let t = s.write("", "true,true,true");
        assert_eq!(ini_get(&t, "EmuCore/CPU/Recompiler", "fpuFullMode").as_deref(), Some("true"));
        assert_eq!(s.shown(&s.value(&t, None)), "Full");
        assert_eq!(s.shown(&s.value("[EmuCore/CPU/Recompiler]\nfpuExtraOverflow = true\n", None)), "Extra");
        assert_eq!(s.stored(&s.clear(&t)), None);
    }

    #[test]
    fn dead_rows_are_not_shown() {
        let v = View { base: "", game: None, running: false, say: &plain };
        assert!(!rows(Group::Fixes, &v).iter().any(|r| r.id == "set:align"));
        let on = by_id("manual").unwrap().write("", "true");
        let v = View { base: &on, ..v };
        assert!(rows(Group::Fixes, &v).iter().any(|r| r.id == "set:align"));
        // no heading without rows
        for (g, _) in GROUPS {
            let r = rows(g, &v);
            assert!(r.windows(2).all(|w| w[0].kind != HEAD || w[1].kind != HEAD) && r.last().is_some_and(|r| r.kind != HEAD));
        }
    }

    #[test]
    fn steps_and_search() {
        let v = by_id("volume").unwrap();
        assert_eq!((v.step("200", 1), v.step("100", -1), v.at(0.5)), ("200".into(), "99".into(), "100".into()));
        assert_eq!(by_id("speed").unwrap().shown("1.05"), "105%");
        assert_eq!(by_id("fps").unwrap().step("false", 1), "true");
        let w = View { base: "", game: None, running: true, say: &plain };
        let r = search("graphics vulkan", &w);
        assert_eq!(r.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["", "set:draw"]);
        assert!(r[1].sub.ends_with("Counts from the next start"));
        assert!(search("  ", &w).is_empty() && search("zzzz", &w).is_empty());
        // by the emulator's own name of the key too
        assert_eq!(search("upscale_multiplier", &w).len(), 2);
    }
}
