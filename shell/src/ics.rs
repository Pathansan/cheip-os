//! iCalendar (.ics, RFC 5545): the events of a file or of a calendar link,
//! read into the Calendar's own kind of event.
//!
//! - Times come out in the phone's time zone (`TZID`, UTC and floating
//!   times all handled; Windows zone names from Outlook too).
//! - A repeating event (`RRULE`) becomes one event per day it falls on,
//!   inside a window of dates, so the rest of the Calendar keeps working
//!   with plain dates. `EXDATE` and moved occurrences (`RECURRENCE-ID`) are
//!   followed, cancelled events left out.
//! - An all-day event over several days shows on each of them.
//!
//! Pure text in, events out: no file, no network, no clock.

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, TimeZone, Utc, Weekday};
use chrono_tz::Tz;

/// One event as the Calendar keeps it (local dates and times)
#[derive(Debug, Clone, PartialEq, Default)]
pub struct IcsEvent {
    pub uid: String,
    /// YYYY-MM-DD
    pub date: String,
    /// HH:MM, empty when all day
    pub time: String,
    /// HH:MM, empty when not given, all day or on another day
    pub end: String,
    pub all_day: bool,
    pub title: String,
    pub place: String,
    /// Minutes before the start, from the event's first alarm
    pub alarm: Option<i32>,
}

#[derive(Debug, Default)]
pub struct Calendar {
    /// X-WR-CALNAME, when the file has one
    pub name: String,
    pub events: Vec<IcsEvent>,
}

/// Most occurrences one repeating event gives
const MAX_REPEATS: usize = 1000;
/// Days of an all-day event shown, at most
const MAX_SPAN: i64 = 31;

/// The events of `text` in the phone's time zone. Single events are all
/// kept; a repeating one gives its occurrences from `from` to `to`
pub fn parse(text: &str, from: NaiveDate, to: NaiveDate) -> Calendar {
    parse_with(text, from, to, &|u| u.with_timezone(&chrono::Local).naive_local())
}

/// A property line: name, parameters, value
#[derive(Debug)]
struct Prop {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Prop {
    fn param(&self, k: &str) -> Option<&str> {
        self.params.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
}

/// A time as written in the file
#[derive(Debug, Clone, Copy, PartialEq)]
enum When {
    Date(NaiveDate),
    Floating(NaiveDateTime),
    Utc(NaiveDateTime),
    Zoned(NaiveDateTime, Tz),
}

type ToLocal<'a> = &'a dyn Fn(DateTime<Utc>) -> NaiveDateTime;

impl When {
    /// The time as written, in its own zone
    fn wall(&self) -> NaiveDateTime {
        match *self {
            When::Date(d) => d.and_hms_opt(0, 0, 0).unwrap_or_default(),
            When::Floating(n) | When::Utc(n) | When::Zoned(n, _) => n,
        }
    }
    fn is_date(&self) -> bool {
        matches!(self, When::Date(_))
    }
    /// The same kind of time on another day, same clock time
    fn on(&self, d: NaiveDate) -> When {
        match *self {
            When::Date(_) => When::Date(d),
            When::Floating(n) => When::Floating(d.and_time(n.time())),
            When::Utc(n) => When::Utc(d.and_time(n.time())),
            When::Zoned(n, tz) => When::Zoned(d.and_time(n.time()), tz),
        }
    }
    /// In the phone's time zone
    fn local(&self, conv: ToLocal) -> NaiveDateTime {
        match *self {
            When::Date(_) | When::Floating(_) => self.wall(),
            When::Utc(n) => conv(Utc.from_utc_datetime(&n)),
            // a time that does not exist (the hour the clocks go forward) is
            // taken one hour later, as calendars do
            When::Zoned(n, tz) => match tz.from_local_datetime(&n).earliest().or_else(|| tz.from_local_datetime(&(n + Duration::hours(1))).earliest()) {
                Some(t) => conv(t.with_timezone(&Utc)),
                None => n,
            },
        }
    }
}

/// Lines with their continuations joined (a line that starts with a space
/// or a tab goes on the one before)
fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in text.split('\n') {
        let l = l.strip_suffix('\r').unwrap_or(l);
        if let (Some(rest), Some(last)) = (l.strip_prefix([' ', '\t']), out.last_mut()) {
            last.push_str(rest);
        } else if !l.is_empty() {
            out.push(l.to_string());
        }
    }
    out
}

fn prop(line: &str) -> Option<Prop> {
    // the value starts at the first ':' outside quotes
    let mut quoted = false;
    let colon = line.char_indices().find(|&(_, c)| {
        if c == '"' {
            quoted = !quoted;
        }
        c == ':' && !quoted
    })?;
    let (head, value) = (&line[..colon.0], &line[colon.0 + 1..]);
    let mut parts = Vec::new();
    let (mut cur, mut quoted) = (String::new(), false);
    for c in head.chars() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => parts.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    parts.push(cur);
    let mut it = parts.into_iter();
    let name = it.next()?.trim().to_ascii_uppercase();
    let params = it.filter_map(|p| p.split_once('=').map(|(k, v)| (k.trim().to_ascii_uppercase(), v.to_string()))).collect();
    Some(Prop { name, params, value: value.to_string() })
}

/// TEXT values: \n, \, \; and \\ back to what they stand for
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(o) => out.push(o),
            None => {}
        }
    }
    out.trim().to_string()
}

