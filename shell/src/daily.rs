//! The everyday apps (Tasks, Money, Convert, Codes, News, Habits): what they
//! count and remember. Pure logic, no UI and no network: ctl_daily turns it
//! into the screens.

use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};

fn next_id(ids: impl Iterator<Item = i32>) -> i32 {
    ids.max().unwrap_or(0) + 1
}

fn day(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}

// ---------------------------------------------------------------- Tasks

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Task {
    pub id: i32,
    pub text: String,
    pub done: bool,
    pub star: bool,
    /// YYYY-MM-DD, empty: no day
    pub due: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct TaskList {
    pub name: String,
    pub items: Vec<Task>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Tasks {
    pub lists: Vec<TaskList>,
    pub cur: usize,
}

impl Default for Tasks {
    fn default() -> Self {
        let l = |n: &str| TaskList { name: n.into(), items: Vec::new() };
        Tasks { lists: vec![l("To do"), l("Shopping")], cur: 0 }
    }
}

impl Tasks {
    /// A saved file always has a list to show
    pub fn mend(&mut self) {
        if self.lists.is_empty() {
            *self = Tasks::default();
        }
        self.cur = self.cur.min(self.lists.len() - 1);
    }

    pub fn list(&mut self) -> &mut TaskList {
        self.mend();
        &mut self.lists[self.cur]
    }

    pub fn add(&mut self, text: &str) -> bool {
        let text = text.trim();
        if text.is_empty() {
            return false;
        }
        let l = self.list();
        let id = next_id(l.items.iter().map(|t| t.id));
        l.items.push(Task { id, text: text.into(), ..Default::default() });
        true
    }

    pub fn edit(&mut self, id: i32, f: impl FnOnce(&mut Task)) {
        if let Some(t) = self.list().items.iter_mut().find(|t| t.id == id) {
            f(t);
        }
    }

    /// As shown: open ones first (starred, then by day, then as written), done ones last
    pub fn shown(&mut self) -> Vec<Task> {
        let mut v = self.list().items.clone();
        v.sort_by_key(|t| (t.done, !t.star, if t.due.is_empty() { "9999".to_string() } else { t.due.clone() }, t.id));
        v
    }
}

/// ("Today", late) for a due day; empty when there is none
pub fn due_label(due: &str, today: NaiveDate) -> (String, bool) {
    let Some(d) = day(due) else { return (String::new(), false) };
    let n = (d - today).num_days();
    let t = match n {
        0 => "Today".to_string(),
        1 => "Tomorrow".to_string(),
        -1 => "Yesterday".to_string(),
        _ => d.format(if d.year() == today.year() { "%a %-d %b" } else { "%-d %b %Y" }).to_string(),
    };
    (t, n < 0)
}

// ---------------------------------------------------------------- Money

/// Kinds of spending, by their place in this list (saved as the number:
/// only ever add at the end)
pub const CATS: [&str; 8] = ["Food", "Home", "Transport", "Shopping", "Health", "Fun", "Bills", "Other"];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Entry {
    pub id: i32,
    /// Hundredths, always positive
    pub cents: i64,
    pub income: bool,
    pub cat: usize,
    pub note: String,
    pub date: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Money {
    pub entries: Vec<Entry>,
    /// Hundredths a month, 0: no budget
    pub budget: i64,
}

/// "12", "12.5", "12,50", "1,234.50" to hundredths. The last point or comma is
/// the decimal one when one or two digits follow it
pub fn cents(s: &str) -> Option<i64> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',') {
        return None;
    }
    let (whole, frac) = match s.rfind(['.', ',']) {
        Some(i) if s.len() - i - 1 <= 2 => (&s[..i], &s[i + 1..]),
        _ => (s.as_str(), ""),
    };
    let w: String = whole.chars().filter(|c| c.is_ascii_digit()).collect();
    if (w.is_empty() && frac.is_empty()) || w.len() > 12 {
        return None;
    }
    let w: i64 = if w.is_empty() { 0 } else { w.parse().ok()? };
    let f: i64 = if frac.is_empty() { 0 } else { format!("{frac:0<2}").parse().ok()? };
    Some(w * 100 + f)
}

/// 123456 -> "1,234.56"
pub fn amount(c: i64) -> String {
    let a = c.unsigned_abs();
    format!("{}{}.{:02}", if c < 0 { "-" } else { "" }, thousands(&(a / 100).to_string()), a % 100)
}

fn thousands(d: &str) -> String {
    let mut out = String::new();
    for (i, ch) in d.chars().enumerate() {
        if i > 0 && (d.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// "2026-12" moved by `by` months
pub fn month_add(m: &str, by: i32) -> String {
    let y: i32 = m.get(0..4).and_then(|v| v.parse().ok()).unwrap_or(2026);
    let mo: i32 = m.get(5..7).and_then(|v| v.parse().ok()).unwrap_or(1);
    let t = y * 12 + mo - 1 + by;
    format!("{:04}-{:02}", t.div_euclid(12), t.rem_euclid(12) + 1)
}

impl Money {
    pub fn add(&mut self, cents: i64, income: bool, cat: usize, note: &str, date: NaiveDate) {
        let id = next_id(self.entries.iter().map(|e| e.id));
        self.entries.push(Entry { id, cents, income, cat: cat.min(CATS.len() - 1), note: note.trim().into(), date: date.format("%Y-%m-%d").to_string() });
    }

    /// The entries of "2026-12", newest first
    pub fn month(&self, m: &str) -> Vec<&Entry> {
        let mut v: Vec<&Entry> = self.entries.iter().filter(|e| e.date.starts_with(m)).collect();
        v.sort_by(|a, b| (&b.date, b.id).cmp(&(&a.date, a.id)));
        v
    }

    /// (spent, income) of a month
    pub fn totals(&self, m: &str) -> (i64, i64) {
        self.month(m).iter().fold((0, 0), |(s, i), e| if e.income { (s, i + e.cents) } else { (s + e.cents, i) })
    }

    /// What each kind took in a month, biggest first
    pub fn by_cat(&self, m: &str) -> Vec<(usize, i64)> {
        let mut t = [0i64; CATS.len()];
        for e in self.month(m).iter().filter(|e| !e.income) {
            t[e.cat.min(CATS.len() - 1)] += e.cents;
        }
        let mut v: Vec<(usize, i64)> = t.into_iter().enumerate().filter(|x| x.1 > 0).collect();
        v.sort_by_key(|x| -x.1);
        v
    }

    /// A month as a table for a spreadsheet
    pub fn csv(&self, m: &str) -> String {
        let mut out = String::from("Date,Type,Category,Amount,Note\n");
        for e in self.month(m).iter().rev() {
            // a note that a spreadsheet would run as a formula stays text
            let lead = if e.note.starts_with(['=', '+', '-', '@']) { "'" } else { "" };
            let cat = if e.income { "" } else { CATS[e.cat.min(CATS.len() - 1)] };
            out.push_str(&format!("{},{},{},{}.{:02},\"{}{}\"\n", e.date, if e.income { "Income" } else { "Expense" }, cat, e.cents / 100, e.cents % 100, lead, e.note.replace('"', "\"\"")));
        }
        out
    }
}

// ---------------------------------------------------------------- Convert

pub const KINDS: [&str; 8] = ["Currency", "Length", "Weight", "Temperature", "Volume", "Area", "Speed", "Data"];

/// (short, name, how many of the base unit it is). Temperature has its own rule
pub fn units(kind: usize) -> &'static [(&'static str, &'static str, f64)] {
    match kind {
        1 => &[("m", "Metres", 1.0), ("km", "Kilometres", 1000.0), ("cm", "Centimetres", 0.01), ("mm", "Millimetres", 0.001), ("mi", "Miles", 1609.344), ("ft", "Feet", 0.3048), ("in", "Inches", 0.0254), ("yd", "Yards", 0.9144), ("nmi", "Nautical miles", 1852.0)],
        2 => &[("kg", "Kilograms", 1.0), ("g", "Grams", 0.001), ("lb", "Pounds", 0.45359237), ("oz", "Ounces", 0.028349523125), ("st", "Stones", 6.35029318), ("t", "Tonnes", 1000.0)],
        3 => &[("°C", "Celsius", 1.0), ("°F", "Fahrenheit", 1.0), ("K", "Kelvin", 1.0)],
        4 => &[("l", "Litres", 1.0), ("ml", "Millilitres", 0.001), ("cup", "Cups (US)", 0.2365882365), ("tbsp", "Tablespoons (US)", 0.01478676478125), ("tsp", "Teaspoons (US)", 0.00492892159375), ("fl oz", "Fluid ounces (US)", 0.0295735295625), ("pt", "Pints (UK)", 0.56826125), ("gal", "Gallons (US)", 3.785411784), ("gal UK", "Gallons (UK)", 4.54609)],
        5 => &[("m²", "Square metres", 1.0), ("ft²", "Square feet", 0.09290304), ("ha", "Hectares", 10000.0), ("ac", "Acres", 4046.8564224), ("km²", "Square kilometres", 1e6), ("mi²", "Square miles", 2589988.110336)],
        6 => &[("km/h", "Kilometres an hour", 1.0), ("mph", "Miles an hour", 1.609344), ("m/s", "Metres a second", 3.6), ("kn", "Knots", 1.852)],
        7 => &[("MB", "Megabytes", 1e6), ("GB", "Gigabytes", 1e9), ("TB", "Terabytes", 1e12), ("KB", "Kilobytes", 1e3), ("MiB", "Mebibytes", 1048576.0), ("GiB", "Gibibytes", 1073741824.0), ("Mbit", "Megabits", 125000.0)],
        _ => &[],
    }
}

pub fn convert(kind: usize, v: f64, from: usize, to: usize) -> f64 {
    if kind == 3 {
        let c = match from {
            1 => (v - 32.0) / 1.8,
            2 => v - 273.15,
            _ => v,
        };
        return match to {
            1 => c * 1.8 + 32.0,
            2 => c + 273.15,
            _ => c,
        };
    }
    let u = units(kind);
    match (u.get(from), u.get(to)) {
        (Some(a), Some(b)) => v * a.2 / b.2,
        _ => 0.0,
    }
}

/// A number to read: up to six figures that matter, no trailing zeros
pub fn number(v: f64) -> String {
    if !v.is_finite() {
        return "–".into();
    }
    if v == 0.0 {
        return "0".into();
    }
    let mag = v.abs().log10().floor() as i32;
    if !(-6..15).contains(&mag) {
        return format!("{v:.4e}");
    }
    let s = format!("{:.*}", (5 - mag).clamp(0, 11) as usize, v.abs());
    let (w, f) = s.split_once('.').unwrap_or((&s, ""));
    let f = f.trim_end_matches('0');
    format!("{}{}{}{}", if v < 0.0 { "-" } else { "" }, thousands(w), if f.is_empty() { "" } else { "." }, f)
}

/// What was typed as a number: "1,5" and "1.5" both work, and "-4"
pub fn typed(s: &str) -> Option<f64> {
    let s = s.trim();
    let (neg, s) = s.strip_prefix('-').map(|r| (true, r)).unwrap_or((false, s));
    let s = if s.contains('.') { s.replace(',', "") } else { s.replacen(',', ".", 1) };
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    s.parse::<f64>().ok().map(|v| if neg { -v } else { v })
}

pub fn currency_name(code: &str) -> &'static str {
    match code {
        "USD" => "US dollar",
        "EUR" => "Euro",
        "GBP" => "British pound",
        "INR" => "Indian rupee",
        "CAD" => "Canadian dollar",
        "AUD" => "Australian dollar",
        "JPY" => "Japanese yen",
        "CNY" => "Chinese yuan",
        "CHF" => "Swiss franc",
        "MXN" => "Mexican peso",
        "BRL" => "Brazilian real",
        "SGD" => "Singapore dollar",
        "HKD" => "Hong Kong dollar",
        "NZD" => "New Zealand dollar",
        "KRW" => "South Korean won",
        "SEK" => "Swedish krona",
        "NOK" => "Norwegian krone",
        "DKK" => "Danish krone",
        "PLN" => "Polish zloty",
        "CZK" => "Czech koruna",
        "HUF" => "Hungarian forint",
        "RON" => "Romanian leu",
        "TRY" => "Turkish lira",
        "ZAR" => "South African rand",
        "THB" => "Thai baht",
        "IDR" => "Indonesian rupiah",
        "MYR" => "Malaysian ringgit",
        "PHP" => "Philippine peso",
        "ILS" => "Israeli shekel",
        "ISK" => "Icelandic krona",
        _ => "",
    }
}

/// The most used first, the rest by letter
pub fn currency_order(code: &str) -> (usize, String) {
    const TOP: [&str; 8] = ["USD", "EUR", "GBP", "INR", "CAD", "AUD", "JPY", "CNY"];
    (TOP.iter().position(|c| *c == code).unwrap_or(TOP.len()), code.to_string())
}

// ---------------------------------------------------------------- Codes

/// One account whose sign-in codes the phone makes (RFC 6238)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Otp {
    pub issuer: String,
    pub account: String,
    /// The key as sites show it, base32
    pub secret: String,
    pub digits: u32,
    pub period: u64,
    /// SHA1, SHA256 or SHA512
    pub algo: String,
}

pub fn base32(s: &str) -> Option<Vec<u8>> {
    let (mut acc, mut bits, mut out) = (0u32, 0, Vec::new());
    for c in s.chars().filter(|c| !c.is_whitespace() && *c != '-' && *c != '=') {
        let v = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u32 - 'A' as u32,
            c @ '2'..='7' => c as u32 - '2' as u32 + 26,
            _ => return None,
        };
        acc = (acc << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    (!out.is_empty()).then_some(out)
}

impl Otp {
    /// From the key a site shows, or a whole otpauth:// link
    pub fn new(name: &str, account: &str, key: &str) -> Result<Otp, &'static str> {
        let key = key.trim();
        let mut o = Otp { issuer: name.trim().into(), account: account.trim().into(), secret: String::new(), digits: 6, period: 30, algo: "SHA1".into() };
        if key.to_ascii_lowercase().starts_with("otpauth://") {
            let u = url::Url::parse(key).map_err(|_| "This link can't be read")?;
            if !u.host_str().is_some_and(|h| h.eq_ignore_ascii_case("totp")) {
                return Err("Only time-based codes work here");
            }
            let label = percent_encoding::percent_decode_str(u.path().trim_start_matches('/')).decode_utf8_lossy().to_string();
            let (who, acc) = label.split_once(':').map(|(a, b)| (a.trim().to_string(), b.trim().to_string())).unwrap_or((String::new(), label.trim().to_string()));
            let mut issuer = who;
            for (k, v) in u.query_pairs() {
                match k.as_ref() {
                    "secret" => o.secret = v.to_string(),
                    "issuer" if !v.is_empty() => issuer = v.to_string(),
                    "digits" => o.digits = v.parse().ok().filter(|d| (6..=8).contains(d)).ok_or("This link can't be read")?,
                    "period" => o.period = v.parse().ok().filter(|p| (5..=300).contains(p)).ok_or("This link can't be read")?,
                    "algorithm" => o.algo = v.to_ascii_uppercase().replace('-', ""),
                    _ => {}
                }
            }
            if o.issuer.is_empty() {
                o.issuer = issuer;
            }
            if o.account.is_empty() {
                o.account = acc;
            }
        } else {
            o.secret = key.into();
        }
        if !matches!(o.algo.as_str(), "SHA1" | "SHA256" | "SHA512") {
            return Err("This kind of code is not supported");
        }
        // keys are 80 bits or more in practice; a very short one is a typing slip
        if base32(&o.secret).filter(|b| b.len() >= 5).is_none() {
            return Err("The key has letters A to Z and digits 2 to 7");
        }
        o.secret = o.secret.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_uppercase();
        if o.issuer.is_empty() {
            o.issuer = if o.account.is_empty() { "Account".into() } else { o.account.clone() };
        }
        Ok(o)
    }

    /// The code at a moment (seconds since 1970)
    #[cfg(feature = "native")]
    pub fn code(&self, unix: u64) -> String {
        use ring::hmac;
        let Some(k) = base32(&self.secret) else { return String::new() };
        let alg = match self.algo.as_str() {
            "SHA256" => hmac::HMAC_SHA256,
            "SHA512" => hmac::HMAC_SHA512,
            _ => hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
        };
        let h = hmac::sign(&hmac::Key::new(alg, &k), &(unix / self.period.max(1)).to_be_bytes());
        let h = h.as_ref();
        let o = (h[h.len() - 1] & 15) as usize;
        let n = u32::from_be_bytes([h[o] & 0x7f, h[o + 1], h[o + 2], h[o + 3]]) as u64;
        format!("{:0w$}", n % 10u64.pow(self.digits), w = self.digits as usize)
    }
}

/// "123456" -> "123 456"
pub fn spaced(code: &str) -> String {
    if code.len() < 6 {
        return code.into();
    }
    let (a, b) = code.split_at(code.len() / 2);
    format!("{a} {b}")
}

// ---------------------------------------------------------------- News

/// Sources offered to pick from: (name, address)
pub const FEEDS: [(&str, &str); 9] = [
    ("BBC World", "https://feeds.bbci.co.uk/news/world/rss.xml"),
    ("The Guardian", "https://www.theguardian.com/world/rss"),
    ("Al Jazeera", "https://www.aljazeera.com/xml/rss/all.xml"),
    ("NPR", "https://feeds.npr.org/1001/rss.xml"),
    ("Ars Technica", "https://feeds.arstechnica.com/arstechnica/index"),
    ("The Verge", "https://www.theverge.com/rss/index.xml"),
    ("Hacker News", "https://hnrss.org/frontpage"),
    ("Science Daily", "https://www.sciencedaily.com/rss/top/science.xml"),
    ("ESPN", "https://www.espn.com/espn/rss/news"),
];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Story {
    pub title: String,
    pub link: String,
    pub text: String,
    /// Seconds since 1970, 0: not said
    pub at: i64,
    pub source: String,
}

/// Inside of the first <tag ...>...</tag> in `s`; the name must match whole
fn tag<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let mut from = 0;
    while let Some(i) = s[from..].find(&format!("<{name}")) {
        let a = from + i + 1 + name.len();
        let rest = &s[a..];
        if !rest.starts_with(['>', ' ', '\n', '\t', '\r', '/']) {
            from = a;
            continue;
        }
        let open = rest.find('>')?;
        if rest[..open].ends_with('/') {
            from = a + open;
            continue;
        }
        let body = &rest[open + 1..];
        return Some(&body[..body.find(&format!("</{name}>"))?]);
    }
    None
}

