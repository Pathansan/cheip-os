//! Photos: what does not need the screen. The date of a picture, the grid (what
//! is where, what is visible), the crop frame, and the edits: turned, mirrored,
//! cropped and with other light, on a small picture for the preview and on the
//! full one for the saved copy.

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime};
use image::metadata::Orientation;
use image::{DynamicImage, GenericImageView, ImageBuffer, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Pixel, RgbImage};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use crate::files::{self, Entry, Kind};

// ---------- the list ----------

#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    /// path and time of the file: a changed file is another one
    pub key: u64,
    pub path: PathBuf,
    pub name: String,
    pub video: bool,
    pub size: u64,
    pub taken: NaiveDateTime,
}

/// The numbers in a file name with where they start and end
fn numbers(name: &str) -> Vec<(usize, usize, &str)> {
    let b = name.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            let s = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            out.push((s, i, &name[s..i]));
        } else {
            i += 1;
        }
    }
    out
}

/// The day, and the time when it is there, that cameras and phones write into
/// the name: IMG_20261230_101112, PXL_20261230_101112345, 20261230_101112,
/// IMG-20261230-WA0001, Screenshot_2026-12-30-10-11-12
pub fn date_in_name(name: &str) -> Option<(NaiveDate, Option<NaiveTime>)> {
    let n = numbers(name);
    let num = |s: &str| s.parse::<u32>().ok();
    let day = |y: &str, m: &str, d: &str| {
        let y = y.parse::<i32>().ok().filter(|y| (1990..2100).contains(y))?;
        NaiveDate::from_ymd_opt(y, num(m)?, num(d)?)
    };
    let time = |s: &str| NaiveTime::from_hms_opt(num(&s[..2])?, num(&s[2..4])?, num(&s[4..6])?);
    for (i, &(_, end, s)) in n.iter().enumerate() {
        // one character between two numbers
        let next = |k: usize| n.get(i + k).filter(|x| x.0 == n[i + k - 1].1 + 1).map(|x| x.2);
        if s.len() == 8 || s.len() >= 14 {
            if let Some(d) = day(&s[..4], &s[4..6], &s[6..8]) {
                let t = if s.len() >= 14 { time(&s[8..14]) } else { n.get(i + 1).filter(|x| x.0 == end + 1 && x.2.len() >= 6).and_then(|x| time(x.2)) };
                return Some((d, t));
            }
        }
        if s.len() == 4 {
            if let (Some(m), Some(dd)) = (next(1).filter(|m| m.len() == 2), next(2).filter(|d| d.len() == 2)) {
                if let Some(d) = day(s, m, dd) {
                    let part = |k: usize| next(k).filter(|x| x.len() == 2).and_then(num);
                    let t = match (part(3), part(4), part(5)) {
                        (Some(h), Some(m), Some(s)) => NaiveTime::from_hms_opt(h, m, s),
                        _ => None,
                    };
                    return Some((d, t));
                }
            }
        }
    }
    None
}

/// When a picture was taken: from its name, else when the file was written. A
/// day in the name after the file was written is some other number
pub fn taken(name: &str, modified: i64) -> NaiveDateTime {
    let file = DateTime::from_timestamp(modified, 0).map(|d| d.with_timezone(&Local).naive_local()).unwrap_or_default();
    match date_in_name(name) {
        Some((d, _)) if d > file.date().succ_opt().unwrap_or(file.date()) => file,
        Some((d, Some(t))) => d.and_time(t),
        Some((d, None)) if d != file.date() => d.and_hms_opt(12, 0, 0).unwrap_or(file),
        _ => file,
    }
}

/// The photos and videos among these files, the newest first
pub fn shots(all: &[Entry]) -> Vec<Shot> {
    let mut v: Vec<Shot> = all
        .iter()
        .filter(|e| matches!(e.kind, Kind::Image | Kind::Video))
        .map(|e| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (&e.path, e.modified).hash(&mut h);
            Shot { key: h.finish(), path: e.path.clone(), name: e.name.clone(), video: e.kind == Kind::Video, size: e.size, taken: taken(&e.name, e.modified) }
        })
        .collect();
    v.sort_by(|a, b| b.taken.cmp(&a.taken).then_with(|| b.name.cmp(&a.name)).then_with(|| b.path.cmp(&a.path)));
    v
}

#[derive(Clone, Debug, PartialEq)]
pub struct Album {
    pub dir: PathBuf,
    pub name: String,
    pub count: usize,
    /// its newest, in the list of all
    pub cover: usize,
}

