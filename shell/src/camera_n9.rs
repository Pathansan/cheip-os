//! The Nokia N9's cameras. No libcamera on its OMAP3 ISP: the helper
//! `n9-cam` (nokia-n9-linux, tools/n9-cam) sets the ISP up, runs exposure,
//! colour and focus, and writes finished frames to a pipe, already turned.

use crate::camera::CamInfo;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};

const HELPER: &str = "/usr/local/sbin/n9-camera";

pub fn list() -> Vec<CamInfo> {
    if !crate::ctl_rotate::n9() || !Path::new(HELPER).exists() {
        return Vec::new();
    }
    // the sensors lie on their sides in the phone
    let turned = |file: &str, or: u32| std::fs::read_to_string(file).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(or) % 360;
    let mut v = vec![CamInfo { id: "n9".into(), front: false, rotation: turned("/etc/n9/camera-rotation", 90), model: "imx125".into(), max: (3264, 2448) }];
    // the one over the screen needs drivers of its own (nokia-n9-linux, patches/camera)
    if Path::new("/etc/n9/front-camera").exists() {
        v.push(CamInfo { id: "n9-front".into(), front: true, rotation: turned("/etc/n9/front-camera", 270), model: "tcm8500md".into(), max: (640, 480) });
    }
    v
}

fn spawn(front: bool, args: &[String]) -> Result<Child, String> {
    // stderr to a file of its own: why it stopped
    let err = std::fs::File::create("/run/n9-cam.log").map(Stdio::from).unwrap_or_else(|_| Stdio::null());
    Command::new(HELPER).args(front.then_some("-f")).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(err).spawn().map_err(|e| e.to_string())
}

fn why() -> String {
    std::fs::read_to_string("/run/n9-cam.log").ok().and_then(|t| t.lines().last().map(|l| l.trim_start_matches("n9-cam: ").to_string())).unwrap_or_default()
}

/// One frame: width, height, bytes per pixel, pixels
fn frame(r: &mut impl Read) -> Option<(u32, u32, u32, Vec<u8>)> {
    let mut h = [0u8; 16];
    r.read_exact(&mut h).ok()?;
    let n = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
    let (w, hh, bpp) = (n(4), n(8), n(12));
    if &h[..4] != b"N9CM" || w > 4096 || hh > 4096 || !(3..=4).contains(&bpp) {
        return None;
    }
    let len = (w * hh * bpp) as usize;
    let mut d = Vec::with_capacity(len);
    (r.take(len as u64).read_to_end(&mut d).ok()? == len).then_some((w, hh, bpp, d))
}

fn end(child: &mut Child) {
    // it stops the sensor itself: a kill in the middle would leave that to
    // the kernel, so only after it had its time
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    for _ in 0..150 {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// The running preview
pub struct Run {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    error: Arc<Mutex<Option<String>>>,
}

impl Run {
    pub fn start<F>(front: bool, rot: u32, on_frame: F) -> Result<Self, String>
    where
        F: Fn(u32, u32, Vec<u8>) + Send + Sync + 'static,
    {
        let mut child = spawn(front, &["preview".into(), rot.to_string()])?;
        let mut out = child.stdout.take().ok_or("no pipe")?;
        let stdin = child.stdin.take();
        let error = Arc::new(Mutex::new(None));
        let e2 = error.clone();
        std::thread::spawn(move || {
            while let Some((w, h, _, d)) = frame(&mut out) {
                on_frame(w, h, d);
            }
            *e2.lock().unwrap_or_else(|e| e.into_inner()) = Some(why());
        });
        Ok(Run { child: Some(child), stdin, error })
    }

    pub fn focus(&mut self) {
        if let Some(i) = self.stdin.as_mut() {
            let _ = i.write_all(b"focus\n");
        }
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stdin.take();
        if let Some(mut c) = self.child.take() {
            // not on the interface thread. What starts next waits for this
            // one: the helper takes a lock
            std::thread::spawn(move || end(&mut c));
        }
    }
}

/// One full-size picture, turned, as a JPEG at `dst`; gives back a small copy.
/// The helper writes the file: its NEON encoder needs a fraction of the time
/// of the one here, and 24 MB need not come through a pipe
pub fn photo(front: bool, rot: u32, wide: bool, dst: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let mut child = spawn(front, &["still".into(), rot.to_string(), (wide as u8).to_string(), dst.to_string_lossy().into_owned()])?;
    let mut out = child.stdout.take().ok_or("no pipe")?;
    let got = frame(&mut out);
    drop(out);
    end(&mut child);
    let (w, h, _, d) = got.filter(|f| f.2 == 4).ok_or_else(why)?;
    Ok((w, h, d))
}

/// A photo for the screen, a quarter of its size: decoding all 8 MP here took seconds
pub fn show(p: &Path) -> Option<(u32, u32, Vec<u8>)> {
    if !Path::new(HELPER).exists() || p.extension()? != "jpg" {
        return None;
    }
    let mut child = Command::new("/usr/local/bin/n9-cam").arg("show").arg(p).arg("800").stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let got = child.stdout.take().and_then(|mut o| frame(&mut o));
    let _ = child.wait();
    got.filter(|f| f.2 == 4).map(|(w, h, _, d)| (w, h, d))
}
