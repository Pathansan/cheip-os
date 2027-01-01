//! Camera: libcamera through GStreamer (libcamerasrc). The phone's sensors
//! come from the device tree (each one says where it faces and how it is
//! turned on the board), the picture is turned upright here before it goes
//! to the interface, to the photo or to the video file.
//!
//! Preview: 1280x960 frames, turned, to an appsink in RGBA.
//! Photo: the preview stops, the camera runs once more at the sensor's full
//! size for a few frames (the exposure settles), the last one is saved as
//! JPEG in ~/Pictures.
//! Video: the same preview with a second branch to H.264 + AAC in MP4, in
//! ~/Videos.
//!
//! A camera with its own ISP that libcamera has no pipeline for (the
//! Galaxy S4's m10mo gives finished NV21 frames on a plain capture node) is
//! read with v4l2src instead: the device names that node in its shell.env
//! with CHEIP_CAMERA_DEV, for its rear camera (and CHEIP_CAMERA_ROTATE,
//! degrees clockwise, when its frames do not come the way the device tree
//! rotation says). CHEIP_CAMERA_TURN=90, 180 or 270 turns the pictures of
//! every camera that much more, clockwise.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Current digital zoom percentage (100 = 1x, 200 = 2x, 400 = 4x)
static ZOOM_PCT: AtomicU32 = AtomicU32::new(100);

pub fn set_zoom(pct: u32) {
    ZOOM_PCT.store(pct.clamp(100, 400), Ordering::Relaxed);
}

pub fn zoom() -> u32 {
    ZOOM_PCT.load(Ordering::Relaxed)
}

/// Center-crop RGBA buffer by `zoom_pct` percent (>= 100) for crisp digital zoom
pub fn apply_zoom_rgba(w: u32, h: u32, rgba: Vec<u8>, zoom_pct: u32) -> (u32, u32, Vec<u8>) {
    if zoom_pct <= 100 || w < 8 || h < 8 {
        return (w, h, rgba);
    }
    let nw = ((w * 100 / zoom_pct) & !1).max(2);
    let nh = ((h * 100 / zoom_pct) & !1).max(2);
    if nw >= w || nh >= h {
        return (w, h, rgba);
    }
    let x0 = ((w - nw) / 2) as usize;
    let y0 = ((h - nh) / 2) as usize;
    let src_stride = w as usize * 4;
    let dst_stride = nw as usize * 4;
    let mut out = vec![0u8; dst_stride * nh as usize];
    for y in 0..nh as usize {
        let s = (y0 + y) * src_stride + x0 * 4;
        let d = y * dst_stride;
        if let Some(slice) = rgba.get(s..s + dst_stride) {
            out[d..d + dst_stride].copy_from_slice(slice);
        }
    }
    (nw, nh, out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct CamInfo {
    /// libcamera's camera id: the sensor's device tree path
    pub id: String,
    pub front: bool,
    /// Degrees clockwise the picture needs to stand upright on the phone
    pub rotation: u32,
    /// "imx363", "s5k3m3"... from the compatible
    pub model: String,
    /// Largest frame the sensor gives (0 when unknown)
    pub max: (u32, u32),
    /// A V4L2 capture node read directly, without libcamera (CHEIP_CAMERA_DEV)
    pub dev: Option<String>,
}

impl CamInfo {
    /// Rear lenses by what they are, as a zoom label
    pub fn lens_label(&self) -> &'static str {
        match self.model.as_str() {
            "s5k3m3" => "0.5×",
            _ => "1×",
        }
    }
    /// The chip's own image processor makes the pictures of these two (Lumia
    /// 950 XL, camss pipeline of libcamera): NV12 only, in widths of 16, and
    /// the lens focuses by itself
    pub fn isp(&self) -> bool {
        self.dev.is_none() && matches!(self.model.as_str(), "imx230" | "vs6955")
    }
    /// Megapixels of a photo
    pub fn mp(&self) -> u32 {
        ((self.max.0 as u64 * self.max.1 as u64 + 500_000) / 1_000_000) as u32
    }
}

/// Sensors from the V4L2 subdevices that carry a device tree "orientation"
/// (the camera sensors; the camss blocks have none). Rear first, the main
/// lens before the others.
pub fn list() -> Vec<CamInfo> {
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir("/sys/class/video4linux") else { return out };
    for e in dir.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with("v4l-subdev") {
            continue;
        }
        let Ok(node) = std::fs::canonicalize(e.path().join("device/of_node")) else { continue };
        let Some(orient) = read_u32(&node.join("orientation")) else { continue };
        let node_s = node.to_string_lossy().to_string();
        let Some(i) = node_s.find("/devicetree/base/") else { continue };
        let id = format!("/base/{}", &node_s[i + "/devicetree/base/".len()..]);
        let model = std::fs::read(node.join("compatible"))
            .ok()
            .and_then(|c| c.split(|b| *b == 0).next().map(|s| String::from_utf8_lossy(s).to_string()))
            .map(|c| c.rsplit(',').next().unwrap_or("").to_string())
            .unwrap_or_default();
        let max = max_size(&Path::new("/dev").join(&name)).unwrap_or((0, 0));
        push_cam(
            &mut out,
            CamInfo {
                id,
                front: orient == 0,
                rotation: read_u32(&node.join("rotation")).unwrap_or(0) % 360,
                model,
                max,
                dev: None,
            },
        );
    }
    // Where the pictures of every camera come out turned (#265: the device
    // tree's degrees are counter-clockwise, and some ports already make up for
    // it in their own), the device's shell.env adds the degrees missing
    if let Some(t) = std::env::var("CHEIP_CAMERA_TURN").ok().and_then(|v| v.trim().parse::<u32>().ok()) {
        for c in &mut out {
            c.rotation = turned(c.rotation, t);
        }
    }
    let rank = |c: &CamInfo| (c.front, c.lens_label() != "1×", c.id.clone());
    out.sort_by_key(rank);
    if let Some(dev) = std::env::var("CHEIP_CAMERA_DEV").ok().filter(|d| !d.is_empty() && Path::new(d).exists()) {
        if let Some(c) = out.iter_mut().find(|c| !c.front) {
            c.dev = Some(dev);
            // the module's ISP may already turn the frames: then the device
            // tree rotation (calibrated for libcamera) is off, and the device
            // gives the right one, degrees clockwise
            if let Some(r) = std::env::var("CHEIP_CAMERA_ROTATE").ok().and_then(|v| v.trim().parse::<u32>().ok()) {
                c.rotation = r % 360 / 90 * 90;
            }
        }
    }
    out
}

/// Multi-subdev sensors (e.g. SMIA++/CCS registering pixel_array, binner and
/// scaler) share one device tree node: collapse them to a single entry and keep
/// the largest reported frame size.
fn push_cam(out: &mut Vec<CamInfo>, cam: CamInfo) {
    if let Some(existing) = out.iter_mut().find(|c| c.id == cam.id) {
        if cam.max.0 as u64 * cam.max.1 as u64 > existing.max.0 as u64 * existing.max.1 as u64 {
            existing.max = cam.max;
        }
        return;
    }
    out.push(cam);
}

/// Degrees clockwise, plus a quarter, half or three quarter turn
fn turned(rotation: u32, by: u32) -> u32 {
    (rotation + by % 360 / 90 * 90) % 360
}