/// A folder with pictures is an album; the one with the newest first
pub fn albums(all: &[Shot], home: &Path) -> Vec<Album> {
    let mut v: Vec<Album> = Vec::new();
    let mut at: std::collections::HashMap<&Path, usize> = Default::default();
    for (i, s) in all.iter().enumerate() {
        let dir = s.path.parent().unwrap_or(home);
        if let Some(k) = at.get(dir) {
            v[*k].count += 1;
            continue;
        }
        at.insert(dir, v.len());
        let name = if dir == home { crate::i18n::tr("Internal storage") } else { dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() };
        v.push(Album { dir: dir.to_path_buf(), name, count: 1, cover: i });
    }
    v
}

/// "Today", "Yesterday", "Wednesday, November 25", with the year when it is another
pub fn day_label(d: NaiveDate, today: NaiveDate) -> String {
    match (today - d).num_days() {
        0 => crate::i18n::tr("Today"),
        1 => crate::i18n::tr("Yesterday"),
        _ if d.year() == today.year() => crate::calendar::long_label(d),
        _ => format!("{} {}", crate::calendar::long_label(d), d.year()),
    }
}

// ---------- the grid ----------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Day {
    pub date: NaiveDate,
    pub first: usize,
    pub n: usize,
    pub y: f32,
    pub h: f32,
}

/// Square cells under a line for each day
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Grid {
    pub cols: usize,
    /// a cell and the gap after it
    pub pitch: f32,
    pub days: Vec<Day>,
    pub height: f32,
}

pub const HEAD: f32 = 44.0;
pub const GAP: f32 = 3.0;

/// Four in a row on a phone held upright, more where there is room
pub fn columns(width: f32) -> usize {
    ((width / if width < 600.0 { 88.0 } else { 112.0 }) as usize).max(3)
}

impl Grid {
    pub fn new(dates: impl Iterator<Item = NaiveDate>, width: f32) -> Grid {
        let cols = columns(width);
        let pitch = (width + GAP) / cols as f32;
        let mut days: Vec<Day> = Vec::new();
        for (i, d) in dates.enumerate() {
            match days.last_mut() {
                Some(l) if l.date == d => l.n += 1,
                _ => days.push(Day { date: d, first: i, n: 1, y: 0.0, h: 0.0 }),
            }
        }
        let mut y = 0.0;
        for d in &mut days {
            d.y = y;
            d.h = HEAD + d.n.div_ceil(cols) as f32 * pitch;
            y += d.h;
        }
        Grid { cols, pitch, days, height: y }
    }

    /// The days that touch this part of the page
    pub fn days_in(&self, top: f32, bottom: f32) -> Range<usize> {
        let a = self.days.partition_point(|d| d.y + d.h <= top);
        let b = self.days.partition_point(|d| d.y < bottom);
        a..b.max(a)
    }

    /// The pictures whose rows touch this part of the page, always one run
    pub fn visible(&self, top: f32, bottom: f32) -> Range<usize> {
        let r = self.days_in(top, bottom);
        let (Some(f), Some(l)) = (self.days.get(r.start), r.end.checked_sub(1).and_then(|i| self.days.get(i))) else { return 0..0 };
        if r.is_empty() {
            return 0..0;
        }
        let row = |d: &Day, y: f32| ((y - d.y - HEAD) / self.pitch).max(0.0);
        let a = f.first + (row(f, top) as usize * self.cols).min(f.n);
        let b = l.first + (row(l, bottom).ceil() as usize * self.cols).min(l.n);
        a..b.max(a)
    }

    /// Where a picture sits
    pub fn at(&self, i: usize) -> (f32, f32) {
        let k = self.days.partition_point(|d| d.first <= i).saturating_sub(1);
        let Some(d) = self.days.get(k) else { return (0.0, 0.0) };
        let n = i - d.first;
        ((n % self.cols) as f32 * self.pitch, d.y + HEAD + (n / self.cols) as f32 * self.pitch)
    }

    pub fn cell(&self) -> f32 {
        self.pitch - GAP
    }
}

// ---------- turning and mirroring ----------

/// Quarter turns to the right, then mirrored left to right: the eight ways a
/// picture can lie, those of EXIF among them
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Geo {
    pub turns: u8,
    pub mirror: bool,
}

impl Geo {
    pub fn exif(o: Orientation) -> Geo {
        let (turns, mirror) = match o {
            Orientation::NoTransforms => (0, false),
            Orientation::Rotate90 => (1, false),
            Orientation::Rotate180 => (2, false),
            Orientation::Rotate270 => (3, false),
            Orientation::FlipHorizontal => (0, true),
            Orientation::FlipVertical => (2, true),
            Orientation::Rotate90FlipH => (1, true),
            Orientation::Rotate270FlipH => (3, true),
        };
        Geo { turns, mirror }
    }

