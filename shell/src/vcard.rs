//! Contacts from a vCard file (.vcf), what Google Contacts, iCloud and every
//! phone export. Versions 2.1, 3.0 and 4.0; only names and numbers are read.

use crate::store::PhoneNumber;

/// A person in the file: the numbers as written there
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub name: String,
    pub numbers: Vec<PhoneNumber>,
}

/// The largest file read: photos make them big, more than this is no export
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Text of the file: UTF-8, or Latin-1 as old phones write
pub fn text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.trim_start_matches('\u{feff}').to_string(),
        Err(_) => latin1(bytes),
    }
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

/// "=C3=A8" back to bytes
fn unquote(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'=' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// The logical lines: a line that starts with a space goes on from the one
/// before, and so does a quoted-printable one that ends with "="
fn lines(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut soft = false;
    for l in text.split('\n') {
        let l = l.strip_suffix('\r').unwrap_or(l);
        if soft {
            if let Some(p) = out.last_mut() {
                p.pop();
                p.push_str(l);
            }
        } else if let Some(rest) = l.strip_prefix(' ').or_else(|| l.strip_prefix('\t')) {
            match out.last_mut() {
                Some(p) => p.push_str(rest),
                None => out.push(rest.to_string()),
            }
        } else {
            out.push(l.to_string());
        }
        soft = out.last().is_some_and(|p| p.ends_with('=') && head(p).is_some_and(|(h, _)| h.to_ascii_uppercase().contains("QUOTED-PRINTABLE")));
    }
    out
}

/// "TEL;TYPE=CELL:+39..." in the part before the colon and the value. A
/// colon inside quotes is part of a parameter
fn head(line: &str) -> Option<(&str, &str)> {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => return Some((&line[..i], &line[i + 1..])),
            _ => {}
        }
    }
    None
}

/// Splits on a separator that has no backslash before it
fn split(s: &str, sep: char) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut esc = false;
    for c in s.chars() {
        if !esc && c == sep {
            out.push(String::new());
            continue;
        }
        esc = !esc && c == '\\';
        if let Some(l) = out.last_mut() {
            l.push(c);
        }
    }
    out
}

/// Takes the backslashes away; everything on one line, single spaces
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => match it.next() {
                Some('n') | Some('N') => out.push(' '),
                Some(x) => out.push(x),
                None => {}
            },
            c => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The digits of a number (with + in front, * and #), without brackets,
/// dashes, "tel:" and the extension
fn number(value: &str) -> String {
    let v = value.trim();
    let v = if v.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("tel:")) { &v[4..] } else { v };
    let mut out = String::new();
    for c in v.chars() {
        match c {
            '0'..='9' | '*' | '#' => out.push(c),
            '+' if out.is_empty() => out.push(c),
            // an extension, a pause: what follows is not the number
            ';' | ',' | 'x' | 'X' | 'p' | 'w' if !out.is_empty() => break,
            _ => {}
        }
    }
    if out.chars().any(|c| c.is_ascii_digit()) { out } else { String::new() }
}

