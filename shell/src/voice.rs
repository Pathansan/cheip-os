//! Call audio. The modem hands the call to the ADSP (CS voice); q6voice
//! routes it to the codec on SLIMBUS_0 and takes the mic back from it. The
//! voice front end only runs while its PCM is open, so cheip-voice holds the
//! playback and capture streams open for the length of the call.

use std::process::{Child, Command};
use std::sync::Mutex;

static HOLDER: Mutex<Option<Child>> = Mutex::new(None);

const COMMON: &[(&str, &str)] = &[
    // DSP: voice to the codec port, codec port to voice
    ("SLIMBUS_0_RX Voice Mixer CS-Voice", "1"),
    ("CS-Voice Capture Mixer SLIMBUS_0_TX", "1"),
    // Codec: the SLIMbus channels of AIF1, both ways
    ("SLIM RX1 MUX", "AIF1_PB"),
    ("SLIM RX2 MUX", "AIF1_PB"),
    ("AIF1_CAP Mixer SLIM TX1", "1"),
    ("AIF1_CAP Mixer SLIM TX2", "1"),
    ("SLIM TX1 MUX", "DEC1"),
    ("SLIM TX2 MUX", "DEC2"),
    ("RX1 Digital Volume", "84"),
    ("RX2 Digital Volume", "84"),
    ("DEC1 Volume", "84"),
    ("DEC2 Volume", "84"),
    ("ADC1 Volume", "6"),
];

const MIC_ON: &[(&str, &str)] = &[("DEC1 MUX", "ADC1"), ("DEC2 MUX", "ADC1")];
const MIC_OFF: &[(&str, &str)] = &[("DEC1 MUX", "ZERO"), ("DEC2 MUX", "ZERO")];

const EARPIECE_ON: &[(&str, &str)] = &[
    ("RX1 MIX1 INP1", "RX1"),
    ("RX1 MIX1 INP2", "RX2"),
    ("CLASS_H_DSM MUX", "RX_HPHL"),
    ("DAC1 Switch", "1"),
];
const EARPIECE_OFF: &[(&str, &str)] = &[("DAC1 Switch", "0"), ("RX1 MIX1 INP1", "ZERO"), ("RX1 MIX1 INP2", "ZERO")];

const SPEAKER_ON: &[(&str, &str)] = &[
    ("RX3 MIX1 INP1", "RX1"),
    ("RX3 MIX1 INP2", "RX2"),
    ("RX3 Digital Volume", "78"),
    ("CLASS_H_DSM MUX", "RX_SPKR"),
    ("SPK DRV Volume", "7"),
    ("SPK DAC Switch", "1"),
];
const SPEAKER_OFF: &[(&str, &str)] = &[("SPK DAC Switch", "0"), ("RX3 MIX1 INP1", "ZERO"), ("RX3 MIX1 INP2", "ZERO")];

const STOP: &[(&str, &str)] = &[
    ("SLIMBUS_0_RX Voice Mixer CS-Voice", "0"),
    ("CS-Voice Capture Mixer SLIMBUS_0_TX", "0"),
];

const SDM_COMMON: &[(&str, &str)] = &[
    ("CS-Voice Capture Mixer LPI_MI2S_TX_3", "1"),
    ("Digital CIC1 MUX", "AMIC"),
    ("Digital DEC1 MUX", "ADC1"),
    ("ADC1 Volume", "5"),
    ("Digital TX1 Digital Volume", "96"),
    ("Digital RX1 Mute Switch", "0"),
    ("Digital RX1 Digital Volume", "88"),
];
const SDM_MIC_ON: &[(&str, &str)] = &[("Digital DEC1 MUX", "ADC1")];
const SDM_MIC_OFF: &[(&str, &str)] = &[("Digital DEC1 MUX", "ZERO")];
const SDM_EARPIECE_ROUTE: &[(&str, &str)] = &[
    ("PRI_MI2S_RX Voice Mixer CS-Voice", "0"),
    ("LPI_MI2S_RX_0 Voice Mixer CS-Voice", "1"),
    ("Digital RX1 MIX1 INP1", "RX1"),
    ("EAR_S", "Switch"),
];
const SDM_SPEAKER_ROUTE: &[(&str, &str)] = &[
    ("EAR_S", "ZERO"),
    ("LPI_MI2S_RX_0 Voice Mixer CS-Voice", "0"),
    ("PRI_MI2S_RX Voice Mixer CS-Voice", "1"),
    ("Speaker Volume", "6"),
    ("Digital Volume", "96"),
];
const SDM_STOP: &[(&str, &str)] = &[
    ("EAR_S", "ZERO"),
    ("PRI_MI2S_RX Voice Mixer CS-Voice", "0"),
    ("LPI_MI2S_RX_0 Voice Mixer CS-Voice", "0"),
    ("CS-Voice Capture Mixer LPI_MI2S_TX_3", "0"),
    ("PRI_MI2S_RX Audio Mixer MultiMedia1", "1"),
];

