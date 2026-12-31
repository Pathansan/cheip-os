//! Word suggestions in the bar above the keys. The words come from the lists
//! in words/ (tools/words.py) and from what the user types; nothing leaves the
//! phone, and nothing changes in a text unless a word is tapped.
//!
//! The keyboard knows only its own keys, so it follows the word being typed
//! from them. Whenever the cursor may have moved (a finger on the page,
//! another field, a paste) it starts afresh.

mod dict;

use crate::{AppWindow, Kbd, Shell, Typing};
use dict::List;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// Words are learned in these apps only: a password, an address or a search
/// typed in a web page, a Linux or an Android app is never kept
const LEARN_IN: [&str; 5] = ["messages", "notes", "novagram", "mail", "calendar"];
/// The user's own words kept at most
const OWN: usize = 1500;

#[derive(Default)]
struct State {
    word: String,
    /// the start of the word was not typed here: nothing to suggest until the
    /// next one
    lost: bool,
    /// typed from a clear beginning: may be learned
    whole: bool,
    /// a suggestion was tapped and its space typed: a full stop takes the
    /// place of the space
    picked: bool,
    /// the languages in use, by code
    lists: Vec<(String, List)>,
    /// own words and how often, the last used first
    own: Option<Vec<(String, u32)>>,
}

thread_local! {
    static S: RefCell<State> = RefCell::new(State::default());
    static SOON: slint::Timer = slint::Timer::default();
    static WRITE: slint::Timer = slint::Timer::default();
}

/// Where the keyboard begins on the screen (a tap above it moves the cursor)
static KB_TOP: AtomicU32 = AtomicU32::new(0);

pub fn kb_top(y: f32) {
    KB_TOP.store(y.to_bits(), Ordering::Relaxed);
}

/// A finger landed on the screen
pub fn touched(y: f32) {
    if y < f32::from_bits(KB_TOP.load(Ordering::Relaxed)) {
        moved();
    }
}

/// The cursor may be anywhere now
pub fn moved() {
    let had = S.with(|s| {
        let mut s = s.borrow_mut();
        let had = !s.word.is_empty();
        s.word.clear();
        s.lost = false;
        s.whole = false;
        s.picked = false;
        had
    });
    if had {
        soon();
    }
}

fn file() -> std::path::PathBuf {
    crate::store::Store::data_dir().join("words.txt")
}

/// "word number" lines
fn parse(t: &str) -> Vec<(String, u32)> {
    t.lines().filter_map(|l| l.rsplit_once(' ')).filter_map(|(w, n)| Some((w.to_string(), n.parse().ok()?))).take(OWN).collect()
}

/// `word` typed once more
fn learned(own: &mut Vec<(String, u32)>, word: &str) {
    let n = match own.iter().position(|(w, _)| w == word) {
        Some(i) => own.remove(i).1,
        None => 0,
    };
    own.insert(0, (word.to_string(), n.saturating_add(1)));
    own.truncate(OWN);
}

fn pref(k: &str) -> bool {
    crate::controller::shared().and_then(|st| st.try_borrow().ok().map(|s| s.store.data.prefs.get(k).map(|v| v != "0").unwrap_or(true))).unwrap_or(true)
}

/// Suggestions have a place here: not for passwords, code and terminals
fn fits(ui: &AppWindow) -> bool {
    let (k, g) = (ui.global::<Kbd>(), ui.global::<Shell>());
    let outside = g.get_wl_app() && g.get_app_open();
    k.get_suggest() && !(k.get_pc() && k.get_pc_able()) && !(g.get_app_open() && g.get_app_id() == "code") && if outside { !crate::words::outside_secret() } else { !ui.global::<Typing>().get_secret() }
}

/// The field of the app on the screen is a password
fn outside_secret() -> bool {
    #[cfg(feature = "native")]
    return smithay::wayland::text_input::SECRET_FIELD.load(Ordering::Relaxed);
    #[cfg(not(feature = "native"))]
    false
}

/// Letters, and what joins them inside a word
fn joins(c: char, word: &str) -> bool {
    c.is_alphabetic() || (c == '\'' && !word.is_empty())
}

/// A key before it reaches the field. True: it is not to reach it at all
pub fn before(ui: &AppWindow, t: &str) -> bool {
    if !S.with(|s| std::mem::take(&mut s.borrow_mut().picked)) {
        return false;
    }
    if t == " " {
        // the space is there already
        return true;
    }
    if matches!(t, "." | "," | "!" | "?" | ";" | ":" | ")") {
        send(ui, &backspace());
    }
    false
}

/// A key that reached the field
pub fn after(ui: &AppWindow, t: &str) {
    let back = t == backspace().as_str();
    let learn = S.with(|s| {
        let mut s = s.borrow_mut();
        let mut c = t.chars();
        match (c.next(), c.next()) {
            _ if back => {
                if s.word.pop().is_none() {
                    // into what was there before
                    s.lost = true;
                }
                None
            }
            (Some(c), None) if joins(c, &s.word) => {
                if !s.lost {
                    s.word.push(c);
                }
                None
            }
            // "2nd", "mp3": no words
            (Some(c), None) if c.is_ascii_digit() => {
                s.word.clear();
                s.lost = true;
                None
            }
            _ => {
                let w = std::mem::take(&mut s.word);
                let learn = s.whole && !s.lost;
                // a text pasted: the next letters may go on from its last word
                s.lost = t.chars().last().is_some_and(char::is_alphanumeric);
                s.whole = !s.lost;
                learn.then_some(w)
            }
        }
    });
    if let Some(w) = learn {
        remember(ui, w.trim_end_matches('\''));
    }
    let typing = S.with(|s| !s.borrow().word.is_empty());
    if typing && fits(ui) {
        ui.global::<Kbd>().set_typing(true);
    }
    soon();
}