/// The people in a vCard file that have at least one number, and how many
/// have none (a contact of the address book with only a mail address)
pub fn read(text: &str) -> (Vec<Card>, usize) {
    let mut cards = Vec::new();
    let mut without = 0;
    let (mut inside, mut full, mut parts, mut org) = (false, String::new(), String::new(), String::new());
    let mut numbers: Vec<PhoneNumber> = Vec::new();
    for line in lines(text) {
        let Some((h, value)) = head(&line) else { continue };
        let up = h.to_ascii_uppercase();
        let mut params = up.split(';');
        // "item1.TEL": the group is not part of the name
        let name = params.next().unwrap_or("").trim();
        let name = name.rsplit('.').next().unwrap_or(name);
        let params: Vec<&str> = params.collect();
        if name == "BEGIN" && value.trim().eq_ignore_ascii_case("VCARD") {
            inside = true;
            full.clear();
            parts.clear();
            org.clear();
            numbers.clear();
            continue;
        }
        if !inside || !matches!(name, "FN" | "N" | "ORG" | "TEL" | "END") {
            continue;
        }
        let value = if params.iter().any(|p| p.contains("QUOTED-PRINTABLE")) {
            let b = unquote(value);
            if params.iter().any(|p| p.contains("ISO-8859-1")) { latin1(&b) } else { self::text(&b) }
        } else {
            value.to_string()
        };
        match name {
            "FN" => full = plain(&value),
            "N" => {
                // family; given; middle; prefix; suffix
                let p: Vec<String> = split(&value, ';').iter().map(|x| plain(x)).collect();
                let at = |i: usize| p.get(i).cloned().unwrap_or_default();
                parts = [at(3), at(1), at(2), at(0), at(4)].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" ");
            }
            "ORG" => org = split(&value, ';').iter().map(|x| plain(x)).find(|x| !x.is_empty()).unwrap_or_default(),
            "TEL" => {
                let n = number(&value);
                if !n.is_empty() {
                    let is = |w: &str| params.iter().any(|p| p.rsplit('=').next().unwrap_or("").replace('"', "").split(',').any(|t| t.trim() == w));
                    let label = if is("CELL") || is("MOBILE") || is("IPHONE") {
                        "mobile"
                    } else if is("FAX") || is("PAGER") {
                        "other"
                    } else if is("WORK") {
                        "work"
                    } else if is("HOME") {
                        "home"
                    } else if params.iter().any(|p| *p != "VOICE" && *p != "PREF" && !p.contains("PREF") && !p.contains("VOICE") && !p.starts_with("VALUE=") && !p.contains("ENCODING") && !p.starts_with("CHARSET")) {
                        "other"
                    } else {
                        "mobile"
                    };
                    numbers.push(PhoneNumber::new(&n, label));
                }
            }
            "END" => {
                inside = false;
                if numbers.is_empty() {
                    without += 1;
                    continue;
                }
                let numbers = std::mem::take(&mut numbers);
                let name = [&full, &parts, &org].into_iter().find(|x| !x.is_empty()).cloned().unwrap_or_else(|| numbers[0].number.clone());
                cards.push(Card { name, numbers });
            }
            _ => {}
        }
    }
    (cards, without)
}

/// A number the way the phone keeps it, with the country in front. `prefix`
/// ("+39") is for the ones written without it
pub fn with_country(prefix: &str, number: &str) -> String {
    let n: String = number.chars().filter(|c| !c.is_whitespace()).collect();
    let digits = n.chars().filter(|c| c.is_ascii_digit()).count();
    // *100#, 112, 40404: they work only as they are
    if n.starts_with('+') || n.contains(['*', '#']) || digits < 7 {
        return n;
    }
    if let Some(rest) = n.strip_prefix("00") {
        return format!("+{rest}");
    }
    if prefix == "+1" {
        // 011 to call abroad: a country and a number, so a long one
        if let Some(rest) = n.strip_prefix("011").filter(|_| digits >= 13) {
            return format!("+{rest}");
        }
        let local = if digits == 11 { n.strip_prefix('1').unwrap_or(&n) } else { n.as_str() };
        // one that can't be from here (a friend abroad, saved without the
        // country) stays as it is written: a wrong country is worse
        return if north_american(local) { format!("+1{local}") } else { n };
    }
    // the 0 in front is only for calls inside the country, but Italy and a
    // few others keep it
    let n = if matches!(prefix, "+39" | "+378") { n.as_str() } else { n.strip_prefix('0').unwrap_or(&n) };
    format!("{prefix}{n}")
}

/// Ten digits; the area code and the exchange start from 2, and an area code
/// has no 9 in the middle and is not 211, 911...
fn north_american(n: &str) -> bool {
    let b = n.as_bytes();
    b.len() == 10 && b.iter().all(u8::is_ascii_digit) && b[0] >= b'2' && b[1] != b'9' && b[1..3] != *b"11" && b[3] >= b'2'
}

