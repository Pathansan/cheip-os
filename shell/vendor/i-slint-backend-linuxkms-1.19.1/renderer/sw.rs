// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

//! Delegate the rendering to the [`i_slint_renderer_software::SoftwareRenderer`]

use i_slint_core::api::PhysicalSize as PhysicalWindowSize;
use i_slint_core::platform::PlatformError;
use i_slint_core::renderer::DrawOutcome;
pub use i_slint_renderer_software::SoftwareRenderer;
use i_slint_renderer_software::{PhysicalRegion, RecordedFrame, RepaintBufferType, TargetPixel};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::display::RenderingRotation;
use crate::display::swdisplay::{Canvas, Rect};

mod painter;
mod pixels;
use painter::{DrawLines, Painter, Target};
use pixels::{DumbBufferPixelBgra8888, DumbBufferPixelXrgb888};

pub struct SoftwareRendererAdapter {
    renderer: SoftwareRenderer,
    /// Cheip OS: draws on the other cores. Before `display`, so that it's dropped, and with it
    /// done drawing, while the buffers are there. None: all on this thread.
    painter: Option<Painter>,
    display: Arc<dyn crate::display::swdisplay::SoftwareBufferDisplay>,
    presenter: Arc<dyn crate::display::Presenter>,
    size: PhysicalWindowSize,
}

const SOFTWARE_RENDER_SUPPORTED_DRM_FOURCC_FORMATS: &[drm::buffer::DrmFourcc] = &[
    // Preferred formats
    drm::buffer::DrmFourcc::Xrgb8888,
    drm::buffer::DrmFourcc::Argb8888,
    drm::buffer::DrmFourcc::Bgra8888,
    // drm::buffer::DrmFourcc::Rgba8888,

    // 16-bit formats
    drm::buffer::DrmFourcc::Rgb565,
    // drm::buffer::DrmFourcc::Bgr565,

    // // 4444 formats
    // drm::buffer::DrmFourcc::Argb4444,
    // drm::buffer::DrmFourcc::Abgr4444,
    // drm::buffer::DrmFourcc::Rgba4444,
    // drm::buffer::DrmFourcc::Bgra4444,

    // // Single channel formats
    // drm::buffer::DrmFourcc::Gray8,
    // drm::buffer::DrmFourcc::C8,
    // drm::buffer::DrmFourcc::R8,
    // drm::buffer::DrmFourcc::R16,

    // // Dual channel formats
    // drm::buffer::DrmFourcc::Gr88,
    // drm::buffer::DrmFourcc::Rg88,
    // drm::buffer::DrmFourcc::Gr1616,
    // drm::buffer::DrmFourcc::Rg1616,

    // // 10-bit formats
    // drm::buffer::DrmFourcc::Xrgb2101010,
    // drm::buffer::DrmFourcc::Argb2101010,
    // drm::buffer::DrmFourcc::Abgr2101010,
    // drm::buffer::DrmFourcc::Rgba1010102,
    // drm::buffer::DrmFourcc::Bgra1010102,
    // drm::buffer::DrmFourcc::Rgbx1010102,
    // drm::buffer::DrmFourcc::Bgrx1010102,
];

impl SoftwareRendererAdapter {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(
        device_opener: &crate::DeviceOpener,
        _requested_graphics_api: Option<&i_slint_core::graphics::RequestedGraphicsAPI>,
    ) -> Result<Box<dyn crate::fullscreenwindowadapter::FullscreenRenderer>, PlatformError> {
        let display = crate::display::swdisplay::new(
            device_opener,
            SOFTWARE_RENDER_SUPPORTED_DRM_FOURCC_FORMATS,
        )?;

        let (width, height) = display.size();
        let size = i_slint_core::api::PhysicalSize::new(width, height);

        let renderer = Box::new(Self {
            renderer: SoftwareRenderer::new(),
            painter: Painter::from_environment(),
            display: display.clone(),
            presenter: display.as_presenter(),
            size,
        });

        let threads = renderer.painter.as_ref().map_or(0, Painter::threads);
        eprintln!("Using Software renderer, {threads} threads that draw");

        Ok(renderer)
    }
}

impl crate::fullscreenwindowadapter::FullscreenRenderer for SoftwareRendererAdapter {
    fn as_core_renderer(&self) -> &dyn i_slint_core::renderer::Renderer {
        &self.renderer
    }

