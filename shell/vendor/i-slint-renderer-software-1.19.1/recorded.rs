// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

//! Cheip OS: a frame as a list of commands, for drawing on several CPU cores.
//!
//! [`SoftwareRenderer::render`] draws each command as it walks the items, on one thread.
//! [`SoftwareRenderer::record`] writes the commands down instead, and
//! [`RecordedFrame::draw_lines`] draws any run of lines of the frame from them.
//! No command looks at the pixels of another line, so several threads can each draw their own
//! lines, and the picture is the one [`SoftwareRenderer::render`] draws, pixel for pixel.

use super::*;
use alloc::boxed::Box;
use core::ops::Range;
#[cfg(feature = "path")]
use std::sync::OnceLock;

/// The drawing commands of one frame, made by [`SoftwareRenderer::record`].
pub struct RecordedFrame {
    region: PhysicalRegion,
    background: Background,
    /// Where each of `commands` draws. Apart from them, so that finding the ones
    /// that touch a few lines only reads this.
    rects: Vec<PhysicalRect>,
    commands: Vec<RecordedCommand>,
    /// The shape clips of all the commands
    clips: Vec<ShapeClip>,
    /// The rounded clips of the paths, whose shape clips depend on the rectangle being drawn
    #[cfg(feature = "path")]
    rounded_clips: Vec<RoundedClip>,
}

/// What is under the first command
enum Background {
    /// The first command covers it
    Covered,
    Clear,
    Color(PremultipliedRgbaColor),
}

struct RecordedCommand {
    /// Range in [`RecordedFrame::clips`]
    clips: Range<u32>,
    draw: Draw,
}

enum Draw {
    Texture(SceneTexture<'static>),
    SharedBuffer(SharedBufferCommand),
    Rectangle(draw_functions::SolidColor),
    RoundedRectangle(RoundedRectangle),
    LinearGradient(LinearGradientCommand),
    RadialGradient(RadialGradientCommand),
    ConicGradient(ConicGradientCommand),
    BoxShadow(Box<BoxShadowCommand>),
    #[cfg(feature = "path")]
    Path(Box<RecordedPath>),
}

#[cfg(feature = "path")]
struct RecordedPath {
    path_geometry: PhysicalRect,
    clip_geometry: PhysicalRect,
    commands: Vec<path::Command>,
    style: PathStyle,
    paint: path::Paint,
    /// Range in [`RecordedFrame::rounded_clips`]
    rounded_clips: Range<u32>,
    /// The path's coverage, rasterized by the first thread that draws a part of it
    mask: OnceLock<Vec<u8>>,
}

#[cfg(feature = "path")]
enum PathStyle {
    Fill(FillRule),
    Stroke {
        /// Without the dashes, which it only borrows
        style: path::StrokeStyle<'static>,
        dash_array: Vec<f32>,
    },
}

#[cfg(feature = "path")]
impl RecordedPath {
    fn mask(&self) -> &[u8] {
        self.mask.get_or_init(|| {
            let style = match &self.style {
                PathStyle::Fill(rule) => path::fill_style(*rule),
                PathStyle::Stroke { style, dash_array } => {
                    path::stroke_style(path::StrokeStyle { dash_array, ..*style })
                }
            };
            path::rasterize(&self.commands, &self.path_geometry, style)
        })
    }
}

/// Whether `area` lies where a rounded `shape` drawn in `rect` is a plain fill:
/// clear of its corners and `border` pixels in from its edges.
fn is_inside(rect: &PhysicalRect, shape: &RoundedShape, border: i16, area: &PhysicalRect) -> bool {
    let radius = &shape.radius;
    let left = rect.min_x() as i32 - shape.left_clip.get() as i32 + border as i32;
    let right = rect.max_x() as i32 + shape.right_clip.get() as i32 - border as i32;
    let top = rect.min_y() as i32 - shape.top_clip.get() as i32
        + border.max(radius.top_left).max(radius.top_right) as i32;
    let bottom = rect.max_y() as i32 + shape.bottom_clip.get() as i32
        - border.max(radius.bottom_left).max(radius.bottom_right) as i32;
    area.min_x() as i32 >= left
        && area.max_x() as i32 <= right
        && area.min_y() as i32 >= top
        && area.max_y() as i32 <= bottom
}

impl RecordedCommand {
    /// Whether drawing it in `rect` overwrites every pixel of `area`,
    /// so nothing drawn there before can be seen.
    fn hides(&self, rect: &PhysicalRect, area: &PhysicalRect, clips: &[ShapeClip]) -> bool {
        if !rect.contains_rect(area) {
            return false;
        }
        let opaque = match &self.draw {
            Draw::Rectangle(color) => color.0.alpha == u8::MAX,
            Draw::RoundedRectangle(r) => {
                r.inner_color.alpha == u8::MAX && is_inside(rect, &r.shape, r.width.get(), area)
            }
            // Below alpha 255 a texture blends rather than overwrites, see `draw_texture_line`
            Draw::Texture(t) => {
                t.extra.alpha == u8::MAX && matches!(t.format, i_slint_core::graphics::TexturePixelFormat::Rgb)
            }
            Draw::SharedBuffer(b) => {
                b.extra.alpha == u8::MAX
                    && matches!(b.buffer, SharedBufferData::SharedImage(SharedImageBuffer::RGB8(_)))
            }
            Draw::LinearGradient(g) => g.covers_line(),
            _ => false,
        };
        opaque
            && clips[self.clips.start as usize..self.clips.end as usize]
                .iter()
                .all(|clip| is_inside(rect, &clip.shape, clip.opaque_border.get(), area))
    }
}

impl RecordedFrame {
    /// The part of the buffer this frame repaints
    pub fn region(&self) -> &PhysicalRegion {
        &self.region
    }

