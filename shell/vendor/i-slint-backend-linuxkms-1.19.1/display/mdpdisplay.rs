// Cheip OS (Lumia MSM8x26): GPU frames straight to the screen.
//
// The screen is driven by the display pipe the UEFI left running (MDP5
// RGB_0, video mode panel); Linux only has simpledrm on top of it. The
// Adreno 305B is a render-only device (renderD128) with a VRAM carveout and
// no IOMMU, so a buffer's GPU address is its physical address. Each frame:
// render with GLES into a linear gbm buffer, then write that address into
// the pipe and flush, the same thing lk2nd does to move the boot splash. The
// flush takes effect at the next vsync, so there is no tearing and no copy.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::os::fd::{AsFd, AsRawFd};

use gbm::AsRaw;
use i_slint_core::platform::PlatformError;

/// Panel size: the preferred mode of the connected simpledrm connector (the
/// UEFI framebuffer), read once. 720 x 1280 on the Lumia 735, 480 x 854 on
/// the 630/635/636; 720 x 1280 when it can't be read.
pub fn size() -> (u32, u32) {
    static SIZE: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
    *SIZE.get_or_init(|| panel_size_from_sysfs("/sys/class/drm").unwrap_or((720, 1280)))
}

fn panel_size_from_sysfs(drm: &str) -> Option<(u32, u32)> {
    let mut dirs: Vec<_> = std::fs::read_dir(drm).ok()?.flatten().map(|e| e.path()).collect();
    dirs.sort();
    dirs.iter()
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("card") && n.contains('-')))
        .filter(|p| std::fs::read_to_string(p.join("status")).is_ok_and(|s| s.trim() == "connected"))
        .find_map(|p| parse_mode(&std::fs::read_to_string(p.join("modes")).ok()?))
}

fn parse_mode(modes: &str) -> Option<(u32, u32)> {
    let (w, h) = modes.lines().next()?.trim().split_once('x')?;
    let h = h.split(|c: char| !c.is_ascii_digit()).next()?;
    match (w.parse().ok()?, h.parse().ok()?) {
        (w, h) if w > 0 && h > 0 => Some((w, h)),
        _ => None,
    }
}

pub fn width() -> u32 {
    size().0
}

pub fn height() -> u32 {
    size().1
}

/// MDP5 registers. The offsets in a pipe are the same on every version
const MDP_BASE: u64 = 0xfd90_0000;
const PIPE_SRC0_ADDR: usize = 0x14;
const PIPE_SRC_YSTRIDE: usize = 0x24;

/// What the UEFI set up to show its framebuffer
struct Scanout {
    map_len: usize,
    /// Each pipe with the flush register of its control path and its bit there
    pipes: &'static [(usize, usize, u32)],
    /// The GPU has an IOMMU and the display pipe does not use one. Buffers
    /// marked for scanout come from contiguous memory (msm.scanout_vram) and
    /// the kernel gives them the same address on the GPU as in the memory
    gpu_iommu: bool,
}
/// MSM8226 (lk2nd: platform/msm8226 iomap.h, mdp5.h): RGB_0 on CTL_0
static MSM8X26: Scanout = Scanout { map_len: 0x3000, pipes: &[(0x1e00, 0x618, 1 << 3)], gpu_iommu: false };
/// MSM8994, Lumia 950 XL: RGB_0 on CTL_0 is the left half of the panel, RGB_1
/// on CTL_1 the right one. Both read the same buffer, each from its own column
static MSM8994: Scanout = Scanout {
    map_len: 0x18000,
    pipes: &[(0x15000, 0x2018, 1 << 3), (0x17000, 0x2218, 1 << 4)],
    gpu_iommu: true,
};

fn scanout() -> &'static Scanout {
    static S: std::sync::OnceLock<&'static Scanout> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let c = std::fs::read("/proc/device-tree/compatible").unwrap_or_default();
        scanout_for(&c)
    })
}

fn scanout_for(compatible: &[u8]) -> &'static Scanout {
    if compatible.split(|b| *b == 0).any(|c| c == b"qcom,msm8994") { &MSM8994 } else { &MSM8X26 }
}

/// Point every pipe at a buffer. All of them are written before the first
/// flush, so that the halves of the panel change in the same frame
fn point_pipes(mdp: usize, addr: u32, stride: u32) {
    let w = |off: usize, v: u32| unsafe { std::ptr::write_volatile((mdp + off) as *mut u32, v) };
    let pipes = scanout().pipes;
    for (pipe, _, _) in pipes {
        w(pipe + PIPE_SRC_YSTRIDE, stride);
        w(pipe + PIPE_SRC0_ADDR, addr);
    }
    for (_, flush, bit) in pipes {
        w(*flush, *bit);
    }
}

