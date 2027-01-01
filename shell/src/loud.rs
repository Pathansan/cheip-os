//! The level of a microphone in recordings. The phones hand over what the
//! microphone gives: speech from close by came to a tenth of the usual level
//! on the Lumia 950 XL. It is turned up here while it is quiet, at once down
//! when something loud comes, and a silent room stays silent.

/// The level speech is brought to (root mean square of 16-bit samples)
const WANTED: f32 = 3200.0;
/// Turned up 24 times (28 dB) at most
const MOST: f32 = 24.0;
/// Below this there is only the noise of the room: the level stays as it is
const SILENCE: f32 = 25.0;
/// No sample goes past this
const CEILING: f32 = 29_000.0;
/// 10 ms at 48 kHz
const BLOCK: usize = 480;

pub struct Loud {
    gain: f32,
    /// How loud the sounds of the last seconds were
    level: f32,
}

impl Default for Loud {
    fn default() -> Self {
        Loud { gain: 8.0, level: WANTED / 8.0 }
    }
}

impl Loud {
    /// One channel of samples, changed in place
    pub fn run(&mut self, samples: &mut [i16]) {
        for block in samples.chunks_mut(BLOCK) {
            let n = block.len() as f32;
            let rms = (block.iter().map(|&s| (s as f32).powi(2)).sum::<f32>() / n).sqrt();
            let peak = block.iter().map(|&s| (s as f32).abs()).fold(1.0, f32::max);
            let part = n / BLOCK as f32;
            if rms > SILENCE {
                // up within 50 ms, down over 3 s: the pauses between words count little
                self.level += (rms - self.level) * part * if rms > self.level { 0.2 } else { 0.0033 };
            }
            let wanted = (WANTED / self.level.max(1.0)).clamp(1.0, MOST);
            let from = self.gain;
            let mut to = from + (wanted - from) * part * if wanted < from { 0.2 } else { 0.02 };
            // a bang does not wait for that
            to = to.min((CEILING / peak).max(1.0));
            for (i, s) in block.iter_mut().enumerate() {
                let gain = (from + (to - from) * (i as f32 + 1.0) / n).min((CEILING / peak).max(1.0));
                *s = (*s as f32 * gain).clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            }
            self.gain = to;
        }
    }

    /// The same on the bytes of a buffer (16 bits, the phone's byte order)
    pub fn run_bytes(&mut self, bytes: &mut [u8]) {
        let mut samples: Vec<i16> = bytes.chunks_exact(2).map(|b| i16::from_ne_bytes([b[0], b[1]])).collect();
        self.run(&mut samples);
        for (b, s) in bytes.chunks_exact_mut(2).zip(samples) {
            b.copy_from_slice(&s.to_ne_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rms: f32, seconds: f32) -> Vec<i16> {
        (0..(48_000.0 * seconds) as usize).map(|i| (rms * 1.414 * (i as f32 * 0.0576).sin()) as i16).collect()
    }
    fn rms(s: &[i16]) -> f32 {
        (s.iter().map(|&x| (x as f32).powi(2)).sum::<f32>() / s.len() as f32).sqrt()
    }
    /// The last second of `s` after the recorder took it in buffers of `size`
    fn after(loud: &mut Loud, mut s: Vec<i16>, size: usize) -> f32 {
        s.chunks_mut(size).for_each(|b| loud.run(b));
        rms(&s[s.len() - 48_000..])
    }

    #[test]
    fn quiet_speech_gets_louder() {
        for size in [480, 441, 960, 4096] {
            let out = after(&mut Loud::default(), tone(250.0, 6.0), size);
            assert!((2600.0..3600.0).contains(&out), "{size}: {out}");
        }
    }

    #[test]
    fn what_is_loud_stays_as_it_is() {
        let out = after(&mut Loud::default(), tone(8000.0, 3.0), 960);
        assert!((7900.0..8100.0).contains(&out), "{out}");
    }

    #[test]
    fn a_silent_room_stays_silent() {
        let out = after(&mut Loud::default(), tone(5.0, 20.0), 960);
        assert!(out < 60.0, "{out}");
    }

    #[test]
    fn a_bang_is_not_clipped() {
        let mut loud = Loud::default();
        after(&mut loud, tone(120.0, 8.0), 960);
        let mut bang = tone(12_000.0, 0.5);
        bang.chunks_mut(960).for_each(|b| loud.run(b));
        let top = bang.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(top <= 29_001, "{top}");
    }

    #[test]
    fn bytes_as_samples() {
        let mut a = tone(300.0, 0.3);
        let mut b: Vec<u8> = a.iter().flat_map(|s| s.to_ne_bytes()).collect();
        Loud::default().run(&mut a);
        Loud::default().run_bytes(&mut b);
        assert_eq!(b, a.iter().flat_map(|s| s.to_ne_bytes()).collect::<Vec<_>>());
    }
}