    /// Draws the lines of the frame that `lines` holds, starting at line `first_line` of the
    /// buffer. Only the pixels in [`Self::region`] are touched.
    ///
    /// `pixel_stride` is the number of pixels between the start of two lines.
    pub fn draw_lines<T: TargetPixel>(
        &self,
        first_line: usize,
        lines: &mut [T],
        pixel_stride: usize,
    ) {
        let last_line = first_line + lines.len() / pixel_stride;
        let region = self.region.intersection(&euclid::rect(
            0,
            first_line as i16,
            pixel_stride as i16,
            (last_line - first_line) as i16,
        ));
        if region.count == 0 {
            return;
        }
        let area = region.bounding_rect();
        let mut target = RenderToBuffer {
            buffer: &mut Lines { pixels: lines, pixel_stride, first_line },
            dirty_range_cache: Vec::new(),
            dirty_region: region,
            scale_factor: ScaleFactor::default(),
            clips: Vec::new(),
        };

        // A command that covers all of it hides everything drawn before it, background included
        let commands = self.rects.iter().zip(&self.commands);
        let first = commands.clone().rposition(|(rect, c)| c.hides(rect, &area, &self.clips));
        let background = match self.background {
            _ if first.is_some() => None,
            Background::Covered => None,
            Background::Clear => Some(T::background()),
            Background::Color(color) => {
                let mut pixel = T::background();
                pixel.blend(color);
                Some(pixel)
            }
        };
        if let Some(pixel) = background {
            target.foreach_ranges(&area, |_, buffer, _, _| buffer.fill(pixel));
        }
        for (rect, command) in commands.skip(first.unwrap_or(0)) {
            if rect.intersects(&area) {
                self.draw(rect, command, &mut target);
            }
        }
    }