/// The zone of a TZID: an IANA name (also behind a prefix, as Mozilla
/// writes them) or one of the Windows names Outlook uses
fn zone(id: &str) -> Option<Tz> {
    let id = id.trim().trim_matches('"');
    if let Ok(t) = id.parse::<Tz>() {
        return Some(t);
    }
    let segs: Vec<&str> = id.split('/').filter(|s| !s.is_empty()).collect();
    for n in [3, 2] {
        if segs.len() >= n {
            if let Ok(t) = segs[segs.len() - n..].join("/").parse::<Tz>() {
                return Some(t);
            }
        }
    }
    let win = match id {
        "UTC" | "Coordinated Universal Time" | "GMT" => "UTC",
        "GMT Standard Time" => "Europe/London",
        "W. Europe Standard Time" => "Europe/Berlin",
        "Romance Standard Time" => "Europe/Paris",
        "Central Europe Standard Time" => "Europe/Budapest",
        "Central European Standard Time" => "Europe/Warsaw",
        "E. Europe Standard Time" => "Europe/Chisinau",
        "FLE Standard Time" => "Europe/Kiev",
        "GTB Standard Time" => "Europe/Bucharest",
        "Russian Standard Time" => "Europe/Moscow",
        "W. Africa Standard Time" => "Africa/Lagos",
        "E. Africa Standard Time" => "Africa/Nairobi",
        "South Africa Standard Time" => "Africa/Johannesburg",
        "Egypt Standard Time" => "Africa/Cairo",
        "Arabian Standard Time" => "Asia/Dubai",
        "India Standard Time" => "Asia/Kolkata",
        "China Standard Time" => "Asia/Shanghai",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "Singapore Standard Time" => "Asia/Singapore",
        "AUS Eastern Standard Time" => "Australia/Sydney",
        "Eastern Standard Time" => "America/New_York",
        "Central Standard Time" => "America/Chicago",
        "Mountain Standard Time" => "America/Denver",
        "Pacific Standard Time" => "America/Los_Angeles",
        "E. South America Standard Time" => "America/Sao_Paulo",
        _ => return None,
    };
    win.parse().ok()
}

fn when(value: &str, p: &Prop) -> Option<When> {
    let v = value.trim();
    if p.param("VALUE").is_some_and(|x| x.eq_ignore_ascii_case("DATE")) || v.len() == 8 {
        return NaiveDate::parse_from_str(v.get(..8)?, "%Y%m%d").ok().map(When::Date);
    }
    let (v, utc) = match v.strip_suffix(['Z', 'z']) {
        Some(x) => (x, true),
        None => (v, false),
    };
    let n = NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S").or_else(|_| NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M")).ok()?;
    Some(if utc {
        When::Utc(n)
    } else {
        match p.param("TZID").and_then(zone) {
            Some(tz) => When::Zoned(n, tz),
            None => When::Floating(n),
        }
    })
}