    fn render_and_present(
        &self,
        rotation: RenderingRotation,
    ) -> Result<DrawOutcome, PlatformError> {
        self.renderer.set_rendering_rotation(match rotation {
            RenderingRotation::NoRotation => {
                i_slint_renderer_software::RenderingRotation::NoRotation
            }
            RenderingRotation::Rotate90 => i_slint_renderer_software::RenderingRotation::Rotate90,
            RenderingRotation::Rotate180 => {
                i_slint_renderer_software::RenderingRotation::Rotate180
            }
            RenderingRotation::Rotate270 => {
                i_slint_renderer_software::RenderingRotation::Rotate270
            }
        });
        let result = match (&self.painter, self.display.canvas()) {
            (Some(painter), Some(canvas)) => self.paint_and_go_on(painter, canvas),
            _ => self.render_and_wait(),
        };
        // Cheip OS: the software renderer's take_snapshot() renders with
        // the rotation left on the renderer into a buffer of the window
        // size. At 90° and 270° that fails its buffer size assertion (at
        // 180° the picture comes out upside down). Every frame sets the
        // rotation again before rendering, so leave the renderer upright
        // between frames and let a screenshot draw the window as it is.
        self.renderer
            .set_rendering_rotation(i_slint_renderer_software::RenderingRotation::NoRotation);
        result.map(|()| DrawOutcome::Success)
    }

    fn size(&self) -> i_slint_core::api::PhysicalSize {
        self.size
    }
}

impl SoftwareRendererAdapter {
    /// Cheip OS: records the frame and lets the painter draw it and send it to the screen,
    /// while this thread goes on. Waits first if the painter is still busy with the last one.
    fn paint_and_go_on(&self, painter: &Painter, canvas: Canvas) -> Result<(), PlatformError> {
        let start = Instant::now();
        let format = pixel_format(canvas.format)?;
        self.renderer.set_repaint_buffer_type(RepaintBufferType::ReusedBuffer);
        let Some(frame) =
            self.renderer.record(canvas.pitch / format.bytes_per_pixel, canvas.lines)
        else {
            return Ok(());
        };
        let damage = rectangles(frame.region());
        // Safety: the canvas stays mapped as long as the display, which `self` keeps longer
        // than the painter, and `render_and_wait` waits before it touches the buffer
        let target = unsafe { Target::new(canvas.pixels, canvas.pitch, format.draw_lines) };
        let recorded = Instant::now();
        painter.wait();
        let waited = recorded.elapsed();
        let recording = recorded - start;
        let show = canvas.show;
        painter.draw(frame, target, move |busy| {
            let drawn = Instant::now();
            show(&damage);
            FrameTimes {
                record: recording.as_secs_f32() * 1000.,
                wait: waited.as_secs_f32() * 1000.,
                draw: busy as f32 / 1000.,
                show: drawn.elapsed().as_secs_f32() * 1000.,
            }
            .note();
        });
        Ok(())
    }

    /// Draws into the display's back buffer and presents it
    fn render_and_wait(&self) -> Result<(), PlatformError> {
        if let Some(painter) = &self.painter {
            painter.wait();
        }
        self.display.map_back_buffer(&mut |pixels, age, format| {
            self.renderer.set_repaint_buffer_type(match age {
                1 => RepaintBufferType::ReusedBuffer,
                2 => RepaintBufferType::SwappedBuffers,
                _ => RepaintBufferType::NewBuffer,
            });
            let format = pixel_format(format)?;
            let damage = match &self.painter {
                Some(painter) => {
                    // The buffer's rows may be padded to the driver's pitch; the
                    // stride in pixels comes from the mapping, not from the width.
                    let lines = (self.size.height as usize).max(1);
                    let pitch = pixels.len() / lines;
                    match self.renderer.record(pitch / format.bytes_per_pixel, lines) {
                        Some(frame) => {
                            let damage = rectangles(frame.region());
                            // Safety: `pixels` is borrowed until the painter is done with it
                            let target = unsafe {
                                Target::new(
                                    NonNull::from(&mut *pixels).cast(),
                                    pitch,
                                    format.draw_lines,
                                )
                            };
                            painter.draw(frame, target, |_| ());
                            painter.wait();
                            damage
                        }
                        None => Vec::new(),
                    }
                }
                None => (format.render)(&self.renderer, pixels, self.size),
            };
            self.display.set_damage(&damage);
            Ok(())
        })?;
        self.presenter.present()?;
        Ok(())
    }
}

/// What it takes to draw pixels of a format
struct PixelFormat {
    bytes_per_pixel: usize,
    render: fn(&SoftwareRenderer, &mut [u8], PhysicalWindowSize) -> Vec<Rect>,
    draw_lines: DrawLines,
}

