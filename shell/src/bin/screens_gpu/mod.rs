//! The phones' own renderer (FemtoVG on OpenGL ES) without a screen, for
//! cheip-screens: the CPU renderer ignores `cache-rendering-hint`, so its
//! pictures cannot show whether a cached part looks right.
use slint::platform::femtovg_renderer::{FemtoVGRenderer, OpenGLInterface};
use slint::platform::{Renderer, WindowAdapter};
use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::num::NonZeroU32;
use std::rc::Rc;

type P = *mut c_void;
type Error = Box<dyn std::error::Error + Send + Sync>;

#[link(name = "EGL")]
extern "C" {
    fn eglGetDisplay(native: P) -> P;
    fn eglInitialize(d: P, major: *mut c_int, minor: *mut c_int) -> u32;
    fn eglBindAPI(api: u32) -> u32;
    fn eglChooseConfig(d: P, attr: *const c_int, out: *mut P, size: c_int, n: *mut c_int) -> u32;
    fn eglCreatePbufferSurface(d: P, c: P, attr: *const c_int) -> P;
    fn eglCreateContext(d: P, c: P, share: P, attr: *const c_int) -> P;
    fn eglMakeCurrent(d: P, draw: P, read: P, ctx: P) -> u32;
    fn eglGetProcAddress(name: *const c_char) -> *const c_void;
}

type ReadPixels = unsafe extern "C" fn(c_int, c_int, c_int, c_int, u32, u32, *mut u8);

struct Offscreen {
    display: P,
    surface: P,
    context: P,
    size: (u32, u32),
    read: ReadPixels,
    frame: Rc<RefCell<Vec<u8>>>,
}

impl Offscreen {
    fn new(w: u32, h: u32, frame: Rc<RefCell<Vec<u8>>>) -> Self {
        // EGL_PLATFORM=surfaceless (Mesa): no display server needed
        unsafe {
            let display = eglGetDisplay(std::ptr::null_mut());
            assert_eq!(eglInitialize(display, std::ptr::null_mut(), std::ptr::null_mut()), 1, "eglInitialize");
            assert_eq!(eglBindAPI(0x30A0), 1, "eglBindAPI");
            // pbuffer, ES 2, RGBA 8888, stencil 8
            let want = [0x3033, 1, 0x3040, 4, 0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3021, 8, 0x3026, 8, 0x3038];
            let (mut config, mut n) = (std::ptr::null_mut(), 0);
            assert!(eglChooseConfig(display, want.as_ptr(), &mut config, 1, &mut n) == 1 && n == 1, "eglChooseConfig");
            let surface = eglCreatePbufferSurface(display, config, [0x3057, w as c_int, 0x3056, h as c_int, 0x3038].as_ptr());
            let context = eglCreateContext(display, config, std::ptr::null_mut(), [0x3098, 2, 0x3038].as_ptr());
            assert!(!surface.is_null() && !context.is_null(), "EGL surface or context");
            let read = eglGetProcAddress(c"glReadPixels".as_ptr());
            assert!(!read.is_null(), "glReadPixels");
            Self { display, surface, context, size: (w, h), read: std::mem::transmute::<*const c_void, ReadPixels>(read), frame }
        }
    }
}

unsafe impl OpenGLInterface for Offscreen {
    fn ensure_current(&self) -> Result<(), Error> {
        match unsafe { eglMakeCurrent(self.display, self.surface, self.surface, self.context) } {
            1 => Ok(()),
            _ => Err("eglMakeCurrent".into()),
        }
    }
    fn swap_buffers(&self) -> Result<(), Error> {
        let (w, h) = self.size;
        let mut frame = self.frame.borrow_mut();
        frame.resize((w * h * 4) as usize, 0);
        unsafe { (self.read)(0, 0, w as c_int, h as c_int, 0x1908, 0x1401, frame.as_mut_ptr()) };
        Ok(())
    }
    fn resize(&self, _: NonZeroU32, _: NonZeroU32) -> Result<(), Error> {
        Ok(())
    }
    fn get_proc_address(&self, name: &CStr) -> *const c_void {
        unsafe { eglGetProcAddress(name.as_ptr()) }
    }
}

pub struct GpuWindow {
    window: slint::Window,
    renderer: FemtoVGRenderer,
    size: Cell<slint::PhysicalSize>,
    frame: Rc<RefCell<Vec<u8>>>,
}

impl GpuWindow {
    pub fn new(w: u32, h: u32) -> Rc<Self> {
        let frame = Rc::new(RefCell::new(Vec::new()));
        let gl = Offscreen::new(w, h, frame.clone());
        gl.ensure_current().unwrap();
        let renderer = FemtoVGRenderer::new(gl).unwrap();
        Rc::new_cyclic(|me: &std::rc::Weak<Self>| Self {
            window: slint::Window::new(me.clone()),
            renderer,
            size: Cell::new(slint::PhysicalSize::new(w, h)),
            frame,
        })
    }

    /// Draws one frame, as the phone does.
    pub fn render(&self) {
        self.renderer.render().unwrap();
    }

    /// Draws one frame and gives it back as a picture (OpenGL's rows start at the bottom).
    pub fn picture(&self) -> image::RgbImage {
        self.render();
        let (size, frame) = (self.size.get(), self.frame.borrow());
        image::RgbImage::from_fn(size.width, size.height, |x, y| {
            let i = (((size.height - 1 - y) * size.width + x) * 4) as usize;
            image::Rgb([frame[i], frame[i + 1], frame[i + 2]])
        })
    }
}

impl WindowAdapter for GpuWindow {
    fn window(&self) -> &slint::Window {
        &self.window
    }
    fn size(&self) -> slint::PhysicalSize {
        self.size.get()
    }
    fn renderer(&self) -> &dyn Renderer {
        &self.renderer
    }
}