    fn draw<B: target_pixel_buffer::TargetPixelBuffer>(
        &self,
        rect: &PhysicalRect,
        command: &RecordedCommand,
        target: &mut RenderToBuffer<'_, B>,
    ) {
        let clips = &self.clips[command.clips.start as usize..command.clips.end as usize];
        match &command.draw {
            Draw::Texture(texture) => target.draw_in_clips(rect, clips, texture),
            Draw::SharedBuffer(buffer) => target.draw_in_clips(rect, clips, &buffer.as_texture()),
            Draw::Rectangle(color) => target.draw_in_clips(rect, clips, color),
            Draw::RoundedRectangle(r) => target.draw_in_clips(rect, clips, r),
            Draw::LinearGradient(g) => target.draw_in_clips(rect, clips, g),
            Draw::RadialGradient(g) => target.draw_in_clips(rect, clips, g),
            Draw::ConicGradient(g) => target.draw_in_clips(rect, clips, g),
            Draw::BoxShadow(shadow) => target.draw_in_clips(rect, clips, &**shadow),
            #[cfg(feature = "path")]
            Draw::Path(p) => {
                let rounded_clips =
                    &self.rounded_clips[p.rounded_clips.start as usize..p.rounded_clips.end as usize];
                path::draw_rasterized(
                    p.mask(),
                    &p.path_geometry,
                    &target.dirty_region.intersection(&p.clip_geometry),
                    rounded_clips,
                    &mut target.clips,
                    &p.paint,
                    target.buffer,
                );
            }
        }
    }
}

impl<B: target_pixel_buffer::TargetPixelBuffer> RenderToBuffer<'_, B> {
    fn draw_in_clips(
        &mut self,
        geometry: &PhysicalRect,
        clips: &[ShapeClip],
        cmd: &impl draw_functions::LineCommand<B::TargetPixel>,
    ) {
        self.foreach_ranges(geometry, |line, buffer, extra_left_clip, extra_right_clip| {
            draw_functions::draw_clipped_line(
                geometry,
                PhysicalLength::new(line),
                clips,
                cmd,
                buffer,
                extra_left_clip,
                extra_right_clip,
            );
        });
    }
}

/// Some lines of a buffer, `first_line` being the first of them
struct Lines<'a, T> {
    pixels: &'a mut [T],
    pixel_stride: usize,
    first_line: usize,
}

impl<T: TargetPixel> target_pixel_buffer::TargetPixelBuffer for Lines<'_, T> {
    type TargetPixel = T;

    fn line_slice(&mut self, line_number: usize) -> &mut [T] {
        let start = (line_number - self.first_line) * self.pixel_stride;
        &mut self.pixels[start..start + self.pixel_stride]
    }

    fn num_lines(&self) -> usize {
        self.first_line + self.pixels.len() / self.pixel_stride
    }
}

/// Writes the commands of a frame down
#[derive(Default)]
struct Recorder {
    scale_factor: ScaleFactor,
    rects: Vec<PhysicalRect>,
    commands: Vec<RecordedCommand>,
    clips: Vec<ShapeClip>,
    #[cfg(feature = "path")]
    rounded_clips: Vec<RoundedClip>,
}

impl Recorder {
    fn push(
        &mut self,
        geometry: PhysicalRect,
        rounded_clips: &[RoundedClip],
        own_clip: Option<ShapeClip>,
        draw: Draw,
    ) {
        if geometry.is_empty() {
            return;
        }
        let start = self.clips.len() as u32;
        self.clips.extend(shape_clips(rounded_clips, &geometry).chain(own_clip));
        self.rects.push(geometry);
        self.commands.push(RecordedCommand { clips: start..self.clips.len() as u32, draw });
    }

    #[cfg(feature = "path")]
    fn push_path(
        &mut self,
        path_geometry: PhysicalRect,
        clip_geometry: PhysicalRect,
        commands: Vec<path::Command>,
        style: PathStyle,
        paint: path::Paint,
        rounded_clips: &[RoundedClip],
    ) {
        let Some(geometry) = path_geometry.intersection(&clip_geometry) else { return };
        let start = self.rounded_clips.len() as u32;
        self.rounded_clips.extend_from_slice(rounded_clips);
        let path = RecordedPath {
            path_geometry,
            clip_geometry,
            commands,
            style,
            paint,
            rounded_clips: start..self.rounded_clips.len() as u32,
            mask: OnceLock::new(),
        };
        self.push(geometry, &[], None, Draw::Path(Box::new(path)));
    }

    fn finish(self, region: PhysicalRegion, background: Background) -> RecordedFrame {
        RecordedFrame {
            region,
            background,
            rects: self.rects,
            commands: self.commands,
            clips: self.clips,
            #[cfg(feature = "path")]
            rounded_clips: self.rounded_clips,
        }
    }
}