fn attr(open: &str, name: &str) -> Option<String> {
    for q in ['"', '\''] {
        if let Some(i) = open.find(&format!(" {name}={q}")) {
            let r = &open[i + name.len() + 3..];
            return r.find(q).map(|e| entities(&r[..e]));
        }
    }
    None
}

/// &amp; and friends, and &#8217;
pub fn entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        // names are short: look a few bytes ahead only
        let end = rest.bytes().take(12).position(|b| b == b';');
        let ch = end.and_then(|e| {
            let n = &rest[1..e];
            match n {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "hellip" => Some('…'),
                "ndash" => Some('–'),
                "mdash" => Some('—'),
                "lsquo" => Some('‘'),
                "rsquo" => Some('’'),
                "ldquo" => Some('“'),
                "rdquo" => Some('”'),
                _ => {
                    let d = n.strip_prefix('#')?;
                    let v = d.strip_prefix(['x', 'X']).map(|h| u32::from_str_radix(h, 16)).unwrap_or_else(|| d.parse());
                    char::from_u32(v.ok()?)
                }
            }
        });
        match (ch, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The text of a field: CDATA opened, tags dropped, a paragraph on its own line
fn plain(s: &str) -> String {
    let s = s.trim();
    let s = match s.strip_prefix("<![CDATA[") {
        Some(r) => r.trim_end().strip_suffix("]]>").unwrap_or(r).to_string(),
        None => entities(s),
    };
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        // a lone "<" in the text is not a tag
        if !after[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!') {
            out.push('<');
            rest = &after[1..];
            continue;
        }
        // the tag's name only: lowering all that follows, for every tag, took
        // time with the square of the length
        let t: String = after.chars().take(8).collect::<String>().to_ascii_lowercase();
        if ["</p", "<br", "</li", "</h", "</div"].iter().any(|p| t.starts_with(p)) {
            out.push('\n');
        }
        // what a script or style says is not for reading
        let skip = ["script", "style"].iter().find(|n| t.starts_with(&format!("<{n}"))).and_then(|n| after.find(&format!("</{n}")).or_else(|| after.find(&format!("</{}", n.to_ascii_uppercase()))));
        let from = skip.unwrap_or(0);
        rest = match after[from..].find('>') {
            Some(e) => &after[from + e + 1..],
            None => "",
        };
    }
    out.push_str(rest);
    let out = entities(&out);
    out.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n\n")
}