/// True only when both SDM660 LPI_MI2S CS-Voice mixer controls are present.
pub fn has_sdm660_voice_controls(scontrols: &str) -> bool {
    scontrols.contains("LPI_MI2S_RX_0 Voice Mixer CS-Voice")
        && scontrols.contains("CS-Voice Capture Mixer LPI_MI2S_TX_3")
}

fn is_sdm_voice(card: u32) -> bool {
    Command::new("amixer")
        .args(["-c", &card.to_string(), "scontrols"])
        .output()
        .map(|o| has_sdm660_voice_controls(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or(false)
}

/// Card and device of the CS-Voice front end, from /proc/asound/pcm
/// ("00-04: CS-Voice (*) :  : playback 1 : capture 1")
pub fn voice_pcm(list: &str) -> Option<(u32, u32)> {
    let line = list.lines().find(|l| l.contains("CS-Voice"))?;
    let (c, d) = line.split(':').next()?.trim().split_once('-')?;
    Some((c.parse().ok()?, d.parse().ok()?))
}

fn cset(card: u32, list: &[(&str, &str)]) {
    // one amixer for the whole list (stdin batch), so a route change is quick
    let mut script = String::new();
    for (name, val) in list {
        script.push_str(&format!("cset name='{name}' {val}\n"));
    }
    if let Ok(mut child) = Command::new("amixer")
        .args(["-q", "-c", &card.to_string(), "-s"])
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let _ = stdin.write_all(script.as_bytes());
        }
        let _ = child.wait();
    }
}

fn pcm() -> Option<(u32, u32)> {
    voice_pcm(&std::fs::read_to_string("/proc/asound/pcm").ok()?)
}

/// The Lumia 950 XL: a service of its own knows the paths of its sound card,
/// moves calls to a headset and holds the call streams. It reads commands.
const SERVICE: &str = "/run/cityman-sound";

#[cfg(not(unix))]
fn service(_cmd: &str) -> bool {
    false
}

#[cfg(unix)]
fn service(cmd: &str) -> bool {
    use std::io::Write;
    use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
    if !std::fs::metadata(SERVICE).is_ok_and(|m| m.file_type().is_fifo()) {
        return false;
    }
    // without a reader the open fails at once and does not wait for one
    std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(0o4000 /* O_NONBLOCK */)
        .open(SERVICE)
        .and_then(|mut f| f.write_all(format!("{cmd}\n").as_bytes()))
        .is_ok()
}

fn out_name(speaker: bool) -> &'static str {
    if speaker { "speaker" } else { "earpiece" }
}

/// Loudness of the call, 0..1: true when this phone sets it apart from the
/// volume of music
pub fn volume(v: f32) -> bool {
    service(&format!("volume {}", volume_step(v)))
}

/// The six steps of the DSP, 0 is the loudest
fn volume_step(v: f32) -> u8 {
    5 - (v.clamp(0.0, 1.0) * 5.0).round() as u8
}

