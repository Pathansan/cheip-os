//! Video pictures an app hands over as they are (planar 4:2:0), turned into
//! RGBA on the CPU. Android does this for every camera preview and most
//! videos: the layer goes straight to the compositor, as NV12 or YV12, turned
//! and cut by the compositor too. Refusing such a buffer is a protocol error,
//! and Android's display service dies of it.

/// Where the samples are: a plane starts at its slice's first byte
pub struct Planes<'a> {
    pub y: &'a [u8],
    pub y_stride: usize,
    pub u: &'a [u8],
    pub v: &'a [u8],
    pub c_stride: usize,
    /// bytes from one chroma sample to the next: 2 in NV12, 1 in YV12
    pub c_step: usize,
    pub w: usize,
    pub h: usize,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Colors {
    /// what a camera's JPEG pictures hold: BT.601, 0 to 255
    Full601,
    Video601,
    Video709,
}

/// A wl_output transform as steps from a place in the shown picture to one in
/// the buffer: swap x and y, then count from the far side
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Turn {
    pub swap: bool,
    pub flip_x: bool,
    pub flip_y: bool,
}

impl Turn {
    /// The number of the protocol's transform (0 to 7). The app already turned
    /// its picture that far to the left: 1 shows it a quarter to the right
    pub fn from_wl(n: u32) -> Turn {
        let (swap, flip_x, flip_y) = match n {
            1 => (true, false, true),
            2 => (false, true, true),
            3 => (true, true, false),
            4 => (false, true, false),
            5 => (true, false, false),
            6 => (false, false, true),
            7 => (true, true, true),
            _ => (false, false, false),
        };
        Turn { swap, flip_x, flip_y }
    }

    /// Size of a buffer once turned
    pub fn size(self, w: usize, h: usize) -> (usize, usize) {
        if self.swap { (h, w) } else { (w, h) }
    }
}