fn pipe_addr(mdp: usize) -> u32 {
    unsafe { std::ptr::read_volatile((mdp + scanout().pipes[0].0 + PIPE_SRC0_ADDR) as *const u32) }
}
/// The UEFI framebuffer simpledrm draws into (cont-splash at 0x400000,
/// panel width x 4 bytes a row): where the pipe must point when the GPU is not used
pub const SIMPLEDRM_ADDR: u32 = 0x0040_0000;
pub fn simpledrm_stride() -> u32 {
    width() * 4
}

/// Point the screen back at the simpledrm framebuffer, after a GPU session
/// that ended without cleaning up (a crash)
pub fn restore_simpledrm() -> Result<(), String> {
    let mem = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags_sync()
        .open("/dev/mem")
        .map_err(|e| format!("/dev/mem: {e}"))?;
    let mdp = memmap2::MmapOptions::new()
        .offset(MDP_BASE)
        .len(scanout().map_len)
        .map_raw(&mem)
        .map_err(|e| format!("map MDP registers: {e}"))?;
    let base = mdp.as_mut_ptr() as usize;
    let addr = pipe_addr(base);
    if addr != SIMPLEDRM_ADDR {
        point_pipes(base, SIMPLEDRM_ADDR, simpledrm_stride());
        eprintln!("MDP: screen pointed back at simpledrm (was {addr:#x})");
    }
    Ok(())
}

#[repr(C)]
struct MsmGemInfo {
    handle: u32,
    info: u32,
    value: u64,
    len: u32,
    pad: u32,
}
const MSM_INFO_GET_IOVA: u32 = 0x01;
// DRM_IOWR(DRM_COMMAND_BASE + DRM_MSM_GEM_INFO, struct drm_msm_gem_info)
nix::ioctl_readwrite!(msm_gem_info, b'd', 0x43, MsmGemInfo);

pub struct MdpDisplay {
    gbm_surface: gbm::Surface<u64>,
    gbm_device: gbm::Device<File>,
    mdp: memmap2::MmapRaw,
    /// What the UEFI / simpledrm screen used, put back when we stop
    old_addr: u32,
    old_stride: u32,
    /// Buffers on screen or queued, with their frame number: one is given
    /// back to the renderer only once a newer frame is on screen
    held: RefCell<VecDeque<(u64, gbm::BufferObject<u64>)>>,
    /// EGL fence of the frame just rendered (set by the GL side before present)
    pub pending_sync: Cell<usize>,
    /// eglClientWaitSyncKHR / eglDestroySyncKHR and the EGLDisplay, for the flip thread
    pub egl_sync: Cell<Option<EglSyncFns>>,
    seq: Cell<u64>,
    shown: Arc<AtomicU64>,
    tx: RefCell<Option<mpsc::Sender<FlipJob>>>,
    thread: RefCell<Option<std::thread::JoinHandle<()>>>,
}

/// Raw EGL entry points (addresses) the flip thread uses to wait for the GPU
#[derive(Clone, Copy)]
pub struct EglSyncFns {
    pub display: usize,
    pub client_wait: usize,
    pub destroy: usize,
}

struct FlipJob {
    addr: u32,
    stride: u32,
    sync: usize,
    seq: u64,
    egl: Option<EglSyncFns>,
}

/// The flip thread: waits until the GPU has finished a frame (its fence),
/// then points the display pipe at it. The render thread never blocks on the
/// GPU, so CPU and GPU work in parallel, and no half-drawn frame is shown.
/// When frames queue up, only the newest is shown.
/// Last wait for a frame's GPU fence in the flip thread, in microseconds
pub static GPU_WAIT_US: AtomicU64 = AtomicU64::new(0);

/// No new frame for this long: the picture stands still
const STILL_AFTER: std::time::Duration = std::time::Duration::from_millis(300);

/// Tells the kernel when nothing moves. A panel with a memory of its own then
/// needs no more pictures, and the memory bus can slow down. Only where the
/// kernel offers it (Lumia 950 XL)
struct Still {
    file: Option<File>,
    on: bool,
    /// Frames shown since the last pause
    frames: u32,
}

impl Still {
    fn new() -> Self {
        let find = || {
            std::fs::read_dir("/sys/class/backlight")
                .ok()?
                .flatten()
                .find_map(|e| OpenOptions::new().write(true).open(e.path().join("device/still")).ok())
        };
        Self::with(find())
    }