/// Call audio on, through the earpiece or the loudspeaker. Safe to call again.
pub fn start(speaker: bool) {
    if service(&format!("call {}", out_name(speaker))) {
        return;
    }
    let Some((card, dev)) = pcm() else { return };
    let mut h = HOLDER.lock().unwrap();
    if let Some(c) = h.as_mut() {
        if matches!(c.try_wait(), Ok(None)) {
            drop(h);
            route(speaker);
            return;
        }
    }
    if is_sdm_voice(card) {
        cset(card, SDM_COMMON);
        cset(card, if speaker { SDM_SPEAKER_ROUTE } else { SDM_EARPIECE_ROUTE });
    } else {
        cset(card, COMMON);
        cset(card, MIC_ON);
        cset(card, if speaker { EARPIECE_OFF } else { SPEAKER_OFF });
        cset(card, if speaker { SPEAKER_ON } else { EARPIECE_ON });
    }
    let bin = if std::path::Path::new("/usr/libexec/cheip/voice-hold").exists() {
        "/usr/libexec/cheip/voice-hold"
    } else {
        "/usr/libexec/cheip-voice"
    };
    *h = Command::new(bin).arg(format!("hw:{card},{dev}")).spawn().ok();
}

/// Earpiece or loudspeaker during the call
pub fn route(speaker: bool) {
    if service(&format!("route {}", out_name(speaker))) {
        return;
    }
    let Some((card, _)) = pcm() else { return };
    if is_sdm_voice(card) {
        cset(card, if speaker { SDM_SPEAKER_ROUTE } else { SDM_EARPIECE_ROUTE });
    } else if speaker {
        cset(card, EARPIECE_OFF);
        cset(card, SPEAKER_ON);
    } else {
        cset(card, SPEAKER_OFF);
        cset(card, EARPIECE_ON);
    }
}

pub fn mute(on: bool) {
    if service(if on { "mute on" } else { "mute off" }) {
        return;
    }
    let Some((card, _)) = pcm() else { return };
    if is_sdm_voice(card) {
        cset(card, if on { SDM_MIC_OFF } else { SDM_MIC_ON });
    } else {
        cset(card, if on { MIC_OFF } else { MIC_ON });
    }
}

pub fn stop() {
    if service("call off") {
        return;
    }
    if let Some(mut c) = HOLDER.lock().unwrap().take() {
        let _ = c.kill();
        let _ = c.wait();
    }
    let Some((card, _)) = pcm() else { return };
    if is_sdm_voice(card) {
        cset(card, SDM_STOP);
    } else {
        cset(card, STOP);
        cset(card, EARPIECE_OFF);
        cset(card, SPEAKER_OFF);
        cset(card, MIC_OFF);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_volume_steps() {
        assert_eq!([0.0, 0.2, 0.5, 0.8, 1.0, 7.0].map(volume_step), [5, 4, 2, 1, 0, 0]);
    }

    #[test]
    fn finds_voice_pcm() {
        let l = "00-00: MultiMedia1 (*) :  : playback 1\n00-01: MultiMedia2 (*) :  : capture 1\n00-04: CS-Voice (*) :  : playback 1 : capture 1\n";
        assert_eq!(voice_pcm(l), Some((0, 4)));
        assert_eq!(voice_pcm("00-00: MultiMedia1 (*) :  : playback 1\n"), None);
    }

    #[test]
    fn detects_sdm660_voice_controls_only_when_both_exist() {
        let sdm = "Simple mixer control 'LPI_MI2S_RX_0 Voice Mixer CS-Voice',0\nSimple mixer control 'CS-Voice Capture Mixer LPI_MI2S_TX_3',0\n";
        let lumia = "Simple mixer control 'SLIMBUS_0_RX Voice Mixer CS-Voice',0\nSimple mixer control 'CS-Voice Capture Mixer SLIMBUS_0_TX',0\n";
        let partial = "Simple mixer control 'LPI_MI2S_RX_0 Voice Mixer CS-Voice',0\n";
        assert!(has_sdm660_voice_controls(sdm));
        assert!(!has_sdm660_voice_controls(lumia));
        assert!(!has_sdm660_voice_controls(partial));
    }
}