    /// This, and then `b` on what it gives
    pub fn then(self, b: Geo) -> Geo {
        let t = if self.mirror { 4 - b.turns % 4 } else { b.turns };
        Geo { turns: (self.turns + t) % 4, mirror: self.mirror != b.mirror }
    }

    pub fn size(self, w: u32, h: u32) -> (u32, u32) {
        if self.turns % 2 == 1 { (h, w) } else { (w, h) }
    }

    /// The pixel of the source (w x h) seen at (x, y) of the result
    #[inline]
    pub fn source(self, x: u32, y: u32, w: u32, h: u32) -> (u32, u32) {
        let x = if self.mirror { self.size(w, h).0 - 1 - x } else { x };
        match self.turns {
            0 => (x, y),
            1 => (y, h - 1 - x),
            2 => (w - 1 - x, h - 1 - y),
            _ => (w - 1 - y, x),
        }
    }
}

// ---------- the crop frame, in parts of the picture (0 to 1) ----------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub const FULL: Rect = Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };
pub const LEFT: u8 = 1;
pub const RIGHT: u8 = 2;
pub const TOP: u8 = 4;
pub const BOTTOM: u8 = 8;
/// The smallest frame, in parts of a side
const MIN: f32 = 0.08;

impl Rect {
    pub fn is_full(&self) -> bool {
        self.x < 0.001 && self.y < 0.001 && self.w > 0.998 && self.h > 0.998
    }

    /// The same part of the picture after a quarter turn to the right
    pub fn turned(self) -> Rect {
        Rect { x: 1.0 - self.y - self.h, y: self.x, w: self.h, h: self.w }
    }

    pub fn mirrored(self) -> Rect {
        Rect { x: 1.0 - self.x - self.w, ..self }
    }

    /// The pixels in a picture of w x h: x, y, width, height
    pub fn pixels(&self, w: u32, h: u32) -> (u32, u32, u32, u32) {
        let side = |a: f32, l: f32, n: u32| {
            let s = ((a * n as f32).round() as u32).min(n.saturating_sub(1));
            (s, ((l * n as f32).round() as u32).clamp(1, (n - s).max(1)))
        };
        let ((x, cw), (y, ch)) = (side(self.x, self.w, w), side(self.y, self.h, h));
        (x, y, cw, ch)
    }

    /// The biggest frame of this ratio, in the middle. `ratio` in parts of the
    /// picture's sides: the wanted width / height, divided by the picture's
    pub fn of_ratio(ratio: f32) -> Rect {
        let w = ratio.min(1.0);
        let h = (w / ratio).min(1.0);
        Rect { x: (1.0 - w) / 2.0, y: (1.0 - h) / 2.0, w, h }
    }

    /// What a finger at (x, y) takes: sides (two of them: a corner), 0 the
    /// whole frame, nothing outside of it. `tx`, `ty`: how near is near
    pub fn grab(&self, x: f32, y: f32, tx: f32, ty: f32) -> Option<u8> {
        if x < self.x - tx || x > self.x + self.w + tx || y < self.y - ty || y > self.y + self.h + ty {
            return None;
        }
        let near = |p: f32, a: f32, l: f32, t: f32, lo: u8, hi: u8| {
            // a small frame keeps a middle to move it by
            let t = t.min(l / 3.0);
            if p < a + t { lo } else if p > a + l - t { hi } else { 0 }
        };
        Some(near(x, self.x, self.w, tx, LEFT, RIGHT) | near(y, self.y, self.h, ty, TOP, BOTTOM))
    }