    fn with(file: Option<File>) -> Self {
        let mut s = Still { file, on: true, frames: 0 };
        // A shell that crashed may have left it on
        s.set(false);
        s
    }

    fn set(&mut self, on: bool) {
        use std::os::unix::fs::FileExt;
        if self.on == on {
            return;
        }
        self.on = on;
        self.frames = 0;
        if let Some(f) = &self.file {
            let _ = f.write_all_at(if on { b"1" } else { b"0" }, 0);
        }
    }

    /// Which buffer is certainly on screen once a new frame is handed over:
    /// the previous one (false), or for sure only the one before it (true).
    /// After a pause the first refresh comes up to two refreshes late, so the
    /// frame before may still be waiting for it
    fn late(&mut self) -> bool {
        self.frames = self.frames.saturating_add(1);
        self.file.is_some() && self.frames <= 3
    }

    /// The next frame. `None`: the shell stops
    fn next<T>(&mut self, rx: &mpsc::Receiver<T>) -> Option<T> {
        if self.file.is_some() && !self.on {
            match rx.recv_timeout(STILL_AFTER) {
                Ok(j) => return Some(j),
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                Err(mpsc::RecvTimeoutError::Timeout) => self.set(true),
            }
        }
        let j = rx.recv().ok();
        // Before the wait for the GPU, which draws faster with it. Also when
        // the shell stops: whoever draws next knows nothing about this
        self.set(false);
        j
    }
}

fn flip_thread(mdp: usize, rx: mpsc::Receiver<FlipJob>, shown: Arc<AtomicU64>) {
    type Wait = unsafe extern "C" fn(*const std::ffi::c_void, *const std::ffi::c_void, i32, u64) -> i32;
    type Destroy = unsafe extern "C" fn(*const std::ffi::c_void, *const std::ffi::c_void) -> u32;
    // Shortest time between two flips: one 60 Hz refresh plus a margin, so a
    // vsync always falls between them. CHEIP_FLIP_US overrides it
    let flip_us: u64 = std::env::var("CHEIP_FLIP_US").ok().and_then(|v| v.parse().ok()).unwrap_or(17_000);
    let mut last_flush: Option<std::time::Instant> = None;
    let mut prev_seq: u64 = 0;
    let mut older_seq: u64 = 0;
    let drop_sync = |j: &FlipJob| {
        if let (Some(e), true) = (j.egl, j.sync != 0) {
            let destroy: Destroy = unsafe { std::mem::transmute(e.destroy) };
            unsafe { destroy(e.display as _, j.sync as _) };
        }
    };
    let mut still = Still::new();
    while let Some(mut job) = still.next(&rx) {
        // Skip to the newest frame already queued
        while let Ok(next) = rx.try_recv() {
            drop_sync(&job);
            job = next;
        }
        if let (Some(e), true) = (job.egl, job.sync != 0) {
            let wait: Wait = unsafe { std::mem::transmute(e.client_wait) };
            // EGL_SYNC_FLUSH_COMMANDS_BIT_KHR, at most 200 ms
            let t = std::time::Instant::now();
            unsafe { wait(e.display as _, job.sync as _, 0x0001, 200_000_000) };
            // GPU still busy with this frame when it reached the flip thread
            GPU_WAIT_US.store(t.elapsed().as_micros() as u64, Ordering::Relaxed);
        }
        drop_sync(&job);
        // Pacing instead of a fixed sleep after every flip. The fixed 17.5 ms
        // came on top of the GPU wait, one after the other: a frame every
        // 40 ms (25 fps) whatever the GPU and the CPU did
        if let Some(l) = last_flush {
            let min = std::time::Duration::from_micros(flip_us);
            let el = l.elapsed();
            if el < min {
                std::thread::sleep(min - el);
            }
        }
        point_pipes(mdp, job.addr, job.stride);
        last_flush = Some(std::time::Instant::now());
        // The pipe takes a new address at the next vsync, so this buffer is
        // not on screen yet and the previous one still is. The previous frame
        // was flushed at least one refresh ago (pacing above): it is on screen
        // now, and every buffer older than it is free. Never the one shown
        // (garbage when apps opened quickly, 0.4.6x)
        shown.store(if still.late() { older_seq } else { prev_seq }, Ordering::Release);
        older_seq = prev_seq;
        prev_seq = job.seq;
    }
}