/// A part of a picture
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Part {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

/// The part of the buffer that `crop` (in the turned picture) shows
fn in_buffer(crop: Option<Part>, turn: Turn, w: usize, h: usize) -> Part {
    let (tw, th) = turn.size(w, h);
    let c = crop.unwrap_or(Part { x: 0, y: 0, w: tw, h: th });
    let x = c.x.min(tw.saturating_sub(1));
    let y = c.y.min(th.saturating_sub(1));
    let (cw, ch) = (c.w.clamp(1, (tw - x).max(1)), c.h.clamp(1, (th - y).max(1)));
    let (mut bx, mut by, bw, bh) = if turn.swap { (y, x, ch, cw) } else { (x, y, cw, ch) };
    if turn.flip_x {
        bx = w - bx - bw;
    }
    if turn.flip_y {
        by = h - by - bh;
    }
    Part { x: bx, y: by, w: bw, h: bh }
}

/// Rows worked on at once: a turned picture then writes runs of pixels instead
/// of one pixel in every row
const BLOCK: usize = 16;

/// The whole picture as RGBA into `out`, turned and cut; its size, or None when
/// the planes are too short for it
pub fn convert(p: &Planes, colors: Colors, turn: Turn, crop: Option<Part>, out: &mut Vec<u8>) -> Option<(usize, usize)> {
    let (cw, ch) = (p.w.div_ceil(2), p.h.div_ceil(2));
    if p.w == 0 || p.h == 0 || p.y_stride < p.w || p.c_stride < (cw - 1) * p.c_step + 1 {
        return None;
    }
    let c_len = (ch - 1) * p.c_stride + (cw - 1) * p.c_step + 1;
    if p.y.len() < (p.h - 1) * p.y_stride + p.w || p.u.len() < c_len || p.v.len() < c_len {
        return None;
    }
    let r = in_buffer(crop, turn, p.w, p.h);
    let (ow, oh) = turn.size(r.w, r.h);
    if out.len() != ow * oh * 4 {
        out.clear();
        out.resize(ow * oh * 4, 0);
    }
    // the buffer is slow to read in small bits (not cached): whole rows first
    let mut line = vec![0u8; p.w];
    let mut chroma_u = vec![0u8; (cw - 1) * p.c_step + 1];
    let mut chroma_v = chroma_u.clone();
    let mut us = vec![0i32; p.w + 1];
    let mut vs = us.clone();
    let mut last = usize::MAX;
    let mut block = vec![0u8; r.w * 4 * BLOCK];
    let mut done = 0;
    while done < r.h {
        let n = BLOCK.min(r.h - done);
        for (i, dst) in block.chunks_exact_mut(r.w * 4).take(n).enumerate() {
            let by = r.y + done + i;
            line.copy_from_slice(&p.y[by * p.y_stride..][..p.w]);
            if by / 2 != last {
                last = by / 2;
                let at = last * p.c_stride;
                let len = chroma_u.len();
                chroma_u.copy_from_slice(&p.u[at..][..len]);
                chroma_v.copy_from_slice(&p.v[at..][..len]);
                for (src, dst) in [(&chroma_u, &mut us), (&chroma_v, &mut vs)] {
                    for (s, d) in src.iter().step_by(p.c_step).zip(dst.chunks_exact_mut(2)) {
                        d.fill(*s as i32 - 128);
                    }
                }
            }
            let end = r.x + r.w;
            row(&line[r.x..end], &us[r.x..end], &vs[r.x..end], colors, dst);
        }
        place(&block, n, done, r.w, r.h, turn, out);
        done += n;
    }
    Some((ow, oh))
}

fn row(y: &[u8], u: &[i32], v: &[i32], colors: Colors, out: &mut [u8]) {
    // 16.16 fixed point: luma gain, black, then red, green (two) and blue
    let (gain, black, rv, gu, gv, bu) = match colors {
        Colors::Full601 => (65536, 0, 91881, 22554, 46802, 116130),
        Colors::Video601 => (76309, 16, 104597, 25675, 53279, 132201),
        Colors::Video709 => (76309, 16, 117489, 13975, 34925, 138438),
    };
    for (((d, y), u), v) in out.chunks_exact_mut(4).zip(y).zip(u).zip(v) {
        let l = (*y as i32 - black) * gain + 32768;
        d[0] = ((l + rv * v) >> 16).clamp(0, 255) as u8;
        d[1] = ((l - gu * u - gv * v) >> 16).clamp(0, 255) as u8;
        d[2] = ((l + bu * u) >> 16).clamp(0, 255) as u8;
        d[3] = 255;
    }
}

/// `n` finished buffer rows, the first being row `from`, to their place in the
/// turned picture
fn place(block: &[u8], n: usize, from: usize, w: usize, h: usize, turn: Turn, out: &mut [u8]) {
    let px = |i: usize, x: usize| &block[(i * w + x) * 4..][..4];
    if !turn.swap {
        for i in 0..n {
            let by = from + i;
            let oy = if turn.flip_y { h - 1 - by } else { by };
            let dst = &mut out[oy * w * 4..][..w * 4];
            let src = &block[i * w * 4..][..w * 4];
            if turn.flip_x {
                for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4).rev()) {
                    d.copy_from_slice(s);
                }
            } else {
                dst.copy_from_slice(src);
            }
        }
        return;
    }
    for bx in 0..w {
        let oy = if turn.flip_x { w - 1 - bx } else { bx };
        let ox = if turn.flip_y { h - from - n } else { from };
        let dst = &mut out[(oy * h + ox) * 4..][..n * 4];
        for (k, d) in dst.chunks_exact_mut(4).enumerate() {
            let i = if turn.flip_y { n - 1 - k } else { k };
            d.copy_from_slice(px(i, bx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture whose luma names the place: y * 7 + x, no colour
    fn grey(w: usize, h: usize, stride: usize) -> (Vec<u8>, Vec<u8>) {
        let mut y = vec![0; stride * h];
        for r in 0..h {
            for c in 0..w {
                y[r * stride + c] = (r * 7 + c) as u8;
            }
        }
        (y, vec![128; stride * h.div_ceil(2) + 1])
    }

    fn planes<'a>(y: &'a [u8], c: &'a [u8], w: usize, h: usize, stride: usize) -> Planes<'a> {
        Planes { y, y_stride: stride, u: c, v: &c[1..], c_stride: stride, c_step: 2, w, h }
    }

    #[test]
    fn every_turn_puts_every_pixel_in_its_place() {
        // taller and wider than a block, odd sizes
        for (w, h) in [(5usize, 35usize), (34, 6), (3, 3), (1, 1)] {
            let stride = w + 9;
            let (y, c) = grey(w, h, stride);
            for n in 0..8 {
                let t = Turn::from_wl(n);
                let mut out = Vec::new();
                let (ow, oh) = convert(&planes(&y, &c, w, h, stride), Colors::Full601, t, None, &mut out).unwrap();
                assert_eq!((ow, oh), t.size(w, h));
                for oy in 0..oh {
                    for ox in 0..ow {
                        let (mut bx, mut by) = if t.swap { (oy, ox) } else { (ox, oy) };
                        if t.flip_x { bx = w - 1 - bx }
                        if t.flip_y { by = h - 1 - by }
                        let want = (by * 7 + bx) as u8;
                        assert_eq!(out[(oy * ow + ox) * 4..][..4], [want, want, want, 255], "turn {n} at {ox},{oy}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_quarter_turn_goes_to_the_right() {
        // the buffer's top left corner is shown top right
        let (y, c) = grey(4, 2, 4);
        let mut out = Vec::new();
        assert_eq!(convert(&planes(&y, &c, 4, 2, 4), Colors::Full601, Turn::from_wl(1), None, &mut out), Some((2, 4)));
        assert_eq!(out[4], 0);
        assert_eq!(out[0], 7);
    }

    #[test]
    fn the_cut_is_the_same_part_of_the_whole_picture() {
        let (w, h, stride) = (12, 40, 16);
        let (y, c) = grey(w, h, stride);
        for n in 0..8 {
            let t = Turn::from_wl(n);
            let p = planes(&y, &c, w, h, stride);
            let (mut all, mut cut) = (Vec::new(), Vec::new());
            let (aw, _) = convert(&p, Colors::Full601, t, None, &mut all).unwrap();
            let part = Part { x: 3, y: 2, w: 7, h: 9 };
            assert_eq!(convert(&p, Colors::Full601, t, Some(part), &mut cut), Some((7, 9)));
            for r in 0..9 {
                assert_eq!(cut[r * 28..][..28], all[((r + 2) * aw + 3) * 4..][..28], "turn {n} row {r}");
            }
        }
    }

    #[test]
    fn a_cut_outside_the_picture_stays_inside() {
        let (y, c) = grey(4, 4, 4);
        let mut out = Vec::new();
        let part = Part { x: 90, y: 3, w: 50, h: 50 };
        assert_eq!(convert(&planes(&y, &c, 4, 4, 4), Colors::Full601, Turn::default(), Some(part), &mut out), Some((1, 1)));
    }

    #[test]
    fn colours_and_chroma_order() {
        let one = |y: u8, u: u8, v: u8, c: Colors| {
            let p = Planes { y: &[y; 4], y_stride: 2, u: &[u], v: &[v], c_stride: 1, c_step: 1, w: 2, h: 2 };
            let mut out = Vec::new();
            convert(&p, c, Turn::default(), None, &mut out).unwrap();
            [out[0], out[1], out[2]]
        };
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2);
        assert!(near(one(16, 128, 128, Colors::Video601), [0, 0, 0]));
        assert!(near(one(235, 128, 128, Colors::Video709), [255, 255, 255]));
        assert!(near(one(76, 85, 255, Colors::Full601), [254, 0, 0]));
        assert!(near(one(81, 90, 240, Colors::Video601), [255, 0, 0]));
        assert!(near(one(41, 240, 110, Colors::Video601), [0, 0, 255]));
        assert!(near(one(173, 42, 26, Colors::Video709), [0, 255, 0]));
    }

    #[test]
    fn short_planes_are_refused() {
        let (y, c) = grey(4, 4, 4);
        let mut out = Vec::new();
        assert_eq!(convert(&planes(&y[..15], &c, 4, 4, 4), Colors::Full601, Turn::default(), None, &mut out), None);
        assert_eq!(convert(&planes(&y, &c[..5], 4, 4, 4), Colors::Full601, Turn::default(), None, &mut out), None);
    }
}