fn moment(s: &str) -> i64 {
    let s = s.trim();
    chrono::DateTime::parse_from_rfc3339(s).or_else(|_| chrono::DateTime::parse_from_rfc2822(s)).map(|d| d.timestamp()).unwrap_or(0)
}

fn cut(s: String, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", s[..i].trim_end()),
        None => s,
    }
}

/// An RSS or Atom feed: its own name and its stories
pub fn feed(xml: &str, source: &str) -> (String, Vec<Story>) {
    let atom = !xml.contains("<item") && xml.contains("<entry");
    let name = if atom { "entry" } else { "item" };
    let mut out = Vec::new();
    let open = format!("<{name}");
    let mut parts = xml.split(open.as_str());
    let head = parts.next().unwrap_or("");
    let own = tag(head, "title").map(plain).unwrap_or_default();
    for p in parts.filter(|p| p.starts_with(['>', ' ', '\n', '\t', '\r'])).take(40) {
        let p = &p[..p.find(&format!("</{name}>")).unwrap_or(p.len())];
        let title = tag(p, "title").map(plain).unwrap_or_default().replace("\n\n", " ");
        let link = if atom {
            let links: Vec<&str> = p.split("<link").skip(1).filter_map(|l| l.find('>').map(|e| &l[..e])).collect();
            links.iter().find(|l| !l.contains("rel=") || l.contains("alternate")).or(links.first()).and_then(|l| attr(l, "href")).unwrap_or_default()
        } else {
            tag(p, "link").map(plain).unwrap_or_default()
        };
        if title.is_empty() || !(link.starts_with("https://") || link.starts_with("http://")) {
            continue;
        }
        let text = ["content:encoded", "content", "description", "summary"].iter().filter_map(|t| tag(p, t)).map(plain).max_by_key(|t| t.len()).unwrap_or_default();
        let at = ["pubDate", "published", "updated", "dc:date"].iter().find_map(|t| tag(p, t)).map(moment).unwrap_or(0);
        out.push(Story { title: cut(title, 300), link, text: cut(text, 6000), at, source: source.into() });
    }
    (own, out)
}

