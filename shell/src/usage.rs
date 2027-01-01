//! The books behind Settings > Battery and Settings > Data use: what each app
//! took, per hour (battery) and per day (data). Bookkeeping only: no clock, no
//! files, no interface, so that all of it can be tested. `usage_read.rs` reads
//! the phone, `ctl_usage.rs` puts the two together.
//!
//! Battery. The phone measures one battery, not its apps. Measured are the
//! points the battery lost, the seconds each app was on the screen and the
//! seconds of processor it took. The split is worked out: every stretch of time
//! gets a weight for the screen, for each app's processor time and for the
//! system, and when the battery has lost a point, the point is shared out by the
//! weights gathered since the one before.
//!
//! Data. Counters of the kernel, which begin at zero with every start of the
//! phone (and an interface's with every new connection). Only the difference
//! to the reading before counts.

use std::collections::BTreeMap;

/// Rows that are not apps
pub const SCREEN: &str = "@screen";
pub const SYSTEM: &str = "@system";
pub const HOME: &str = "@home";
/// Android itself, or in the data book all of Android together
pub const ANDROID: &str = "@android";
/// The apps inside the shell, in the data book
pub const SHELL: &str = "@shell";
const TOTAL: &str = "@total";

/// Current in mA each thing takes, roughly, on a phone of this kind. Only
/// their proportion counts: the sum is what the battery really lost
const MA_SCREEN: f64 = 90.0;
const MA_SCREEN_BRIGHT: f64 = 210.0;
const MA_AWAKE: f64 = 60.0;
const MA_ASLEEP: f64 = 12.0;
/// one core, busy
const MA_CPU: f64 = 180.0;

const HOURS_KEPT: i64 = 7 * 24;
const DAYS_KEPT: i64 = 62;
/// No clock before this is right (2026-01-01): the phone has no clock that
/// goes on while it is off, some starts begin in 1970
const SANE: i64 = 1_767_225_600;
/// The file never grows past this
const MAX_TEXT: usize = 200 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Net {
    Wifi,
    Mobile,
}

/// Whose bytes a counter counts
#[derive(Clone, PartialEq, Debug)]
pub enum What {
    /// everything through a network
    Total(Net),
    /// one row's part of it
    Part(String, Net),
    /// not to be counted now (a hotspot's own side): only remembered
    Nothing,
}

#[derive(Clone, Debug)]
pub struct Counter {
    pub key: String,
    pub what: What,
    pub value: u64,
}