impl MdpDisplay {
    pub fn new() -> Result<Self, PlatformError> {
        let node = OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/dri/renderD128")
            .map_err(|e| format!("MDP display: no GPU render node: {e}"))?;
        let gbm_device =
            gbm::Device::new(node).map_err(|e| format!("MDP display: gbm device: {e}"))?;

        // Linear: the display pipe reads plain rows of pixels. Scanout: the
        // kernel takes these from contiguous memory when the GPU has an IOMMU
        let usage = if scanout().gpu_iommu {
            gbm::BufferObjectFlags::RENDERING | gbm::BufferObjectFlags::SCANOUT
        } else {
            gbm::BufferObjectFlags::RENDERING
        };
        let gbm_surface = gbm_device
            .create_surface_with_modifiers2::<u64>(
                width(),
                height(),
                gbm::Format::Xrgb8888,
                std::iter::once(gbm::Modifier::Linear),
                usage,
            )
            .or_else(|_| {
                gbm_device.create_surface::<u64>(
                    width(),
                    height(),
                    gbm::Format::Xrgb8888,
                    usage | gbm::BufferObjectFlags::LINEAR,
                )
            })
            .map_err(|e| format!("MDP display: gbm surface: {e}"))?;

        let mem = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags_sync()
            .open("/dev/mem")
            .map_err(|e| format!("MDP display: /dev/mem: {e}"))?;
        let mdp = memmap2::MmapOptions::new()
            .offset(MDP_BASE)
            .len(scanout().map_len)
            .map_raw(&mem)
            .map_err(|e| format!("MDP display: map MDP registers: {e}"))?;

        let mut d = MdpDisplay {
            gbm_surface,
            gbm_device,
            mdp,
            old_addr: 0,
            old_stride: 0,
            held: RefCell::new(VecDeque::new()),
            pending_sync: Cell::new(0),
            egl_sync: Cell::new(None),
            seq: Cell::new(0),
            shown: Arc::new(AtomicU64::new(0)),
            tx: RefCell::new(None),
            thread: RefCell::new(None),
        };
        // Cheip OS: frame rate choices (the panel runs at 60 Hz)
        crate::display::default_panel_refresh_hz(60);
        if pipe_addr(d.mdp.as_mut_ptr() as usize) == 0 {
            return Err("MDP display: the RGB_0 pipe is not scanning out".into());
        }
        // Not what the pipe shows now: a crashed GPU session may have left
        // it on one of its own buffers
        d.old_addr = SIMPLEDRM_ADDR;
        d.old_stride = simpledrm_stride();
        let (tx, rx) = mpsc::channel();
        let base = d.mdp.as_mut_ptr() as usize;
        let shown = d.shown.clone();
        let t = std::thread::Builder::new()
            .name("cheip-flip".into())
            .spawn(move || flip_thread(base, rx, shown))
            .map_err(|e| format!("MDP display: flip thread: {e}"))?;
        *d.tx.borrow_mut() = Some(tx);
        *d.thread.borrow_mut() = Some(t);
        eprintln!(
            "MDP display: GPU frames to {} pipe(s) (screen was at {:#x}, stride {})",
            scanout().pipes.len(),
            d.old_addr, d.old_stride
        );
        Ok(d)
    }

    fn flip(&self, addr: u32, stride: u32) {
        point_pipes(self.mdp.as_mut_ptr() as usize, addr, stride);
    }

    fn iova(&self, bo: &gbm::BufferObject<u64>) -> Result<u64, String> {
        let mut req = MsmGemInfo {
            handle: unsafe { bo.handle().u32_ },
            info: MSM_INFO_GET_IOVA,
            value: 0,
            len: 0,
            pad: 0,
        };
        unsafe { msm_gem_info(self.gbm_device.as_fd().as_raw_fd(), &mut req) }
            .map_err(|e| format!("MSM_INFO_GET_IOVA: {e}"))?;
        Ok(req.value)
    }

    pub fn config_template_builder(&self) -> glutin::config::ConfigTemplateBuilder {
        glutin::config::ConfigTemplateBuilder::new().with_transparency(false).with_alpha_size(0)
    }

    pub fn filter_gl_config(&self, config: &glutin::config::Config) -> bool {
        match &config {
            glutin::config::Config::Egl(egl_config) => {
                drm::buffer::DrmFourcc::try_from(egl_config.native_visual())
                    == Ok(drm::buffer::DrmFourcc::Xrgb8888)
            }
            _ => false,
        }
    }
}

trait SyncOpen {
    fn custom_flags_sync(&mut self) -> &mut Self;
}
impl SyncOpen for OpenOptions {
    fn custom_flags_sync(&mut self) -> &mut Self {
        use std::os::unix::fs::OpenOptionsExt;
        self.custom_flags(nix::libc::O_SYNC)
    }
}