fn pixel_format(format: drm::buffer::DrmFourcc) -> Result<PixelFormat, PlatformError> {
    fn of<P: TargetPixel + bytemuck::Pod>() -> PixelFormat {
        PixelFormat {
            bytes_per_pixel: std::mem::size_of::<P>(),
            render: render_to_pixels::<P>,
            draw_lines: draw_lines::<P>,
        }
    }
    Ok(match format {
        drm::buffer::DrmFourcc::Xrgb8888 | drm::buffer::DrmFourcc::Argb8888 => {
            of::<DumbBufferPixelXrgb888>()
        }
        drm::buffer::DrmFourcc::Bgra8888 => of::<DumbBufferPixelBgra8888>(),
        drm::buffer::DrmFourcc::Rgb565 => of::<i_slint_renderer_software::Rgb565Pixel>(),
        _ => {
            return Err(format!(
                "Unsupported frame buffer format {format} used with software renderer"
            )
            .into());
        }
    })
}

fn rectangles(region: &PhysicalRegion) -> Vec<Rect> {
    region.iter().map(|(p, s)| (p.x, p.y, s.width as i32, s.height as i32)).collect()
}

/// Renders into the mapped frame buffer, reinterpreted as pixels of type `P`.
fn render_to_pixels<P: TargetPixel + bytemuck::Pod>(
    renderer: &SoftwareRenderer,
    pixels: &mut [u8],
    size: PhysicalWindowSize,
) -> Vec<Rect> {
    // The buffer's rows may be padded to the driver's pitch; the
    // stride in pixels comes from the mapping, not from the width.
    let height = (size.height as usize).max(1);
    let stride = (pixels.len() / height / std::mem::size_of::<P>()).max(size.width as usize);
    let buffer: &mut [P] = bytemuck::cast_slice_mut(pixels);
    rectangles(&renderer.render(buffer, stride))
}

/// Draws some lines of a recorded frame, `bytes` being those of the lines
fn draw_lines<P: TargetPixel + bytemuck::Pod>(
    frame: &RecordedFrame,
    first_line: usize,
    bytes: &mut [u8],
    pitch: usize,
) {
    let pixels: &mut [P] = bytemuck::cast_slice_mut(bytes);
    frame.draw_lines(first_line, pixels, pitch / std::mem::size_of::<P>());
}

/// Cheip OS: what a frame took, in milliseconds
struct FrameTimes {
    /// The interface thread, to record it
    record: f32,
    /// The interface thread, until the last frame was out of the way
    wait: f32,
    /// All the threads that drew it, together
    draw: f32,
    /// To send it to the screen
    show: f32,
}

impl FrameTimes {
    /// Settings, Display, Show frame rate reads the averages from a file, the same line as
    /// the other renderers write
    fn note(self) {
        #[derive(Default)]
        struct Sum {
            last: Option<Instant>,
            frames: u32,
            gaps: u32,
            gap: f32,
            slow: u32,
            record: f32,
            wait: f32,
            draw: f32,
            show: f32,
        }
        static SUM: Mutex<Option<Sum>> = Mutex::new(None);
        let mut sum = SUM.lock().unwrap_or_else(|e| e.into_inner());
        let sum = sum.get_or_insert_default();
        let now = Instant::now();
        if let Some(last) = sum.last.replace(now) {
            let gap = (now - last).as_secs_f32() * 1000.;
            // Idle pauses are not frame time
            if gap < 250. {
                sum.gap += gap;
                sum.gaps += 1;
                sum.slow += (gap > 25.) as u32;
            }
        }
        sum.frames += 1;
        sum.record += self.record;
        sum.wait += self.wait;
        sum.draw += self.draw;
        sum.show += self.show;
        if sum.frames < 120 {
            return;
        }
        let n = sum.frames as f32;
        let line = format!(
            "frames: record {:.1} ms, draw {:.1} ms, show {:.1} ms, waited {:.1} ms, {} of {} late; cpu {:.1} ms, interval {:.1} ms\n",
            sum.record / n,
            sum.draw / n,
            sum.show / n,
            sum.wait / n,
            sum.slow,
            sum.gaps,
            (sum.record + sum.draw + sum.show) / n,
            sum.gap / sum.gaps.max(1) as f32,
        );
        *sum = Sum { last: sum.last, ..Default::default() };
        // The session's own folder: the shell runs as a user, /run itself is root's
        let folder = std::env::var_os("XDG_RUNTIME_DIR")
            .map(std::path::PathBuf::from)
            .filter(|d| d.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let _ = std::fs::write(folder.join("cheip-frames.txt"), line);
    }
}

#[cfg(test)]
mod tests;
