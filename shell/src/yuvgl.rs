//! Video frames as the decoder makes them (planar YUV 4:2:0), turned into
//! pictures by the GPU. On one 1 GHz core the conversion to RGBA, the copies
//! and the uploads of four bytes per pixel cost more than decoding the video;
//! here the planes go up straight from the decoder's memory (1.5 bytes
//! per pixel) and a small shader does the rest.
//!
//! Everything runs on the UI thread between two frames, where the shell's GL
//! context stays current. The renderer sets its whole state again when a frame
//! starts; only the framebuffer, the viewport and the active texture unit are
//! put back.

use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr};
use std::num::NonZeroU32;

use gstreamer as gst;
use gstreamer_video::{self as gst_video, prelude::*};

macro_rules! gl_api {
    ($($name:ident: $sym:literal ($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        struct Gl { $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }
        impl Gl {
            fn load() -> Option<Gl> {
                let gpa = sym(c"libEGL.so.1", c"eglGetProcAddress");
                if gpa == 0 {
                    return None;
                }
                let gpa: unsafe extern "C" fn(*const c_char) -> usize = unsafe { std::mem::transmute(gpa) };
                Some(Gl { $($name: {
                    let mut p = sym(c"libGLESv2.so.2", $sym);
                    if p == 0 {
                        p = unsafe { gpa($sym.as_ptr()) };
                    }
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
    active_texture: c"glActiveTexture" (u32);
    bind_texture: c"glBindTexture" (u32, u32);
    tex_parameter: c"glTexParameteri" (u32, u32, i32);
    tex_image: c"glTexImage2D" (u32, i32, i32, i32, i32, i32, u32, u32, *const c_void);
    tex_sub_image: c"glTexSubImage2D" (u32, i32, i32, i32, i32, i32, u32, u32, *const c_void);
    pixel_store: c"glPixelStorei" (u32, i32);
    gen_framebuffers: c"glGenFramebuffers" (i32, *mut u32);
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
    create_program: c"glCreateProgram" () -> u32;
    attach_shader: c"glAttachShader" (u32, u32);
    bind_attrib: c"glBindAttribLocation" (u32, u32, *const c_char);
    link_program: c"glLinkProgram" (u32);
    get_program: c"glGetProgramiv" (u32, u32, *mut i32);
    use_program: c"glUseProgram" (u32);
    uniform_location: c"glGetUniformLocation" (u32, *const c_char) -> i32;
    uniform_int: c"glUniform1i" (i32, i32);
    uniform_vec4: c"glUniform4fv" (i32, i32, *const f32);
    gen_buffers: c"glGenBuffers" (i32, *mut u32);
    bind_buffer: c"glBindBuffer" (u32, u32);
    buffer_data: c"glBufferData" (u32, isize, *const c_void, u32);
    enable_attrib: c"glEnableVertexAttribArray" (u32);
    attrib_pointer: c"glVertexAttribPointer" (u32, i32, u32, u8, i32, *const c_void);
    draw_arrays: c"glDrawArrays" (u32, i32, i32);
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

/// Whether this thread has a GL context now (the UI thread on the GPU has)
pub fn available() -> bool {
    let p = sym(c"libEGL.so.1", c"eglGetCurrentContext");
    if p == 0 {
        return false;
    }
    let ctx: unsafe extern "C" fn() -> usize = unsafe { std::mem::transmute(p) };
    unsafe { ctx() != 0 }
}

const TEX: u32 = 0x0DE1;
const FBO: u32 = 0x8D40;
const LUMINANCE: u32 = 0x1909;
const LUMINANCE_ALPHA: u32 = 0x190A;
const BYTE: u32 = 0x1401;

const VERTEX: &CStr = c"attribute vec2 at; uniform vec4 span; varying vec2 luma; varying vec2 chroma;
void main() { vec2 t = at * 0.5 + 0.5; luma = t * span.xy; chroma = t * span.zw; gl_Position = vec4(at, 0.0, 1.0); }";
const FRAGMENT: &CStr = c"precision mediump float;
varying highp vec2 luma; varying highp vec2 chroma;
uniform lowp sampler2D ty; uniform lowp sampler2D tu; uniform lowp sampler2D tv;
uniform vec4 rgb[3];
void main() {
    vec4 c = vec4(texture2D(ty, luma).r, texture2D(tu, chroma).r, texture2D(tv, chroma).r, 1.0);
    gl_FragColor = vec4(dot(c, rgb[0]), dot(c, rgb[1]), dot(c, rgb[2]), 1.0);
}";

/// The same for NV12, what video hardware makes: U and V side by side in one
/// plane, a texture of two bytes a pixel
const FRAGMENT_NV12: &CStr = c"precision mediump float;
varying highp vec2 luma; varying highp vec2 chroma;
uniform lowp sampler2D ty; uniform lowp sampler2D tu;
uniform vec4 rgb[3];
void main() {
    vec4 c = vec4(texture2D(ty, luma).r, texture2D(tu, chroma).ra, 1.0);
    gl_FragColor = vec4(dot(c, rgb[0]), dot(c, rgb[1]), dot(c, rgb[2]), 1.0);
}";

struct Program {
    id: u32,
    span: i32,
    rgb: i32,
}

impl Program {
    unsafe fn new(gl: &Gl, fragment: &CStr) -> Option<Self> {
        let id = (gl.create_program)();
        for (kind, src) in [(0x8B31, VERTEX), (0x8B30, fragment)] {
            let s = (gl.create_shader)(kind);
            (gl.shader_source)(s, 1, &src.as_ptr(), std::ptr::null());
            (gl.compile_shader)(s);
            (gl.attach_shader)(id, s);
        }
        (gl.bind_attrib)(id, 0, c"at".as_ptr());
        (gl.link_program)(id);
        let mut ok = 0;
        (gl.get_program)(id, 0x8B82, &mut ok); // GL_LINK_STATUS
        if ok == 0 {
            eprintln!("video: the GPU did not take the YUV shader");
            return None;
        }
        (gl.use_program)(id);
        for (i, n) in [c"ty", c"tu", c"tv"].into_iter().enumerate() {
            (gl.uniform_int)((gl.uniform_location)(id, n.as_ptr()), i as i32);
        }
        Some(Program { id, span: (gl.uniform_location)(id, c"span".as_ptr()), rgb: (gl.uniform_location)(id, c"rgb".as_ptr()) })
    }
}

struct Converter {
    gl: Gl,
    /// I420, NV12
    programs: [Program; 2],
    quad: u32,
    /// one for each picture in `out`, tied to it when the size changes
    fbo: [u32; 2],
    /// Two sets in turn, like the pictures: writing into one the GPU still
    /// reads from makes the driver wait or copy
    planes: [[u32; 3]; 2],
    /// width, height, format
    plane_size: [[(i32, i32, u32); 3]; 2],
    /// Two pictures in turn: one may still be on its way to the screen
    out: [u32; 2],
    size: (i32, i32),
    next: usize,
}

/// The rows of the matrix from Y, U, V as sampled (0 to 1) to R, G, B
fn matrix(info: &gst_video::VideoInfo) -> [f32; 12] {
    let c = info.colorimetry();
    let (kr, kb) = match c.matrix() {
        gst_video::VideoColorMatrix::Bt709 => (0.2126, 0.0722),
        gst_video::VideoColorMatrix::Bt2020 => (0.2627, 0.0593),
        _ => (0.299f32, 0.114f32),
    };
    let kg = 1.0 - kr - kb;
    let full = c.range() == gst_video::VideoColorRange::Range0_255;
    let (ys, cs, y0) = if full { (1.0, 1.0, 0.0) } else { (255.0 / 219.0, 255.0 / 224.0, 16.0 / 255.0) };
    let mid = 128.0 / 255.0;
    let (rv, bu) = (2.0 * (1.0 - kr) * cs, 2.0 * (1.0 - kb) * cs);
    let (gu, gv) = (-bu * kb / kg, -rv * kr / kg);
    [
        ys, 0.0, rv, -ys * y0 - rv * mid, //
        ys, gu, gv, -ys * y0 - (gu + gv) * mid, //
        ys, bu, 0.0, -ys * y0 - bu * mid,
    ]
}

impl Converter {
    fn new() -> Option<Self> {
        let gl = Gl::load()?;
        unsafe {
            let programs = [Program::new(&gl, FRAGMENT)?, Program::new(&gl, FRAGMENT_NV12)?];
            let mut quad = 0;
            (gl.gen_buffers)(1, &mut quad);
            (gl.bind_buffer)(0x8892, quad);
            let at: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
            (gl.buffer_data)(0x8892, 32, at.as_ptr() as *const _, 0x88E4); // GL_STATIC_DRAW
            let mut fbo = [0u32; 2];
            (gl.gen_framebuffers)(2, fbo.as_mut_ptr());
            let mut t = [0u32; 8];
            (gl.gen_textures)(8, t.as_mut_ptr());
            (gl.active_texture)(0x84C0);
            for t in t {
                (gl.bind_texture)(TEX, t);
                (gl.tex_parameter)(TEX, 0x2801, 0x2601); // MIN_FILTER LINEAR
                (gl.tex_parameter)(TEX, 0x2800, 0x2601); // MAG_FILTER LINEAR
                (gl.tex_parameter)(TEX, 0x2802, 0x812F); // WRAP_S CLAMP_TO_EDGE
                (gl.tex_parameter)(TEX, 0x2803, 0x812F); // WRAP_T CLAMP_TO_EDGE
            }
            Some(Converter {
                gl,
                programs,
                quad,
                fbo,
                planes: [[t[0], t[1], t[2]], [t[5], t[6], t[7]]],
                plane_size: [[(0, 0, 0); 3]; 2],
                out: [t[3], t[4]],
                size: (0, 0),
                next: 0,
            })
        }
    }

    fn convert(&mut self, frame: &gst_video::VideoFrameRef<&gst::BufferRef>) -> Option<(NonZeroU32, u32, u32)> {
        let info = frame.info();
        let (w, h) = (info.width() as i32, info.height() as i32);
        let gl = &self.gl;
        let n = self.next;
        let nv12 = info.format() == gst_video::VideoFormat::Nv12;
        unsafe {
            (gl.pixel_store)(0x0CF5, 1); // GL_UNPACK_ALIGNMENT
            let mut span = [0f32; 4];
            for i in 0..if nv12 { 2 } else { 3 } {
                // the rows with their padding, which GLES 2 cannot skip; the coordinates leave it out
                let (pw, ph) = if i == 0 { (w, h) } else { ((w + 1) / 2, (h + 1) / 2) };
                // bytes a pixel: two where U and V share a plane
                let (px, kind) = if nv12 && i == 1 { (2, LUMINANCE_ALPHA) } else { (1, LUMINANCE) };
                let data = frame.plane_data(i as u32).ok()?;
                let stride = frame.plane_stride()[i];
                if stride < pw * px || stride % px != 0 || data.len() < (stride * (ph - 1) + pw * px) as usize {
                    return None;
                }
                // the last row may end with its pixels: it goes up on its own then
                let whole = if data.len() >= (stride * ph) as usize { ph } else { ph - 1 };
                let across = stride / px;
                (gl.active_texture)(0x84C0 + i as u32);
                (gl.bind_texture)(TEX, self.planes[n][i]);
                if self.plane_size[n][i] != (across, ph, kind) {
                    self.plane_size[n][i] = (across, ph, kind);
                    (gl.tex_image)(TEX, 0, kind as i32, across, ph, 0, kind, BYTE, std::ptr::null());
                }
                (gl.tex_sub_image)(TEX, 0, 0, 0, across, whole, kind, BYTE, data.as_ptr() as *const _);
                if whole < ph {
                    let last = data[(stride * whole) as usize..].as_ptr();
                    (gl.tex_sub_image)(TEX, 0, 0, whole, pw, 1, kind, BYTE, last as *const _);
                }
                let at = if i == 0 { 0 } else { 2 };
                span[at] = pw as f32 / across as f32;
                span[at + 1] = 1.0;
            }
            (gl.pixel_store)(0x0CF5, 4);
            let out = self.out[n];
            self.next ^= 1;
            let (mut old_fbo, mut old_view) = (0i32, [0i32; 4]);
            (gl.get)(0x8CA6, &mut old_fbo); // GL_FRAMEBUFFER_BINDING
            (gl.get)(0x0BA2, old_view.as_mut_ptr()); // GL_VIEWPORT
            let mut ok = true;
            if self.size != (w, h) {
                (gl.active_texture)(0x84C0);
                for (t, f) in self.out.into_iter().zip(self.fbo) {
                    (gl.bind_texture)(TEX, t);
                    (gl.tex_image)(TEX, 0, 0x1908, w, h, 0, 0x1908, BYTE, std::ptr::null()); // GL_RGBA
                    (gl.bind_framebuffer)(FBO, f);
                    (gl.framebuffer_texture)(FBO, 0x8CE0, TEX, t, 0);
                    ok &= (gl.framebuffer_status)(FBO) == 0x8CD5;
                }
                (gl.bind_texture)(TEX, self.planes[n][0]);
                if ok {
                    self.size = (w, h);
                }
            }
            (gl.bind_framebuffer)(FBO, self.fbo[n]);
            if ok {
                (gl.viewport)(0, 0, w, h);
                for cap in [0x0BE2, 0x0C11, 0x0B71, 0x0B90, 0x0B44] {
                    (gl.disable)(cap); // blending, scissor, depth, stencil, culling
                }
                (gl.color_mask)(1, 1, 1, 1);
                // a tile GPU then has nothing to load back from the old picture
                (gl.clear)(0x4000);
                let program = &self.programs[nv12 as usize];
                (gl.use_program)(program.id);
                (gl.uniform_vec4)(program.span, 1, span.as_ptr());
                (gl.uniform_vec4)(program.rgb, 3, matrix(info).as_ptr());
                (gl.bind_buffer)(0x8892, self.quad);
                (gl.enable_attrib)(0);
                (gl.attrib_pointer)(0, 2, 0x1406, 0, 0, std::ptr::null());
                (gl.draw_arrays)(5, 0, 4); // GL_TRIANGLE_STRIP
            }
            (gl.bind_framebuffer)(FBO, old_fbo as u32);
            (gl.viewport)(old_view[0], old_view[1], old_view[2], old_view[3]);
            (gl.bind_buffer)(0x8892, 0);
            (gl.use_program)(0);
            (gl.active_texture)(0x84C0);
            (gl.bind_texture)(TEX, 0);
            if !ok {
                return None;
            }
            Some((NonZeroU32::new(out)?, w as u32, h as u32))
        }
    }
}

/// The picture of a decoded frame in I420 or NV12, or None where it cannot be made
pub fn picture(sample: &gst::Sample) -> Option<slint::Image> {
    thread_local! {
        // made once and kept: the outer None is "not yet", the inner one "does not work here"
        static CONVERTER: RefCell<Option<Option<Converter>>> = const { RefCell::new(None) };
    }
    if !available() {
        return None;
    }
    let info = gst_video::VideoInfo::from_caps(sample.caps()?).ok()?;
    let frame = gst_video::VideoFrameRef::from_buffer_ref_readable(sample.buffer()?, &info).ok()?;
    let (tex, w, h) = CONVERTER.with(|c| c.borrow_mut().get_or_insert_with(Converter::new).as_mut()?.convert(&frame))?;
    Some(unsafe { slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(tex, (w, h).into()).build() })
}