/// The last ten digits: what a number written with and without its country
/// has in common
pub fn tail(number: &str) -> Option<String> {
    let d: Vec<char> = number.chars().filter(char::is_ascii_digit).collect();
    (d.len() >= 10).then(|| d[d.len() - 10..].iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google_export() {
        let f = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Anna Rossi\r\nN:Rossi;Anna;;;\r\nTEL;TYPE=CELL:+39 333 123 4567\r\nTEL;TYPE=WORK:(02) 5550-1234\r\nitem1.TEL:555-0100\r\nitem1.X-ABLabel:Lake house\r\nPHOTO;ENCODING=b;TYPE=JPEG:AAAA\r\n BBBB\r\nEND:VCARD\r\nBEGIN:VCARD\r\nVERSION:3.0\r\nFN:Only Mail\r\nEMAIL:a@example.com\r\nEND:VCARD\r\n";
        let (c, without) = read(f);
        assert_eq!(without, 1);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].name, "Anna Rossi");
        assert_eq!(c[0].numbers, vec![PhoneNumber::new("+393331234567", "mobile"), PhoneNumber::new("0255501234", "work"), PhoneNumber::new("5550100", "mobile")]);
    }

    #[test]
    fn old_phone_quoted_printable() {
        let f = "BEGIN:VCARD\nVERSION:2.1\nN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:Bianch=C3=AC;Nicol=\n=C3=B2;;;\nTEL;CELL;PREF:3331234567\nTEL;HOME;FAX:021234567\nEND:VCARD\n";
        let (c, _) = read(f);
        assert_eq!(c[0].name, "Nicolò Bianchì");
        assert_eq!(c[0].numbers[0].label, "mobile");
        assert_eq!(c[0].numbers[1].label, "other");
    }

    #[test]
    fn version_four_and_folding() {
        let f = "\u{feff}BEGIN:VCARD\nVERSION:4.0\nFN:Bar\\, da\n  Mario\nTEL;VALUE=uri;TYPE=\"voice,home\":tel:+1-555-010-0199;ext=12\nEND:VCARD\n";
        let (c, _) = read(text(f.as_bytes()).as_str());
        assert_eq!(c[0].name, "Bar, da Mario");
        assert_eq!(c[0].numbers, vec![PhoneNumber::new("+15550100199", "home")]);
    }

    #[test]
    fn name_from_what_there_is() {
        let (c, _) = read("BEGIN:VCARD\nFN:\nORG:Plumber;Shop\nTEL:5550100\nEND:VCARD\nBEGIN:VCARD\nTEL:5550101\nEND:VCARD\n");
        assert_eq!(c[0].name, "Plumber");
        assert_eq!(c[1].name, "5550101");
    }

    #[test]
    fn not_a_vcard() {
        assert_eq!(read("hello\nTEL:123456\n"), (vec![], 0));
        assert_eq!(read(""), (vec![], 0));
        // cut in the middle: nothing half read
        assert_eq!(read("BEGIN:VCARD\nFN:A\nTEL:123").0.len(), 0);
        assert_eq!(text(&[b'P', 0xe8]), "Pè");
    }

    #[test]
    fn countries() {
        assert_eq!(with_country("+1", "5552100199"), "+15552100199");
        assert_eq!(with_country("+1", "15552100199"), "+15552100199");
        // not from here: 0 in front, an area code that does not exist
        assert_eq!(with_country("+1", "09812345678"), "09812345678");
        assert_eq!(with_country("+1", "01123456789"), "01123456789");
        assert_eq!(with_country("+1", "9912345678"), "9912345678");
        assert_eq!(with_country("+1", "011393331234567"), "+393331234567");
        assert_eq!(with_country("+44", "07700900123"), "+447700900123");
        assert_eq!(with_country("+39", "0255501234"), "+390255501234");
        assert_eq!(with_country("+1", "911"), "911");
        assert_eq!(with_country("+39", "*100#"), "*100#");
        assert_eq!(with_country("+39", "0044 7700900123"), "+447700900123");
        assert_eq!(with_country("+39", "+15550100199"), "+15550100199");
        assert_eq!(with_country("+39", ""), "");
    }
}