/// "5 min", "3 h", "2 d"
pub fn ago(at: i64, now: i64) -> String {
    match (at, (now - at).max(0) / 60) {
        (0, _) => String::new(),
        (_, m) if m < 60 => format!("{} min", m.max(1)),
        (_, m) if m < 1440 => format!("{} h", m / 60),
        (_, m) => format!("{} d", m / 1440),
    }
}

// ---------------------------------------------------------------- Habits

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Habit {
    pub id: i32,
    pub name: String,
    /// The days it was done, YYYY-MM-DD
    pub days: std::collections::BTreeSet<String>,
}

impl Habit {
    pub fn done(&self, d: NaiveDate) -> bool {
        self.days.contains(&d.format("%Y-%m-%d").to_string())
    }

    pub fn toggle(&mut self, d: NaiveDate) {
        let k = d.format("%Y-%m-%d").to_string();
        if !self.days.remove(&k) {
            self.days.insert(k);
        }
    }

    /// Days in a row up to today. Today still open does not break it
    pub fn streak(&self, today: NaiveDate) -> i32 {
        let mut d = today;
        if !self.done(d) {
            match d.pred_opt() {
                Some(p) => d = p,
                None => return 0,
            }
        }
        let mut n = 0;
        while self.done(d) {
            n += 1;
            match d.pred_opt() {
                Some(p) => d = p,
                None => break,
            }
        }
        n
    }
}