    /// The frame after the finger moved by (dx, dy) from where it took it.
    /// `ratio` as in `of_ratio`, or none: every side for itself
    pub fn dragged(self, part: u8, dx: f32, dy: f32, ratio: Option<f32>) -> Rect {
        if part == 0 {
            return Rect { x: (self.x + dx).clamp(0.0, 1.0 - self.w), y: (self.y + dy).clamp(0.0, 1.0 - self.h), ..self };
        }
        let (r, b) = (self.x + self.w, self.y + self.h);
        let Some(q) = ratio else {
            let x = if part & LEFT != 0 { (self.x + dx).clamp(0.0, (r - MIN).max(0.0)) } else { self.x };
            let y = if part & TOP != 0 { (self.y + dy).clamp(0.0, (b - MIN).max(0.0)) } else { self.y };
            let r = if part & RIGHT != 0 { (r + dx).clamp((x + MIN).min(1.0), 1.0) } else { r };
            let b = if part & BOTTOM != 0 { (b + dy).clamp((y + MIN).min(1.0), 1.0) } else { b };
            return Rect { x, y, w: r - x, h: b - y };
        };
        // the opposite side stays; a side alone grows the other two evenly
        let axis = |lo: bool, hi: bool, a: f32, l: f32, d: f32| {
            if lo {
                (l - d, a + l, a + l)
            } else if hi {
                (l + d, a, 1.0 - a)
            } else {
                let c = a + l / 2.0;
                (l, c, 2.0 * c.min(1.0 - c))
            }
        };
        let (wx, ax, room_x) = axis(part & LEFT != 0, part & RIGHT != 0, self.x, self.w, dx);
        let (wy, ay, room_y) = axis(part & TOP != 0, part & BOTTOM != 0, self.y, self.h, dy);
        let across = part & (LEFT | RIGHT) != 0;
        let down = part & (TOP | BOTTOM) != 0;
        let want = if across && down { wx.max(wy * q) } else if across { wx } else { wy * q };
        let most = room_x.min(room_y * q);
        let w = want.max(MIN.max(MIN * q)).min(most);
        let h = w / q;
        let put = |lo: bool, hi: bool, a: f32, l: f32| (if lo { a - l } else if hi { a } else { a - l / 2.0 }).clamp(0.0, (1.0 - l).max(0.0));
        Rect { x: put(part & LEFT != 0, part & RIGHT != 0, ax, w), y: put(part & TOP != 0, part & BOTTOM != 0, ay, h), w, h }
    }
}

// ---------- light ----------

/// Brightness and contrast as a table, saturation on top of it
#[derive(Clone)]
pub struct Tone {
    table: [u8; 256],
    sat: i32,
    same: bool,
}

impl Tone {
    /// Each from -1 to 1, 0: as it is
    pub fn new(bright: f32, contrast: f32, sat: f32) -> Tone {
        // a curve for the light: black stays black, white stays white
        let gamma = 2f32.powf(-bright * 1.2);
        let k = if contrast >= 0.0 { 1.0 + contrast } else { 1.0 + 0.8 * contrast };
        let mut table = [0u8; 256];
        for (i, t) in table.iter_mut().enumerate() {
            let v = (i as f32 / 255.0).powf(gamma);
            *t = (((v - 0.5) * k + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        let sat = ((1.0 + sat) * 256.0).round() as i32;
        let same = sat == 256 && table.iter().enumerate().all(|(i, t)| i == *t as usize);
        Tone { table, sat, same }
    }

    #[inline]
    pub fn apply(&self, p: &mut [u8]) {
        if self.same {
            return;
        }
        for c in p.iter_mut().take(3) {
            *c = self.table[*c as usize];
        }
        if self.sat != 256 {
            let grey = (p[0] as i32 * 77 + p[1] as i32 * 150 + p[2] as i32 * 29) >> 8;
            for c in p.iter_mut().take(3) {
                *c = (grey + (((*c as i32 - grey) * self.sat) >> 8)).clamp(0, 255) as u8;
            }
        }
    }
}

/// A picture as edited, worked out pixel by pixel when asked for: the full
/// size one is written without a second copy in memory
struct Seen<'a, P: Pixel<Subpixel = u8>> {
    img: &'a ImageBuffer<P, Vec<u8>>,
    geo: Geo,
    tone: &'a Tone,
    area: (u32, u32, u32, u32),
}

impl<P: Pixel<Subpixel = u8>> GenericImageView for Seen<'_, P> {
    type Pixel = P;

    fn dimensions(&self) -> (u32, u32) {
        (self.area.2, self.area.3)
    }

    #[inline]
    fn get_pixel(&self, x: u32, y: u32) -> P {
        let (sx, sy) = self.geo.source(x + self.area.0, y + self.area.1, self.img.width(), self.img.height());
        let mut p = *self.img.get_pixel(sx, sy);
        self.tone.apply(p.channels_mut());
        p
    }
}

/// The preview: the whole small picture, turned and with its light
pub fn preview(img: &RgbImage, geo: Geo, tone: &Tone) -> RgbImage {
    let (w, h) = geo.size(img.width(), img.height());
    let s = Seen { img, geo, tone, area: (0, 0, w, h) };
    RgbImage::from_fn(w, h, |x, y| s.get_pixel(x, y))
}

// ---------- files ----------

/// Held while a full-size picture is in memory (60 MB for one of the rear
/// camera): one at a time, whoever asks
static BIG: Mutex<()> = Mutex::new(());

fn big() -> MutexGuard<'static, ()> {
    BIG.lock().unwrap_or_else(|e| e.into_inner())
}

struct Loaded {
    img: DynamicImage,
    turn: Orientation,
    exif: Option<Vec<u8>>,
    icc: Option<Vec<u8>>,
    jpeg: bool,
}