/// A big-endian u32 device tree property
fn read_u32(p: &Path) -> Option<u32> {
    let b = std::fs::read(p).ok()?;
    Some(u32::from_be_bytes(b.get(..4)?.try_into().ok()?))
}

/// The largest frame size the sensor lists on its pad 0
#[cfg(feature = "native")]
fn max_size(dev: &Path) -> Option<(u32, u32)> {
    use std::os::fd::AsRawFd;
    #[repr(C)]
    #[derive(Default)]
    struct CodeEnum {
        index: u32,
        pad: u32,
        code: u32,
        which: u32,
        flags: u32,
        stream: u32,
        reserved: [u32; 6],
    }
    #[repr(C)]
    #[derive(Default)]
    struct SizeEnum {
        index: u32,
        pad: u32,
        code: u32,
        min_width: u32,
        max_width: u32,
        min_height: u32,
        max_height: u32,
        which: u32,
        stream: u32,
        reserved: [u32; 7],
    }
    #[repr(C)]
    #[derive(Default)]
    #[allow(dead_code)]
    struct SubdevSelection {
        which: u32,
        pad: u32,
        target: u32,
        flags: u32,
        left: i32,
        top: i32,
        width: u32,
        height: u32,
        stream: u32,
        reserved: [u32; 7],
    }
    // _IOWR('V', 2, struct v4l2_subdev_mbus_code_enum),
    // _IOWR('V', 74, struct v4l2_subdev_frame_size_enum),
    // _IOWR('V', 61, struct v4l2_subdev_selection)
    const ENUM_CODE: u32 = (3 << 30) | ((std::mem::size_of::<CodeEnum>() as u32) << 16) | (0x56 << 8) | 2;
    const ENUM_SIZE: u32 = (3 << 30) | ((std::mem::size_of::<SizeEnum>() as u32) << 16) | (0x56 << 8) | 74;
    const G_SELECTION: u32 = (3 << 30) | ((std::mem::size_of::<SubdevSelection>() as u32) << 16) | (0x56 << 8) | 61;
    const WHICH_ACTIVE: u32 = 1;
    const SEL_TGT_CROP_BOUNDS: u32 = 0x0002;
    const SEL_TGT_NATIVE_SIZE: u32 = 0x0003;
    let f = std::fs::File::open(dev).ok()?;
    let mut best = (0u32, 0u32);
    for ci in 0..16 {
        let mut c = CodeEnum { index: ci, which: WHICH_ACTIVE, ..Default::default() };
        // SAFETY: the struct matches the kernel's layout for this ioctl
        if unsafe { libc::ioctl(f.as_raw_fd(), ENUM_CODE as _, &mut c) } != 0 {
            break;
        }
        for si in 0..16 {
            let mut s = SizeEnum { index: si, code: c.code, which: WHICH_ACTIVE, ..Default::default() };
            // SAFETY: as above
            if unsafe { libc::ioctl(f.as_raw_fd(), ENUM_SIZE as _, &mut s) } != 0 {
                break;
            }
            if s.max_width as u64 * s.max_height as u64 > best.0 as u64 * best.1 as u64 {
                best = (s.max_width, s.max_height);
            }
        }
    }
    if best.0 == 0 {
        // SMIA++/CCS sensors advertise full resolution via subdev selection
        // rather than ENUM_FRAME_SIZE.
        for target in [SEL_TGT_NATIVE_SIZE, SEL_TGT_CROP_BOUNDS] {
            let mut sel = SubdevSelection { which: WHICH_ACTIVE, pad: 0, target, ..Default::default() };
            // SAFETY: the struct matches struct v4l2_subdev_selection
            if unsafe { libc::ioctl(f.as_raw_fd(), G_SELECTION as _, &mut sel) } == 0
                && sel.width as u64 * sel.height as u64 > best.0 as u64 * best.1 as u64
            {
                best = (sel.width, sel.height);
            }
        }
    }
    (best.0 > 0).then_some(best)
}

#[cfg(not(feature = "native"))]
fn max_size(_dev: &Path) -> Option<(u32, u32)> {
    None
}

/// videoflip method for `deg` clockwise, then a left-right mirror
pub fn flip_method(deg: u32, mirror: bool) -> &'static str {
    match (deg % 360, mirror) {
        (0, false) => "none",
        (90, false) => "clockwise",
        (180, false) => "rotate-180",
        (270, false) => "counterclockwise",
        (0, true) => "horizontal-flip",
        (90, true) => "upper-left-diagonal",
        (180, true) => "vertical-flip",
        _ => "upper-right-diagonal",
    }
}

/// Turn an RGBA frame `deg` clockwise, then mirror it left-right if asked.
/// In small squares: a quarter turn that walks whole lines misses the cache
/// at every pixel, and on a slow CPU that alone held the preview at 4 fps.
pub fn turn(w: u32, h: u32, rgba: Vec<u8>, deg: u32, mirror: bool) -> (u32, u32, Vec<u8>) {
    let deg = deg % 360;
    let (sw, sh) = (w as usize, h as usize);
    if (deg == 0 && !mirror) || sw == 0 || sh == 0 || rgba.len() != sw * sh * 4 {
        return (w, h, rgba);
    }
    let (dw, dh) = if deg == 90 || deg == 270 { (sh, sw) } else { (sw, sh) };
    // the source pixel of the top left corner, and the steps from there to
    // the next one on the right and to the one below
    let (iw, ih) = (sw as isize, sh as isize);
    let (mut first, mut right, down) = match deg {
        90 => ((ih - 1) * iw, -iw, 1),
        180 => (ih * iw - 1, -1, -iw),
        270 => (iw - 1, iw, -1),
        _ => (0, 1, iw),
    };
    if mirror {
        first += right * (dw as isize - 1);
        right = -right;
    }
    let mut out = vec![0u8; rgba.len()];
    const B: usize = 16;
    for by in (0..dh).step_by(B) {
        for bx in (0..dw).step_by(B) {
            let ex = (bx + B).min(dw);
            for y in by..(by + B).min(dh) {
                let mut from = first + right * bx as isize + down * y as isize;
                for px in out[(y * dw + bx) * 4..(y * dw + ex) * 4].chunks_exact_mut(4) {
                    let i = from as usize * 4;
                    px.copy_from_slice(&rgba[i..i + 4]);
                    from += right;
                }
            }
        }
    }
    (dw as u32, dh as u32, out)
}

/// Where a point of the picture on the screen lies in the sensor's own frame.
/// Both count 0 to 1 across and down; the picture was turned `deg` clockwise,
/// mirrored and then zoomed (see `turn` and `apply_zoom_rgba`).
pub fn on_sensor(x: f32, y: f32, deg: u32, mirror: bool, zoom_pct: u32) -> (f32, f32) {
    let z = 100.0 / zoom_pct.max(100) as f32;
    let (x, y) = (0.5 + (x - 0.5) * z, 0.5 + (y - 0.5) * z);
    let x = if mirror { 1.0 - x } else { x };
    let (u, v) = match deg % 360 {
        90 => (y, 1.0 - x),
        180 => (1.0 - x, 1.0 - y),
        270 => (1.0 - y, x),
        _ => (x, y),
    };
    (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0))
}

