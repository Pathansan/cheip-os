// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

//! The 32-bit pixels of a frame buffer
//!
//! Cheip OS: they blend with the same result as [`PremultipliedRgbaColor`] does, but on whole
//! pixels and rows. Every translucent layer over the screen (the dimming on phones without a
//! brightness control, scrims, Night Light) goes through here for each of its pixels.

use i_slint_renderer_software::{PremultipliedRgbaColor, TargetPixel};

/// `v / 255`, rounded down, for each 16-bit half of `x`, which can be up to 255 * 255.
#[inline(always)]
fn div_255(x: u32) -> u32 {
    ((x + 0x0001_0001 + ((x >> 8) & 0x00ff_00ff)) >> 8) & 0x00ff_00ff
}

/// `v / 255`, rounded down, for `v` up to 255 * 255
#[inline(always)]
fn div_255_u16(v: u16) -> u8 {
    ((v + 1 + (v >> 8)) >> 8) as u8
}

/// How [`TargetPixel::blend_slice`] changes one byte of each pixel.
///
/// Blending a color into a channel is `channel * (255 - alpha) / 255 + color`, and into the
/// alpha channel `a + alpha - a * alpha / 255`. This is both: the second one takes away what
/// it multiplies (`flip`) from what was there (`keep`).
#[derive(Clone, Copy, Default)]
struct Lane {
    multiply: u8,
    flip: u8,
    keep: u8,
    add: u8,
}

impl Lane {
    fn channel(color: u8, alpha: u8) -> Self {
        Self { multiply: 255 - alpha, flip: 0, keep: 0, add: color }
    }
    fn alpha(alpha: u8) -> Self {
        // `x ^ 255` is `-x - 1`
        Self { multiply: alpha, flip: 255, keep: 255, add: alpha.wrapping_add(1) }
    }
}

/// Applies `lanes` to the bytes of each pixel
#[inline(always)]
fn blend_lanes<P: bytemuck::Pod>(pixels: &mut [P], lanes: [Lane; 4]) {
    /// Four pixels: what a NEON register holds
    const RUN: usize = 16;
    let field = |f: fn(&Lane) -> u8| -> [u8; RUN] { std::array::from_fn(|i| f(&lanes[i % 4])) };
    let (multiply, flip) = (field(|l| l.multiply), field(|l| l.flip));
    let (keep, add) = (field(|l| l.keep), field(|l| l.add));
    let (runs, rest) = bytemuck::cast_slice_mut::<P, u8>(pixels).as_chunks_mut::<RUN>();
    for run in runs {
        for i in 0..RUN {
            let v = div_255_u16(run[i] as u16 * multiply[i] as u16);
            run[i] = (v ^ flip[i]).wrapping_add(run[i] & keep[i]).wrapping_add(add[i]);
        }
    }
    for (i, byte) in rest.iter_mut().enumerate() {
        let v = div_255_u16(*byte as u16 * multiply[i] as u16);
        *byte = (v ^ flip[i]).wrapping_add(*byte & keep[i]).wrapping_add(add[i]);
    }
}