impl ProcessScene for Recorder {
    fn process_scene_texture(
        &mut self,
        geometry: PhysicalRect,
        texture: SceneTexture<'static>,
        rounded_clips: &[RoundedClip],
    ) {
        self.push(geometry, rounded_clips, None, Draw::Texture(texture));
    }

    fn process_shared_buffer(
        &mut self,
        geometry: PhysicalRect,
        command: SharedBufferCommand,
        rounded_clips: &[RoundedClip],
    ) {
        self.push(geometry, rounded_clips, None, Draw::SharedBuffer(command));
    }

    fn process_target_texture(
        &mut self,
        texture: &target_pixel_buffer::DrawTextureArgs,
        clip: PhysicalRect,
        rounded_clips: &[RoundedClip],
    ) {
        let Some((extra, geometry)) = SceneTextureExtra::from_target_texture(texture, &clip) else {
            return;
        };
        match &texture.data {
            target_pixel_buffer::TextureDataContainer::Static(source) => self.process_scene_texture(
                geometry,
                SceneTexture {
                    data: source.data,
                    format: source.pixel_format,
                    pixel_stride: (source.byte_stride / source.pixel_format.bpp()) as u16,
                    extra,
                },
                rounded_clips,
            ),
            target_pixel_buffer::TextureDataContainer::Shared { buffer, source_rect } => self
                .process_shared_buffer(
                    geometry,
                    SharedBufferCommand { buffer: buffer.clone(), source_rect: *source_rect, extra },
                    rounded_clips,
                ),
        }
    }

    fn process_rectangle(
        &mut self,
        args: &target_pixel_buffer::DrawRectangleArgs,
        clip: PhysicalRect,
        rounded_clips: &[RoundedClip],
    ) {
        let scale_factor = self.scale_factor;
        process_rectangle_impl(self, args, &clip, scale_factor, rounded_clips);
    }

    fn process_simple_rectangle(
        &mut self,
        geometry: PhysicalRect,
        color: PremultipliedRgbaColor,
        rounded_clips: &[RoundedClip],
    ) {
        self.push(
            geometry,
            rounded_clips,
            None,
            Draw::Rectangle(draw_functions::SolidColor(color)),
        );
    }

    fn process_rounded_rectangle(
        &mut self,
        geometry: PhysicalRect,
        data: RoundedRectangle,
        rounded_clips: &[RoundedClip],
    ) {
        self.push(geometry, rounded_clips, None, Draw::RoundedRectangle(data));
    }

    fn process_linear_gradient(
        &mut self,
        geometry: PhysicalRect,
        gradient: LinearGradientCommand,
        rounded_clips: &[RoundedClip],
        clip: Option<ShapeClip>,
    ) {
        self.push(geometry, rounded_clips, clip, Draw::LinearGradient(gradient));
    }

    fn process_radial_gradient(
        &mut self,
        geometry: PhysicalRect,
        gradient: RadialGradientCommand,
        rounded_clips: &[RoundedClip],
        clip: Option<ShapeClip>,
    ) {
        self.push(geometry, rounded_clips, clip, Draw::RadialGradient(gradient));
    }

    fn process_conic_gradient(
        &mut self,
        geometry: PhysicalRect,
        gradient: ConicGradientCommand,
        rounded_clips: &[RoundedClip],
        clip: Option<ShapeClip>,
    ) {
        self.push(geometry, rounded_clips, clip, Draw::ConicGradient(gradient));
    }

    fn process_box_shadow(
        &mut self,
        geometry: PhysicalRect,
        shadow: BoxShadowCommand,
        rounded_clips: &[RoundedClip],
    ) {
        self.push(geometry, rounded_clips, None, Draw::BoxShadow(Box::new(shadow)));
    }

    #[cfg(feature = "path")]
    fn process_filled_path(
        &mut self,
        path_geometry: PhysicalRect,
        clip_geometry: PhysicalRect,
        commands: Vec<path::Command>,
        paint: path::Paint,
        fill_rule: FillRule,
        rounded_clips: &[RoundedClip],
    ) {
        let style = PathStyle::Fill(fill_rule);
        self.push_path(path_geometry, clip_geometry, commands, style, paint, rounded_clips);
    }