impl super::Presenter for MdpDisplay {
    fn present(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let mut bo = unsafe {
            self.gbm_surface
                .lock_front_buffer()
                .map_err(|err| format!("Could not lock gbm front buffer: {err}"))?
        };
        let addr = match bo.userdata() {
            Some(a) => *a,
            None => {
                let a = self.iova(&bo)?;
                if a == 0 || a > u32::MAX as u64 {
                    return Err(format!("unusable buffer address {a:#x}").into());
                }
                bo.set_userdata(a);
                a
            }
        };
        let seq = self.seq.get() + 1;
        self.seq.set(seq);
        let job = FlipJob {
            addr: addr as u32,
            stride: bo.stride(),
            sync: self.pending_sync.replace(0),
            seq,
            egl: self.egl_sync.get(),
        };
        match self.tx.borrow().as_ref() {
            Some(tx) => {
                let _ = tx.send(job);
            }
            None => self.flip(job.addr, job.stride),
        }
        let mut held = self.held.borrow_mut();
        held.push_back((seq, bo));
        // Give a buffer back once a newer frame is on screen. Keep at most
        // three: if the GPU is behind, wait for it here (a light back-pressure)
        let mut spins = 0;
        loop {
            let shown = self.shown.load(Ordering::Acquire);
            while held.len() > 1 && held.get(1).map(|(s, _)| *s <= shown).unwrap_or(false) {
                held.pop_front();
            }
            if held.len() <= 3 || spins > 300 {
                break;
            }
            spins += 1;
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        Ok(())
    }
}

impl Drop for MdpDisplay {
    fn drop(&mut self) {
        // Stop the flip thread before the registers are unmapped
        self.tx.borrow_mut().take();
        if let Some(t) = self.thread.borrow_mut().take() {
            let _ = t.join();
        }
        // Back to the simpledrm framebuffer
        self.flip(self.old_addr, self.old_stride);
    }
}

impl raw_window_handle::HasWindowHandle for MdpDisplay {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        Ok(unsafe {
            let h = raw_window_handle::GbmWindowHandle::new(
                std::ptr::NonNull::from(&*self.gbm_surface.as_raw()).cast(),
            );
            raw_window_handle::WindowHandle::borrow_raw(raw_window_handle::RawWindowHandle::Gbm(h))
        })
    }
}

impl raw_window_handle::HasDisplayHandle for MdpDisplay {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        Ok(unsafe {
            let h = raw_window_handle::GbmDisplayHandle::new(
                std::ptr::NonNull::from(&*self.gbm_device.as_raw()).cast(),
            );
            raw_window_handle::DisplayHandle::borrow_raw(raw_window_handle::RawDisplayHandle::Gbm(
                h,
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_without_changes_is_still() {
        let p = std::env::temp_dir().join(format!("cheip-still-{}", std::process::id()));
        std::fs::write(&p, "").unwrap();
        let now = || std::fs::read_to_string(&p).unwrap();
        let mut s = Still::with(OpenOptions::new().write(true).open(&p).ok());
        assert_eq!(now(), "0");
        let (tx, rx) = mpsc::channel();
        tx.send(1).unwrap();
        assert_eq!((s.next(&rx), now().as_str()), (Some(1), "0"));
        let q = p.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(STILL_AFTER * 3);
            let seen = std::fs::read_to_string(&q).unwrap();
            tx.send(2).unwrap();
            seen
        });
        assert_eq!(s.next(&rx), Some(2));
        assert_eq!((t.join().unwrap().as_str(), now().as_str()), ("1", "0"));
        // the first refreshes after a pause may come late
        assert_eq!([(); 5].map(|_| s.late()), [true, true, true, false, false]);
        // the sender is gone: the shell stops
        assert_eq!((s.next(&rx), now().as_str()), (None, "0"));
        let _ = std::fs::remove_file(&p);
        // a phone without it
        let (tx, rx) = mpsc::channel();
        tx.send(3).unwrap();
        assert_eq!(Still::with(None).next(&rx), Some(3));
        assert!(!Still::with(None).late());
    }

    #[test]
    fn display_pipes_by_soc() {
        assert_eq!(scanout_for(b"microsoft,cityman\0qcom,msm8994\0").pipes.len(), 2);
        assert_eq!(scanout_for(b"microsoft,superman-lte\0qcom,msm8926\0").pipes.len(), 1);
        assert_eq!(scanout_for(b"").pipes.len(), 1);
    }
}