/// A DURATION in minutes (negative: before), as "-PT30M", "P1DT2H", "P1W"
fn minutes(d: &str) -> Option<i64> {
    let d = d.trim();
    let (neg, d) = match d.strip_prefix('-') {
        Some(x) => (true, x),
        None => (false, d.strip_prefix('+').unwrap_or(d)),
    };
    let d = d.strip_prefix(['P', 'p'])?;
    let (mut total, mut num, mut in_time) = (0i64, String::new(), false);
    for c in d.chars() {
        match c.to_ascii_uppercase() {
            'T' => in_time = true,
            c if c.is_ascii_digit() => num.push(c),
            u => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                total += match (u, in_time) {
                    ('W', _) => n * 7 * 1440,
                    ('D', _) => n * 1440,
                    ('H', true) => n * 60,
                    ('M', true) => n,
                    ('S', true) => n / 60,
                    _ => return None,
                };
            }
        }
    }
    Some(if neg { -total } else { total })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

#[derive(Debug)]
struct Rule {
    freq: Freq,
    interval: i64,
    count: Option<usize>,
    until: Option<When>,
    /// (ordinal, day): 0 any, 2 the second, -1 the last
    byday: Vec<(i32, Weekday)>,
    bymonthday: Vec<i32>,
    bymonth: Vec<u32>,
}