macro_rules! pixel_32 {
    ($(#[$doc:meta])* $name:ident, red: $red:literal, green: $green:literal, blue: $blue:literal, alpha: $alpha:literal) => {
        $(#[$doc])*
        #[repr(transparent)]
        #[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
        pub struct $name(pub u32);

        impl From<$name> for PremultipliedRgbaColor {
            #[inline]
            fn from(pixel: $name) -> Self {
                let v = pixel.0;
                PremultipliedRgbaColor {
                    red: (v >> $red) as u8,
                    green: (v >> $green) as u8,
                    blue: (v >> $blue) as u8,
                    alpha: (v >> $alpha) as u8,
                }
            }
        }

        impl From<PremultipliedRgbaColor> for $name {
            #[inline]
            fn from(pixel: PremultipliedRgbaColor) -> Self {
                Self(
                    (pixel.alpha as u32) << $alpha
                        | (pixel.red as u32) << $red
                        | (pixel.green as u32) << $green
                        | (pixel.blue as u32) << $blue,
                )
            }
        }

        impl TargetPixel for $name {
            #[inline]
            fn blend(&mut self, color: PremultipliedRgbaColor) {
                // Two channels at a time: red and blue sit 16 bits apart, green and alpha too
                let color_alpha = color.alpha as u32;
                let through = 255 - color_alpha;
                let c = Self::from(color).0;
                let low = $red.min($blue);
                let red_blue = div_255(((self.0 >> low) & 0x00ff_00ff) * through)
                    .wrapping_add((c >> low) & 0x00ff_00ff)
                    & 0x00ff_00ff;
                let green = (self.0 >> $green) & 0xff;
                let alpha = (self.0 >> $alpha) & 0xff;
                let products = div_255((alpha * color_alpha) << 16 | green * through);
                let green = (products as u8).wrapping_add(color.green) as u32;
                let alpha = alpha + color_alpha - (products >> 16);
                *self = Self(red_blue << low | green << $green | alpha << $alpha);
            }

            fn blend_slice(slice: &mut [Self], color: PremultipliedRgbaColor) {
                if color.alpha == u8::MAX {
                    slice.fill(Self::from_rgb(color.red, color.green, color.blue));
                    return;
                }
                let mut lanes = [Lane::default(); 4];
                let byte = |shift: usize| {
                    if cfg!(target_endian = "little") { shift / 8 } else { 3 - shift / 8 }
                };
                lanes[byte($red)] = Lane::channel(color.red, color.alpha);
                lanes[byte($green)] = Lane::channel(color.green, color.alpha);
                lanes[byte($blue)] = Lane::channel(color.blue, color.alpha);
                lanes[byte($alpha)] = Lane::alpha(color.alpha);
                blend_lanes(slice, lanes);
            }

            #[inline]
            fn from_rgb(red: u8, green: u8, blue: u8) -> Self {
                PremultipliedRgbaColor { red, green, blue, alpha: 255 }.into()
            }

            fn background() -> Self {
                Self(0)
            }
        }
    };
}

pixel_32!(
    /// XRGB8888 and ARGB8888
    DumbBufferPixelXrgb888, red: 16, green: 8, blue: 0, alpha: 24
);
pixel_32!(DumbBufferPixelBgra8888, red: 8, green: 16, blue: 24, alpha: 0);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn division_is_exact() {
        for v in 0..=255 * 255 {
            assert_eq!(div_255_u16(v as u16) as u32, v / 255);
            assert_eq!(div_255(v << 16 | (255 * 255 - v)), (v / 255) << 16 | (255 * 255 - v) / 255);
        }
    }

    /// Every color and pixel value blends as [`PremultipliedRgbaColor`] does it, alone and in rows.
    fn blends_the_same<P>()
    where
        P: TargetPixel + bytemuck::Pod + From<PremultipliedRgbaColor>,
        PremultipliedRgbaColor: From<P>,
    {
        let mut seed = 1_u32;
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed.to_ne_bytes()
        };
        for alpha in 0..=255_u8 {
            // Odd lengths, so that a row has pixels left after the last whole run
            for len in [1, 4, 7, 64, 67] {
                let c = random();
                let color = PremultipliedRgbaColor {
                    red: c[0].min(alpha),
                    green: c[1].min(alpha),
                    blue: c[2].min(alpha),
                    alpha,
                };
                let before: Vec<PremultipliedRgbaColor> = (0..len)
                    .map(|i| {
                        let p = random();
                        let a = if i % 3 == 0 { 255 } else { p[3] };
                        PremultipliedRgbaColor { red: p[0], green: p[1], blue: p[2], alpha: a }
                    })
                    .collect();
                let expected: Vec<P> = before
                    .iter()
                    .map(|p| {
                        let mut p = *p;
                        p.blend(color);
                        p.into()
                    })
                    .collect();
                let mut row: Vec<P> = before.iter().map(|p| (*p).into()).collect();
                let mut one_by_one = row.clone();
                P::blend_slice(&mut row, color);
                one_by_one.iter_mut().for_each(|p| p.blend(color));
                let bytes = |v: &[P]| bytemuck::cast_slice::<P, u8>(v).to_vec();
                assert_eq!(bytes(&row), bytes(&expected), "row of {len}, {color:?}");
                assert_eq!(bytes(&one_by_one), bytes(&expected), "pixels, {color:?}");
            }
        }
    }

    #[test]
    fn xrgb_blends_the_same() {
        blends_the_same::<DumbBufferPixelXrgb888>();
    }

    #[test]
    fn bgra_blends_the_same() {
        blends_the_same::<DumbBufferPixelBgra8888>();
    }

    #[test]
    fn every_value_of_a_channel() {
        for alpha in 0..=255 {
            for value in 0..=255 {
                let gray = |v, alpha| PremultipliedRgbaColor { red: v, green: v, blue: v, alpha };
                let mut expected = gray(value, value);
                let mut pixel = [DumbBufferPixelXrgb888::from(expected)];
                let mut row = pixel;
                expected.blend(gray(alpha / 2, alpha));
                pixel[0].blend(gray(alpha / 2, alpha));
                TargetPixel::blend_slice(&mut row, gray(alpha / 2, alpha));
                assert_eq!(pixel[0].0, DumbBufferPixelXrgb888::from(expected).0);
                assert_eq!(row[0].0, pixel[0].0);
            }
        }
    }
}
