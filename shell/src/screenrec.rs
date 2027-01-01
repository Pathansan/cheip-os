//! The screen as a video. The shell draws all there is on the screen, so each
//! finished picture is taken on the GPU before it is shown: made smaller and
//! turned into the format of the video encoder (NV12) by one shader. Only that
//! comes back to the processor, an eighth of what the screen holds, and one
//! picture later, so that nothing waits for the GPU.
//!
//! All of the GL is on the interface thread, as in yuvgl.rs. A screen that
//! stands still gives no new pictures: the last one goes in again once a second.

use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gstreamer::{self as gst, prelude::*};
use gstreamer_app as gst_app;
use slint::ComponentHandle;

use crate::controller::{shared, toast, ui_handle};
use crate::Shell;

macro_rules! gl_api {
    ($($name:ident: $sym:literal ($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        struct Gl { $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }
        impl Gl {
            fn load() -> Option<Gl> {
                Some(Gl { $($name: {
                    let p = address($sym);
                    if p == 0 {
                        return None;
                    }
                    unsafe { std::mem::transmute::<usize, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(p) }
                },)* })
            }
        }
    };
}

gl_api! {
    get: c"glGetIntegerv" (u32, *mut i32);
    gen_textures: c"glGenTextures" (i32, *mut u32);
    delete_textures: c"glDeleteTextures" (i32, *const u32);
    active_texture: c"glActiveTexture" (u32);
    bind_texture: c"glBindTexture" (u32, u32);
    tex_parameter: c"glTexParameteri" (u32, u32, i32);
    tex_image: c"glTexImage2D" (u32, i32, i32, i32, i32, i32, u32, u32, *const c_void);
    copy_tex: c"glCopyTexSubImage2D" (u32, i32, i32, i32, i32, i32, i32, i32);
    gen_framebuffers: c"glGenFramebuffers" (i32, *mut u32);
    delete_framebuffers: c"glDeleteFramebuffers" (i32, *const u32);
    bind_framebuffer: c"glBindFramebuffer" (u32, u32);
    framebuffer_texture: c"glFramebufferTexture2D" (u32, u32, u32, u32, i32);
    framebuffer_status: c"glCheckFramebufferStatus" (u32) -> u32;
    viewport: c"glViewport" (i32, i32, i32, i32);
    disable: c"glDisable" (u32);
    color_mask: c"glColorMask" (u8, u8, u8, u8);
    clear: c"glClear" (u32);
    create_shader: c"glCreateShader" (u32) -> u32;
    shader_source: c"glShaderSource" (u32, i32, *const *const c_char, *const i32);
    compile_shader: c"glCompileShader" (u32);
    delete_shader: c"glDeleteShader" (u32);
    create_program: c"glCreateProgram" () -> u32;
    delete_program: c"glDeleteProgram" (u32);
    attach_shader: c"glAttachShader" (u32, u32);
    bind_attrib: c"glBindAttribLocation" (u32, u32, *const c_char);
    link_program: c"glLinkProgram" (u32);
    get_program: c"glGetProgramiv" (u32, u32, *mut i32);
    use_program: c"glUseProgram" (u32);
    uniform_location: c"glGetUniformLocation" (u32, *const c_char) -> i32;
    uniform_int: c"glUniform1i" (i32, i32);
    uniform_vec2: c"glUniform2f" (i32, f32, f32);
    gen_buffers: c"glGenBuffers" (i32, *mut u32);
    delete_buffers: c"glDeleteBuffers" (i32, *const u32);
    bind_buffer: c"glBindBuffer" (u32, u32);
    buffer_data: c"glBufferData" (u32, isize, *const c_void, u32);
    enable_attrib: c"glEnableVertexAttribArray" (u32);
    attrib_pointer: c"glVertexAttribPointer" (u32, i32, u32, u8, i32, *const c_void);
    draw_arrays: c"glDrawArrays" (u32, i32, i32);
    read_pixels: c"glReadPixels" (i32, i32, i32, i32, u32, u32, *mut c_void);
    map: c"glMapBufferRange" (u32, isize, isize, u32) -> *const u8;
    unmap: c"glUnmapBuffer" (u32) -> u8;
}

fn sym(lib: &CStr, name: &CStr) -> usize {
    unsafe {
        let h = libc::dlopen(lib.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL);
        if h.is_null() {
            return 0;
        }
        libc::dlsym(h, name.as_ptr()) as usize
    }
}

fn address(name: &CStr) -> usize {
    match sym(c"libGLESv2.so.2", name) {
        0 => match sym(c"libEGL.so.1", c"eglGetProcAddress") {
            0 => 0,
            p => unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(*const c_char) -> usize>(p)(name.as_ptr()) },
        },
        p => p,
    }
}

/// The size of what is drawn on now, in its own pixels
fn surface_size() -> Option<(i32, i32)> {
    let egl = |n: &CStr| Some(sym(c"libEGL.so.1", n)).filter(|p| *p != 0);
    let (d, s, q) = (egl(c"eglGetCurrentDisplay")?, egl(c"eglGetCurrentSurface")?, egl(c"eglQuerySurface")?);
    unsafe {
        let d = std::mem::transmute::<usize, unsafe extern "C" fn() -> usize>(d)();
        let s = std::mem::transmute::<usize, unsafe extern "C" fn(i32) -> usize>(s)(0x3059); // EGL_DRAW
        let q = std::mem::transmute::<usize, unsafe extern "C" fn(usize, usize, i32, *mut i32) -> u32>(q);
        let (mut w, mut h) = (0, 0);
        if d == 0 || s == 0 || q(d, s, 0x3057, &mut w) == 0 || q(d, s, 0x3056, &mut h) == 0 {
            return None;
        }
        (w > 0 && h > 0).then_some((w, h))
    }
}

const TEX: u32 = 0x0DE1;
const FBO: u32 = 0x8D40;
const RGB: u32 = 0x1907;
const RGBA: u32 = 0x1908;
const BYTE: u32 = 0x1401;
const PACK: u32 = 0x88EB; // GL_PIXEL_PACK_BUFFER

const VERTEX: &CStr = c"attribute vec2 at; void main() { gl_Position = vec4(at, 0.0, 1.0); }";
/// Each pixel written holds four bytes of the picture: four of Y in the upper
/// two thirds, U V U V below. BT.709, 16 to 235
const FRAGMENT: &CStr = c"precision highp float;
uniform sampler2D screen; uniform vec2 size;
vec3 at(float x, float y) { return texture2D(screen, vec2(x / size.x, 1.0 - y / size.y)).rgb; }
float luma(vec3 c) { return 0.0627 + dot(c, vec3(0.1826, 0.6142, 0.0620)); }
vec2 chroma(vec3 c) { return 0.5020 + vec2(dot(c, vec3(-0.1006, -0.3386, 0.4392)), dot(c, vec3(0.4392, -0.3989, -0.0403))); }
void main() {
    float x = floor(gl_FragCoord.x) * 4.0;
    float y = floor(gl_FragCoord.y);
    if (y < size.y) {
        gl_FragColor = vec4(luma(at(x + 0.5, y + 0.5)), luma(at(x + 1.5, y + 0.5)), luma(at(x + 2.5, y + 0.5)), luma(at(x + 3.5, y + 0.5)));
    } else {
        y = (y - size.y) * 2.0 + 1.0;
        gl_FragColor = vec4(chroma(at(x + 1.0, y)), chroma(at(x + 3.0, y)));
    }
}";

/// The size of the video for a screen: 720 on the short side at most, whole
/// blocks of 16 for the encoder
fn video_size(w: i32, h: i32) -> (i32, i32) {
    let k = (720.0 / w.min(h) as f32).min(1.0);
    let block = |v: i32| ((v as f32 * k / 16.0).round() as i32 * 16).max(16);
    (block(w), block(h))
}

struct Grabber {
    gl: Gl,
    program: u32,
    quad: u32,
    /// the screen as drawn, and the small picture made of it
    tex: [u32; 2],
    fbo: u32,
    /// where the GPU puts the small picture: one is filled while the other,
    /// filled a picture ago, is read
    pbo: [u32; 2],
    waiting: [Option<gst::ClockTime>; 2],
    next: usize,
    from: (i32, i32),
    to: (i32, i32),
}

impl Grabber {
    fn new() -> Option<Self> {
        let (gl, from) = (Gl::load()?, surface_size()?);
        let to = video_size(from.0, from.1);
        unsafe {
            let mut version = 0;
            (gl.get)(0x821B, &mut version); // GL_MAJOR_VERSION
            if version < 3 {
                eprintln!("screen recording: needs OpenGL ES 3");
                return None;
            }
            let program = (gl.create_program)();
            for (kind, src) in [(0x8B31, VERTEX), (0x8B30, FRAGMENT)] {
                let s = (gl.create_shader)(kind);
                (gl.shader_source)(s, 1, &src.as_ptr(), std::ptr::null());
                (gl.compile_shader)(s);
                (gl.attach_shader)(program, s);
                (gl.delete_shader)(s);
            }
            (gl.bind_attrib)(program, 0, c"at".as_ptr());
            (gl.link_program)(program);
            let mut ok = 0;
            (gl.get_program)(program, 0x8B82, &mut ok); // GL_LINK_STATUS
            if ok == 0 {
                eprintln!("screen recording: the GPU did not take the shader");
                (gl.delete_program)(program);
                return None;
            }
            (gl.use_program)(program);
            (gl.uniform_int)((gl.uniform_location)(program, c"screen".as_ptr()), 0);
            (gl.uniform_vec2)((gl.uniform_location)(program, c"size".as_ptr()), to.0 as f32, to.1 as f32);
            (gl.use_program)(0);
            let mut quad = 0;
            (gl.gen_buffers)(1, &mut quad);
            (gl.bind_buffer)(0x8892, quad);
            let at: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
            (gl.buffer_data)(0x8892, 32, at.as_ptr() as *const _, 0x88E4); // GL_STATIC_DRAW
            (gl.bind_buffer)(0x8892, 0);
            let mut pbo = [0u32; 2];
            (gl.gen_buffers)(2, pbo.as_mut_ptr());
            for b in pbo {
                (gl.bind_buffer)(PACK, b);
                (gl.buffer_data)(PACK, (to.0 * to.1 * 3 / 2) as isize, std::ptr::null(), 0x88E1); // GL_STREAM_READ
            }
            (gl.bind_buffer)(PACK, 0);
            let mut old_fbo = 0;
            (gl.get)(0x8CA6, &mut old_fbo); // GL_FRAMEBUFFER_BINDING
            let mut tex = [0u32; 2];
            (gl.gen_textures)(2, tex.as_mut_ptr());
            (gl.active_texture)(0x84C0);
            // the screen has no alpha, and a copy may not add one
            for (t, (w, h), kind) in [(tex[0], from, RGB), (tex[1], (to.0 / 4, to.1 * 3 / 2), RGBA)] {
                (gl.bind_texture)(TEX, t);
                (gl.tex_parameter)(TEX, 0x2801, 0x2601); // MIN_FILTER LINEAR
                (gl.tex_parameter)(TEX, 0x2800, 0x2601); // MAG_FILTER LINEAR
                (gl.tex_parameter)(TEX, 0x2802, 0x812F); // WRAP_S CLAMP_TO_EDGE
                (gl.tex_parameter)(TEX, 0x2803, 0x812F); // WRAP_T CLAMP_TO_EDGE
                (gl.tex_image)(TEX, 0, kind as i32, w, h, 0, kind, BYTE, std::ptr::null());
            }
            (gl.bind_texture)(TEX, 0);
            let mut fbo = 0;
            (gl.gen_framebuffers)(1, &mut fbo);
            (gl.bind_framebuffer)(FBO, fbo);
            (gl.framebuffer_texture)(FBO, 0x8CE0, TEX, tex[1], 0);
            let ok = (gl.framebuffer_status)(FBO) == 0x8CD5;
            (gl.bind_framebuffer)(FBO, old_fbo as u32);
            let g = Grabber { gl, program, quad, tex, fbo, pbo, waiting: [None; 2], next: 0, from, to };
            if !ok {
                eprintln!("screen recording: the GPU cannot draw the small picture");
                g.free();
                return None;
            }
            Some(g)
        }
    }

    /// The picture just drawn, on its way to the processor
    fn grab(&mut self, at: gst::ClockTime) {
        let gl = &self.gl;
        unsafe {
            let (mut old_fbo, mut old_view) = (0i32, [0i32; 4]);
            (gl.get)(0x8CA6, &mut old_fbo);
            (gl.get)(0x0BA2, old_view.as_mut_ptr()); // GL_VIEWPORT
            (gl.active_texture)(0x84C0);
            (gl.bind_texture)(TEX, self.tex[0]);
            (gl.copy_tex)(TEX, 0, 0, 0, 0, 0, self.from.0, self.from.1);
            (gl.bind_framebuffer)(FBO, self.fbo);
            let (w, h) = (self.to.0 / 4, self.to.1 * 3 / 2);
            (gl.viewport)(0, 0, w, h);
            for cap in [0x0BE2, 0x0C11, 0x0B71, 0x0B90, 0x0B44] {
                (gl.disable)(cap); // blending, scissor, depth, stencil, culling
            }
            (gl.color_mask)(1, 1, 1, 1);
            (gl.clear)(0x4000);
            (gl.use_program)(self.program);
            (gl.bind_buffer)(0x8892, self.quad);
            (gl.enable_attrib)(0);
            (gl.attrib_pointer)(0, 2, 0x1406, 0, 0, std::ptr::null());
            (gl.draw_arrays)(5, 0, 4); // GL_TRIANGLE_STRIP
            (gl.bind_buffer)(PACK, self.pbo[self.next]);
            (gl.read_pixels)(0, 0, w, h, RGBA, BYTE, std::ptr::null_mut());
            self.waiting[self.next] = Some(at);
            self.next ^= 1;
            (gl.bind_buffer)(PACK, 0);
            (gl.bind_buffer)(0x8892, 0);
            (gl.use_program)(0);
            (gl.bind_texture)(TEX, 0);
            (gl.bind_framebuffer)(FBO, old_fbo as u32);
            (gl.viewport)(old_view[0], old_view[1], old_view[2], old_view[3]);
        }
    }

    /// The picture taken before the last one (or the last, when no more come)
    fn fetch(&mut self) -> Option<(gst::ClockTime, Vec<u8>)> {
        let n = if self.waiting[self.next].is_some() { self.next } else { self.next ^ 1 };
        let at = self.waiting[n].take()?;
        let size = (self.to.0 * self.to.1 * 3 / 2) as usize;
        unsafe {
            (self.gl.bind_buffer)(PACK, self.pbo[n]);
            let p = (self.gl.map)(PACK, 0, size as isize, 1); // GL_MAP_READ_BIT
            let data = (!p.is_null()).then(|| std::slice::from_raw_parts(p, size).to_vec());
            if data.is_some() {
                (self.gl.unmap)(PACK);
            }
            (self.gl.bind_buffer)(PACK, 0);
            data.map(|d| (at, d))
        }
    }

    fn free(&self) {
        let gl = &self.gl;
        unsafe {
            (gl.delete_framebuffers)(1, &self.fbo);
            (gl.delete_textures)(2, self.tex.as_ptr());
            (gl.delete_buffers)(2, self.pbo.as_ptr());
            (gl.delete_buffers)(1, &self.quad);
            (gl.delete_program)(self.program);
        }
    }
}

struct Recording {
    grabber: Grabber,
    pipe: gst::Pipeline,
    src: gst_app::AppSrc,
    path: PathBuf,
    started: Instant,
    /// when the last picture was taken, and the last one handed on
    taken: Option<Instant>,
    last: Option<(gst::ClockTime, Vec<u8>)>,
    ticks: slint::Timer,
}

thread_local! {
    static REC: RefCell<Option<Recording>> = const { RefCell::new(None) };
}

/// 30 pictures a second, with some room for a screen that draws 60
const APART: Duration = Duration::from_millis(28);

impl Recording {
    fn now(&self) -> Option<gst::ClockTime> {
        self.pipe.current_running_time()
    }

    /// One picture to the encoder, never at or before the time of the last
    fn push(&mut self, at: gst::ClockTime, data: Vec<u8>) {
        if self.last.as_ref().is_some_and(|(l, _)| at <= *l) {
            return;
        }
        // the encoder is behind: a picture less, the memory stays free
        if self.src.current_level_bytes() < 6 * data.len() as u64 {
            let mut b = gst::Buffer::from_slice(data.clone());
            if let Some(b) = b.get_mut() {
                b.set_pts(at);
            }
            let _ = self.src.push_buffer(b);
        }
        self.last = Some((at, data));
    }

    fn drain(&mut self) {
        if let Some((at, d)) = self.grabber.fetch() {
            self.push(at, d);
        }
    }

    fn again(&mut self) {
        if let (Some(at), Some((_, d))) = (self.now(), self.last.clone()) {
            self.push(at, d);
        }
    }
}

pub fn active() -> bool {
    REC.with(|r| r.try_borrow().map(|r| r.is_some()).unwrap_or(true))
}

/// The interface has drawn a picture and shows it next
pub fn frame() {
    REC.with(|r| {
        let Ok(mut r) = r.try_borrow_mut() else { return };
        let Some(r) = r.as_mut() else { return };
        if r.taken.is_some_and(|t| t.elapsed() < APART) {
            return;
        }
        let Some(at) = r.now() else { return };
        r.taken = Some(Instant::now());
        r.drain();
        r.grabber.grab(at);
    });
}

fn make(name: &str) -> Result<gst::Element, String> {
    gst::ElementFactory::make(name).build().map_err(|_| format!("GStreamer element {name} missing"))
}

fn pipeline(size: (i32, i32), rot: u32, mic: bool, path: &std::path::Path) -> Result<(gst::Pipeline, gst_app::AppSrc), String> {
    let caps = gst::Caps::builder("video/x-raw")
        .field("format", "NV12")
        .field("width", size.0)
        .field("height", size.1)
        .field("framerate", gst::Fraction::new(30, 1))
        .field("colorimetry", "bt709")
        .build();
    let src = gst_app::AppSrc::builder().caps(&caps).format(gst::Format::Time).is_live(true).build();
    let (enc, format) = crate::camera::encoder()?;
    let pipe = gst::Pipeline::new();
    let q = make("queue")?;
    let conv = make("videoconvert")?;
    let raw = make("capsfilter")?;
    raw.set_property("caps", gst::Caps::builder("video/x-raw").field("format", format).build());
    let flip = make("videoflip")?;
    flip.set_property_from_str("method", crate::camera::flip_method(rot, false));
    let after = make("capsfilter")?;
    if format == "NV12" {
        after.set_property("caps", gst::Caps::builder("video/x-h264").field("profile", "high").field("level", "4").build());
    }
    let (parse, mux, file) = (make("h264parse")?, make("mp4mux")?, make("filesink")?);
    file.set_property("location", path.to_string_lossy().to_string());
    let chain = [src.upcast_ref(), &q, &conv, &raw, &flip, &enc, &after, &parse, &mux, &file];
    pipe.add_many(chain).map_err(|e| e.to_string())?;
    gst::Element::link_many(chain).map_err(|e| e.to_string())?;
    if mic {
        let (asrc, aconv, ares, acaps, aq, aconv2) = (make("alsasrc")?, make("audioconvert")?, make("audioresample")?, make("capsfilter")?, make("queue")?, make("audioconvert")?);
        acaps.set_property("caps", gst::Caps::builder("audio/x-raw").field("format", crate::camera::MIC_FORMAT).field("rate", 48000i32).field("channels", 1i32).build());
        crate::camera::louder(&acaps);
        let aenc = make("fdkaacenc").or_else(|_| make("avenc_aac"))?;
        let sound = [&asrc, &aconv, &ares, &acaps, &aq, &aconv2, &aenc];
        pipe.add_many(sound).map_err(|e| e.to_string())?;
        gst::Element::link_many(sound).map_err(|e| e.to_string())?;
        aenc.link(&mux).map_err(|e| e.to_string())?;
    }
    Ok((pipe, src))
}

fn pref(k: &str) -> bool {
    shared().and_then(|st| st.try_borrow().ok().map(|s| s.store.data.prefs.get(k).is_some_and(|v| v == "1"))).unwrap_or(false)
}

fn begin() -> Result<(), String> {
    if !crate::media::gst_ready() {
        return Err("GStreamer not available".into());
    }
    let grabber = Grabber::new().ok_or("the screen is not drawn by the GPU")?;
    let path = crate::camera::new_path("Videos", "Screen", "mp4");
    // a turned screen: what is drawn lies on its side in the picture
    let rot = (360 - crate::ctl_rotate::current()) % 360;
    let mut mic = pref("p_rec_mic");
    let made = loop {
        let made = pipeline(grabber.to, rot, mic, &path).and_then(|(p, s)| match p.set_state(gst::State::Playing) {
            Ok(_) => Ok((p, s)),
            Err(e) => {
                let why = p.bus().and_then(|b| b.pop_filtered(&[gst::MessageType::Error])).and_then(|m| match m.view() {
                    gst::MessageView::Error(e) => Some(format!("{} ({})", e.error(), e.debug().unwrap_or_default())),
                    _ => None,
                });
                let _ = p.set_state(gst::State::Null);
                Err(format!("{e} {}", why.unwrap_or_default()))
            }
        });
        match made {
            // the encoder of the chip, then the microphone: once each without
            Err(e) if crate::camera::hardware_failed(&e) => eprintln!("screen recording: {e}"),
            Err(e) if mic => {
                eprintln!("screen recording: without the microphone: {e}");
                mic = false;
            }
            other => break other,
        }
    };
    let (pipe, src) = match made {
        Ok(m) => m,
        Err(e) => {
            grabber.free();
            let _ = std::fs::remove_file(&path);
            return Err(e);
        }
    };
    eprintln!("screen recording: {:?} to {:?}, turned {rot}, microphone {mic}", grabber.from, grabber.to);
    let ticks = slint::Timer::default();
    ticks.start(slint::TimerMode::Repeated, Duration::from_millis(250), tick);
    REC.with(|r| *r.borrow_mut() = Some(Recording { grabber, pipe, src, path, started: Instant::now(), taken: None, last: None, ticks }));
    Ok(())
}

/// Four times a second: the time, the last picture of a screen that stopped
/// moving, and whether all is well
fn tick() {
    let Some(ui) = ui_handle() else { return };
    let (secs, failed) = REC.with(|r| {
        let mut r = r.borrow_mut();
        let Some(r) = r.as_mut() else { return (0, None) };
        if r.taken.is_none_or(|t| t.elapsed() > Duration::from_millis(200)) {
            r.drain();
        }
        if let (Some(now), Some((at, _))) = (r.now(), r.last.as_ref()) {
            if now.saturating_sub(*at) > gst::ClockTime::from_seconds(1) {
                r.again();
            }
        }
        let failed = r.pipe.bus().and_then(|b| b.pop_filtered(&[gst::MessageType::Error])).map(|m| match m.view() {
            gst::MessageView::Error(e) => format!("{} ({})", e.error(), e.debug().unwrap_or_default()),
            _ => String::new(),
        });
        (r.started.elapsed().as_secs(), failed)
    });
    let g = ui.global::<Shell>();
    let t: slint::SharedString = format!("{}:{:02}", secs / 60, secs % 60).into();
    if g.get_rec_time() != t {
        g.set_rec_time(t);
    }
    if let Some(e) = failed {
        eprintln!("screen recording: {e}");
        crate::camera::hardware_failed(&e);
        end(&ui);
        toast(&ui, "The screen recording stopped early");
    } else if g.get_screen_off() {
        end(&ui);
    }
}

fn end(ui: &crate::AppWindow) {
    let Some(mut r) = REC.with(|r| r.borrow_mut().take()) else { return };
    r.ticks.stop();
    r.drain();
    // the last picture lasts to the end
    r.again();
    r.grabber.free();
    let g = ui.global::<Shell>();
    g.set_recording(false);
    push(ui, false);
    let (pipe, src, path) = (r.pipe, r.src, r.path);
    // closing the file takes a moment: off the interface thread
    std::thread::spawn(move || {
        pipe.send_event(gst::event::Eos::new());
        let _ = src.end_of_stream();
        let done = pipe.bus().and_then(|b| b.timed_pop_filtered(gst::ClockTime::from_seconds(10), &[gst::MessageType::Eos, gst::MessageType::Error]));
        let ok = done.is_some_and(|m| matches!(m.view(), gst::MessageView::Eos(_)));
        let _ = pipe.set_state(gst::State::Null);
        eprintln!("screen recording: {} {}", if ok { "saved" } else { "not closed cleanly:" }, path.display());
        let _ = slint::invoke_from_event_loop(move || {
            let (Some(ui), Some(st)) = (ui_handle(), shared()) else { return };
            if !ok {
                toast(&ui, "Couldn't save the screen recording");
                return;
            }
            if let Ok(mut s) = st.try_borrow_mut() {
                crate::controller::post(&ui, &mut s, "files", "Screen recording saved", "In Videos", crate::feedback::Sound::Lock);
            }
            crate::ctl_files::index(&ui, &st, true);
        });
    });
}

/// The button in quick settings follows
fn push(ui: &crate::AppWindow, on: bool) {
    if let Some(st) = shared() {
        if let Ok(mut s) = st.try_borrow_mut() {
            if let Some(t) = s.toggles.iter_mut().find(|t| t.id == "rec") {
                t.on = on;
            }
            crate::controller::push_toggles(ui, &s);
        }
    }
}

/// The button: starts once quick settings are out of the picture, or ends
pub fn toggle(ui: &crate::AppWindow) {
    if active() {
        end(ui);
        return;
    }
    ui.global::<Shell>().set_controls_open(false);
    slint::Timer::single_shot(Duration::from_millis(900), || {
        let Some(ui) = ui_handle() else { return };
        if active() {
            return;
        }
        match begin() {
            Ok(()) => {
                let g = ui.global::<Shell>();
                g.set_rec_time("0:00".into());
                g.set_recording(true);
                push(&ui, true);
            }
            Err(e) => {
                eprintln!("screen recording: {e}");
                toast(&ui, "Screen recording is not available");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_video_fits_the_encoder() {
        assert_eq!(video_size(1080, 1920), (720, 1280));
        assert_eq!(video_size(1440, 2560), (720, 1280));
        assert_eq!(video_size(720, 1280), (720, 1280));
        // never larger than the screen, always whole blocks
        assert_eq!(video_size(480, 800), (480, 800));
        let (w, h) = video_size(1080, 2340);
        assert!(w % 16 == 0 && h % 16 == 0 && w == 720 && (h - 1560).abs() <= 8);
    }
}