fn weekday(s: &str) -> Option<Weekday> {
    Some(match s {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

fn rule(v: &str, tzid: &Prop) -> Option<Rule> {
    let mut r = Rule { freq: Freq::Daily, interval: 1, count: None, until: None, byday: vec![], bymonthday: vec![], bymonth: vec![] };
    let mut freq = None;
    for part in v.split(';') {
        let Some((k, val)) = part.split_once('=') else { continue };
        let val = val.trim().to_ascii_uppercase();
        match k.trim().to_ascii_uppercase().as_str() {
            "FREQ" => {
                freq = Some(match val.as_str() {
                    "DAILY" => Freq::Daily,
                    "WEEKLY" => Freq::Weekly,
                    "MONTHLY" => Freq::Monthly,
                    "YEARLY" => Freq::Yearly,
                    // hourly and finer: not a calendar's kind of repeat
                    _ => return None,
                })
            }
            "INTERVAL" => r.interval = val.parse::<i64>().ok().filter(|n| *n > 0).unwrap_or(1),
            "COUNT" => r.count = val.parse().ok(),
            "UNTIL" => r.until = when(&val, &Prop { name: String::new(), params: tzid.params.clone(), value: String::new() }),
            "BYDAY" => {
                r.byday = val
                    .split(',')
                    .filter_map(|d| {
                        let d = d.trim();
                        let (n, w) = d.split_at(d.len().saturating_sub(2));
                        Some((if n.is_empty() || n == "+" { 0 } else { n.trim_start_matches('+').parse().ok()? }, weekday(w)?))
                    })
                    .collect()
            }
            "BYMONTHDAY" => r.bymonthday = val.split(',').filter_map(|x| x.trim().parse().ok()).collect(),
            "BYMONTH" => r.bymonth = val.split(',').filter_map(|x| x.trim().parse().ok()).collect(),
            _ => {}
        }
    }
    r.freq = freq?;
    Some(r)
}

fn days_in_month(d: NaiveDate) -> u32 {
    crate::calendar::days_in_month(d.year(), d.month())
}

impl Rule {
    fn day_ok(&self, d: NaiveDate, start: NaiveDate) -> bool {
        if !self.byday.is_empty() {
            let nth = ((d.day() - 1) / 7 + 1) as i32;
            let from_end = -(((days_in_month(d) - d.day()) / 7 + 1) as i32);
            self.byday.iter().any(|&(n, w)| w == d.weekday() && (n == 0 || n == nth || n == from_end))
        } else if !self.bymonthday.is_empty() {
            let dim = days_in_month(d) as i32;
            self.bymonthday.iter().any(|&v| (v > 0 && d.day() as i32 == v) || (v < 0 && d.day() as i32 == dim + 1 + v))
        } else {
            d.day() == start.day()
        }
    }

    /// Does the rule fall on day `d` (start: the first day)?
    fn hits(&self, d: NaiveDate, s: NaiveDate) -> bool {
        if !self.bymonth.is_empty() && !self.bymonth.contains(&d.month()) {
            return false;
        }
        let months = (d.year() * 12 + d.month0() as i32 - s.year() * 12 - s.month0() as i32) as i64;
        match self.freq {
            Freq::Daily => {
                (d - s).num_days() % self.interval == 0
                    && (self.byday.is_empty() || self.byday.iter().any(|&(_, w)| w == d.weekday()))
                    && (self.bymonthday.is_empty() || self.day_ok(d, s))
            }
            Freq::Weekly => {
                let monday = |x: NaiveDate| x - Duration::days(x.weekday().num_days_from_monday() as i64);
                let weeks = (monday(d) - monday(s)).num_days() / 7;
                weeks % self.interval == 0 && if self.byday.is_empty() { d.weekday() == s.weekday() } else { self.byday.iter().any(|&(_, w)| w == d.weekday()) }
            }
            Freq::Monthly => months % self.interval == 0 && self.day_ok(d, s),
            Freq::Yearly => {
                (d.year() - s.year()) as i64 % self.interval == 0
                    && (!self.bymonth.is_empty() || d.month() == s.month())
                    && self.day_ok(d, s)
            }
        }
    }
}

/// One VEVENT as read
#[derive(Debug, Default)]
struct Raw {
    uid: String,
    title: String,
    place: String,
    start: Option<When>,
    end: Option<When>,
    duration: Option<i64>,
    rrule: Option<Rule>,
    exdates: Vec<When>,
    recurrence_id: Option<When>,
    cancelled: bool,
    alarm: Option<i32>,
}

fn read(text: &str) -> (String, Vec<Raw>) {
    let mut name = String::new();
    let mut events = Vec::new();
    let mut cur: Option<Raw> = None;
    // nesting inside the event (VALARM), or a part we skip (VTIMEZONE)
    let mut depth: Vec<String> = Vec::new();
    for line in unfold(text) {
        let Some(p) = prop(&line) else { continue };
        match p.name.as_str() {
            "BEGIN" => {
                let what = p.value.trim().to_ascii_uppercase();
                if what == "VEVENT" && cur.is_none() && depth.is_empty() {
                    cur = Some(Raw::default());
                } else if what != "VCALENDAR" {
                    depth.push(what);
                }
                continue;
            }
            "END" => {
                let what = p.value.trim().to_ascii_uppercase();
                if what == "VEVENT" && depth.is_empty() {
                    events.extend(cur.take());
                } else if depth.last() == Some(&what) {
                    depth.pop();
                }
                continue;
            }
            _ => {}
        }
        let Some(e) = cur.as_mut() else {
            if depth.is_empty() && p.name == "X-WR-CALNAME" {
                name = unescape(&p.value);
            }
            continue;
        };
        if let Some(inner) = depth.last() {
            if inner == "VALARM" && p.name == "TRIGGER" && e.alarm.is_none() && p.param("VALUE").is_none_or(|v| v.eq_ignore_ascii_case("DURATION")) {
                e.alarm = minutes(&p.value).map(|m| (-m).max(0) as i32);
            }
            continue;
        }
        match p.name.as_str() {
            "UID" => e.uid = p.value.trim().to_string(),
            "SUMMARY" => e.title = unescape(&p.value),
            "LOCATION" => e.place = unescape(&p.value),
            "DTSTART" => e.start = when(&p.value, &p),
            "DTEND" => e.end = when(&p.value, &p),
            "DURATION" => e.duration = minutes(&p.value),
            "RRULE" => e.rrule = rule(&p.value, &p),
            "EXDATE" => e.exdates.extend(p.value.split(',').filter_map(|v| when(v, &p))),
            "RECURRENCE-ID" => e.recurrence_id = when(&p.value, &p),
            "STATUS" => e.cancelled = p.value.trim().eq_ignore_ascii_case("CANCELLED"),
            _ => {}
        }
    }
    (name, events)
}

/// Is `w` the same occurrence as `other` (same day for dates, same moment
/// otherwise)?
fn same(w: &When, other: &When, conv: ToLocal) -> bool {
    if w.is_date() || other.is_date() {
        w.local(conv).date() == other.local(conv).date()
    } else {
        w.local(conv) == other.local(conv)
    }
}

/// The starts of a repeating event that fall from `from` to `to`
fn repeats(r: &Raw, rule: &Rule, start: When, from: NaiveDate, to: NaiveDate, conv: ToLocal) -> Vec<When> {
    let s = start.wall().date();
    let mut out = Vec::new();
    let mut n = 0usize;
    let mut d = s;
    // a day either side: the zone can move an occurrence to the next day
    let last = to + Duration::days(1);
    let mut steps = 0;
    while d <= last && steps < 366 * 80 {
        steps += 1;
        if d == s || rule.hits(d, s) {
            let w = start.on(d);
            if let Some(u) = rule.until {
                let past = if u.is_date() || start.is_date() { w.local(conv).date() > u.local(conv).date() } else { w.local(conv) > u.local(conv) };
                if past {
                    break;
                }
            }
            n += 1;
            let day = w.local(conv).date();
            if day >= from && day <= to && !r.exdates.iter().any(|x| same(&w, x, conv)) {
                out.push(w);
                if out.len() >= MAX_REPEATS {
                    break;
                }
            }
            if rule.count.is_some_and(|c| n >= c) {
                break;
            }
        }
        d = match d.succ_opt() {
            Some(x) => x,
            None => break,
        };
    }
    out
}

pub(crate) fn parse_with(text: &str, from: NaiveDate, to: NaiveDate, conv: ToLocal) -> Calendar {
    let (name, raws) = read(text);
    // occurrences moved or cancelled one by one: (uid, the occurrence)
    let moved: Vec<(String, When)> = raws.iter().filter_map(|r| Some((r.uid.clone(), r.recurrence_id?))).collect();
    let mut events = Vec::new();
    for r in &raws {
        if r.cancelled {
            continue;
        }
        let Some(start) = r.start else { continue };
        let starts = match (&r.rrule, r.recurrence_id) {
            (Some(rule), None) => {
                let mut v = repeats(r, rule, start, from, to, conv);
                v.retain(|w| !moved.iter().any(|(uid, m)| *uid == r.uid && same(w, m, conv)));
                v
            }
            _ => vec![start],
        };
        // all day: the days it covers (the end date is the day after)
        let span = match (start, r.end) {
            (When::Date(a), Some(When::Date(b))) => (b - a).num_days().clamp(1, MAX_SPAN),
            (When::Date(_), None) => r.duration.map(|m| (m / 1440).clamp(1, MAX_SPAN)).unwrap_or(1),
            _ => 1,
        };
        let length = match (r.end, r.duration) {
            (Some(e), _) if !start.is_date() => Some(e.local(conv) - start.local(conv)),
            (_, Some(m)) => Some(Duration::minutes(m)),
            _ => None,
        };
        for w in starts {
            if w.is_date() {
                for k in 0..span {
                    let day = w.wall().date() + Duration::days(k);
                    events.push(IcsEvent { uid: r.uid.clone(), date: day.format("%Y-%m-%d").to_string(), all_day: true, title: r.title.clone(), place: r.place.clone(), alarm: r.alarm, ..Default::default() });
                }
            } else {
                let t = w.local(conv);
                let end = length.map(|l| t + l).filter(|e| e.date() == t.date() && *e > t).map(|e| e.format("%H:%M").to_string()).unwrap_or_default();
                events.push(IcsEvent {
                    uid: r.uid.clone(),
                    date: t.format("%Y-%m-%d").to_string(),
                    time: t.format("%H:%M").to_string(),
                    end,
                    all_day: false,
                    title: r.title.clone(),
                    place: r.place.clone(),
                    alarm: r.alarm,
                });
            }
        }
    }
    events.sort_by(|a, b| (&a.date, &a.time).cmp(&(&b.date, &b.time)));
    Calendar { name, events }
}

/// A calendar link as typed or pasted: webcal:// is https://, a bare
/// address gets https://. None when it is not a web address
pub fn link(s: &str) -> Option<String> {
    let s = s.trim();
    let lower = s.to_ascii_lowercase();
    let url = if let Some(rest) = lower.strip_prefix("webcals://").or_else(|| lower.strip_prefix("webcal://")) {
        format!("https://{}", &s[s.len() - rest.len()..])
    } else if lower.starts_with("https://") || lower.starts_with("http://") {
        s.to_string()
    } else if !s.is_empty() && !s.contains(' ') && s.contains('.') && !s.contains("://") {
        format!("https://{s}")
    } else {
        return None;
    };
    let u = url::Url::parse(&url).ok()?;
    u.host_str().filter(|h| !h.is_empty())?;
    Some(url)
}

/// The site of a link, to show instead of the link itself (it can carry a
/// private key)
pub fn host(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    /// The phone one hour ahead of UTC (Lagos)
    fn lagos(u: DateTime<Utc>) -> NaiveDateTime {
        u.naive_utc() + Duration::hours(1)
    }

    fn cal(body: &str) -> Calendar {
        let text = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}\r\nEND:VCALENDAR\r\n");
        parse_with(&text, d("2026-01-01"), d("2027-12-31"), &lagos)
    }

    fn when_of(c: &Calendar) -> Vec<String> {
        c.events.iter().map(|e| format!("{} {}", e.date, e.time).trim().to_string()).collect()
    }

    #[test]
    fn utc_event_in_local_time() {
        let c = cal("BEGIN:VEVENT\r\nUID:a@x\r\nDTSTART:20261213T090000Z\r\nDTEND:20261213T103000Z\r\nSUMMARY:Stand-up\r\nLOCATION:Room 2\\, first floor\r\nEND:VEVENT");
        assert_eq!(c.events.len(), 1);
        let e = &c.events[0];
        assert_eq!((e.date.as_str(), e.time.as_str(), e.end.as_str()), ("2026-12-13", "10:00", "11:30"));
        assert_eq!(e.title, "Stand-up");
        assert_eq!(e.place, "Room 2, first floor");
        assert_eq!(e.uid, "a@x");
        assert!(!e.all_day);
    }

    #[test]
    fn folded_lines_escapes_and_name() {
        let c = cal("X-WR-CALNAME:Holidays\\, Nigeria\r\nBEGIN:VEVENT\r\nUID:b\r\nDTSTART;VALUE=DATE:20261225\r\nSUMMARY:Christmas\r\n  Day\\nand more\r\nEND:VEVENT");
        assert_eq!(c.name, "Holidays, Nigeria");
        assert_eq!(c.events[0].title, "Christmas Day\nand more");
        assert!(c.events[0].all_day);
        assert_eq!(c.events[0].time, "");
    }

    #[test]
    fn all_day_over_three_days() {
        let c = cal("BEGIN:VEVENT\r\nUID:c\r\nDTSTART;VALUE=DATE:20261228\r\nDTEND;VALUE=DATE:20261231\r\nSUMMARY:Trip\r\nEND:VEVENT");
        assert_eq!(when_of(&c), ["2026-12-28", "2026-12-29", "2026-12-30"]);
    }

    #[test]
    fn zoned_time_and_windows_names() {
        // 10:00 in Rome in December is 09:00 UTC, 10:00 in Lagos
        let c = cal("BEGIN:VEVENT\r\nUID:d\r\nDTSTART;TZID=Europe/Rome:20261214T100000\r\nSUMMARY:Call\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:e\r\nDTSTART;TZID=\"Eastern Standard Time\":20261214T080000\r\nDURATION:PT45M\r\nSUMMARY:NY\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:f\r\nDTSTART;TZID=/mozilla.org/20050126_1/Europe/London:20260714T100000\r\nSUMMARY:Summer\r\nEND:VEVENT");
        let by = |uid: &str| c.events.iter().find(|e| e.uid == uid).unwrap().clone();
        assert_eq!(by("d").time, "10:00");
        // 08:00 in New York (UTC-5) is 13:00 UTC, 14:00 in Lagos
        assert_eq!((by("e").time.as_str(), by("e").end.as_str()), ("14:00", "14:45"));
        // London in summer is UTC+1: 10:00 there is 10:00 in Lagos
        assert_eq!(by("f").time, "10:00");
    }

    #[test]
    fn floating_time_stays_as_written() {
        let c = cal("BEGIN:VEVENT\r\nUID:g\r\nDTSTART:20261213T180000\r\nSUMMARY:Dinner\r\nEND:VEVENT");
        assert_eq!(c.events[0].time, "18:00");
    }

    #[test]
    fn weekly_with_days_count_and_exdate() {
        let c = cal("BEGIN:VEVENT\r\nUID:w\r\nDTSTART:20261201T080000Z\r\nRRULE:FREQ=WEEKLY;BYDAY=TU,TH;COUNT=5\r\nEXDATE:20261208T080000Z\r\nSUMMARY:Gym\r\nEND:VEVENT");
        // Tue 1, Thu 3, (Tue 8 left out), Thu 10, Tue 15: five counted
        assert_eq!(when_of(&c), ["2026-12-01 09:00", "2026-12-03 09:00", "2026-12-10 09:00", "2026-12-15 09:00"]);
    }

    #[test]
    fn monthly_last_friday_until() {
        let c = cal("BEGIN:VEVENT\r\nUID:m\r\nDTSTART;TZID=Africa/Lagos:20261030T170000\r\nRRULE:FREQ=MONTHLY;BYDAY=-1FR;UNTIL=20270131T235959Z\r\nSUMMARY:Payday drinks\r\nEND:VEVENT");
        assert_eq!(when_of(&c), ["2026-10-30 17:00", "2026-11-27 17:00", "2026-12-25 17:00", "2027-01-29 17:00"]);
    }

    #[test]
    fn yearly_birthday_only_inside_the_window() {
        let c = cal("BEGIN:VEVENT\r\nUID:y\r\nDTSTART;VALUE=DATE:19900315\r\nDTEND;VALUE=DATE:19900316\r\nRRULE:FREQ=YEARLY\r\nSUMMARY:Ada's birthday\r\nEND:VEVENT");
        assert_eq!(when_of(&c), ["2026-03-15", "2027-03-15"]);
    }

    #[test]
    fn monthly_by_month_day_and_interval() {
        let c = cal("BEGIN:VEVENT\r\nUID:r\r\nDTSTART;VALUE=DATE:20260131\r\nRRULE:FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=-1;COUNT=3\r\nSUMMARY:Rent\r\nEND:VEVENT");
        assert_eq!(when_of(&c), ["2026-01-31", "2026-03-31", "2026-05-31"]);
    }

    #[test]
    fn moved_occurrence_and_cancelled_event() {
        let c = cal(concat!(
            "BEGIN:VEVENT\r\nUID:s\r\nDTSTART:20261207T090000Z\r\nRRULE:FREQ=DAILY;COUNT=3\r\nSUMMARY:Sprint\r\nEND:VEVENT\r\n",
            "BEGIN:VEVENT\r\nUID:s\r\nRECURRENCE-ID:20261208T090000Z\r\nDTSTART:20261208T130000Z\r\nSUMMARY:Sprint (moved)\r\nEND:VEVENT\r\n",
            "BEGIN:VEVENT\r\nUID:x\r\nDTSTART:20261209T090000Z\r\nSTATUS:CANCELLED\r\nSUMMARY:Gone\r\nEND:VEVENT"
        ));
        assert_eq!(when_of(&c), ["2026-12-07 10:00", "2026-12-08 14:00", "2026-12-09 10:00"]);
        assert_eq!(c.events[1].title, "Sprint (moved)");
    }

    #[test]
    fn alarm_and_skipped_parts() {
        let c = cal(concat!(
            "BEGIN:VTIMEZONE\r\nTZID:Custom\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n",
            "BEGIN:VEVENT\r\nUID:al\r\nDTSTART:20261213T090000Z\r\nSUMMARY:Dentist\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT1H\r\nDESCRIPTION:Reminder\r\nEND:VALARM\r\nEND:VEVENT"
        ));
        assert_eq!(c.events.len(), 1);
        assert_eq!(c.events[0].alarm, Some(60));
        assert_eq!(c.events[0].title, "Dentist");
    }

    #[test]
    fn bad_input_gives_nothing() {
        assert!(cal("BEGIN:VEVENT\r\nSUMMARY:no start\r\nEND:VEVENT").events.is_empty());
        assert!(parse_with("not a calendar", d("2026-01-01"), d("2026-12-31"), &lagos).events.is_empty());
        assert_eq!(minutes("P1DT2H"), Some(1560));
        assert_eq!(minutes("-PT30M"), Some(-30));
        assert_eq!(minutes("P1W"), Some(10080));
        assert_eq!(minutes("junk"), None);
    }

    #[test]
    fn links() {
        assert_eq!(link("webcal://example.com/a.ics").as_deref(), Some("https://example.com/a.ics"));
        assert_eq!(link("WEBCAL://Example.com/A.ics").as_deref(), Some("https://Example.com/A.ics"));
        assert_eq!(link(" https://calendar.google.com/calendar/ical/x/basic.ics ").as_deref(), Some("https://calendar.google.com/calendar/ical/x/basic.ics"));
        assert_eq!(link("example.org/cal.ics").as_deref(), Some("https://example.org/cal.ics"));
        assert_eq!(link("ftp://x.org/a"), None);
        assert_eq!(link("hello world"), None);
        assert_eq!(link(""), None);
        assert_eq!(host("https://calendar.google.com/calendar/ical/secret/basic.ics"), "calendar.google.com");
    }
}