/// What was seen since the reading before
#[derive(Clone, Default, Debug)]
pub struct Seen {
    /// wall clock (unix seconds), seconds since the phone started (sleep
    /// included) and the name of this start
    pub wall: i64,
    pub up: f64,
    pub boot: String,
    /// local time minus UTC, seconds
    pub tz: i64,
    pub charging: bool,
    /// charge of the battery in percent
    pub level: Option<f64>,
    /// current out of the battery now, mA
    pub ma: Option<f64>,
    /// 0..1
    pub bright: f64,
    /// seconds in front of a lit screen
    pub front: Vec<(String, f64)>,
    /// processor seconds, and those of the whole phone
    pub cpu: Vec<(String, f64)>,
    pub cpu_all: f64,
    pub counters: Vec<Counter>,
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Use {
    /// points of battery
    pub points: f64,
    pub screen: f64,
    pub cpu: f64,
}

impl Use {
    fn add(&mut self, o: Use) {
        self.points += o.points;
        self.screen += o.screen;
        self.cpu += o.cpu;
    }
}

#[derive(Clone, PartialEq, Debug)]
struct Last {
    wall: i64,
    up: f64,
    boot: String,
    charging: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Span {
    SinceFull,
    Day,
    Week,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Period {
    Today,
    Month,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Book {
    last: Option<Last>,
    /// the level the last whole share-out ended at
    level: Option<f64>,
    base: BTreeMap<String, u64>,
    hours: BTreeMap<(i64, String), Use>,
    /// the same since the battery was last full, and when that was
    full: BTreeMap<String, Use>,
    pub full_at: Option<i64>,
    /// when the counting began
    pub begun: Option<i64>,
    /// weights waiting for the next point the battery loses
    pending: BTreeMap<(i64, String), f64>,
    days: BTreeMap<(i64, String), [u64; 2]>,
    /// (time, level, charging)
    pub levels: Vec<(i64, i32, bool)>,
    /// the month (days key of its first) the data warning was given for
    warned: Option<i64>,
}

/// Stretch [from, to) cut at every multiple of `size` (shifted by `tz`):
/// (number of the piece, its part of the whole)
fn cut(from: i64, to: i64, size: i64, tz: i64) -> Vec<(i64, f64)> {
    let whole = to - from;
    if whole <= 0 {
        return vec![((to + tz).div_euclid(size), 1.0)];
    }
    let mut v = Vec::new();
    let mut a = from;
    while a < to {
        let n = (a + tz).div_euclid(size);
        let b = ((n + 1) * size - tz).min(to);
        v.push((n, (b - a) as f64 / whole as f64));
        a = b;
    }
    v
}

/// The first day of the month that day (counted from 1970) is in
pub fn month_start(day: i64) -> i64 {
    // days to a date, Howard Hinnant's way
    let z = day + 719_468;
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    day - (doy - (153 * mp + 2) / 5)
}

/// Whole percents that add up to 100 (none at all: all zero)
pub fn percents(parts: &[f64]) -> Vec<i32> {
    let sum: f64 = parts.iter().sum();
    if sum <= 0.0 {
        return vec![0; parts.len()];
    }
    let exact: Vec<f64> = parts.iter().map(|p| p / sum * 100.0).collect();
    let mut out: Vec<i32> = exact.iter().map(|e| e.floor() as i32).collect();
    let mut order: Vec<usize> = (0..parts.len()).collect();
    order.sort_by(|a, b| (exact[*b].fract()).total_cmp(&exact[*a].fract()));
    let missing = (100 - out.iter().sum::<i32>()).max(0) as usize;
    for i in order.into_iter().take(missing) {
        out[i] += 1;
    }
    out
}

/// A row's name as the book keeps it. A website on the home counts as the
/// browser: which pages are opened is nobody's business
pub fn row_of(id: &str) -> String {
    if id.starts_with("web:") {
        return "browser".into();
    }
    id.chars().map(|c| if c.is_whitespace() || c.is_control() { '_' } else { c }).take(120).collect()
}

impl Book {
    /// One reading
    pub fn see(&mut self, s: &Seen) {
        let same = self.last.as_ref().filter(|l| l.boot == s.boot && s.up >= l.up).cloned();
        // how long since the reading before, by the clock nobody sets; after
        // a restart, since the phone started
        let dt = same.as_ref().map(|l| s.up - l.up).unwrap_or(s.up).max(0.0);
        let now = if s.wall >= SANE {
            s.wall
        } else {
            // a clock that is plainly wrong: go on from the last good time
            match &self.last {
                Some(l) => l.wall + if same.is_some() { dt.round() as i64 } else { 0 },
                None => {
                    self.counters(s, 0, 0);
                    return;
                }
            }
        };
        self.no_future(now, s.tz);
        self.begun.get_or_insert(now);
        let from = now - dt.round() as i64;
        self.counters(s, from, now);
        self.battery(s, same.as_ref(), dt, from, now);
        self.last = Some(Last { wall: now, up: s.up, boot: s.boot.clone(), charging: s.charging });
        self.prune(now, s.tz);
    }

    fn counters(&mut self, s: &Seen, from: i64, now: i64) {
        let first = self.last.is_none();
        let new_boot = self.last.as_ref().is_some_and(|l| l.boot != s.boot);
        if new_boot {
            self.base.clear();
        }
        for c in &s.counters {
            let before = self.base.insert(c.key.clone(), c.value);
            let d = match before {
                // counted again from zero: an interface that came back
                Some(b) if c.value < b => c.value,
                Some(b) => c.value - b,
                // never seen: new since the reading before, all of it counts;
                // at the very first reading it is from before the counting
                None if first => 0,
                None => c.value,
            };
            let (row, net) = match &c.what {
                What::Total(n) => (TOTAL.to_string(), *n),
                What::Part(r, n) => (row_of(r), *n),
                What::Nothing => continue,
            };
            if d == 0 {
                continue;
            }
            // over midnight with the screen off: shared out by time
            let pieces = cut(from, now, 86_400, s.tz);
            let mut left = d;
            for (i, (day, part)) in pieces.iter().enumerate() {
                let n = if i + 1 == pieces.len() { left } else { ((d as f64 * part) as u64).min(left) };
                left -= n;
                if n > 0 {
                    self.days.entry((*day, row.clone())).or_default()[net as usize] += n;
                }
            }
        }
    }

    fn battery(&mut self, s: &Seen, same: Option<&Last>, dt: f64, from: i64, now: i64) {
        if let Some(l) = s.level {
            let l = l.round() as i32;
            if self.levels.last().is_none_or(|(t, b, c)| *b != l || *c != s.charging || now - t >= 1800) {
                self.levels.push((now, l, s.charging));
            }
        }
        let was_charging = same.is_some_and(|l| l.charging);
        if same.is_some() {
            let hours = cut(from, now, 3600, 0);
            let on: f64 = s.front.iter().map(|f| f.1).sum::<f64>().min(dt);
            let off = (dt - on).max(0.0);
            for (row, secs) in &s.front {
                self.count(&hours, row, Use { screen: *secs, ..Default::default() });
            }
            let mut apps = 0.0;
            for (row, secs) in &s.cpu {
                self.count(&hours, row, Use { cpu: *secs, ..Default::default() });
                apps += secs;
            }
            let rest = (s.cpu_all - apps).max(0.0);
            self.count(&hours, SCREEN, Use { screen: on, ..Default::default() });
            self.count(&hours, SYSTEM, Use { cpu: rest, ..Default::default() });
            if !was_charging {
                let mut w: Vec<(&str, f64)> = vec![
                    (SCREEN, on * (MA_SCREEN + MA_SCREEN_BRIGHT * s.bright.clamp(0.0, 1.0))),
                    (SYSTEM, on * MA_AWAKE + off * MA_ASLEEP + rest * MA_CPU),
                ];
                w.extend(s.cpu.iter().map(|(r, c)| (r.as_str(), c * MA_CPU)));
                // a short stretch with the screen on: the current measured now
                // says how much this minute weighs against the others
                let sum: f64 = w.iter().map(|x| x.1).sum();
                let k = match s.ma {
                    Some(ma) if ma > 0.0 && dt <= 180.0 && on > dt * 0.8 && sum > 0.0 => (ma * dt / sum).clamp(0.2, 5.0),
                    _ => 1.0,
                };
                for (row, x) in w.into_iter().filter(|x| x.1 > 0.0) {
                    for (h, part) in &hours {
                        *self.pending.entry((*h, row_of(row))).or_default() += x * k * part;
                    }
                }
            }
        }
        let Some(level) = s.level else { return };
        match self.level {
            Some(old) if same.is_some() && !was_charging => {
                if level < old {
                    self.share_out(old - level);
                    self.level = Some(level);
                } else if level >= old + 1.0 {
                    // the gauge thought again: nothing was charged
                    self.level = Some(level);
                }
            }
            _ => {
                // charged, or off, in between: what is waiting cannot be told
                self.pending.clear();
                self.level = Some(level);
            }
        }
        // full, on the charger: "since full" begins when it leaves it
        if (s.charging || was_charging) && level >= 99.5 {
            self.full.clear();
            self.full_at = Some(now);
        }
    }

    fn count(&mut self, hours: &[(i64, f64)], row: &str, u: Use) {
        if u == Use::default() {
            return;
        }
        let row = row_of(row);
        for (h, part) in hours {
            let piece = Use { points: u.points * part, screen: u.screen * part, cpu: u.cpu * part };
            self.hours.entry((*h, row.clone())).or_default().add(piece);
        }
        self.full.entry(row).or_default().add(u);
    }

    fn share_out(&mut self, points: f64) {
        let sum: f64 = self.pending.values().sum();
        if sum <= 0.0 {
            return;
        }
        for ((h, row), w) in std::mem::take(&mut self.pending) {
            let u = Use { points: points * w / sum, ..Default::default() };
            self.hours.entry((h, row.clone())).or_default().add(u);
            self.full.entry(row).or_default().add(u);
        }
    }

    /// The clock was put back: what lies ahead of it now belongs to this hour
    fn no_future(&mut self, now: i64, tz: i64) {
        let hour = now.div_euclid(3600);
        let day = (now + tz).div_euclid(86_400);
        for (k, u) in self.hours.split_off(&(hour + 1, String::new())) {
            self.hours.entry((hour, k.1)).or_default().add(u);
        }
        for (k, w) in self.pending.split_off(&(hour + 1, String::new())) {
            *self.pending.entry((hour, k.1)).or_default() += w;
        }
        // (a day ahead can be real: flown west over the date line)
        for (k, b) in self.days.split_off(&(day + 2, String::new())) {
            let e = self.days.entry((day, k.1)).or_default();
            e[0] += b[0];
            e[1] += b[1];
        }
        self.levels.retain(|l| l.0 <= now);
        for t in [&mut self.full_at, &mut self.begun] {
            *t = t.map(|t| t.min(now));
        }
        if self.warned.is_some_and(|m| m > day) {
            self.warned = None;
        }
    }

    fn prune(&mut self, now: i64, tz: i64) {
        self.hours = self.hours.split_off(&(now.div_euclid(3600) - HOURS_KEPT, String::new()));
        self.days = self.days.split_off(&((now + tz).div_euclid(86_400) - DAYS_KEPT, String::new()));
        // one from before the day, for the line to start from
        let old = self.levels.iter().filter(|l| l.0 < now - 86_400).count();
        self.levels.drain(..old.saturating_sub(1));
        let many = self.levels.len().saturating_sub(600);
        self.levels.drain(..many);
    }

    /// What each row took, most first
    pub fn battery_rows(&self, span: Span, now: i64) -> Vec<(String, Use)> {
        let mut m: BTreeMap<String, Use> = BTreeMap::new();
        if span == Span::SinceFull {
            m = self.full.clone();
        } else {
            let back = if span == Span::Day { 24 } else { HOURS_KEPT };
            for ((_, row), u) in self.hours.range((now.div_euclid(3600) - back + 1, String::new())..) {
                m.entry(row.clone()).or_default().add(*u);
            }
        }
        let mut v: Vec<(String, Use)> = m.into_iter().collect();
        v.sort_by(|a, b| b.1.points.total_cmp(&a.1.points).then(b.1.screen.total_cmp(&a.1.screen)));
        v
    }

    fn first_day(period: Period, now: i64, tz: i64) -> i64 {
        let day = (now + tz).div_euclid(86_400);
        if period == Period::Today { day } else { month_start(day) }
    }

    /// Everything through each network (Wi-Fi, mobile), and each row's part,
    /// most first. What no row claims is left to the caller
    pub fn data_rows(&self, period: Period, now: i64, tz: i64) -> ([u64; 2], Vec<(String, [u64; 2])>) {
        let mut m: BTreeMap<String, [u64; 2]> = BTreeMap::new();
        for ((_, row), b) in self.days.range((Self::first_day(period, now, tz), String::new())..) {
            let e = m.entry(row.clone()).or_default();
            e[0] += b[0];
            e[1] += b[1];
        }
        let total = m.remove(TOTAL).unwrap_or_default();
        let mut v: Vec<(String, [u64; 2])> = m.into_iter().collect();
        v.sort_by_key(|r| std::cmp::Reverse(r.1[0] + r.1[1]));
        (total, v)
    }

    /// The month's mobile data went over the limit: true once a month
    pub fn over_limit(&mut self, limit: u64, now: i64, tz: i64) -> bool {
        let month = Self::first_day(Period::Month, now, tz);
        if limit == 0 || self.warned == Some(month) || self.data_rows(Period::Month, now, tz).0[1] < limit {
            return false;
        }
        self.warned = Some(month);
        true
    }

    /// Another limit: it may warn again
    pub fn new_limit(&mut self) {
        self.warned = None;
    }

    pub fn clear_battery(&mut self, now: i64) {
        self.hours.clear();
        self.full.clear();
        self.pending.clear();
        self.levels.clear();
        self.full_at = None;
        self.begun = Some(now);
    }

    /// The counters go on from where they are
    pub fn clear_data(&mut self) {
        self.days.clear();
        self.warned = None;
    }

    pub fn to_text(&self) -> String {
        let mut cut_off = i64::MIN;
        loop {
            let t = self.write(cut_off);
            if t.len() <= MAX_TEXT {
                return t;
            }
            // too long: the oldest quarter of the hours goes
            let hours: Vec<i64> = self.hours.keys().map(|k| k.0).filter(|h| *h >= cut_off).collect();
            match hours.get(hours.len() / 4) {
                Some(h) => cut_off = h + 1,
                None => return t,
            }
        }
    }

    fn write(&self, from_hour: i64) -> String {
        use std::fmt::Write;
        let mut t = String::from("cheip-usage 1\n");
        if let Some(l) = &self.last {
            let _ = writeln!(t, "t {} {:.2} {} {}", l.wall, l.up, l.boot, l.charging as i32);
        }
        for (c, v) in [('b', self.begun), ('F', self.full_at), ('w', self.warned)] {
            if let Some(v) = v {
                let _ = writeln!(t, "{c} {v}");
            }
        }
        if let Some(l) = self.level {
            let _ = writeln!(t, "l {l:.3}");
        }
        for (k, v) in &self.base {
            let _ = writeln!(t, "c {k} {v}");
        }
        for ((h, r), u) in self.hours.range((from_hour, String::new())..) {
            let _ = writeln!(t, "h {h} {r} {:.4} {:.0} {:.1}", u.points, u.screen, u.cpu);
        }
        for (r, u) in &self.full {
            let _ = writeln!(t, "f {r} {:.4} {:.0} {:.1}", u.points, u.screen, u.cpu);
        }
        for ((h, r), w) in &self.pending {
            let _ = writeln!(t, "p {h} {r} {w:.1}");
        }
        for ((d, r), b) in &self.days {
            let _ = writeln!(t, "d {d} {r} {} {}", b[0], b[1]);
        }
        for (a, l, c) in &self.levels {
            let _ = writeln!(t, "s {a} {l} {}", *c as i32);
        }
        t
    }

    /// A line that cannot be read is left out, the others still count
    pub fn from_text(t: &str) -> Book {
        let mut b = Book::default();
        if !t.starts_with("cheip-usage 1") {
            return b;
        }
        for line in t.lines().skip(1) {
            let f: Vec<&str> = line.split(' ').collect();
            let _ = b.read(&f);
        }
        b
    }

    fn read(&mut self, f: &[&str]) -> Option<()> {
        let int = |i: usize| f.get(i)?.parse::<i64>().ok();
        let num = |i: usize| f.get(i)?.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0);
        let big = |i: usize| f.get(i)?.parse::<u64>().ok();
        let s = |i: usize| f.get(i).map(|s| s.to_string()).filter(|s| !s.is_empty());
        match *f.first()? {
            "t" => self.last = Some(Last { wall: int(1)?, up: num(2)?, boot: s(3)?, charging: int(4)? == 1 }),
            "b" => self.begun = Some(int(1)?),
            "F" => self.full_at = Some(int(1)?),
            "w" => self.warned = Some(int(1)?),
            "l" => self.level = Some(num(1)?),
            "c" => {
                self.base.insert(s(1)?, big(2)?);
            }
            "h" => {
                let u = Use { points: num(3)?, screen: num(4)?, cpu: num(5)? };
                self.hours.insert((int(1)?, s(2)?), u);
            }
            "f" => {
                let u = Use { points: num(2)?, screen: num(3)?, cpu: num(4)? };
                self.full.insert(s(1)?, u);
            }
            "p" => {
                let w = num(3)?;
                self.pending.insert((int(1)?, s(2)?), w);
            }
            "d" => {
                let v = [big(3)?, big(4)?];
                self.days.insert((int(1)?, s(2)?), v);
            }
            "s" => self.levels.push((int(1)?, int(2)? as i32, int(3)? == 1)),
            _ => {}
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3600;
    const DAY: i64 = 86_400;
    /// 2026-06-15 12:00 UTC
    const NOON: i64 = 1_781_524_800;

    fn seen(wall: i64, up: f64) -> Seen {
        Seen { wall, up, boot: "a".into(), ..Default::default() }
    }

    fn wifi(v: u64) -> Counter {
        Counter { key: "i:wlan0".into(), what: What::Total(Net::Wifi), value: v }
    }

    fn mobile(v: u64) -> Counter {
        Counter { key: "i:wwan0".into(), what: What::Total(Net::Mobile), value: v }
    }

    fn with(mut s: Seen, c: Vec<Counter>) -> Seen {
        s.counters = c;
        s
    }

    fn today(b: &Book, now: i64) -> [u64; 2] {
        b.data_rows(Period::Today, now, 0).0
    }

    #[test]
    fn what_was_there_before_is_not_counted() {
        let mut b = Book::default();
        b.see(&with(seen(NOON, 100.0), vec![wifi(5_000)]));
        assert_eq!(today(&b, NOON), [0, 0]);
        b.see(&with(seen(NOON + 60, 160.0), vec![wifi(5_700), mobile(30)]));
        // the mobile interface is new: all of it is
        assert_eq!(today(&b, NOON), [700, 30]);
    }

    #[test]
    fn counters_that_start_again() {
        let mut b = Book::default();
        b.see(&with(seen(NOON, 100.0), vec![wifi(1_000)]));
        // the interface came back at zero
        b.see(&with(seen(NOON + 60, 160.0), vec![wifi(40)]));
        assert_eq!(today(&b, NOON), [40, 0]);
        // the phone restarted; the counter is already past the old value
        let mut s = with(seen(NOON + 600, 30.0), vec![wifi(9_000)]);
        s.boot = "b".into();
        b.see(&s);
        assert_eq!(today(&b, NOON), [9_040, 0]);
    }

    #[test]
    fn the_shell_restarts_and_nothing_is_lost_or_twice() {
        let mut b = Book::default();
        b.see(&with(seen(NOON, 100.0), vec![wifi(1_000)]));
        b.see(&with(seen(NOON + 60, 160.0), vec![wifi(1_500)]));
        let mut b = Book::from_text(&b.to_text());
        b.see(&with(seen(NOON + 300, 400.0), vec![wifi(1_800)]));
        assert_eq!(today(&b, NOON), [800, 0]);
    }

    #[test]
    fn midnight_shares_by_time_and_keeps_the_sum() {
        let mut b = Book::default();
        let eve = NOON + 11 * HOUR; // 23:00
        b.see(&with(seen(eve, 1_000.0), vec![wifi(0)]));
        b.see(&with(seen(eve + 4 * HOUR, 1_000.0 + 4.0 * 3600.0), vec![wifi(1_001)]));
        assert_eq!(b.data_rows(Period::Today, eve + 4 * HOUR, 0).0, [751, 0]);
        assert_eq!(b.data_rows(Period::Month, eve + 4 * HOUR, 0).0, [1_001, 0]);
        // the day is the local one: two hours east it was 01:00 already
        let mut b = Book::default();
        for (n, v) in [(0, 0), (60, 500)] {
            let mut s = with(seen(eve + n, 1_000.0 + n as f64), vec![wifi(v)]);
            s.tz = 2 * HOUR;
            b.see(&s);
        }
        assert_eq!(b.data_rows(Period::Today, eve + 60, 2 * HOUR).0, [500, 0]);
        assert_eq!(b.data_rows(Period::Today, eve + 60 + DAY, 2 * HOUR).0, [0, 0]);
    }

    #[test]
    fn a_new_month_begins_at_zero() {
        let last = NOON + 15 * DAY; // June 30, noon
        let mut b = Book::default();
        b.see(&with(seen(last, 100.0), vec![mobile(0)]));
        b.see(&with(seen(last + 60, 160.0), vec![mobile(900)]));
        assert_eq!(b.data_rows(Period::Month, last, 0).0, [0, 900]);
        assert!(b.over_limit(800, last, 0));
        assert!(!b.over_limit(800, last, 0));
        let july = last + DAY;
        assert_eq!(b.data_rows(Period::Month, july, 0).0, [0, 0]);
        assert!(!b.over_limit(800, july, 0));
        b.see(&with(seen(july, 100.0 + DAY as f64), vec![mobile(900)]));
        b.see(&with(seen(july + 60, 160.0 + DAY as f64), vec![mobile(1_900)]));
        assert!(b.over_limit(800, july + 60, 0));
        assert!(!b.over_limit(0, july + 60, 0));
    }

    #[test]
    fn months() {
        let d = |t: i64| t / DAY;
        assert_eq!(month_start(d(NOON)), d(NOON) - 14);
        assert_eq!(month_start(0), 0);
        assert_eq!(month_start(58), 31); // 28 February 1970
        assert_eq!(month_start(59), 59);
        assert_eq!(month_start(19_782), 19_754); // 29 February 2024
        assert_eq!(month_start(19_783), 19_783);
    }

    #[test]
    fn a_clock_that_jumps() {
        let mut b = Book::default();
        b.see(&with(seen(NOON, 100.0), vec![wifi(0)]));
        // set to 2030 by mistake for a minute, then put right
        let far = NOON + 1500 * DAY;
        b.see(&with(seen(far, 160.0), vec![wifi(100)]));
        b.see(&with(seen(NOON + 120, 220.0), vec![wifi(300)]));
        assert_eq!(today(&b, NOON), [300, 0]);
        assert!(b.levels.iter().all(|l| l.0 <= NOON + 120));
        // started in 1970: counted at the last time that was right
        let mut s = with(seen(50, 50.0), vec![wifi(7)]);
        s.boot = "b".into();
        b.see(&s);
        assert_eq!(today(&b, NOON), [307, 0]);
        // and a first reading then only remembers
        let mut b = Book::default();
        b.see(&with(seen(50, 50.0), vec![wifi(7)]));
        assert_eq!(b.begun, None);
    }

    fn minute(n: i64, level: f64) -> Seen {
        let mut s = seen(NOON + n * 60, 100.0 + n as f64 * 60.0);
        s.level = Some(level);
        s.bright = 0.5;
        s.front = vec![("maps".into(), 60.0)];
        s.cpu = vec![("maps".into(), 20.0), ("browser".into(), 5.0)];
        s.cpu_all = 30.0;
        s
    }

    #[test]
    fn a_point_is_shared_out_whole() {
        let mut b = Book::default();
        for n in 0..=10 {
            b.see(&minute(n, if n < 10 { 80.0 } else { 78.0 }));
        }
        let now = NOON + 600;
        for span in [Span::SinceFull, Span::Day, Span::Week] {
            let rows = b.battery_rows(span, now);
            let sum: f64 = rows.iter().map(|r| r.1.points).sum();
            assert!((sum - 2.0).abs() < 1e-6, "{sum}");
            assert_eq!(rows[0].0, SCREEN);
            let get = |id: &str| rows.iter().find(|r| r.0 == id).unwrap().1;
            assert!((get("maps").points / get("browser").points - 4.0).abs() < 1e-6);
            assert!((get("maps").screen - 600.0).abs() < 1e-6);
            assert!((get("browser").cpu - 50.0).abs() < 1e-6);
            assert_eq!(percents(&rows.iter().map(|r| r.1.points).collect::<Vec<_>>()).iter().sum::<i32>(), 100);
        }
    }

    #[test]
    fn percents_add_up() {
        assert_eq!(percents(&[1.0, 1.0, 1.0]).iter().sum::<i32>(), 100);
        assert_eq!(percents(&[0.004, 7.3, 2.2, 0.9, 11.1]).iter().sum::<i32>(), 100);
        assert_eq!(percents(&[0.0, 0.0]), [0, 0]);
        assert!(percents(&[]).is_empty());
    }

    #[test]
    fn charging_costs_no_app_anything() {
        let mut b = Book::default();
        b.see(&minute(0, 60.0));
        let mut s = minute(1, 60.0);
        s.charging = true;
        b.see(&s);
        for n in 2..6 {
            let mut s = minute(n, 60.0 + n as f64);
            s.charging = true;
            b.see(&s);
        }
        b.see(&minute(6, 66.0));
        assert_eq!(b.battery_rows(Span::Day, NOON + 360).iter().map(|r| r.1.points).sum::<f64>(), 0.0);
        b.see(&minute(7, 65.0));
        assert!((b.battery_rows(Span::Day, NOON + 420).iter().map(|r| r.1.points).sum::<f64>() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn since_full_begins_when_it_is_full() {
        let mut b = Book::default();
        b.see(&minute(0, 60.0));
        b.see(&minute(1, 59.0));
        let mut s = minute(2, 100.0);
        s.charging = true;
        b.see(&s);
        assert_eq!(b.full_at, Some(NOON + 120));
        // unplugged between two readings: the last minute on the cable is not in it
        b.see(&minute(3, 100.0));
        assert_eq!(b.full_at, Some(NOON + 180));
        assert!(b.battery_rows(Span::SinceFull, NOON + 180).is_empty());
        b.see(&minute(4, 99.0));
        let sum = |s| b.battery_rows(s, NOON + 240).iter().map(|r| r.1.points).sum::<f64>();
        assert!((sum(Span::SinceFull) - 1.0).abs() < 1e-6);
        assert!((sum(Span::Day) - 2.0).abs() < 1e-6);
    }

    #[test]
    fn off_for_a_while_is_nobodys() {
        let mut b = Book::default();
        b.see(&minute(0, 80.0));
        b.see(&minute(1, 80.0));
        let mut s = minute(300, 70.0);
        s.up = 40.0;
        s.boot = "b".into();
        b.see(&s);
        assert_eq!(b.battery_rows(Span::Day, NOON + 300 * 60).iter().map(|r| r.1.points).sum::<f64>(), 0.0);
    }

    #[test]
    fn a_night_asleep_goes_to_its_hours() {
        let mut b = Book::default();
        b.see(&minute(0, 80.0));
        let mut s = seen(NOON + 30 * HOUR, 100.0 + 30.0 * 3600.0);
        s.level = Some(74.0);
        b.see(&s);
        let sum = |s| b.battery_rows(s, NOON + 30 * HOUR).iter().map(|r| r.1.points).sum::<f64>();
        assert!((sum(Span::Week) - 6.0).abs() < 1e-6);
        assert!(sum(Span::Day) < 5.0 && sum(Span::Day) > 4.4, "{}", sum(Span::Day));
        // and is forgotten a week later
        b.see(&seen(NOON + 9 * DAY, 100.0 + 9.0 * 86_400.0));
        assert_eq!(b.battery_rows(Span::Week, NOON + 9 * DAY).iter().map(|r| r.1.points).sum::<f64>(), 0.0);
    }

    #[test]
    fn a_gauge_that_wavers() {
        let mut b = Book::default();
        for (n, l) in [80.0, 79.6, 79.9, 79.5, 79.8, 79.4].into_iter().enumerate() {
            b.see(&minute(n as i64, l));
        }
        let sum: f64 = b.battery_rows(Span::Day, NOON + 300).iter().map(|r| r.1.points).sum();
        assert!((sum - 0.6).abs() < 1e-6, "{sum}");
    }

    #[test]
    fn the_file_comes_back_the_same_and_stays_small() {
        let mut b = Book::default();
        for n in 0..4 {
            let mut s = minute(n, 80.0 - n as f64);
            s.counters = vec![wifi(n as u64 * 10), Counter { key: "b:7:3".into(), what: What::Part("browser".into(), Net::Wifi), value: n as u64 * 9 }];
            b.see(&s);
        }
        let t = b.to_text();
        assert_eq!(Book::from_text(&t).to_text(), t);
        assert_eq!(Book::from_text(&t).data_rows(Period::Today, NOON, 0), b.data_rows(Period::Today, NOON, 0));
        // damaged lines, another file
        assert_eq!(Book::from_text(&format!("{t}h x y\nd 1\nc\nq\nh 1 a NaN 0 0\n")).to_text(), t);
        assert_eq!(Book::from_text("{}"), Book::default());
        for h in 0..HOURS_KEPT {
            for a in 0..60 {
                b.hours.insert((NOON / HOUR - h, format!("org.example.a_rather_long_name_{a}")), Use { points: 1.0, screen: 1.0, cpu: 1.0 });
            }
        }
        assert!(b.to_text().len() <= MAX_TEXT);
        assert!(b.to_text().contains(&format!("h {} ", NOON / HOUR)));
    }

    #[test]
    fn no_page_is_named() {
        assert_eq!(row_of("web:https://example.org/a"), "browser");
        assert_eq!(row_of("a b\nc"), "a_b_c");
    }

    #[test]
    fn cleared() {
        let mut b = Book::default();
        b.see(&with(minute(0, 80.0), vec![wifi(0)]));
        b.see(&with(minute(1, 79.0), vec![wifi(50)]));
        b.clear_data();
        b.clear_battery(NOON + 60);
        assert_eq!(today(&b, NOON), [0, 0]);
        assert!(b.battery_rows(Span::Week, NOON + 60).is_empty());
        b.see(&with(minute(2, 79.0), vec![wifi(60)]));
        assert_eq!(today(&b, NOON), [10, 0]);
    }
}
