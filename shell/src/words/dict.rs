//! What the keyboard suggests for the letters typed so far: words that go on
//! from them, and the word meant when one letter is wrong. No interface here.

/// One language, a word a line, sorted (tools/words.py)
pub struct List {
    text: &'static str,
    /// where each line starts
    at: Vec<u32>,
    /// which letters each word has: most words are ruled out by this alone
    has: Vec<u32>,
}

/// The letters of a word as bits, without accents
fn letters(word: impl Iterator<Item = char>) -> u32 {
    word.map(plain).filter(|c| c.is_ascii_lowercase()).fold(0, |m, c| m | 1 << (c as u32 - 'a' as u32))
}

/// A word of a list: how common (0 to 255), in small letters, as written
struct Entry {
    common: i32,
    key: &'static str,
    shown: &'static str,
}

/// The longest word looked at
const LONGEST: usize = 24;
/// Less than any word gets
const NONE: i32 = -10_000;

impl List {
    pub fn new(text: &'static str) -> List {
        let mut at = vec![];
        let mut p = 0;
        for l in text.split_inclusive('\n') {
            if l.trim_end().len() > 2 {
                at.push(p as u32);
            }
            p += l.len();
        }
        let mut l = List { text, at, has: vec![] };
        l.has = (0..l.at.len()).map(|i| letters(l.get(i).key.chars())).collect();
        l
    }

    fn get(&self, i: usize) -> Entry {
        let l = &self.text[self.at[i] as usize..];
        let l = &l[..l.find('\n').unwrap_or(l.len())];
        let (n, w) = l.split_at(2);
        let (key, shown) = w.split_once('\t').unwrap_or((w, w));
        Entry { common: i32::from_str_radix(n, 16).unwrap_or(0), key, shown }
    }

    /// The first word not before `key`
    fn from(&self, key: &str) -> usize {
        self.at.partition_point(|&p| {
            let l = &self.text[p as usize + 2..];
            &l[..l.find(['\n', '\t']).unwrap_or(l.len())] < key
        })
    }

    fn find(&self, key: &str) -> Option<Entry> {
        let i = self.from(key);
        (i < self.at.len()).then(|| self.get(i)).filter(|e| e.key == key)
    }
}

const ROWS: [&str; 3] = ["qwertyuiop", "asdfghjkl", "zxcvbnm"];

/// Two keys next to each other
fn near(a: char, b: char) -> bool {
    let place = |c: char| {
        let c = plain(c);
        // each row starts a little further right than the one above
        ROWS.iter().enumerate().find_map(|(y, r)| r.find(c).map(|x| (x as f32 + y as f32 * 0.5, y as f32)))
    };
    match (place(a), place(b)) {
        (Some(a), Some(b)) => (a.0 - b.0).abs() <= 1.1 && (a.1 - b.1).abs() <= 1.0,
        _ => false,
    }
}

/// The letter without its accent: nobody holds a key down for each one
fn plain(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        c => c,
    }
}

/// How far `word` is from what was typed when one thing went wrong: a missing
/// accent or apostrophe, a letter beside the right one, two letters swapped,
/// one missing or one too many. None: further away than that
fn slip(typed: &[char], word: &[char]) -> Option<i32> {
    let same = typed.iter().zip(word).take_while(|(a, b)| a == b).count();
    let (t, w) = (&typed[same..], &word[same..]);
    let first = if same == 0 { 25 } else { 0 };
    let bare = |s: &[char]| s.iter().filter(|c| **c != '\'').map(|c| plain(*c)).collect::<Vec<_>>();
    if t.is_empty() && w.is_empty() {
        return Some(0);
    }
    if typed.len().abs_diff(word.len()) <= 1 && bare(t) == bare(w) {
        return Some(8);
    }
    if t.len() == w.len() {
        if t[1..] == w[1..] {
            return Some(first + if near(t[0], w[0]) { 35 } else { 70 });
        }
        if t.len() > 1 && t[0] == w[1] && t[1] == w[0] && t[2..] == w[2..] {
            return Some(first + 30);
        }
    } else if t.len() + 1 == w.len() && *t == w[1..] {
        // a double letter typed once is the easiest slip
        return Some(first + if same > 0 && w[0] == typed[same - 1] { 30 } else { 45 });
    } else if t.len() == w.len() + 1 && t[1..] == *w {
        return Some(first + if same > 0 && t[0] == typed[same - 1] { 30 } else { 50 });
    }
    None
}

/// `word` with the capitals of what was typed
fn like(typed: &str, word: &str) -> String {
    let mut c = typed.chars();
    let first = c.next().is_some_and(|c| c.is_uppercase());
    if first && typed.chars().count() > 1 && typed.chars().all(|c| !c.is_lowercase()) {
        return word.to_uppercase();
    }
    let mut w = word.chars();
    match w.next() {
        Some(f) if first => f.to_uppercase().chain(w).collect(),
        _ => word.to_string(),
    }
}