fn load(p: &Path) -> image::ImageResult<Loaded> {
    let r = ImageReader::open(p)?.with_guessed_format()?;
    let jpeg = r.format() == Some(ImageFormat::Jpeg);
    let mut d = r.into_decoder()?;
    let exif = d.exif_metadata().ok().flatten();
    let icc = d.icc_profile().ok().flatten();
    let turn = d.orientation().unwrap_or(Orientation::NoTransforms);
    Ok(Loaded { img: DynamicImage::from_decoder(d)?, turn, exif, icc, jpeg })
}

/// A picture the right way up, no bigger than this. Slow: never on the
/// interface thread
pub fn upright(p: &Path, max_w: u32, max_h: u32) -> Option<DynamicImage> {
    let _one = big();
    let l = load(p).ok()?;
    let (w, h) = Geo::exif(l.turn).size(max_w, max_h);
    let mut img = if l.img.width() > w || l.img.height() > h { l.img.thumbnail(w, h) } else { l.img };
    img.apply_orientation(l.turn);
    Some(img)
}

/// The middle of a picture as a square, the right way up
pub fn square(p: &Path, side: u32) -> Option<DynamicImage> {
    let _one = big();
    let l = load(p).ok()?;
    let short = l.img.width().min(l.img.height()).max(1);
    // most of the way with the fast one
    let img = if short > side * 3 {
        let k = (side * 2) as f32 / short as f32;
        l.img.thumbnail_exact(((l.img.width() as f32 * k) as u32).max(1), ((l.img.height() as f32 * k) as u32).max(1))
    } else {
        l.img
    };
    let mut t = img.resize_to_fill(side, side, image::imageops::FilterType::Triangle);
    t.apply_orientation(l.turn);
    Some(t)
}

/// Width and height as seen, from the head of the file
pub fn pixels(p: &Path) -> Option<(u32, u32)> {
    let mut d = ImageReader::open(p).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
    let turn = d.orientation().unwrap_or(Orientation::NoTransforms);
    let (w, h) = d.dimensions();
    Some(Geo::exif(turn).size(w, h))
}

/// EXIF for an edited copy: the pixels are upright now, and the small picture
/// inside still shows the one before (and what was cropped away): it goes
fn exif_for_copy(x: &mut [u8]) {
    let _ = Orientation::remove_from_exif_chunk(x);
    let le = x.starts_with(b"II");
    let u16_at = |x: &[u8], o: usize| x.get(o..o + 2).map(|b| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) } as usize);
    let u32_at = |x: &[u8], o: usize| x.get(o..o + 4).map(|b| if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) } as usize);
    let Some(ifd0) = u32_at(x, 4) else { return };
    let Some(link) = u16_at(x, ifd0).map(|n| ifd0 + 2 + n * 12) else { return };
    let Some(ifd1) = u32_at(x, link).filter(|o| *o != 0) else { return };
    let (mut at, mut len) = (0, 0);
    for i in 0..u16_at(x, ifd1).unwrap_or(0) {
        let e = ifd1 + 2 + i * 12;
        match u16_at(x, e) {
            Some(0x0201) => at = u32_at(x, e + 8).unwrap_or(0),
            Some(0x0202) => len = u32_at(x, e + 8).unwrap_or(0),
            _ => {}
        }
    }
    if at > 0 {
        if let Some(t) = at.checked_add(len).and_then(|end| x.get_mut(at..end)) {
            t.fill(0);
        }
    }
    if let Some(l) = x.get_mut(link..link + 4) {
        l.fill(0);
    }
}

#[derive(Clone)]
pub struct Edit {
    pub geo: Geo,
    pub crop: Rect,
    pub tone: Tone,
}

