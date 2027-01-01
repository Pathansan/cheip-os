//! What the app remembers, on the phone only: channels followed, playlists,
//! what was watched and how far, searches, settings.
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::yt::{Item, Kind};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Vid {
    pub id: String,
    pub title: String,
    pub by: String,
    pub by_id: String,
    pub badge: String,
}

impl Vid {
    pub fn of(i: &Item) -> Vid {
        Vid { id: i.id.clone(), title: i.title.clone(), by: i.by.clone(), by_id: i.by_id.clone(), badge: i.badge.clone() }
    }
    pub fn item(&self) -> Item {
        Item { kind: Kind::Video, id: self.id.clone(), title: self.title.clone(), by: self.by.clone(), by_id: self.by_id.clone(), badge: self.badge.clone(), thumb: super::yt::video_thumb(&self.id), sub: String::new() }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Seen {
    pub v: Vid,
    pub at: i64,
    pub pos: u64,
    pub len: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Sub {
    pub id: String,
    pub name: String,
    pub avatar: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct List {
    pub name: String,
    pub v: Vec<Vid>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Db {
    pub subs: Vec<Sub>,
    pub lists: Vec<List>,
    /// the newest first
    pub seen: Vec<Seen>,
    pub searches: Vec<String>,
    /// picture height: 144, 240, 360, 480, and 720, 1080 with video hardware
    pub quality: u32,
    pub autoplay: bool,
    pub keep_history: bool,
    /// leaving the app with a video on: the sound goes on
    pub background: bool,
}

impl Default for Db {
    fn default() -> Self {
        Db { subs: vec![], lists: vec![], seen: vec![], searches: vec![], quality: 360, autoplay: false, keep_history: true, background: true }
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn dir() -> PathBuf {
    home().join(".local/share/cheip-pipe")
}

pub fn cache() -> PathBuf {
    home().join(".cache/cheip-pipe")
}

pub fn load() -> Db {
    let f = dir().join("pipe.json");
    match std::fs::read(&f) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|_| {
            // not readable: kept aside, never written over
            let _ = std::fs::rename(&f, f.with_extension("bad"));
            Db::default()
        }),
        Err(_) => Db::default(),
    }
}

impl Db {
    pub fn save(&self) {
        let Ok(b) = serde_json::to_vec(self) else { return };
        let d = dir();
        let _ = std::fs::create_dir_all(&d);
        let tmp = d.join("pipe.part");
        if std::fs::write(&tmp, b).is_ok() {
            let _ = std::fs::rename(&tmp, d.join("pipe.json"));
        }
    }

    pub fn follows(&self, id: &str) -> bool {
        self.subs.iter().any(|s| s.id == id)
    }

    /// Follow or leave a channel; true: followed now
    pub fn follow(&mut self, id: &str, name: &str, avatar: &str) -> bool {
        if id.is_empty() {
            return false;
        }
        if self.follows(id) {
            self.subs.retain(|s| s.id != id);
            return false;
        }
        self.subs.push(Sub { id: id.into(), name: name.into(), avatar: avatar.into() });
        self.subs.sort_by_key(|s| s.name.to_lowercase());
        true
    }

    pub fn watched(&mut self, v: Vid, at: i64, pos: u64, len: u64) {
        if !self.keep_history || v.id.is_empty() {
            return;
        }
        self.seen.retain(|s| s.v.id != v.id);
        self.seen.insert(0, Seen { v, at, pos, len });
        self.seen.truncate(500);
    }

    /// Where to go on with a video: not in its first seconds nor at its end
    pub fn resume(&self, id: &str) -> u64 {
        self.seen.iter().find(|s| s.v.id == id).filter(|s| s.pos >= 10 && s.pos + 15 < s.len).map(|s| s.pos).unwrap_or(0)
    }

    pub fn searched(&mut self, q: &str) {
        if !self.keep_history {
            return;
        }
        self.searches.retain(|s| !s.eq_ignore_ascii_case(q));
        self.searches.insert(0, q.into());
        self.searches.truncate(30);
    }

    /// Channels from another app: NewPipe's subscriptions export (JSON) or
    /// Google Takeout's subscriptions.csv. How many were new
    pub fn import(&mut self, t: &str) -> Result<usize, &'static str> {
        let id_of = |u: &str| u.split("/channel/").nth(1).map(|s| s.chars().take_while(|c| c.is_ascii_alphanumeric() || "-_".contains(*c)).collect::<String>()).filter(|s| s.starts_with("UC") && s.len() == 24);
        let mut found = Vec::new();
        if let Ok(v) = serde_json::from_str::<Value>(t) {
            for s in v["subscriptions"].as_array().into_iter().flatten() {
                if let Some(id) = s["url"].as_str().and_then(id_of) {
                    found.push((id, s["name"].as_str().unwrap_or("").to_string()));
                }
            }
        } else {
            for l in t.lines() {
                let mut c = l.splitn(3, ',');
                if let (Some(_), Some(u), Some(n)) = (c.next(), c.next(), c.next()) {
                    if let Some(id) = id_of(u) {
                        found.push((id, n.trim().trim_matches('"').to_string()));
                    }
                }
            }
        }
        if found.is_empty() {
            return Err("No channels in this file");
        }
        let mut n = 0;
        for (id, name) in found {
            if !self.follows(&id) {
                self.follow(&id, &name, "");
                n += 1;
            }
        }
        Ok(n)
    }

    /// The channels in NewPipe's own format, to take them to another phone
    pub fn export(&self) -> String {
        let l: Vec<Value> = self.subs.iter().map(|s| serde_json::json!({"service_id": 0, "url": format!("https://www.youtube.com/channel/{}", s.id), "name": s.name})).collect();
        serde_json::json!({"app_version": "0.27.0", "app_version_int": 997, "subscriptions": l}).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_come_and_go() {
        let mut a = Db::default();
        assert!(a.follow("UCXuqSBlHAE6Xw-yeJA0Tunw", "Linus", ""));
        assert!(a.follow("UC4QobU6STFB0P71PMvOGN5A", "jawed", ""));
        assert_eq!(a.subs[0].name, "jawed");
        let mut b = Db::default();
        assert_eq!(b.import(&a.export()), Ok(2));
        assert_eq!(b.import(&a.export()), Ok(0));
        let mut c = Db::default();
        assert_eq!(c.import("Channel Id,Channel Url,Channel Title\nUCXuqSBlHAE6Xw-yeJA0Tunw,http://www.youtube.com/channel/UCXuqSBlHAE6Xw-yeJA0Tunw,\"Linus, Tech\"\n"), Ok(1));
        assert_eq!(c.subs[0].name, "Linus, Tech");
        assert!(c.import("nothing").is_err());
        assert!(!a.follow("UC4QobU6STFB0P71PMvOGN5A", "", ""));
        assert_eq!(a.subs.len(), 1);
    }

    #[test]
    fn goes_on_where_it_stopped() {
        let mut d = Db::default();
        let v = |id: &str| Vid { id: id.into(), ..Default::default() };
        d.watched(v("a"), 1, 50, 100);
        d.watched(v("b"), 2, 95, 100);
        d.watched(v("c"), 3, 4, 100);
        assert_eq!((d.resume("a"), d.resume("b"), d.resume("c"), d.resume("x")), (50, 0, 0, 0));
        d.watched(v("a"), 4, 60, 100);
        assert_eq!((d.seen.len(), d.seen[0].v.id.as_str(), d.resume("a")), (3, "a", 60));
        d.keep_history = false;
        d.watched(v("z"), 5, 1, 2);
        assert_eq!(d.seen.len(), 3);
    }
}
