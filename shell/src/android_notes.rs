//! Notifications of Android apps, read from what Android's own notification
//! service prints (dumpsys notification, 0.1 s). The shell asks only while
//! Android is awake: asleep nothing in it can post one.

use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Note {
    /// Android's name for it: an update keeps it
    pub key: String,
    pub pkg: String,
    pub title: String,
    pub text: String,
    /// Android's own level: 1 hidden, 2 silent, 3 with sound, 4 with a banner
    pub importance: u8,
}

/// What stands between "String (" (or another kind of text) and its end
fn value(line: &str) -> String {
    let Some((_, v)) = line.split_once(" (") else { return String::new() };
    // the first line of a longer text has no bracket at its end
    v.strip_suffix(')').unwrap_or(v).trim().to_string()
}

/// The notifications a person cares about: not those that only say an app is
/// at work (music, downloads), not the head of a group, not Android's own
pub fn parse(dump: &str) -> Vec<Note> {
    let mut out = Vec::new();
    let mut at: Option<(Note, u32)> = None;
    let mut done = |n: Option<(Note, u32)>| {
        let Some((n, flags)) = n else { return };
        const ONGOING: u32 = 0x2;
        const SERVICE: u32 = 0x40;
        const GROUP: u32 = 0x200;
        let own = matches!(n.pkg.as_str(), "android" | "com.android.systemui" | "com.android.settings" | "com.android.providers.downloads" | "lineageos.platform");
        if !own && flags & (ONGOING | SERVICE | GROUP) == 0 && n.importance >= 2 && !(n.title.is_empty() && n.text.is_empty()) {
            out.push(n);
        }
    };
    for l in dump.lines() {
        let depth = l.len() - l.trim_start().len();
        let l = l.trim();
        if depth == 4 && l.starts_with("NotificationRecord(") {
            done(at.take());
            let word = |k: &str| l.split_once(k).and_then(|(_, r)| r.split(' ').next()).unwrap_or("").to_string();
            // a tag may hold spaces: up to the notification itself
            let key = l.split_once(" key=").and_then(|(_, r)| r.split_once(": Notification(")).map(|(k, _)| k.to_string()).unwrap_or_default();
            at = Some((Note { key, pkg: word("pkg="), importance: word(" importance=").parse().unwrap_or(0), ..Default::default() }, 0));
        } else if depth == 2 && !l.starts_with("Notification List") {
            // the end of the list: older ones and settings follow
            break;
        } else if let Some((n, flags)) = at.as_mut() {
            if let Some(f) = l.strip_prefix("flags=0x") {
                *flags = u32::from_str_radix(f, 16).unwrap_or(0);
            } else if l.starts_with("android.title=") {
                n.title = value(l);
            } else if l.starts_with("android.text=") {
                n.text = value(l);
            }
        }
    }
    done(at);
    out
}

/// What was there at the last look
#[derive(Default)]
pub struct Seen(Option<HashMap<String, (String, String)>>);

impl Seen {
    /// The new and the changed ones. Nothing the first time: those are from
    /// before, the shell has shown them or nobody waits for them
    pub fn news(&mut self, now: Vec<Note>) -> Vec<Note> {
        let map = now.iter().map(|n| (n.key.clone(), (n.title.clone(), n.text.clone()))).collect();
        let Some(old) = self.0.replace(map) else { return Vec::new() };
        now.into_iter().filter(|n| old.get(&n.key).is_none_or(|(t, x)| *t != n.title || *x != n.text)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(pkg: &str, tag: &str, importance: u8, flags: &str, title: &str, text: &str) -> String {
        format!(
            "    NotificationRecord(0x01b400a7: pkg={pkg} user=UserHandle{{0}} id=20 tag={tag} importance={importance} key=0|{pkg}|20|{tag}|2000: Notification(channel=a shortcut=null flags=0x0 vis=PRIVATE))\n      uid=2000 userId=0\n      flags=0x{flags}\n      originalFlags=0x0\n      notification=\n            extras={{\n                android.title=String ({title})\n                android.text=SpannableString ({text})\n                android.bigText=null\n            }}\n      mImportance=DEFAULT\n"
        )
    }

    fn dump(records: &[String]) -> String {
        format!("Current Notification Manager state:\n  Notification List:\n{}  \n  mArchive=Archive (0 notifications)\n  Snoozed notifications:\n{}", records.concat(), record("org.old", "x", 4, "0", "Old", "gone"))
    }

    #[test]
    fn reads_what_android_prints() {
        let v = parse(&dump(&[
            record("org.chat", "a b", 4, "10", "Ann (work)", "hi there"),
            record("org.chat", "group", 4, "700", "", ""),
            record("org.music", "p", 3, "62", "Song", "Singer"),
            record("org.quiet", "q", 1, "0", "Hidden", "x"),
            record("android", "u", 4, "0", "USB debugging connected", "Tap"),
        ]));
        assert_eq!(v, [Note { key: "0|org.chat|20|a b|2000".into(), pkg: "org.chat".into(), title: "Ann (work)".into(), text: "hi there".into(), importance: 4 }]);
    }

    #[test]
    fn a_long_text_gives_its_first_line() {
        let v = parse(&dump(&[record("org.chat", "a", 3, "0", "Ann", "first line\nsecond (line)")]));
        assert_eq!(v[0].text, "first line");
    }

    #[test]
    fn news_are_new_or_changed() {
        let n = |k: &str, t: &str| Note { key: k.into(), text: t.into(), ..Default::default() };
        let mut s = Seen::default();
        assert!(s.news(vec![n("a", "1")]).is_empty());
        assert_eq!(s.news(vec![n("a", "1"), n("b", "1")]), [n("b", "1")]);
        assert_eq!(s.news(vec![n("a", "2"), n("b", "1")]), [n("a", "2")]);
        assert!(s.news(vec![n("a", "2")]).is_empty());
        // taken away and posted again
        assert_eq!(s.news(vec![n("a", "2"), n("b", "1")]), [n("b", "1")]);
    }
}