    #[cfg(feature = "path")]
    fn process_stroked_path(
        &mut self,
        path_geometry: PhysicalRect,
        clip_geometry: PhysicalRect,
        commands: Vec<path::Command>,
        paint: path::Paint,
        stroke_style: path::StrokeStyle<'_>,
        rounded_clips: &[RoundedClip],
    ) {
        let style = PathStyle::Stroke {
            dash_array: stroke_style.dash_array.to_vec(),
            style: path::StrokeStyle {
                width: stroke_style.width,
                line_cap: stroke_style.line_cap,
                line_join: stroke_style.line_join,
                miter_limit: stroke_style.miter_limit,
                dash_array: &[],
                dash_offset: stroke_style.dash_offset,
            },
        };
        self.push_path(path_geometry, clip_geometry, commands, style, paint, rounded_clips);
    }
}

impl SoftwareRenderer {
    /// Records the window's next frame, to draw with [`RecordedFrame::draw_lines`] into a
    /// buffer of `num_lines` lines of `pixels_per_line` pixels.
    ///
    /// This is [`Self::render`] without the drawing: the renderer takes the frame as drawn,
    /// so every recorded frame has to be drawn, in the order they were recorded.
    /// Returns None when there is nothing to draw into or no window.
    pub fn record(&self, pixels_per_line: usize, num_lines: usize) -> Option<RecordedFrame> {
        let window = self.maybe_window_adapter.borrow().as_ref().and_then(|w| w.upgrade())?;
        let window_inner = WindowInner::from_pub(window.window());
        let factor = ScaleFactor::new(window_inner.scale_factor());
        let rotation = self.rotation.get();
        let (size, background): (PhysicalSize, Brush) = if let Some(window_item) =
            window_inner.window_item().as_ref().map(|item| item.as_pin_ref())
        {
            (
                (LogicalSize::from_lengths(window_item.width(), window_item.height()).cast()
                    * factor)
                    .cast(),
                window_item.background(),
            )
        } else if rotation.is_transpose() {
            (euclid::size2(num_lines as _, pixels_per_line as _), Brush::default())
        } else {
            (euclid::size2(pixels_per_line as _, num_lines as _), Brush::default())
        };
        if size.is_empty() {
            return None;
        }
        let needed = if rotation.is_transpose() {
            (size.height as usize, size.width as usize)
        } else {
            (size.width as usize, size.height as usize)
        };
        assert!(
            pixels_per_line >= needed.0 && num_lines >= needed.1,
            "buffer of {num_lines} lines with {pixels_per_line} pixels per line is too small to handle a window of size {size:?}",
        );

        let scene_builder = SceneBuilder::new(
            size,
            factor,
            window_inner,
            Recorder { scale_factor: factor, ..Default::default() },
            rotation,
            #[cfg(feature = "systemfonts")]
            &self.text_layout_cache,
        );
        let mut renderer = self.partial_rendering_state.create_partial_renderer(scene_builder);
        let window_adapter = renderer.window_adapter.clone();
        let gradient = gradient_background(&background);

        let region = window_inner.draw_contents(|components, post_render| {
            let logical_size = (size.cast() / factor).cast();
            let dirty_region = self.compute_frame_dirty_region(
                &mut renderer,
                components,
                logical_size,
                factor,
                size,
            );
            if let Some(gradient) = gradient {
                renderer.actual_renderer.draw_window_background_gradient(gradient);
            }

            let partial = self.repaint_buffer_type.get() != RepaintBufferType::NewBuffer;
            for (component, origin) in components {
                if let Some(component) = ItemTreeWeak::upgrade(component) {
                    i_slint_core::item_rendering::render_component_items(
                        &component,
                        if partial { &mut renderer } else { &mut renderer.actual_renderer },
                        *origin,
                        &window_adapter,
                    );
                }
            }
            if partial {
                post_render(&mut renderer);
            } else {
                post_render(&mut renderer.actual_renderer);
            }
            self.measure_frame_rendered(&mut renderer);
            dirty_region
        })?;

        let background = match gradient {
            Some(gradient) if gradient.is_opaque() => Background::Covered,
            Some(_) => Background::Clear,
            None => Background::Color(background.color().into()),
        };
        Some(renderer.into_inner().processor.finish(region, background))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use i_slint_core::graphics::{
        ConicGradientBrush, GradientStop, LinearGradientBrush, RadialGradientBrush, Rgb8Pixel,
        Rgba8Pixel, SharedPixelBuffer,
    };
    use target_pixel_buffer::{DrawRectangleArgs, DrawTextureArgs, TextureDataContainer};

    const SCREEN: PhysicalSize = PhysicalSize::new(120, 97);

    /// A small random number generator, the same sequence on every run
    struct Random(u32);

    impl Random {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0
        }
        fn up_to(&mut self, n: u32) -> u32 {
            self.next() % (n + 1)
        }
        fn one_in(&mut self, n: u32) -> bool {
            self.next() % n == 0
        }
        fn fraction(&mut self) -> f32 {
            self.up_to(1000) as f32 / 1000.
        }
        /// Not empty, and within `area`
        fn rect_in(&mut self, area: PhysicalRect) -> PhysicalRect {
            let x = self.up_to(area.width() as u32 - 1) as i16;
            let y = self.up_to(area.height() as u32 - 1) as i16;
            let size = PhysicalSize::new(
                1 + self.up_to((area.width() - x) as u32 - 1) as i16,
                1 + self.up_to((area.height() - y) as u32 - 1) as i16,
            );
            PhysicalRect::new(area.origin + euclid::vec2(x, y), size)
        }
        fn color(&mut self) -> Color {
            let alpha = if self.one_in(2) { 255 } else { self.up_to(255) as u8 };
            let c = self.next().to_ne_bytes();
            Color::from_argb_u8(alpha, c[0], c[1], c[2])
        }
        fn brush(&mut self) -> Brush {
            let mut stops = [0., 0.4, 1.].map(|position| GradientStop {
                color: self.color(),
                position,
            });
            match self.up_to(5) {
                0 => Brush::LinearGradient(LinearGradientBrush::new(
                    self.up_to(360) as f32,
                    stops.into_iter(),
                )),
                1 => {
                    stops.iter_mut().for_each(|s| s.color = s.color.with_alpha(1.));
                    Brush::LinearGradient(LinearGradientBrush::new(90., stops.into_iter()))
                }
                2 => Brush::RadialGradient(RadialGradientBrush::new_circle(stops.into_iter())),
                3 => Brush::ConicGradient(ConicGradientBrush::new(0., stops.into_iter())),
                _ => Brush::SolidColor(self.color()),
            }
        }
        fn radius(&mut self) -> f32 {
            if self.one_in(3) { 0. } else { self.up_to(300) as f32 / 10. }
        }
    }