fn remember(ui: &AppWindow, word: &str) {
    let n = word.chars().count();
    let g = ui.global::<Shell>();
    if !(3..=24).contains(&n) || !g.get_app_open() || !LEARN_IN.contains(&g.get_app_id().as_str()) || !fits(ui) || !pref("p_kbd_learn") {
        return;
    }
    load();
    let new = S.with(|s| {
        let mut s = s.borrow_mut();
        let s = &mut *s;
        let lists: Vec<&List> = s.lists.iter().map(|l| &l.1).collect();
        if dict::knows(&lists, word) {
            return false;
        }
        learned(s.own.get_or_insert_with(Vec::new), word);
        true
    });
    if new {
        WRITE.with(|t| t.start(slint::TimerMode::SingleShot, Duration::from_secs(5), write));
    }
}

/// On a thread: the card is slow
fn write() {
    let t: String = S.with(|s| s.borrow().own.iter().flatten().map(|(w, n)| format!("{w} {n}\n")).collect());
    std::thread::spawn(move || {
        use std::os::unix::fs::OpenOptionsExt;
        let (f, new) = (file(), file().with_extension("new"));
        let ok = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&new).and_then(|mut o| std::io::Write::write_all(&mut o, t.as_bytes()));
        if ok.is_ok() {
            let _ = std::fs::rename(new, f);
        }
    });
}

/// Settings > Keyboard > Forget learned words
pub fn forget() {
    WRITE.with(|t| t.stop());
    S.with(|s| s.borrow_mut().own = Some(vec![]));
    let _ = std::fs::remove_file(file());
}

/// The lists of the language in use, read at the first word
fn load() {
    let lang = crate::i18n::current();
    let mut want: Vec<(&str, &'static str)> = match lang.as_str() {
        "it" => vec![("it", include_str!("words/it.txt"))],
        "pt" => vec![("pt", include_str!("words/pt.txt"))],
        // no list for these: their own words only, English ones are in the way
        "hu" | "ru" => vec![],
        _ => vec![("en", include_str!("words/en.txt"))],
    };
    if matches!(lang.as_str(), "it" | "pt") {
        want.push(("en", include_str!("words/en.txt")));
    }
    S.with(|s| {
        let mut s = s.borrow_mut();
        if s.lists.len() != want.len() || s.lists.iter().zip(&want).any(|(a, b)| a.0 != b.0) {
            s.lists = want.into_iter().map(|(c, t)| (c.to_string(), List::new(t))).collect();
        }
        if s.own.is_none() {
            s.own = Some(std::fs::read_to_string(file()).map(|t| parse(&t)).unwrap_or_default());
        }
    });
}

/// The letter first, then the words: fast typing never waits for them
fn soon() {
    SOON.with(|t| {
        t.start(slint::TimerMode::SingleShot, Duration::from_millis(15), || {
            if let Some(ui) = crate::controller::ui_handle() {
                show(&ui);
            }
        })
    });
}

pub fn show(ui: &AppWindow) {
    let k = ui.global::<Kbd>();
    let word = S.with(|s| s.borrow().word.clone());
    let mut found = vec![];
    if !word.is_empty() && fits(ui) {
        load();
        found = S.with(|s| {
            let s = s.borrow();
            let lists: Vec<&List> = s.lists.iter().map(|l| &l.1).collect();
            dict::suggest(&lists, s.own.as_deref().unwrap_or(&[]), &word)
        });
    }
    let v: Vec<SharedString> = found.iter().map(|w| w.as_str().into()).collect();
    k.set_words(ModelRc::new(VecModel::from(v)));
}

fn backspace() -> SharedString {
    slint::platform::Key::Backspace.into()
}

/// As if typed, without coming back here
fn send(ui: &AppWindow, t: &SharedString) {
    crate::controller::type_key(ui, t);
}

fn pick(ui: &AppWindow, w: &str) {
    let word = S.with(|s| std::mem::take(&mut s.borrow_mut().word));
    if word.is_empty() {
        return;
    }
    // what is right already stays: fewer keys for a slow app
    let same = word.chars().zip(w.chars()).take_while(|(a, b)| a == b).count();
    for _ in same..word.chars().count() {
        send(ui, &backspace());
    }
    for c in w.chars().skip(same).chain([' ']) {
        send(ui, &c.to_string().into());
    }
    S.with(|s| {
        let mut s = s.borrow_mut();
        s.picked = true;
        s.whole = true;
        s.lost = false;
    });
    // an own word chosen from the bar counts as typed
    remember(ui, w);
    ui.global::<Kbd>().set_words(ModelRc::default());
}

pub fn wire(ui: &AppWindow) {
    let w = ui.as_weak();
    ui.global::<Kbd>().on_pick_word(move |t| {
        if let Some(ui) = w.upgrade() {
            pick(&ui, &t);
        }
    });
    ui.global::<Kbd>().on_moved(moved);
    ui.global::<Kbd>().on_forget_words(forget);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_words_are_counted_and_the_last_comes_first() {
        let mut o = parse("cityman 2\nnot a line\nTølløse 1\n");
        assert_eq!(o, [("cityman".to_string(), 2), ("Tølløse".to_string(), 1)]);
        learned(&mut o, "Tølløse");
        learned(&mut o, "new");
        assert_eq!(o[0], ("new".to_string(), 1));
        assert_eq!(o[1], ("Tølløse".to_string(), 2));
        for i in 0..2 * OWN {
            learned(&mut o, &format!("w{i}"));
        }
        assert_eq!(o.len(), OWN);
    }

    #[test]
    fn an_apostrophe_joins_only_inside_a_word() {
        assert!(joins('\'', "don") && !joins('\'', "") && joins('é', "") && !joins('-', "a"));
    }
}