/// The part of a `w` x `h` sensor to focus on around a point of it: a fifth of
/// the picture each way, less when zoomed in. `odd` makes it a little wider: the
/// camera looks again only when the area changes, and a second tap on the same
/// place asks for just that.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
fn focus_area(at: (f32, f32), w: u32, h: u32, zoom_pct: u32, odd: bool) -> [i32; 4] {
    let z = 5.0 * zoom_pct.clamp(100, 200) as f32 / 100.0;
    let aw = (w as f32 / z) as i32 + if odd { 64 } else { 0 };
    let ah = (h as f32 / z) as i32;
    let x = ((at.0 * w as f32) as i32 - aw / 2).clamp(0, (w as i32 - aw).max(0));
    let y = ((at.1 * h as f32) as i32 - ah / 2).clamp(0, (h as i32 - ah).max(0));
    [x, y, aw, ah]
}

/// What a digital zoom leaves out of a frame: left and right, above and below
#[cfg_attr(not(feature = "native"), allow(dead_code))]
fn zoom_cut(w: u32, h: u32, zoom_pct: u32) -> (u32, u32) {
    let z = zoom_pct.max(100);
    ((w - w * 100 / z) / 2 & !1, (h - h * 100 / z) / 2 & !1)
}

/// ~/Pictures/IMG_20261207_153012.jpg (a _2, _3... when taken in the same second)
pub fn new_path(dir: &str, prefix: &str, ext: &str) -> PathBuf {
    let d = crate::files::home().join(dir);
    let _ = std::fs::create_dir_all(&d);
    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();
    let mut p = d.join(format!("{prefix}_{stamp}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = d.join(format!("{prefix}_{stamp}_{n}.{ext}"));
        n += 1;
    }
    p
}

/// The newest photo or video the camera saved, for the thumbnail
pub fn latest() -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for (dir, pre) in [("Pictures", "IMG_"), ("Videos", "VID_")] {
        let Ok(rd) = std::fs::read_dir(crate::files::home().join(dir)) else { continue };
        for e in rd.flatten() {
            if !e.file_name().to_string_lossy().starts_with(pre) {
                continue;
            }
            let Ok(t) = e.metadata().and_then(|m| m.modified()) else { continue };
            if best.as_ref().is_none_or(|(bt, _)| t > *bt) {
                best = Some((t, e.path()));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// The torch/flash LED (white:flash on the G8X), with its top brightness
pub fn torch_led() -> Option<(PathBuf, u32)> {
    let rd = std::fs::read_dir("/sys/class/leds").ok()?;
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_lowercase();
        if n.contains("flash") || n.contains("torch") {
            let max = std::fs::read_to_string(e.path().join("max_brightness")).ok()?.trim().parse().ok()?;
            return Some((e.path(), max));
        }
    }
    None
}

pub fn set_torch(on: bool) {
    if let Some((p, max)) = torch_led() {
        let _ = std::fs::write(p.join("brightness"), if on { max.to_string() } else { "0".into() });
    }
}

/// The brightness of the last frames no longer moves. The software ISP looks
/// at one frame in four, so it takes more than four to be sure.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
fn steady(seen: &[f32]) -> bool {
    let Some(last) = seen.len().checked_sub(6).map(|i| &seen[i..]) else { return false };
    let hi = last.iter().cloned().fold(f32::MIN, f32::max);
    let lo = last.iter().cloned().fold(f32::MAX, f32::min);
    hi - lo <= 1.0 + hi * 0.03
}

/// The middle of a frame at 16:9 (the sensor gives 4:3): the long side
/// stays, the short one is cut
pub fn crop_16_9(w: u32, h: u32, rgba: Vec<u8>) -> (u32, u32, Vec<u8>) {
    let Some(img) = image::RgbaImage::from_raw(w, h, rgba.clone()) else { return (w, h, rgba) };
    let (nw, nh) = if w >= h { (w, (w * 9 / 16).min(h)) } else { ((h * 9 / 16).min(w), h) };
    if nw == w && nh == h {
        return (w, h, rgba);
    }
    let cut = image::imageops::crop_imm(&img, (w - nw) / 2, (h - nh) / 2, nw, nh).to_image();
    (nw, nh, cut.into_raw())
}

/// Lines to leave out above and below a frame for 16:9, an even number
#[cfg_attr(not(feature = "native"), allow(dead_code))]
fn cut_16_9(w: u32, h: u32) -> u32 {
    h.saturating_sub(w * 9 / 16) / 2 & !1
}

/// A small RGBA copy, 160 pixels wide, of a full range NV12 frame less `top`
/// lines above and below and `left` columns on each side
#[cfg_attr(not(feature = "native"), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn small_nv12(w: usize, h: usize, left: usize, top: usize, y: &[u8], sy: usize, uv: &[u8], suv: usize) -> Option<(u32, u32, Vec<u8>)> {
    let h = h.checked_sub(2 * top).filter(|h| *h > 0)?;
    let w = w.checked_sub(2 * left).filter(|w| *w > 0)?;
    let tw = w.min(160);
    let th = (h * tw / w.max(1)).max(1);
    let mut out = Vec::with_capacity(tw * th * 4);
    for j in 0..th {
        let line = top + (2 * j + 1) * h / (2 * th);
        for i in 0..tw {
            let x = left + (2 * i + 1) * w / (2 * tw);
            let l = *y.get(line * sy + x)? as f32;
            let c = line / 2 * suv + (x & !1);
            let (u, v) = (*uv.get(c)? as f32 - 128.0, *uv.get(c + 1)? as f32 - 128.0);
            for p in [l + 1.402 * v, l - 0.344 * u - 0.714 * v, l + 1.772 * u] {
                out.push(p.clamp(0.0, 255.0) as u8);
            }
            out.push(255);
        }
    }
    Some((tw as u32, th as u32, out))
}

/// Turn a captured RGBA frame upright and save it as JPEG; gives back a
/// small RGBA thumbnail of it
pub fn save_jpeg(w: u32, h: u32, rgba: Vec<u8>, rot: u32, dst: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let img = image::RgbaImage::from_raw(w, h, rgba).ok_or("bad frame")?;
    let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
    let rgb = match rot % 360 {
        90 => image::imageops::rotate90(&rgb),
        180 => image::imageops::rotate180(&rgb),
        270 => image::imageops::rotate270(&rgb),
        _ => rgb,
    };
    let tmp = dst.with_extension("part");
    let f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    let mut wr = std::io::BufWriter::new(f);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut wr, 92).encode_image(&rgb).map_err(|e| e.to_string())?;
    drop(wr);
    std::fs::rename(&tmp, dst).map_err(|e| e.to_string())?;
    let t = image::DynamicImage::ImageRgb8(rgb).thumbnail(160, 160).to_rgba8();
    Ok((t.width(), t.height(), t.into_raw()))
}

#[cfg(feature = "native")]
pub use real::{encoder, hardware_failed, louder, MIC_FORMAT, Preview, Rec, Shot, Still};

#[cfg(feature = "native")]
mod real {
    use super::{flip_method, turn, CamInfo};
    use crate::media;
    use gstreamer as gst;
    use gstreamer::prelude::*;
    use gstreamer_app as gst_app;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn make(name: &str) -> Result<gst::Element, String> {
        gst::ElementFactory::make(name).build().map_err(|_| format!("GStreamer element {name} missing"))
    }

    /// Full range with the matrix of BT.601 (sYCC): what the picture processor gives
    const FULL_RANGE: &str = "1:4:7:1";

    /// The processor's NV12 uses all levels from 0 to 255, but its source leaves
    /// that out of the format. Taken for a video's 16 to 235, dark parts went
    /// black, bright ones white and the colours came out too strong
    fn says_full_range(src: &gst::Element) {
        if let Some(pad) = src.static_pad("src") {
            full_range_pad(&pad);
        }
    }

    fn full_range_pad(pad: &gst::Pad) {
        pad.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM, |_, info| {
            let caps = match info.data.as_ref() {
                Some(gst::PadProbeData::Event(e)) => match e.view() {
                    gst::EventView::Caps(c) => c.caps_owned(),
                    _ => return gst::PadProbeReturn::Ok,
                },
                _ => return gst::PadProbeReturn::Ok,
            };
            let raw = caps.structure(0).is_some_and(|s| s.name() == "video/x-raw" && !s.has_field("colorimetry") && s.get::<&str>("format") == Ok("NV12"));
            if raw {
                let mut caps = caps;
                caps.make_mut().set("colorimetry", FULL_RANGE);
                info.data = Some(gst::PadProbeData::Event(gst::event::Caps::new(&caps)));
            }
            gst::PadProbeReturn::Ok
        });
    }

    fn source(cam: &CamInfo) -> Result<gst::Element, String> {
        if let Some(dev) = &cam.dev {
            // the ISP's own format, scaled and converted on all the cores
            // (one core does ~8 fps at 1440x1080 on a Krait)
            let desc = format!("v4l2src device={dev} ! videoscale n-threads=4 ! videoconvert n-threads=4");
            return gst::parse::bin_from_description(&desc, true).map(|b| b.upcast()).map_err(|e| format!("camera {dev}: {e}"));
        }
        let src = camera(cam)?;
        if cam.isp() {
            // NV12 in, RGBA out: the size asked for goes through to the camera
            says_full_range(&src);
            let bin = gst::Bin::new();
            let conv = make("videoconvert")?;
            conv.set_property("n-threads", 4u32);
            bin.add_many([&src, &conv]).map_err(|e| e.to_string())?;
            src.link(&conv).map_err(|e| e.to_string())?;
            let pad = conv.static_pad("src").ok_or("no pad")?;
            bin.add_pad(&gst::GhostPad::with_target(&pad).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            return Ok(bin.upcast());
        }
        Ok(src)
    }

    /// The full size a camera with the chip's image processor gives
    fn full_size(cam: &CamInfo) -> (u32, u32) {
        let (mw, mh) = if cam.max.0 > 0 { cam.max } else { (1280, 960) };
        // the front sensor says 2600 columns, its mode gives 2576
        (if cam.front { mw.min(2576) } else { mw } & !15, mh & !1)
    }

    /// The preview (RGBA) and beside it every frame at full size. A photo is
    /// then the newest of these: closing the camera, opening it again at full
    /// size and waiting for its light and focus took seconds.
    fn with_still(cam: &CamInfo) -> Result<(gst::Element, Option<gst_app::AppSink>), String> {
        let (w, h) = full_size(cam);
        let src = camera(cam)?;
        says_full_range(&src);
        let pad = src.request_pad_simple("src_%u").ok_or("one size only")?;
        pad.set_property_from_str("stream-role", "still-capture");
        full_range_pad(&pad);
        let conv = make("videoconvert")?;
        conv.set_property("n-threads", 4u32);
        let sink = gst_app::AppSink::builder()
            .caps(&gst::Caps::builder("video/x-raw").field("format", "NV12").field("width", w as i32).field("height", h as i32).build())
            .max_buffers(1)
            .drop(true)
            .sync(false)
            // one thread brings both sizes: a sink that waits for the start of
            // the other one stops it, and neither ever gets a picture
            .async_(false)
            .build();
        let bin = gst::Bin::new();
        bin.add_many([&src, &conv, sink.upcast_ref()]).map_err(|e| e.to_string())?;
        src.link(&conv).map_err(|e| e.to_string())?;
        let to = sink.static_pad("sink").ok_or("no pad")?;
        pad.link(&to).map_err(|e| e.to_string())?;
        let out = conv.static_pad("src").ok_or("no pad")?;
        bin.add_pad(&gst::GhostPad::with_target(&out).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        Ok((bin.upcast(), Some(sink)))
    }

    /// The name of the camera in its pipeline
    const CAMERA: &str = "camera";

    fn camera(cam: &CamInfo) -> Result<gst::Element, String> {
        let src = gst::ElementFactory::make("libcamerasrc").name(CAMERA).build().map_err(|_| "GStreamer element libcamerasrc missing".to_string())?;
        src.set_property("camera-name", &cam.id);
        Ok(src)
    }

    fn software_encoder() -> Result<gst::Element, String> {
        let enc = make("openh264enc")?;
        enc.set_property("bitrate", 6_000_000u32);
        enc.set_property_from_str("complexity", "low");
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()).min(4);
        if enc.find_property("multi-thread").is_some() {
            enc.set_property("multi-thread", cores as u32);
        }
        if enc.find_property("slice-mode").is_some() {
            enc.set_property_from_str("slice-mode", "auto");
        }
        if enc.find_property("usage-type").is_some() {
            enc.set_property_from_str("usage-type", "camera");
        }
        if enc.find_property("background-detection").is_some() {
            enc.set_property("background-detection", false);
        }
        if enc.find_property("adaptive-quantization").is_some() {
            enc.set_property("adaptive-quantization", false);
        }
        if enc.find_property("gop-size").is_some() {
            enc.set_property("gop-size", 30u32);
        }
        Ok(enc)
    }

    /// The video encoder of the chip gave an error: the software one from then on
    static HARDWARE_FAILED: AtomicBool = AtomicBool::new(false);

    /// 16 bits in the phone's byte order, what `louder` works on
    pub const MIC_FORMAT: &str = if cfg!(target_endian = "little") { "S16LE" } else { "S16BE" };

    /// What leaves `element`, one channel of MIC_FORMAT, at the level of a
    /// recording (loud.rs)
    pub fn louder(element: &gst::Element) {
        let level = std::sync::Mutex::new(crate::loud::Loud::default());
        let Some(pad) = element.static_pad("src") else { return };
        pad.add_probe(gst::PadProbeType::BUFFER, move |_, info| {
            if let Some(gst::PadProbeData::Buffer(b)) = info.data.as_mut() {
                if let (Ok(mut map), Ok(mut level)) = (b.make_mut().map_writable(), level.lock()) {
                    level.run_bytes(&mut map);
                }
            }
            gst::PadProbeReturn::Ok
        });
    }

    /// The best video encoder there is, and the format it wants
    pub fn encoder() -> Result<(gst::Element, &'static str), String> {
        match hardware_encoder() {
            Some(e) => Ok((e, "NV12")),
            None => Ok((software_encoder()?, "I420")),
        }
    }

    /// Whether `why` is the chip's encoder failing for the first time: the same
    /// recording is worth another try then, on the software encoder
    pub fn hardware_failed(why: &str) -> bool {
        why.contains("v4l2h264enc") && !HARDWARE_FAILED.swap(true, Ordering::Relaxed)
    }

    /// Venus of the Lumia 950 XL; the encoders of other chips are not tried yet
    fn hardware_encoder() -> Option<gst::Element> {
        let venus = std::fs::read_dir("/sys/class/video4linux").ok()?.flatten().any(|e| std::fs::read_to_string(e.path().join("name")).is_ok_and(|n| n.trim() == "qcom-venus-encoder"));
        if !venus || HARDWARE_FAILED.load(Ordering::Relaxed) {
            return None;
        }
        let enc = make("v4l2h264enc").ok()?;
        // Its firmware knows a fixed set of buffers and stops for good when it
        // meets another one. The MP4 writer keeps pieces for a while, and the
        // element would ask for more: it gets copies, the encoder its own back
        enc.static_pad("src")?.add_probe(gst::PadProbeType::BUFFER, |_, info| {
            if let Some(gst::PadProbeData::Buffer(b)) = info.data.as_mut() {
                if let Ok(copy) = b.copy_deep() {
                    *b = copy;
                }
            }
            gst::PadProbeReturn::Ok
        });
        // Its rate control drove the quality to the top on a quiet picture: QP 1
        // on a dark room, 30 to 40 Mbit/s for the 12 asked (950 XL). A floor
        // of 20 is still beyond what the eye tells apart: 3 Mbit/s there
        let mut ctl = gst::Structure::builder("controls").field("video_bitrate", 12_000_000i32).field("video_gop_size", 30i32);
        for floor in ["h264_minimum_qp_value", "h264_i_frame_minimum_qp_value", "h264_p_frame_minimum_qp_value"] {
            ctl = ctl.field(floor, 20i32);
        }
        enc.set_property("extra-controls", ctl.build());
        Some(enc)
    }

    fn rgba_caps(w: u32, h: u32) -> gst::Caps {
        gst::Caps::builder("video/x-raw").field("format", "RGBA").field("width", w as i32).field("height", h as i32).build()
    }

    fn appsink<F>(on_frame: F) -> gst_app::AppSink
    where
        F: Fn(u32, u32, Vec<u8>) + Send + Sync + 'static,
    {
        let sink = gst_app::AppSink::builder()
            .caps(&gst::Caps::builder("video/x-raw").field("format", "RGBA").build())
            .max_buffers(1)
            .drop(true)
            .sync(false)
            .build();
        sink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |s| {
                    let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    if let Some((w, h, data)) = media::sample_rgba(&sample) {
                        on_frame(w, h, data);
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        sink
    }

    /// The running camera: preview only, or preview and recording
    pub struct Preview {
        pipe: gst::Pipeline,
        pub recording: bool,
        started: Instant,
        /// The full-size pictures that come beside the preview
        still: Option<gst_app::AppSink>,
        /// A picture came
        seen: Arc<AtomicBool>,
        /// Areas to focus on asked for so far
        areas: AtomicU32,
    }

    /// The camera would not give two sizes at once: the preview alone from then on
    static ONE_SIZE: AtomicBool = AtomicBool::new(false);

    pub struct Rec<'a> {
        pub path: &'a Path,
        /// Degrees clockwise for the file
        pub rot: u32,
        pub audio: bool,
    }

    impl Preview {
        /// `rot` clockwise and `mirror` for the screen; with `rec`, the file
        /// gets its own turned (never mirrored) copy of the frames
        pub fn start<F>(cam: &CamInfo, rot: u32, mirror: bool, rec: Option<Rec>, on_frame: F) -> Result<Self, String>
        where
            F: Fn(u32, u32, Vec<u8>) + Send + Sync + 'static,
        {
            if !media::gst_ready() {
                return Err("GStreamer not available".into());
            }
            let pipe = gst::Pipeline::new();
            let both = rec.is_none() && cam.isp() && cam.dev.is_none() && !ONE_SIZE.load(Ordering::Relaxed);
            let (src, still) = if both { with_still(cam)? } else { (source(cam)?, None) };
            let caps = make("capsfilter")?;
            caps.set_property("caps", rgba_caps(1280, 960));
            let seen = Arc::new(AtomicBool::new(false));
            let seen2 = seen.clone();
            let sink = appsink(move |w, h, data| {
                seen2.store(true, Ordering::Relaxed);
                let (w, h, data) = turn(w, h, data, rot, mirror);
                let (zw, zh, zdata) = super::apply_zoom_rgba(w, h, data, super::zoom());
                on_frame(zw, zh, zdata)
            });
            pipe.add_many([&src, &caps, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            let recording = rec.is_some();
            if let Some(r) = rec {
                let tee = make("tee")?;
                let q1 = make("queue")?;
                q1.set_property_from_str("leaky", "downstream");
                q1.set_property("max-size-buffers", 2u32);
                let q2 = make("queue")?;
                q2.set_property("max-size-time", 2_000_000_000u64);
                q2.set_property("max-size-buffers", 0u32);
                q2.set_property("max-size-bytes", 0u32);
                let vflip = make("videoflip")?;
                vflip.set_property_from_str("method", flip_method(r.rot, false));
                let conv = make("videoconvert")?;
                if conv.find_property("n-threads").is_some() {
                    conv.set_property("n-threads", 4u32);
                }
                let i420 = make("capsfilter")?;
                // the video encoder of the chip where there is one
                let (enc, format) = encoder()?;
                i420.set_property("caps", gst::Caps::builder("video/x-raw").field("format", format).build());
                let q_enc = make("queue")?;
                q_enc.set_property("max-size-time", 2_000_000_000u64);
                q_enc.set_property("max-size-buffers", 0u32);
                q_enc.set_property("max-size-bytes", 0u32);
                let after = make("capsfilter")?;
                if format == "NV12" {
                    after.set_property("caps", gst::Caps::builder("video/x-h264").field("profile", "high").field("level", "4").build());
                }
                let parse = make("h264parse")?;
                let mux = make("mp4mux")?;
                let file = make("filesink")?;
                file.set_property("location", r.path.to_string_lossy().to_string());
                pipe.add_many([&tee, &q1, &q2, &vflip, &conv, &i420, &q_enc, &enc, &after, &parse, &mux, &file]).map_err(|e| e.to_string())?;
                gst::Element::link_many([&src, &caps, &tee]).map_err(|e| e.to_string())?;
                gst::Element::link_many([&tee, &q1, sink.upcast_ref()]).map_err(|e| e.to_string())?;
                // turned after the conversion: videoflip is several times
                // faster on I420 planes than on RGBA
                gst::Element::link_many([&tee, &q2, &conv, &i420, &vflip, &enc, &after, &parse, &mux]).map_err(|e| e.to_string())?;
                mux.link(&file).map_err(|e| e.to_string())?;
                if r.audio {
                    let asrc = make("alsasrc")?;
                    let aconv = make("audioconvert")?;
                    let ares = make("audioresample")?;
                    let acaps = make("capsfilter")?;
                    acaps.set_property("caps", gst::Caps::builder("audio/x-raw").field("format", MIC_FORMAT).field("rate", 48000i32).field("channels", 1i32).build());
                    louder(&acaps);
                    // (the other encoder wants another format)
                    let aconv2 = make("audioconvert")?;
                    let aq = make("queue")?;
                    let aenc = make("fdkaacenc").or_else(|_| make("avenc_aac"))?;
                    pipe.add_many([&asrc, &aconv, &ares, &acaps, &aq, &aconv2, &aenc]).map_err(|e| e.to_string())?;
                    gst::Element::link_many([&asrc, &aconv, &ares, &acaps, &aq, &aconv2, &aenc, &mux]).map_err(|e| e.to_string())?;
                }
            } else {
                gst::Element::link_many([&src, &caps, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            }
            if let Err(e) = pipe.set_state(gst::State::Playing) {
                if still.is_some() {
                    ONE_SIZE.store(true, Ordering::Relaxed);
                }
                // the bus knows which part it was
                let why = pipe.bus().and_then(|b| b.pop_filtered(&[gst::MessageType::Error])).and_then(|m| match m.view() {
                    gst::MessageView::Error(e) => Some(format!("{} ({})", e.error(), e.debug().unwrap_or_default())),
                    _ => None,
                });
                let _ = pipe.set_state(gst::State::Null);
                return Err(format!("camera did not start: {e} {}", why.unwrap_or_default()));
            }
            Ok(Preview { pipe, recording, started: Instant::now(), still, seen, areas: AtomicU32::new(0) })
        }

        /// Focus on the part of the scene around `at` (0 to 1 across and down the
        /// sensor's frame), or on its middle again. The lens moves at once.
        pub fn focus_on(&self, cam: &CamInfo, at: Option<(f32, f32)>) {
            let Some(src) = self.pipe.by_name(CAMERA) else { return };
            if src.find_property("af-windows").is_none() || cam.max.0 == 0 {
                return;
            }
            let odd = self.areas.fetch_add(1, Ordering::Relaxed) % 2 == 1;
            let area = match at {
                Some(at) => super::focus_area(at, cam.max.0, cam.max.1, super::zoom(), odd),
                // the middle half, as the camera does by itself
                None => [cam.max.0 as i32 / 4, cam.max.1 as i32 / 4, cam.max.0 as i32 / 2, cam.max.1 as i32 / 2],
            };
            src.set_property("af-windows", gst::Array::new([gst::Array::new(area)]));
        }

        pub fn elapsed(&self) -> Duration {
            self.started.elapsed()
        }

        /// The first error on the bus, if any
        pub fn error(&self) -> Option<String> {
            let bus = self.pipe.bus()?;
            while let Some(msg) = bus.pop() {
                if let gst::MessageView::Error(e) = msg.view() {
                    // stopped before its first seconds: next time without the second size
                    if self.still.is_some() && self.elapsed() < Duration::from_secs(4) {
                        ONE_SIZE.store(true, Ordering::Relaxed);
                    }
                    return Some(format!("{} ({})", e.error(), e.debug().map(|d| d.to_string()).unwrap_or_default()));
                }
            }
            if self.still.is_some() && !self.seen.load(Ordering::Relaxed) && self.elapsed() > Duration::from_secs(5) {
                ONE_SIZE.store(true, Ordering::Relaxed);
                return Some("no picture with two sizes at once".into());
            }
            None
        }

        /// Where a photo comes from without stopping the preview
        pub fn still(&self) -> Option<gst_app::AppSink> {
            self.still.clone()
        }

        /// End the file cleanly (the muxer writes its index on EOS), then stop
        pub fn finish(self) {
            if self.recording {
                self.pipe.send_event(gst::event::Eos::new());
                if let Some(bus) = self.pipe.bus() {
                    let _ = bus.timed_pop_filtered(gst::ClockTime::from_seconds(5), &[gst::MessageType::Eos, gst::MessageType::Error]);
                }
            }
            let _ = self.pipe.set_state(gst::State::Null);
        }
    }

    impl Drop for Preview {
        fn drop(&mut self) {
            let _ = self.pipe.set_state(gst::State::Null);
        }
    }

    /// One full-size frame, after `settle` frames and once the exposure is still
    pub struct Still;

    /// Mean brightness of an RGBA frame, from a few thousand of its pixels
    fn brightness(sample: &gst::Sample) -> Option<f32> {
        let map = sample.buffer()?.map_readable().ok()?;
        let step = (map.len() / 4 / 4096).max(1) | 1;
        let (mut sum, mut n) = (0u64, 0u64);
        for px in map.chunks_exact(4).step_by(step) {
            sum += px[0] as u64 + 2 * px[1] as u64 + px[2] as u64;
            n += 4;
        }
        (n > 0).then(|| sum as f32 / n as f32)
    }

    /// The same of an NV12 frame: its first plane is the brightness
    fn luma(sample: &gst::Sample) -> Option<f32> {
        let map = sample.buffer()?.map_readable().ok()?;
        let y = &map[..map.len() / 3 * 2];
        let step = (y.len() / 4096).max(1) | 1;
        let (sum, n) = y.iter().step_by(step).fold((0u64, 0u64), |(s, n), p| (s + *p as u64, n + 1));
        (n > 0).then(|| sum as f32 / n as f32)
    }

    /// A full-size picture out of the running camera, in memory of its own:
    /// the camera needs its buffers back
    pub struct Shot(gst::Sample);

    impl Shot {
        /// The newest frame; with `settle`, once that many have gone by and the
        /// light is still (the lamp just came on, the camera just opened)
        pub fn take(sink: &gst_app::AppSink, settle: usize) -> Result<Self, String> {
            let mut seen = Vec::new();
            let t0 = Instant::now();
            loop {
                let Some(s) = sink.try_pull_sample(gst::ClockTime::from_mseconds(1500)) else { return Err("no frame".into()) };
                if settle > 0 {
                    seen.push(luma(&s).unwrap_or(0.0));
                    if (seen.len() <= settle || !super::steady(&seen)) && t0.elapsed() < Duration::from_secs(3) {
                        continue;
                    }
                }
                let buf = s.buffer().ok_or("empty frame")?.copy_deep().map_err(|e| e.to_string())?;
                let caps = s.caps_owned().ok_or("no format")?;
                return Ok(Shot(gst::Sample::builder().buffer(&buf).caps(&caps).build()));
            }
        }

        /// Upright into a JPEG file, straight from the camera's own format;
        /// gives back a small RGBA picture of it
        pub fn save(&self, rot: u32, wide: bool, zoom_pct: u32, dst: &Path) -> Result<(u32, u32, Vec<u8>), String> {
            let caps = self.0.caps().ok_or("no format")?;
            let info = gstreamer_video::VideoInfo::from_caps(caps).map_err(|e| e.to_string())?;
            let (w, h) = (info.width(), info.height());
            // the middle that the zoom shows, and of that the middle at 16:9
            let (left, over) = super::zoom_cut(w, h, zoom_pct);
            let top = over + if wide { super::cut_16_9(w - 2 * left, h - 2 * over) } else { 0 };
            let tmp = dst.with_extension("part");
            let pipe = gst::Pipeline::new();
            let src = gst_app::AppSrc::builder().caps(&caps.to_owned()).format(gst::Format::Time).build();
            let crop = make("videocrop")?;
            crop.set_property("top", top as i32);
            crop.set_property("bottom", top as i32);
            crop.set_property("left", left as i32);
            crop.set_property("right", left as i32);
            let flip = make("videoflip")?;
            flip.set_property_from_str("method", flip_method(rot, false));
            let enc = make("jpegenc")?;
            enc.set_property("quality", 92i32);
            let file = make("filesink")?;
            file.set_property("location", tmp.to_string_lossy().to_string());
            let all = [src.upcast_ref(), &crop, &flip, &enc, &file];
            pipe.add_many(all).map_err(|e| e.to_string())?;
            gst::Element::link_many(all).map_err(|e| e.to_string())?;
            let mut buf = self.0.buffer_owned().ok_or("empty frame")?;
            {
                let b = buf.make_mut();
                b.set_pts(gst::ClockTime::ZERO);
                b.set_dts(gst::ClockTime::NONE);
            }
            pipe.set_state(gst::State::Playing).map_err(|e| e.to_string())?;
            let _ = src.push_buffer(buf);
            let _ = src.end_of_stream();
            let end = pipe.bus().and_then(|b| b.timed_pop_filtered(gst::ClockTime::from_seconds(20), &[gst::MessageType::Eos, gst::MessageType::Error]));
            let _ = pipe.set_state(gst::State::Null);
            match end.as_ref().map(|m| m.view()) {
                Some(gst::MessageView::Eos(_)) => {}
                Some(gst::MessageView::Error(e)) => {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(e.error().to_string());
                }
                _ => {
                    let _ = std::fs::remove_file(&tmp);
                    return Err("not saved in time".into());
                }
            }
            std::fs::rename(&tmp, dst).map_err(|e| e.to_string())?;
            let (tw, th, small) = self.small(&info, left, top).ok_or("bad frame")?;
            Ok(turn(tw, th, small, rot, false))
        }

        /// About 160 pixels wide, every one the pixel of the frame at its place
        fn small(&self, info: &gstreamer_video::VideoInfo, left: u32, top: u32) -> Option<(u32, u32, Vec<u8>)> {
            use gstreamer_video::VideoFrameExt;
            let frame = gstreamer_video::VideoFrameRef::from_buffer_ref_readable(self.0.buffer()?, info).ok()?;
            let (y, uv) = (frame.plane_data(0).ok()?, frame.plane_data(1).ok()?);
            let (sy, suv) = (frame.plane_stride()[0] as usize, frame.plane_stride()[1] as usize);
            super::small_nv12(info.width() as usize, info.height() as usize, left as usize, top as usize, y, sy, uv, suv)
        }
    }

    impl Still {
        pub fn grab(cam: &CamInfo, settle: u32) -> Result<(u32, u32, Vec<u8>), String> {
            if !media::gst_ready() {
                return Err("GStreamer not available".into());
            }
            let (mw, mh) = if cam.max.0 > 0 { cam.max } else { (1280, 960) };
            if cam.dev.is_some() {
                // a camera with its own ISP gives its full size as it is
                return Self::try_size(cam, mw, mh, settle);
            }
            if cam.isp() {
                let (w, h) = full_size(cam);
                return Self::full_isp(cam, w, h);
            }
            // the software ISP leaves a few columns out at the edge: try the
            // sensor's size less 8, then smaller steps
            let mut last_err = String::new();
            for (w, h) in [((mw - 8) & !3, mh & !1), ((mw - 16) & !3, (mh - 8) & !1), (mw / 2 & !3, mh / 2 & !1)] {
                match Self::try_size(cam, w, h, settle) {
                    Ok(f) => return Ok(f),
                    Err(e) => last_err = e,
                }
            }
            Err(last_err)
        }

        /// The camera's own NV12 at full size, and only the last frame turned
        /// into RGBA: at 20 megapixels that is most of the work. It waits for
        /// the exposure, and for the lens to run through its range once.
        fn full_isp(cam: &CamInfo, w: u32, h: u32) -> Result<(u32, u32, Vec<u8>), String> {
            let pipe = gst::Pipeline::new();
            let src = camera(cam)?;
            says_full_range(&src);
            let sink = gst_app::AppSink::builder()
                .caps(&gst::Caps::builder("video/x-raw").field("format", "NV12").field("width", w as i32).field("height", h as i32).build())
                .max_buffers(1)
                .drop(true)
                .sync(false)
                .build();
            pipe.add_many([&src, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            src.link(&sink).map_err(|e| e.to_string())?;
            let res = Self::last_steady(&pipe, &sink, if cam.front { 6 } else { 20 });
            let frame = res.and_then(|s| {
                let rgba = gst::Caps::builder("video/x-raw").field("format", "RGBA").build();
                gstreamer_video::convert_sample(&s, &rgba, Some(gst::ClockTime::from_seconds(10))).map_err(|e| e.to_string())
            });
            let _ = pipe.set_state(gst::State::Null);
            frame.and_then(|s| media::sample_rgba(&s).ok_or_else(|| "bad frame".into()))
        }

        fn last_steady(pipe: &gst::Pipeline, sink: &gst_app::AppSink, settle: usize) -> Result<gst::Sample, String> {
            pipe.set_state(gst::State::Playing).map_err(|e| e.to_string())?;
            let mut seen = Vec::new();
            let mut last = None;
            let mut t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(5) {
                if let Some(m) = pipe.bus().and_then(|b| b.pop_filtered(&[gst::MessageType::Error])) {
                    if let gst::MessageView::Error(e) = m.view() {
                        return Err(e.error().to_string());
                    }
                }
                if let Some(s) = sink.try_pull_sample(gst::ClockTime::from_mseconds(200)) {
                    if seen.is_empty() {
                        t0 = Instant::now();
                    }
                    seen.push(luma(&s).unwrap_or(0.0));
                    last = Some(s);
                    if seen.len() > settle && super::steady(&seen) {
                        break;
                    }
                }
            }
            last.ok_or_else(|| "no frame".into())
        }

        fn try_size(cam: &CamInfo, w: u32, h: u32, settle: u32) -> Result<(u32, u32, Vec<u8>), String> {
            let pipe = gst::Pipeline::new();
            let src = source(cam)?;
            let caps = make("capsfilter")?;
            caps.set_property("caps", rgba_caps(w, h));
            let sink = gst_app::AppSink::builder().max_buffers(2).drop(true).sync(false).build();
            pipe.add_many([&src, &caps, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            gst::Element::link_many([&src, &caps, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            let stop = |p: &gst::Pipeline| {
                let _ = p.set_state(gst::State::Null);
            };
            if pipe.set_state(gst::State::Playing).is_err() {
                stop(&pipe);
                return Err(format!("{w}x{h}: did not start"));
            }
            let mut t0 = Instant::now();
            let mut n = 0;
            let mut got = None;
            let mut seen = Vec::new();
            // 4 s for the first frame, then 6 s for the exposure
            while t0.elapsed() < Duration::from_secs(if n == 0 { 4 } else { 6 }) {
                if let Some(bus) = pipe.bus() {
                    while let Some(msg) = bus.pop() {
                        if let gst::MessageView::Error(e) = msg.view() {
                            stop(&pipe);
                            return Err(format!("{w}x{h}: {}", e.error()));
                        }
                    }
                }
                if let Some(s) = sink.try_pull_sample(gst::ClockTime::from_mseconds(200)) {
                    if n == 0 {
                        t0 = Instant::now();
                    }
                    n += 1;
                    seen.push(brightness(&s).unwrap_or(0.0));
                    got = Some(s);
                    if n > settle && super::steady(&seen) {
                        break;
                    }
                }
            }
            let frame = got.as_ref().and_then(media::sample_rgba);
            stop(&pipe);
            frame.ok_or_else(|| format!("{w}x{h}: no frame"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{turn, turned};
    use image::imageops::{flip_horizontal, rotate180, rotate270, rotate90};

    #[test]
    fn a_device_can_turn_its_cameras() {
        // the Pixel 3a XL: rear 90 and front 270, both upside down (#265)
        assert_eq!((turned(90, 180), turned(270, 180)), (270, 90));
        assert_eq!((turned(90, 0), turned(0, 450)), (90, 90));
    }

    #[test]
    fn turn_matches_the_image_crate() {
        // sizes that do not fill the last square
        for (w, h) in [(37u32, 21u32), (16, 48), (1, 5)] {
            let src = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([x as u8, y as u8, (x * y) as u8, 255]));
            for deg in [0, 90, 180, 270] {
                for mirror in [false, true] {
                    let want = match deg {
                        90 => rotate90(&src),
                        180 => rotate180(&src),
                        270 => rotate270(&src),
                        _ => src.clone(),
                    };
                    let want = if mirror { flip_horizontal(&want) } else { want };
                    let (gw, gh, got) = turn(w, h, src.clone().into_raw(), deg, mirror);
                    assert_eq!((gw, gh), want.dimensions(), "{w}x{h} {deg} {mirror}");
                    assert_eq!(got, want.into_raw(), "{w}x{h} {deg} {mirror}");
                }
            }
        }
    }

    #[test]
    fn small_copy_of_a_frame() {
        // 320x240, lines of 384 bytes: left half red, right half grey
        let (w, h, stride) = (320, 240, 384);
        let y: Vec<u8> = (0..h * stride).map(|i| if i % stride < w / 2 { 76 } else { 100 }).collect();
        let uv: Vec<u8> = (0..h / 2 * stride).map(|i| if i % stride >= w / 2 { 128 } else if i % 2 == 0 { 85 } else { 255 }).collect();
        let top = super::cut_16_9(w as u32, h as u32);
        assert_eq!(top, 30);
        let (tw, th, px) = super::small_nv12(w, h, 0, top as usize, &y, stride, &uv, stride).unwrap();
        assert_eq!((tw, th, px.len()), (160, 90, 160 * 90 * 4));
        assert!(px[0] > 250 && px[1] < 5 && px[2] < 5, "red: {:?}", &px[..4]);
        assert_eq!(&px[px.len() - 4..], &[100, 100, 100, 255]);
        // a buffer that is too short is no picture
        assert!(super::small_nv12(w, h, 0, 0, &y[..1000], stride, &uv, stride).is_none());
        // zoomed in twice: the middle half, still red beside grey
        let (left, top) = super::zoom_cut(w as u32, h as u32, 200);
        assert_eq!((left, top), (80, 60));
        let (tw, th, px) = super::small_nv12(w, h, left as usize, top as usize, &y, stride, &uv, stride).unwrap();
        assert_eq!((tw, th), (160, 120));
        assert!(px[79 * 4] > 250 && px[80 * 4] == 100, "{:?}", &px[79 * 4..81 * 4]);
    }

    #[test]
    fn a_tap_finds_its_place_on_the_sensor() {
        // each corner of a picture turned by `turn` comes from the pixel that
        // `on_sensor` names
        let (w, h) = (4u32, 2u32);
        let px: Vec<u8> = (0..w * h).flat_map(|i| [i as u8, 0, 0, 255]).collect();
        for deg in [0, 90, 180, 270] {
            for mirror in [false, true] {
                let (tw, th, t) = turn(w, h, px.clone(), deg, mirror);
                for y in 0..th {
                    for x in 0..tw {
                        let (u, v) = super::on_sensor((x as f32 + 0.5) / tw as f32, (y as f32 + 0.5) / th as f32, deg, mirror, 100);
                        let from = (v * h as f32) as u32 * w + (u * w as f32) as u32;
                        assert_eq!(t[((y * tw + x) * 4) as usize] as u32, from, "{deg} {mirror} {x},{y}");
                    }
                }
            }
        }
        // zoomed in four times, the corner of the picture is near the middle
        assert_eq!(super::on_sensor(0.0, 1.0, 0, false, 400), (0.375, 0.625));
    }

    #[test]
    fn the_focus_area_stays_on_the_sensor() {
        let (w, h) = (5344, 4016);
        for at in [(0.0, 0.0), (0.5, 0.5), (1.0, 1.0), (0.02, 0.97)] {
            for zoom in [100, 200, 400] {
                for odd in [false, true] {
                    let [x, y, aw, ah] = super::focus_area(at, w, h, zoom, odd);
                    assert!(x >= 0 && y >= 0 && x + aw <= w as i32 && y + ah <= h as i32 && aw >= 512 && ah >= 384, "{at:?} {zoom}: {x} {y} {aw} {ah}");
                }
            }
        }
        assert_ne!(super::focus_area((0.5, 0.5), w, h, 100, false), super::focus_area((0.5, 0.5), w, h, 100, true));
    }

    #[test]
    fn steady_waits_for_the_exposure() {
        assert!(!super::steady(&[40.0; 5]));
        assert!(super::steady(&[40.0; 6]));
        // one step every four frames is still a climb
        assert!(!super::steady(&[40.0, 40.0, 40.0, 40.0, 44.0, 44.0, 44.0, 44.0]));
        assert!(super::steady(&[10.0, 90.0, 90.5, 91.0, 90.0, 90.0, 91.0]));
        // a dark room: noise does not hold the photo up
        assert!(super::steady(&[2.0, 2.6, 2.1, 2.9, 2.3, 2.0]));
    }

    #[test]
    fn turn_leaves_a_bad_frame_alone() {
        assert_eq!(turn(4, 4, vec![1, 2, 3], 90, false), (4, 4, vec![1, 2, 3]));
    }

    #[test]
    fn push_cam_deduplicates_multi_subdev_sensors() {
        use super::{push_cam, CamInfo};
        let mut cams = Vec::new();
        let make = |id: &str, max: (u32, u32)| CamInfo {
            id: id.into(),
            front: false,
            rotation: 90,
            model: "ccs".into(),
            max,
            dev: None,
        };
        push_cam(&mut cams, make("/base/soc@0/cci@fda0c000/i2c-bus@0/camera@10", (0, 0)));
        push_cam(&mut cams, make("/base/soc@0/cci@fda0c000/i2c-bus@0/camera@10", (5344, 3752)));
        push_cam(&mut cams, make("/base/soc@0/cci@fda0c000/i2c-bus@0/camera@10", (1280, 960)));
        push_cam(&mut cams, make("/base/soc@0/cci@fda0c000/i2c-bus@1/camera@10", (2592, 1944)));
        assert_eq!(cams.len(), 2);
        assert_eq!(cams[0].max, (5344, 3752));
        assert_eq!(cams[1].max, (2592, 1944));
    }

    #[test]
    fn apply_zoom_rgba_noop_and_center_crop() {
        let mut src = Vec::with_capacity(8 * 8 * 4);
        for y in 0..8u8 {
            for x in 0..8u8 {
                src.extend_from_slice(&[x, y, 0, 255]);
            }
        }
        assert_eq!(super::apply_zoom_rgba(8, 8, src.clone(), 100), (8, 8, src.clone()));
        let (zw, zh, cropped) = super::apply_zoom_rgba(8, 8, src, 200);
        assert_eq!((zw, zh), (4, 4));
        // Top-left pixel of 4x4 center crop from 8x8 is (x=2, y=2)
        assert_eq!(&cropped[0..4], &[2, 2, 0, 255]);
        // Bottom-right pixel of 4x4 center crop from 8x8 is (x=5, y=5)
        let last = (4 * 4 - 1) * 4;
        assert_eq!(&cropped[last..last + 4], &[5, 5, 0, 255]);
    }
}