pub fn add_habit(v: &mut Vec<Habit>, name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() {
        return false;
    }
    let id = next_id(v.iter().map(|h| h.id));
    v.push(Habit { id, name: name.into(), ..Default::default() });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        day(s).unwrap()
    }

    #[test]
    fn tasks_order_and_days() {
        let mut t = Tasks::default();
        assert!(!t.add("  "));
        for x in ["a", "b", "c", "d"] {
            assert!(t.add(x));
        }
        t.edit(1, |x| x.done = true);
        t.edit(3, |x| x.star = true);
        t.edit(4, |x| x.due = "2026-12-24".into());
        assert_eq!(t.shown().iter().map(|x| x.text.as_str()).collect::<String>(), "cdba");
        assert_eq!(due_label("2026-12-24", d("2026-12-24")), ("Today".into(), false));
        assert_eq!(due_label("2026-12-23", d("2026-12-24")), ("Yesterday".into(), true));
        assert_eq!(due_label("2027-01-02", d("2026-12-24")).0, "2 Jan 2027");
        assert_eq!(due_label("", d("2026-12-24")).0, "");
        t.lists.clear();
        t.cur = 9;
        assert_eq!(t.list().name, "To do");
    }

    #[test]
    fn money() {
        assert_eq!(cents("12"), Some(1200));
        assert_eq!(cents("12.5"), Some(1250));
        assert_eq!(cents("12,50"), Some(1250));
        assert_eq!(cents("1,234.56"), Some(123456));
        assert_eq!(cents("1,234"), Some(123400));
        assert_eq!(cents(".99"), Some(99));
        for bad in ["", ".", "-5", "abc", "1e9"] {
            assert_eq!(cents(bad), None, "{bad}");
        }
        assert_eq!(amount(123456789), "1,234,567.89");
        assert_eq!(amount(-5), "-0.05");
        assert_eq!(month_add("2026-12", 1), "2027-01");
        assert_eq!(month_add("2026-01", -1), "2025-12");
        let mut m = Money::default();
        m.add(1000, false, 0, "=lunch \"x\"", d("2026-12-01"));
        m.add(2500, false, 1, "", d("2026-12-02"));
        m.add(90000, true, 0, "pay", d("2026-12-03"));
        m.add(1, false, 0, "", d("2026-11-30"));
        assert_eq!(m.totals("2026-12"), (3500, 90000));
        assert_eq!(m.by_cat("2026-12"), vec![(1, 2500), (0, 1000)]);
        assert_eq!(m.month("2026-12")[0].note, "pay");
        assert!(m.csv("2026-12").contains("2026-12-01,Expense,Food,10.00,\"'=lunch \"\"x\"\"\"\n"));
    }

    #[test]
    fn conversions() {
        assert!((convert(1, 1.0, 4, 1) - 1.609344).abs() < 1e-9);
        assert!((convert(3, 100.0, 0, 1) - 212.0).abs() < 1e-9);
        assert!((convert(3, 32.0, 1, 2) - 273.15).abs() < 1e-9);
        assert!((convert(2, 1.0, 0, 2) - 2.2046226).abs() < 1e-6);
        for k in 1..KINDS.len() {
            for i in 0..units(k).len() {
                let there = convert(k, 7.0, 0, i);
                assert!((convert(k, there, i, 0) - 7.0).abs() < 1e-9);
            }
        }
        assert_eq!(number(1609.344), "1,609.34");
        assert_eq!(number(0.5), "0.5");
        assert_eq!(number(1234567.0), "1,234,567");
        assert_eq!(number(-40.0), "-40");
        assert_eq!(number(0.000123456), "0.000123456");
        assert_eq!(typed("1,5"), Some(1.5));
        assert_eq!(typed("1,000.5"), Some(1000.5));
        assert_eq!(typed("-4"), Some(-4.0));
        assert_eq!(typed("1.2.3"), None);
        assert_eq!(typed(""), None);
    }

    #[cfg(feature = "native")]
    #[test]
    fn otp_rfc6238() {
        let o = |s: &str, a: &str| Otp { issuer: String::new(), account: String::new(), secret: s.into(), digits: 8, period: 30, algo: a.into() };
        // the keys of RFC 6238 appendix B, in base32
        let k1 = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        let k256 = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZA";
        let k512 = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNA";
        assert_eq!(o(k1, "SHA1").code(59), "94287082");
        assert_eq!(o(k256, "SHA256").code(59), "46119246");
        assert_eq!(o(k512, "SHA512").code(59), "90693936");
        assert_eq!(o(k1, "SHA1").code(1111111109), "07081804");
        assert_eq!(o(k1, "SHA1").code(20000000000), "65353130");
    }

    #[test]
    fn otp_input() {
        let o = Otp::new("", "", "otpauth://totp/Big%20Shop:ann%40example.com?secret=JBSWY3DPEHPK3PXP&issuer=Big%20Shop&digits=8&period=60").unwrap();
        assert_eq!((o.issuer.as_str(), o.account.as_str(), o.digits, o.period), ("Big Shop", "ann@example.com", 8, 60));
        assert_eq!(Otp::new("Mail", "", "jbsw y3dp ehpk 3pxp").unwrap().secret, "JBSWY3DPEHPK3PXP");
        assert!(Otp::new("x", "", "018!").is_err());
        assert!(Otp::new("x", "", "").is_err());
        assert!(Otp::new("x", "", "otpauth://hotp/a?secret=JBSWY3DPEHPK3PXP&counter=1").is_err());
        assert!(Otp::new("x", "", "otpauth://totp/a?secret=JBSWY3DPEHPK3PXP&period=0").is_err());
        assert_eq!(spaced("123456"), "123 456");
    }

    #[test]
    fn feeds() {
        let rss = r#"<?xml version="1.0"?><rss><channel><title><![CDATA[Paper]]></title><link>https://x.y</link>
<item><title><![CDATA[One & <b>two</b>]]></title><link>https://x.y/1?a=1&amp;b=2</link><description>&lt;p&gt;First.&lt;/p&gt;&lt;p&gt;It&amp;#8217;s 3 &amp;lt; 4&lt;/p&gt;</description><pubDate>Thu, 24 Dec 2026 17:14:35 GMT</pubDate></item>
<item><title>No link</title></item>
<item><title>Bad</title><link>javascript:alert(1)</link></item>
</channel></rss>"#;
        let (n, v) = feed(rss, "S");
        assert_eq!(n, "Paper");
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].title, "One & two");
        assert_eq!(v[0].link, "https://x.y/1?a=1&b=2");
        assert_eq!(v[0].text, "First.\n\nIt’s 3 < 4");
        assert_eq!(v[0].at, 1798132475);
        let atom = r#"<feed><title type="text">Verge</title><entry><title type="html"><![CDATA[Hi]]></title><link rel="self" href="https://a/self"/><link rel="alternate" type="text/html" href="https://a/1" /><published>2026-12-24T13:00:00-05:00</published><summary type="html">short</summary><content type="html"><![CDATA[<style>p{}</style><p>Longer text</p>]]></content></entry></feed>"#;
        let (n, v) = feed(atom, "S");
        assert_eq!((n.as_str(), v.len()), ("Verge", 1));
        assert_eq!((v[0].link.as_str(), v[0].text.as_str()), ("https://a/1", "Longer text"));
        // ESPN's way: its zone by letters, line breaks inside the tags
        let espn = "<rss><channel><title>ESPN</title><item>\n<title><![CDATA[Final score]]></title>\n<description><![CDATA[Late win.]]></description>\n<link><![CDATA[https://www.espn.com/story?id=1]]></link>\n<pubDate>Thu, 24 Dec 2026 12:00:00 EST</pubDate>\n</item></channel></rss>";
        let v = feed(espn, "ESPN").1;
        assert_eq!((v[0].title.as_str(), v[0].link.as_str(), v[0].at), ("Final score", "https://www.espn.com/story?id=1", 1798131600));
        // a long story with many tags is read in one pass
        let long = format!("<rss><item><title>t</title><link>https://a/b</link><description><![CDATA[{}]]></description></item></rss>", "<P>word</P>".repeat(60_000));
        let t0 = std::time::Instant::now();
        assert!(feed(&long, "S").1[0].text.starts_with("word\n\nword"));
        assert!(t0.elapsed().as_secs() < 5);
        assert!(feed("<html>not a feed</html>", "S").1.is_empty());
        assert!(feed("<rss><item><title>é<", "S").1.is_empty());
        assert_eq!(entities("a & b &unknown; &#x41;"), "a & b &unknown; A");
        assert_eq!(ago(0, 100), "");
        assert_eq!(ago(100, 100 + 7200), "2 h");
    }

    /// The real feeds, fetched beforehand into CHEIP_FEEDS as 0.xml, 1.xml...
    #[test]
    #[ignore]
    fn live_feeds() {
        let dir = std::env::var("CHEIP_FEEDS").unwrap();
        for (i, (name, _)) in FEEDS.iter().enumerate() {
            let b = std::fs::read(format!("{dir}/{i}.xml")).unwrap();
            // some sites send nothing to the build machines
            if b.is_empty() {
                println!("{name}: SKIPPED, an empty answer here");
                continue;
            }
            let t0 = std::time::Instant::now();
            let (own, v) = feed(&String::from_utf8_lossy(&b), name);
            println!("{name} ({own}): {} stories, {} with a time, {} with text, {:?}: {}", v.len(), v.iter().filter(|s| s.at > 0).count(), v.iter().filter(|s| !s.text.is_empty()).count(), t0.elapsed(), v.first().map(|s| s.title.as_str()).unwrap_or(""));
            assert!(v.len() >= 5 && v.iter().all(|s| s.at > 0), "{name}");
            assert!(!v.iter().any(|s| s.title.contains("CDATA") || s.text.contains("</p>")), "{name}");
        }
    }

    #[test]
    fn habits() {
        let mut v = Vec::new();
        assert!(add_habit(&mut v, "Walk") && !add_habit(&mut v, " "));
        let h = &mut v[0];
        for x in ["2026-12-21", "2026-12-22", "2026-12-23"] {
            h.toggle(d(x));
        }
        assert_eq!(h.streak(d("2026-12-24")), 3);
        h.toggle(d("2026-12-24"));
        assert_eq!(h.streak(d("2026-12-24")), 4);
        h.toggle(d("2026-12-22"));
        assert_eq!(h.streak(d("2026-12-24")), 2);
    }
}