/// Writes the edited picture beside the original, under a name that is free.
/// The original is only read
pub fn save_copy(p: &Path, e: &Edit) -> Result<PathBuf, String> {
    let _one = big();
    let l = load(p).map_err(|e| e.to_string())?;
    let geo = Geo::exif(l.turn).then(e.geo);
    let (w, h) = geo.size(l.img.width(), l.img.height());
    let area = e.crop.pixels(w, h);
    let dir = p.parent().ok_or("No folder")?;
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    // a photo stays a JPEG; the others (screenshots, drawings) keep every pixel
    let ext = if l.jpeg { p.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_else(|| "jpg".into()) } else { "png".into() };
    let dst = files::free_name(dir, &format!("{stem}_edited.{ext}"));
    // create_new: never over a file that is there
    let f = std::fs::OpenOptions::new().write(true).create_new(true).open(&dst).map_err(|e| e.to_string())?;
    let mut out = std::io::BufWriter::with_capacity(1 << 18, f);
    let done = if l.jpeg {
        let img = l.img.into_rgb8();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95);
        if let Some(mut x) = l.exif {
            exif_for_copy(&mut x);
            let _ = enc.set_exif_metadata(x);
        }
        if let Some(c) = l.icc {
            let _ = enc.set_icc_profile(c);
        }
        enc.encode_image(&Seen { img: &img, geo, tone: &e.tone, area })
    } else {
        let img = l.img.into_rgba8();
        let s = Seen { img: &img, geo, tone: &e.tone, area };
        let r = image::RgbaImage::from_fn(area.2, area.3, |x, y| s.get_pixel(x, y));
        drop(img);
        let mut enc = image::codecs::png::PngEncoder::new(&mut out);
        if let Some(c) = l.icc {
            let _ = enc.set_icc_profile(c);
        }
        enc.write_image(r.as_raw(), area.2, area.3, image::ExtendedColorType::Rgba8)
    };
    use std::io::Write;
    let done = done.map_err(|e| e.to_string()).and_then(|_| out.flush().map_err(|e| e.to_string())).and_then(|_| out.get_ref().sync_all().map_err(|e| e.to_string()));
    match done {
        Ok(()) => Ok(dst),
        Err(e) => {
            // the half-written file is ours, made just above
            drop(out);
            let _ = std::fs::remove_file(&dst);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn dates_in_names() {
        let t = |h, m, s| NaiveTime::from_hms_opt(h, m, s);
        assert_eq!(date_in_name("IMG_20261230_101112.jpg"), Some((d(2026, 12, 30), t(10, 11, 12))));
        assert_eq!(date_in_name("IMG_20261230_101112_2.jpg"), Some((d(2026, 12, 30), t(10, 11, 12))));
        assert_eq!(date_in_name("PXL_20261230_101112345.jpg"), Some((d(2026, 12, 30), t(10, 11, 12))));
        assert_eq!(date_in_name("20261230101112.jpg"), Some((d(2026, 12, 30), t(10, 11, 12))));
        assert_eq!(date_in_name("IMG-20261230-WA0001.jpg"), Some((d(2026, 12, 30), None)));
        assert_eq!(date_in_name("Screenshot_2026-12-30-10-11-12.png"), Some((d(2026, 12, 30), t(10, 11, 12))));
        assert_eq!(date_in_name("12345678.jpg"), None);
        assert_eq!(date_in_name("20269999_101112.jpg"), None);
        assert_eq!(date_in_name("été 2026.jpg"), None);
        assert_eq!(date_in_name("cat.jpg"), None);
    }

    #[test]
    fn a_day_after_the_file_is_no_date() {
        let file = d(2026, 5, 1).and_hms_opt(12, 0, 0).unwrap().and_utc().timestamp();
        assert_eq!(taken("IMG_20260402_080000.jpg", file), d(2026, 4, 2).and_hms_opt(8, 0, 0).unwrap());
        assert_eq!(taken("order 20270101.jpg", file).date(), d(2026, 5, 1));
    }

    fn entry(p: &str, t: i64) -> Entry {
        let path = PathBuf::from(p);
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        Entry { kind: files::kind_of(&name, false), name, path, size: 1, modified: t }
    }

    #[test]
    fn newest_first_and_a_folder_is_an_album() {
        let t = d(2026, 5, 1).and_hms_opt(12, 0, 0).unwrap().and_utc().timestamp();
        let all = shots(&[
            entry("/h/Pictures/IMG_20260101_100000.jpg", t),
            entry("/h/notes.txt", t),
            entry("/h/Videos/VID_20260301_100000.mp4", t),
            entry("/h/Pictures/IMG_20260201_100000.jpg", t),
        ]);
        assert_eq!(all.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["VID_20260301_100000.mp4", "IMG_20260201_100000.jpg", "IMG_20260101_100000.jpg"]);
        assert!(all[0].video);
        let a = albums(&all, Path::new("/h"));
        assert_eq!(a.iter().map(|a| (a.name.as_str(), a.count, a.cover)).collect::<Vec<_>>(), [("Videos", 1, 0), ("Pictures", 2, 1)]);
    }

    #[test]
    fn the_grid_finds_what_is_visible() {
        // 5 pictures of one day, 4 of another, 1000 of a third, 4 in a row
        let days = std::iter::repeat_n(d(2026, 1, 3), 5).chain(std::iter::repeat_n(d(2026, 1, 2), 4)).chain(std::iter::repeat_n(d(2026, 1, 1), 1000));
        let g = Grid::new(days, 360.0);
        assert_eq!((g.cols, g.days.len()), (4, 3));
        assert_eq!(g.days[1].y, HEAD + 2.0 * g.pitch);
        assert_eq!(g.at(4), (0.0, HEAD + g.pitch));
        assert_eq!(g.at(6), (g.pitch, g.days[1].y + HEAD));
        // against the slow way, over the whole page
        let mut y = 0.0;
        while y < g.height {
            let v = g.visible(y, y + 500.0);
            for i in 0..1009 {
                let t = g.at(i).1;
                if t + g.pitch > y + 0.01 && t < y + 499.99 {
                    assert!(v.contains(&i), "{i} at {t} is missing at {y}");
                }
            }
            assert!(v.len() <= (500 / 88 + 2) * 4, "{} at {y}", v.len());
            y += 37.0;
        }
        assert_eq!(Grid::new(std::iter::empty(), 360.0).visible(0.0, 500.0), 0..0);
        assert_eq!(columns(552.0), 6);
    }

    /// Every pixel different
    fn sample() -> RgbImage {
        RgbImage::from_fn(5, 3, |x, y| Rgb([x as u8 * 10, y as u8 * 10, 7]))
    }

    #[test]
    fn turns_as_the_image_crate_does() {
        let plain = Tone::new(0.0, 0.0, 0.0);
        for o in 1..=8 {
            let o = Orientation::from_exif(o).unwrap();
            let mut want = DynamicImage::ImageRgb8(sample());
            want.apply_orientation(o);
            assert_eq!(preview(&sample(), Geo::exif(o), &plain), want.to_rgb8(), "{o:?}");
        }
    }

    #[test]
    fn two_turns_are_one() {
        let plain = Tone::new(0.0, 0.0, 0.0);
        let all = |i: u8| Geo { turns: i % 4, mirror: i > 3 };
        for (a, b) in (0..8).flat_map(|a| (0..8).map(move |b| (all(a), all(b)))) {
            assert_eq!(preview(&preview(&sample(), a, &plain), b, &plain), preview(&sample(), a.then(b), &plain), "{a:?} {b:?}");
        }
    }

    fn close(a: Rect, b: Rect) {
        assert!([a.x - b.x, a.y - b.y, a.w - b.w, a.h - b.h].iter().all(|v| v.abs() < 1e-4), "{a:?} {b:?}");
    }

    #[test]
    fn the_frame_follows_a_turn() {
        let r = Rect { x: 0.1, y: 0.2, w: 0.3, h: 0.4 };
        close(r.turned(), Rect { x: 0.4, y: 0.1, w: 0.4, h: 0.3 });
        close(r.turned().turned().turned().turned(), r);
        close(r.mirrored(), Rect { x: 0.6, ..r });
        assert_eq!(FULL.pixels(5344, 3744), (0, 0, 5344, 3744));
        assert_eq!(Rect { x: 0.5, y: 0.5, w: 0.5, h: 0.5 }.pixels(3, 1), (2, 0, 1, 1));
    }

    #[test]
    fn the_frame_under_the_finger() {
        let r = Rect { x: 0.2, y: 0.2, w: 0.6, h: 0.6 };
        assert_eq!(r.grab(0.2, 0.21, 0.05, 0.05), Some(LEFT | TOP));
        assert_eq!(r.grab(0.82, 0.5, 0.05, 0.05), Some(RIGHT));
        assert_eq!(r.grab(0.5, 0.5, 0.05, 0.05), Some(0));
        assert_eq!(r.grab(0.05, 0.5, 0.05, 0.05), None);
        close(r.dragged(0, 0.5, -0.1, None), Rect { x: 0.4, y: 0.1, ..r });
        close(r.dragged(RIGHT | BOTTOM, 0.9, -0.1, None), Rect { w: 0.8, h: 0.5, ..r });
        // never smaller than can be held, never turned inside out
        close(r.dragged(LEFT, 0.9, 0.0, None), Rect { x: 0.72, w: MIN, ..r });
    }

    #[test]
    fn a_fixed_ratio_stays() {
        close(Rect::of_ratio(0.5), Rect { x: 0.25, y: 0.0, w: 0.5, h: 1.0 });
        close(Rect::of_ratio(2.0), Rect { x: 0.0, y: 0.25, w: 1.0, h: 0.5 });
        let r = Rect::of_ratio(1.0).dragged(LEFT | TOP, 0.5, 0.5, Some(1.0));
        close(r, Rect { x: 0.5, y: 0.5, w: 0.5, h: 0.5 });
        for part in [LEFT, RIGHT, TOP, BOTTOM, LEFT | TOP, RIGHT | TOP, LEFT | BOTTOM, RIGHT | BOTTOM] {
            for q in [0.4, 1.0, 1.7] {
                for (dx, dy) in [(0.3, -0.2), (-0.9, 0.9), (0.05, 0.05), (2.0, 2.0)] {
                    let s = Rect { x: 0.3, y: 0.3, w: 0.2 * q, h: 0.2 };
                    let r = s.dragged(part, dx, dy, Some(q));
                    assert!((r.w / r.h - q).abs() < 1e-3, "{part} {q}: {r:?}");
                    assert!(r.x > -1e-4 && r.y > -1e-4 && r.x + r.w < 1.0001 && r.y + r.h < 1.0001, "{part} {q}: {r:?}");
                }
            }
        }
    }

    #[test]
    fn light() {
        let mut p = [10u8, 128, 250];
        Tone::new(0.0, 0.0, 0.0).apply(&mut p);
        assert_eq!(p, [10, 128, 250]);
        let t = Tone::new(0.5, 0.0, 0.0);
        assert!(t.table[128] > 150 && t.table[0] == 0 && t.table[255] == 255);
        assert!(Tone::new(0.0, 0.5, 0.0).table[60] < 40);
        Tone::new(0.0, 0.0, -1.0).apply(&mut p);
        assert!(p[0] == p[1] && p[1] == p[2]);
    }

    fn exif(turn: u8) -> Vec<u8> {
        // II, one IFD with the orientation and the date, then the small picture's
        let mut x = b"II\x2a\0\x08\0\0\0".to_vec();
        let entry = |tag: u16, kind: u16, n: u32, v: u32| [&tag.to_le_bytes()[..], &kind.to_le_bytes(), &n.to_le_bytes(), &v.to_le_bytes()].concat();
        x.extend(2u16.to_le_bytes());
        x.extend(entry(0x0112, 3, 1, turn as u32));
        x.extend(entry(0x0132, 2, 20, 38 + 30));
        x.extend(38u32.to_le_bytes());
        x.extend(2u16.to_le_bytes());
        x.extend(entry(0x0201, 4, 1, 88));
        x.extend(entry(0x0202, 4, 1, 4));
        x.extend(0u32.to_le_bytes());
        x.extend(b"2026:12:30 10:11:12\0");
        x.extend([9, 9, 9, 9]);
        x
    }

    #[test]
    fn a_copy_and_never_the_original() {
        let dir = std::env::temp_dir().join(format!("cheip-photos-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("IMG_20261230_101112.jpg");
        // red on the left, blue on the right, saved lying on its side
        let img = RgbImage::from_fn(64, 32, |x, _| if x < 32 { Rgb([200, 20, 20]) } else { Rgb([20, 20, 200]) });
        let mut f = std::fs::File::create(&src).unwrap();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut f, 95);
        enc.set_exif_metadata(exif(6)).unwrap();
        enc.encode_image(&img).unwrap();
        drop(f);
        let before = std::fs::read(&src).unwrap();
        assert_eq!(pixels(&src), Some((32, 64)));
        assert_eq!(upright(&src, 16, 16).map(|i| (i.width(), i.height())), Some((8, 16)));
        assert_eq!(square(&src, 16).map(|i| (i.width(), i.height())), Some((16, 16)));
        // upright the red is on top: its half, turned once more
        let e = Edit { geo: Geo { turns: 1, mirror: false }, crop: Rect { x: 0.5, y: 0.0, w: 0.5, h: 1.0 }, tone: Tone::new(0.0, 0.0, 0.0) };
        let a = save_copy(&src, &e).unwrap();
        let b = save_copy(&src, &e).unwrap();
        assert_eq!(a.file_name().unwrap(), "IMG_20261230_101112_edited.jpg");
        assert_eq!(b.file_name().unwrap(), "IMG_20261230_101112_edited (2).jpg");
        assert_eq!(std::fs::read(&src).unwrap(), before);
        let l = load(&a).unwrap();
        assert_eq!((l.img.width(), l.img.height(), l.turn), (32, 32, Orientation::NoTransforms));
        let p = l.img.to_rgb8().get_pixel(16, 16).0;
        assert!(p[0] > 150 && p[2] < 80, "{p:?}");
        let x = l.exif.unwrap();
        assert!(x.windows(19).any(|w| w == b"2026:12:30 10:11:12"));
        assert!(x.ends_with(&[0, 0, 0, 0]));
        // a drawing stays a PNG with its see-through parts
        let png = dir.join("drawing.png");
        image::RgbaImage::from_pixel(8, 4, image::Rgba([1, 2, 3, 100])).save(&png).unwrap();
        let c = save_copy(&png, &Edit { crop: FULL, ..e.clone() }).unwrap();
        let i = image::open(&c).unwrap();
        assert_eq!((c.extension().unwrap().to_str(), i.width(), i.height(), i.to_rgba8().get_pixel(0, 0).0), (Some("png"), 4, 8, [1, 2, 3, 100]));
        assert!(save_copy(&dir.join("gone.jpg"), &e).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