    /// Draws one random item. Reads the same numbers whatever `processor` is.
    fn draw_random_item(random: &mut Random, processor: &mut dyn ProcessScene) {
        let screen = PhysicalRect::from_size(SCREEN);
        // Up to two rounded clips, one in the other, and the item inside both
        let mut rounded_clips = Vec::new();
        let mut clip = screen;
        for _ in 0..random.up_to(5).saturating_sub(3) {
            clip = random.rect_in(clip);
            let radius = clip.width().min(clip.height()) / 2;
            rounded_clips.push(RoundedClip {
                rect: clip,
                radius: PhysicalBorderRadius::new(
                    random.up_to(radius as u32) as i16,
                    random.up_to(radius as u32) as i16,
                    random.up_to(radius as u32) as i16,
                    0,
                ),
            });
        }
        if random.one_in(2) {
            clip = random.rect_in(clip);
        }
        let geometry = random.rect_in(screen);

        match random.up_to(7) {
            0..=3 => {
                // Also larger than the screen, so that some hide everything
                let grow = if random.one_in(3) { 150. } else { 0. };
                let args = DrawRectangleArgs {
                    x: geometry.min_x() as f32 - grow + random.fraction(),
                    y: geometry.min_y() as f32 - grow + random.fraction(),
                    width: geometry.width() as f32 + 2. * grow,
                    height: geometry.height() as f32 + 2. * grow,
                    top_left_radius: random.radius(),
                    top_right_radius: random.radius(),
                    bottom_right_radius: random.radius(),
                    bottom_left_radius: random.radius(),
                    border_width: random.up_to(5).saturating_sub(2) as f32 * 1.5,
                    background: random.brush(),
                    border: Brush::SolidColor(random.color()),
                    alpha: if random.one_in(2) { 255 } else { random.up_to(255) as u8 },
                    rotation: RenderingRotation::NoRotation,
                };
                // Radii as large as an item has them: at most half of its smaller side
                let most = args.width.min(args.height) / 2.;
                let args = DrawRectangleArgs {
                    top_left_radius: args.top_left_radius.min(most),
                    top_right_radius: args.top_right_radius.min(most),
                    bottom_right_radius: args.bottom_right_radius.min(most),
                    bottom_left_radius: args.bottom_left_radius.min(most),
                    ..args
                };
                processor.process_rectangle(&args, clip, &rounded_clips);
            }
            4 => {
                let size = (1 + random.up_to(20), 1 + random.up_to(20));
                let source_rect =
                    random.rect_in(PhysicalRect::from_size(PhysicalSize::new(size.0 as i16, size.1 as i16)));
                let bytes: Vec<u8> = (0..size.0 * size.1 * 4).map(|_| random.next() as u8).collect();
                let buffer = match random.up_to(3) {
                    0 => SharedBufferData::SharedImage(SharedImageBuffer::RGB8(
                        SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(
                            &bytes[..(size.0 * size.1 * 3) as usize],
                            size.0,
                            size.1,
                        ),
                    )),
                    1 => SharedBufferData::SharedImage(SharedImageBuffer::RGBA8(
                        SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&bytes, size.0, size.1),
                    )),
                    2 => SharedBufferData::AlphaMap {
                        data: (&*bytes[..(size.0 * size.1) as usize].to_vec().leak()).into(),
                        width: size.0 as u16,
                        sdf: false,
                    },
                    _ => SharedBufferData::AlphaMap {
                        data: fonts::GlyphAlphaMap::Rendered(
                            bytes[..(size.0 * size.1) as usize].into(),
                        ),
                        width: size.0 as u16,
                        sdf: false,
                    },
                };
                let colorize = matches!(buffer, SharedBufferData::AlphaMap { .. })
                    .then(|| random.color().with_alpha(1.));
                let same_size = random.one_in(2);
                let args = DrawTextureArgs {
                    data: TextureDataContainer::Shared { buffer, source_rect },
                    colorize,
                    alpha: if random.one_in(2) { 255 } else { random.up_to(255) as u8 },
                    dst_x: geometry.min_x() as isize,
                    dst_y: geometry.min_y() as isize,
                    dst_width: if same_size { source_rect.width() } else { geometry.width() } as usize,
                    dst_height: if same_size { source_rect.height() } else { geometry.height() }
                        as usize,
                    rotation: RenderingRotation::NoRotation,
                    tiling: None,
                };
                processor.process_target_texture(&args, clip, &rounded_clips);
            }
            5 => {
                let Some(geometry) = geometry.intersection(&clip) else { return };
                let shape = euclid::rect(4., 3., geometry.width() as f32, geometry.height() as f32);
                let radius = BorderRadius::new_uniform(random.up_to(12) as f32);
                let sigma = random.up_to(80) as f32 / 10.;
                let color = random.color().into();
                let shadow =
                    BoxShadowCommand::new(geometry.size, &[(shape, radius, 1.)], sigma, color);
                processor.process_box_shadow(geometry, shadow, &rounded_clips);
            }
            #[cfg(feature = "path")]
            kind => {
                let mut point = || {
                    path::Point::new(
                        random.up_to(geometry.width() as u32 * 10) as f32 / 10.,
                        random.up_to(geometry.height() as u32 * 10) as f32 / 10.,
                    )
                };
                let commands = alloc::vec![
                    path::Command::MoveTo(point()),
                    path::Command::LineTo(point()),
                    path::Command::CurveTo(point(), point(), point()),
                    path::Command::QuadTo(point(), point()),
                    path::Command::Close,
                ];
                let paint = path::Paint::Solid(random.color().into());
                if kind == 6 {
                    let rule = if random.one_in(2) { FillRule::Evenodd } else { FillRule::Nonzero };
                    processor.process_filled_path(
                        geometry,
                        clip,
                        commands,
                        paint,
                        rule,
                        &rounded_clips,
                    );
                } else {
                    let style = path::StrokeStyle {
                        width: 1. + random.up_to(60) as f32 / 10.,
                        line_cap: i_slint_core::items::LineCap::Round,
                        line_join: i_slint_core::items::LineJoin::Miter,
                        miter_limit: 4.,
                        dash_array: if random.one_in(2) { &[] } else { &[5., 3.] },
                        dash_offset: random.up_to(5) as f32,
                    };
                    processor.process_stroked_path(
                        geometry,
                        clip,
                        commands,
                        paint,
                        style,
                        &rounded_clips,
                    );
                }
            }
            #[cfg(not(feature = "path"))]
            _ => {}
        }
    }

    fn random_region(random: &mut Random) -> PhysicalRegion {
        let mut region = PhysicalRegion::default();
        let screen = PhysicalRect::from_size(SCREEN);
        if random.one_in(3) {
            region.rectangles[0] = screen.to_box2d();
            region.count = 1;
            return region;
        }
        for _ in 0..=random.up_to(PHYSICAL_REGION_MAX_SIZE as u32 - 1) {
            region.rectangles[region.count] = random.rect_in(screen).to_box2d();
            region.count += 1;
        }
        region
    }

    /// Any scene, drawn in strips from its recording, is the scene drawn directly.
    #[test]
    fn recorded_frames_are_identical() {
        let stride = SCREEN.width as usize + 3;
        let empty = PremultipliedRgbaColor { red: 9, green: 8, blue: 7, alpha: 6 };
        let mut hidden = 0;
        for seed in 1..=1500_u32 {
            let mut random = Random(seed.wrapping_mul(0x9e37_79b9));
            let region = random_region(&mut random);
            let background = PremultipliedRgbaColor::from(random.color());
            let items = random.up_to(12);
            let scene = random.next() | 1;

            let mut direct = alloc::vec![empty; stride * SCREEN.height as usize];
            let mut processor = RenderToBuffer {
                buffer: &mut TargetPixelSlice { data: &mut direct, pixel_stride: stride },
                dirty_range_cache: Vec::new(),
                dirty_region: region.clone(),
                scale_factor: ScaleFactor::new(1.),
                clips: Vec::new(),
            };
            let mut under = PremultipliedRgbaColor::background();
            under.blend(background);
            processor.foreach_ranges(&region.bounding_rect(), |_, line, _, _| line.fill(under));
            let mut numbers = Random(scene);
            (0..items).for_each(|_| draw_random_item(&mut numbers, &mut processor));

            let mut recorder = Recorder { scale_factor: ScaleFactor::new(1.), ..Default::default() };
            let mut numbers = Random(scene);
            (0..items).for_each(|_| draw_random_item(&mut numbers, &mut recorder));
            let frame = recorder.finish(region.clone(), Background::Color(background));

            let mut strips = alloc::vec![empty; stride * SCREEN.height as usize];
            let lines = 1 + random.up_to(40) as usize;
            for (i, strip) in strips.chunks_mut(stride * lines).enumerate() {
                frame.draw_lines(i * lines, strip, stride);
                let area = euclid::rect(0, (i * lines) as i16, 1, 1);
                hidden += frame
                    .rects
                    .iter()
                    .zip(&frame.commands)
                    .filter(|(rect, c)| c.hides(rect, &area, &frame.clips))
                    .count();
            }
            for (i, (a, b)) in direct.iter().zip(&strips).enumerate() {
                assert_eq!(
                    bytemuck::bytes_of(a),
                    bytemuck::bytes_of(b),
                    "seed {seed}, {lines} lines at a time, x {} y {}",
                    i % stride,
                    i / stride
                );
            }
        }
        assert!(hidden > 100, "the scenes should have items that hide others");
    }

    #[test]
    fn recorded_frames_go_to_other_threads() {
        fn shared<T: Send + Sync>() {}
        shared::<RecordedFrame>();
    }
}