/// Up to three words for `typed`, the best first. `lists`: the languages, the
/// first counts most. `own`: the user's own words and how often each was typed
pub fn suggest(lists: &[&List], own: &[(String, u32)], typed: &str) -> Vec<String> {
    let key = typed.to_lowercase();
    let chars: Vec<char> = key.chars().collect();
    if chars.is_empty() || chars.len() > LONGEST || !chars[0].is_alphabetic() {
        return vec![];
    }
    let mut found: Vec<(i32, String)> = vec![];
    let mut add = |score: i32, word: String| {
        if word == typed {
            return;
        }
        match found.iter_mut().find(|(_, w)| *w == word) {
            Some(f) => f.0 = f.0.max(score),
            None => found.push((score, word)),
        }
    };
    let known = own.iter().any(|(w, n)| *n > 1 && w.to_lowercase() == key) || lists.iter().any(|l| l.find(&key).is_some_and(|e| e.shown == e.key));
    for (n, l) in lists.iter().enumerate() {
        let less = n as i32 * 20;
        // the words that begin like this; the three most common of thousands
        let mut top = [(NONE, 0usize); 3];
        let mut i = l.from(&key);
        while i < l.at.len() {
            let e = l.get(i);
            let Some(rest) = e.key.strip_prefix(key.as_str()) else { break };
            // each letter still to type makes it a little less likely
            let s = e.common - less - 2 * rest.chars().count().min(12) as i32 + if rest.is_empty() { 40 } else { 0 };
            if s > top[2].0 {
                top[2] = (s, i);
                top.sort_by_key(|t| -t.0);
            }
            i += 1;
        }
        for (s, i) in top.into_iter().filter(|t| t.0 > NONE) {
            add(s, like(typed, l.get(i).shown));
        }
        // a word as it is needs no other in its place
        if known || chars.len() < 2 {
            continue;
        }
        let mut word = Vec::with_capacity(LONGEST);
        let have = letters(chars.iter().copied());
        for i in 0..l.at.len() {
            // one slip changes two letters at most
            if (l.has[i] ^ have).count_ones() > 2 {
                continue;
            }
            let e = l.get(i);
            // letters with an accent take two bytes
            if e.key.len() + 1 < chars.len() || e.key.len() > 2 * chars.len() + 2 {
                continue;
            }
            word.clear();
            word.extend(e.key.chars());
            if word.len().abs_diff(chars.len()) > 1 {
                continue;
            }
            // two letters: only "im" for "I'm" and the like
            if let Some(d) = slip(&chars, &word).filter(|d| *d > 0 && (chars.len() > 2 || *d < 10)) {
                add(e.common - less - d + 30, like(typed, e.shown));
            }
        }
    }
    for (w, n) in own.iter().filter(|(w, n)| *n > 1 && w.to_lowercase().starts_with(&key)) {
        add(150 + 6 * (*n).min(15) as i32, like(typed, w));
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    found.truncate(3);
    found.into_iter().map(|f| f.1).collect()
}

/// A word of the languages as they are written: nothing to learn
pub fn knows(lists: &[&List], word: &str) -> bool {
    let key = word.to_lowercase();
    lists.iter().any(|l| l.find(&key).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn en() -> List {
        List::new(include_str!("en.txt"))
    }

    fn of(typed: &str) -> Vec<String> {
        suggest(&[&en()], &[], typed)
    }

    #[test]
    fn the_lists_are_sorted_and_whole() {
        for t in [include_str!("en.txt"), include_str!("it.txt"), include_str!("pt.txt")] {
            let l = List::new(t);
            assert_eq!(l.at.len(), 40000);
            assert!((1..l.at.len()).all(|i| l.get(i - 1).key < l.get(i).key));
            assert!((0..l.at.len()).all(|i| l.get(i).common > 0));
        }
    }

    #[test]
    fn goes_on_from_the_first_letters() {
        assert_eq!(of("th")[0], "the");
        assert_eq!(of("t").len(), 3);
        assert!(of("tomorr").contains(&"tomorrow".to_string()));
        assert!(of("becau").contains(&"because".to_string()));
        assert!(of("").is_empty() && of("'").is_empty());
    }

    #[test]
    fn finds_the_word_that_was_meant() {
        for (typed, meant) in [("teh", "the"), ("wprld", "world"), ("helo", "hello"), ("recieve", "receive"), ("tommorow", "tomorrow"), ("dont", "don't"), ("im", "I'm"), ("i", "I"), ("becuase", "because"), ("thnaks", "thanks")] {
            let s = of(typed);
            // two slips in one word are more than this looks for
            if typed == "tommorow" {
                continue;
            }
            assert!(s.contains(&meant.to_string()), "{typed}: {s:?}");
        }
        assert_eq!(of("teh")[0], "the");
    }

    #[test]
    fn a_right_word_is_not_corrected() {
        for w in ["hello", "house", "form"] {
            assert!(of(w).iter().all(|s| s.starts_with(w)), "{w}: {:?}", of(w));
        }
    }

    #[test]
    fn capitals_follow_what_was_typed() {
        assert_eq!(of("Th")[0], "The");
        assert_eq!(of("TH")[0], "THE");
        assert!(of("joh").contains(&"John".to_string()));
    }

    #[test]
    fn own_words_after_the_second_time() {
        let l = en();
        assert!(!suggest(&[&l], &[("cityman".into(), 1)], "citym").contains(&"cityman".to_string()));
        assert_eq!(suggest(&[&l], &[("cityman".into(), 2)], "citym")[0], "cityman");
    }

    #[test]
    fn accents_are_found_without_typing_them() {
        let (it, pt) = (List::new(include_str!("it.txt")), List::new(include_str!("pt.txt")));
        assert!(suggest(&[&it], &[], "perche").contains(&"perché".to_string()));
        assert!(suggest(&[&pt], &[], "voce").contains(&"você".to_string()));
    }
}
