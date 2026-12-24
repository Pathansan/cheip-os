//! What the app asks YouTube, without an account and without its web page:
//! search, a video with its comments and related videos, channels, playlists,
//! and the addresses to play. The lists come as `Item`s whatever shape
//! YouTube wraps them in (it changes the wrapping often).
use std::io::Read;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{json, Value};

const WEB_VERSION: &str = "2.20261201.00.00";
/// The one client whose answer holds addresses that play as they are: no
/// script to run first (that takes this phone up to a minute)
const VISION: (&str, &str, &str) = ("VISIONOS", "1.02", "101");
pub const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Kind {
    #[default]
    Video,
    Channel,
    Playlist,
}

#[derive(Clone, Debug, Default)]
pub struct Item {
    pub kind: Kind,
    pub id: String,
    pub title: String,
    /// the channel's name (videos, playlists)
    pub by: String,
    pub by_id: String,
    /// views and age, subscribers, number of videos
    pub sub: String,
    /// "12:35", "LIVE", "54 videos"
    pub badge: String,
    pub thumb: String,
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    pub items: Vec<Item>,
    /// what asks for the next items ("" at the end)
    pub more: String,
}

#[derive(Clone, Debug, Default)]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub sub: String,
    pub avatar: String,
    pub page: Page,
}

#[derive(Clone, Debug, Default)]
pub struct Details {
    pub title: String,
    pub by: String,
    pub by_id: String,
    pub by_sub: String,
    pub avatar: String,
    pub views: String,
    pub date: String,
    pub likes: String,
    pub about: String,
    pub related: Vec<Item>,
    pub comments: String,
}

#[derive(Clone, Debug, Default)]
pub struct Comment {
    pub who: String,
    pub when: String,
    pub text: String,
    pub likes: String,
    pub replies: String,
}

#[derive(Clone, Debug, Default)]
pub struct Streams {
    /// (height, playlist with this picture and the original sound)
    pub video: Vec<(u32, String)>,
    /// the original sound alone, as a playlist
    pub audio: String,
    /// for a download: the sound (m4a) and the pictures (mp4, by height)
    pub audio_file: String,
    pub video_files: Vec<(u32, String)>,
    pub live: bool,
}

pub fn agent() -> ureq::Agent {
    static A: once_cell::sync::Lazy<ureq::Agent> = once_cell::sync::Lazy::new(|| {
        ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(12)).timeout_read(Duration::from_secs(25)).user_agent(UA).build()
    });
    A.clone()
}

fn err(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(c, _) => format!("YouTube answered {c}"),
        ureq::Error::Transport(_) => "No connection".into(),
    }
}

fn web() -> Value {
    json!({"client": {"clientName": "WEB", "clientVersion": WEB_VERSION, "hl": "en", "gl": "US"}})
}

fn post(ep: &str, mut body: Value) -> Result<Value, String> {
    body["context"] = web();
    let url = format!("https://www.youtube.com/youtubei/v1/{ep}?prettyPrint=false");
    let r = agent().post(&url).send_json(body).map_err(err)?;
    let mut b = Vec::new();
    r.into_reader().take(12_000_000).read_to_end(&mut b).map_err(|_| "The connection broke off".to_string())?;
    serde_json::from_slice(&b).map_err(|_| "YouTube's answer could not be read".to_string())
}

// ---------------- reading the answers ----------------

/// Text in any of YouTube's shapes: simpleText, runs, content
pub fn text(v: &Value) -> String {
    if let Some(s) = v.as_str().or_else(|| v["simpleText"].as_str()).or_else(|| v["content"].as_str()) {
        return s.to_string();
    }
    v["runs"].as_array().map(|r| r.iter().filter_map(|x| x["text"].as_str()).collect()).unwrap_or_default()
}

/// The first value called `key`, at any depth
fn first<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => m.get(key).or_else(|| m.values().find_map(|x| first(x, key))),
        Value::Array(a) => a.iter().find_map(|x| first(x, key)),
        _ => None,
    }
}

fn each<'a>(v: &'a Value, f: &mut dyn FnMut(&str, &'a Value) -> bool) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                if !f(k, x) {
                    each(x, f);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| each(x, f)),
        _ => {}
    }
}

/// The picture nearest above `want` pixels wide, with a full address
fn thumb(list: &Value, want: u64) -> String {
    let Some(l) = list.as_array() else { return String::new() };
    let u = l.iter().find(|t| t["width"].as_u64().unwrap_or(0) >= want).or(l.last()).and_then(|t| t["url"].as_str()).unwrap_or("");
    if u.starts_with("//") { format!("https:{u}") } else { u.to_string() }
}

/// 320x180 JPEG of a video, without the black bars of the 4:3 sizes
pub fn video_thumb(id: &str) -> String {
    format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg")
}

fn join(parts: &[String]) -> String {
    parts.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join("  ·  ")
}

fn views(s: &str) -> String {
    // "5.9K" alone says nothing
    if !s.is_empty() && s.ends_with(|c: char| c.is_ascii_digit() || "KMB".contains(c)) { format!("{s} views") } else { s.to_string() }
}

fn video_renderer(v: &Value) -> Option<Item> {
    let id = v["videoId"].as_str()?.to_string();
    let who = ["ownerText", "longBylineText", "shortBylineText"].iter().map(|k| &v[*k]).find(|x| !x.is_null()).cloned().unwrap_or_default();
    let live = text(&v["lengthText"]).is_empty() && !text(&v["viewCountText"]).is_empty() && v["publishedTimeText"].is_null();
    let short = text(&v["shortViewCountText"]);
    Some(Item {
        kind: Kind::Video,
        title: text(&v["title"]),
        by: text(&who),
        by_id: first(&who, "browseId").and_then(|x| x.as_str()).unwrap_or("").into(),
        sub: join(&[if short.is_empty() { text(&v["viewCountText"]) } else { short }, text(&v["publishedTimeText"])]),
        badge: if live { "LIVE".into() } else { text(&v["lengthText"]) },
        thumb: video_thumb(&id),
        id,
    })
}

fn channel_renderer(v: &Value) -> Option<Item> {
    // YouTube puts the handle where the subscribers were, and the other way round
    let a = text(&v["videoCountText"]);
    let b = text(&v["subscriberCountText"]);
    Some(Item {
        kind: Kind::Channel,
        id: v["channelId"].as_str()?.into(),
        title: text(&v["title"]),
        sub: if a.contains("subscriber") { a } else { b },
        thumb: thumb(&v["thumbnail"]["thumbnails"], 80),
        ..Default::default()
    })
}

fn lockup(v: &Value) -> Option<Item> {
    let id = v["contentId"].as_str()?.to_string();
    let kind = v["contentType"].as_str().unwrap_or("");
    let meta = &v["metadata"]["lockupMetadataViewModel"];
    let title = text(&meta["title"]);
    let mut rows: Vec<Vec<String>> = Vec::new();
    for r in meta["metadata"]["contentMetadataViewModel"]["metadataRows"].as_array().into_iter().flatten() {
        let p: Vec<String> = r["metadataParts"].as_array().into_iter().flatten().map(|p| text(&p["text"])).filter(|t| !t.is_empty()).collect();
        if !p.is_empty() {
            rows.push(p);
        }
    }
    let badge = first(&v["contentImage"], "thumbnailBadgeViewModel").map(|b| text(&b["text"])).unwrap_or_default();
    // the channel's address is on its name or on its round picture
    let by_id = first(meta, "browseId").and_then(|x| x.as_str()).filter(|x| x.starts_with("UC")).unwrap_or("").to_string();
    if kind.ends_with("_VIDEO") {
        let by = if rows.len() > 1 { rows[0].join(", ") } else { String::new() };
        let last = rows.last().cloned().unwrap_or_default();
        let mut parts: Vec<String> = last;
        if let Some(f) = parts.first_mut() {
            *f = views(f);
        }
        return Some(Item { kind: Kind::Video, title, by, by_id, sub: join(&parts), badge, thumb: video_thumb(&id), id });
    }
    if kind.ends_with("_PLAYLIST") || kind.ends_with("_PODCAST") {
        let by = rows.first().and_then(|r| r.first()).cloned().unwrap_or_default();
        let img = first(&v["contentImage"], "sources").map(|s| thumb(s, 300)).unwrap_or_default();
        return Some(Item { kind: Kind::Playlist, id, title, by: if by == "Playlist" || by.starts_with("View full") { String::new() } else { by }, by_id, sub: String::new(), badge, thumb: img });
    }
    None
}

/// Every video, channel and playlist in an answer, in order, and what asks for more
pub fn items(v: &Value) -> Page {
    let mut p = Page::default();
    let mut seen = std::collections::HashSet::new();
    each(v, &mut |k, x| {
        let it = match k {
            "videoRenderer" | "gridVideoRenderer" | "compactVideoRenderer" | "playlistVideoRenderer" => video_renderer(x),
            "channelRenderer" => channel_renderer(x),
            "lockupViewModel" => lockup(x),
            "continuationItemRenderer" => {
                if let Some(t) = first(x, "continuationCommand").and_then(|c| c["token"].as_str()) {
                    p.more = t.into();
                }
                return true;
            }
            // Shorts and the panels beside a list are not part of it
            "reelShelfRenderer" | "gridShelfViewModel" | "header" | "sidebar" | "engagementPanels" | "frameworkUpdates" | "topbar" => return true,
            _ => return false,
        };
        if let Some(i) = it {
            if !i.title.is_empty() && seen.insert(i.id.clone()) {
                p.items.push(i);
            }
        }
        true
    });
    p
}

// ---------------- the questions ----------------

/// What to search for: 0 all, 1 videos, 2 channels, 3 playlists
pub fn search(q: &str, what: i32) -> Result<Page, String> {
    let params = ["", "EgIQAQ==", "EgIQAg==", "EgIQAw=="][what.clamp(0, 3) as usize];
    Ok(items(&post("search", json!({"query": q, "params": params}))?))
}

/// The next items of a list ("search", "browse" or "next")
pub fn more(ep: &str, token: &str) -> Result<Page, String> {
    Ok(items(&post(ep, json!({"continuation": token}))?))
}

pub fn suggest(q: &str) -> Vec<String> {
    let r = agent().get("https://suggestqueries-clients6.youtube.com/complete/search").query("client", "youtube").query("ds", "yt").query("hl", "en").query("q", q).timeout(Duration::from_secs(6)).call();
    let Some(t) = r.ok().and_then(|r| r.into_string().ok()) else { return vec![] };
    suggestions(&t)
}

fn suggestions(t: &str) -> Vec<String> {
    let (Some(a), Some(b)) = (t.find('('), t.rfind(')')) else { return vec![] };
    let v: Value = t.get(a + 1..b).and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default();
    v[1].as_array().into_iter().flatten().filter_map(|x| x[0].as_str().map(String::from)).take(10).collect()
}

/// What is live now: YouTube has no other list for somebody without an account
pub fn live_now() -> Result<Page, String> {
    Ok(items(&post("browse", json!({"browseId": "UC4R8DWoMoI7CAwX8_LjQHig"}))?))
}

/// A channel: its videos (0), live streams (1) or playlists (2)
pub fn channel(id: &str, tab: i32) -> Result<Channel, String> {
    let params = ["EgZ2aWRlb3PyBgQKAjoA", "EgdzdHJlYW1z8gYECgJ6AA==", "EglwbGF5bGlzdHPyBgoKCEIGCgIQaCIA"][tab.clamp(0, 2) as usize];
    let v = post("browse", json!({"browseId": id, "params": params}))?;
    let m = &v["metadata"]["channelMetadataRenderer"];
    let mut c = Channel { id: id.into(), name: text(&m["title"]), avatar: thumb(&m["avatar"]["thumbnails"], 80), ..Default::default() };
    // a channel without this tab answers with another one
    let on = v["contents"]["twoColumnBrowseResultsRenderer"]["tabs"].as_array().into_iter().flatten().map(|t| &t["tabRenderer"]).find(|t| t["selected"] == true);
    let want = ["Videos", "Live", "Playlists"][tab.clamp(0, 2) as usize];
    if let Some(t) = on.filter(|t| t["title"] == want) {
        c.page = items(&t["content"]);
    }
    if let Some(h) = first(&v["header"], "contentMetadataViewModel") {
        c.sub = h["metadataRows"].as_array().into_iter().flatten().flat_map(|r| r["metadataParts"].as_array().into_iter().flatten()).map(|p| text(&p["text"])).find(|t| t.contains("subscriber")).unwrap_or_default();
    }
    if c.name.is_empty() {
        return Err("This channel is not there".into());
    }
    for i in &mut c.page.items {
        if i.by.is_empty() {
            i.by = c.name.clone();
            i.by_id = id.into();
        }
    }
    Ok(c)
}

/// A playlist: its name, who made it, its videos
pub fn playlist(id: &str) -> Result<(String, String, Page), String> {
    let v = post("browse", json!({"browseId": format!("VL{id}")}))?;
    let h = &v["header"];
    let title = h["pageHeaderRenderer"]["pageTitle"].as_str().map(String::from).unwrap_or_else(|| text(&h["playlistHeaderRenderer"]["title"]));
    let by = first(h, "avatarStackViewModel").map(|a| text(&a["text"])).unwrap_or_default();
    let p = items(&v["contents"]);
    if title.is_empty() && p.items.is_empty() {
        return Err("This playlist is not there".into());
    }
    Ok((title, by.trim_start_matches("by ").to_string(), p))
}

pub fn details(id: &str) -> Result<Details, String> {
    Ok(read_details(&post("next", json!({"videoId": id, "contentCheckOk": true, "racyCheckOk": true}))?))
}

fn read_details(v: &Value) -> Details {
    let two = &v["contents"]["twoColumnWatchNextResults"];
    let empty = Value::Null;
    let main = &two["results"];
    let a = first(main, "videoPrimaryInfoRenderer").unwrap_or(&empty);
    let b = first(main, "videoSecondaryInfoRenderer").unwrap_or(&empty);
    let o = &b["owner"]["videoOwnerRenderer"];
    let mut d = Details {
        title: text(&a["title"]),
        by: text(&o["title"]),
        by_id: first(&o["navigationEndpoint"], "browseId").and_then(|x| x.as_str()).unwrap_or("").into(),
        by_sub: text(&o["subscriberCountText"]),
        avatar: thumb(&o["thumbnail"]["thumbnails"], 80),
        views: text(&a["viewCount"]["videoViewCountRenderer"]["viewCount"]),
        date: text(&a["dateText"]),
        about: text(&b["attributedDescription"]),
        ..Default::default()
    };
    // the like button says "1.2M", or "Like" where the number is hidden
    if let Some(l) = first(a, "likeButtonViewModel").and_then(|l| first(l, "defaultButtonViewModel")).and_then(|l| first(l, "title")) {
        d.likes = text(l);
        if !d.likes.starts_with(|c: char| c.is_ascii_digit()) {
            d.likes.clear();
        }
    }
    d.related = items(&two["secondaryResults"]).items.into_iter().filter(|i| i.kind == Kind::Video).collect();
    each(main, &mut |k, x| {
        if k == "itemSectionRenderer" && x["sectionIdentifier"] == "comment-item-section" {
            d.comments = first(x, "continuationCommand").and_then(|c| c["token"].as_str()).unwrap_or("").into();
        }
        false
    });
    d
}

pub fn comments(token: &str) -> Result<(Vec<Comment>, String), String> {
    Ok(read_comments(&post("next", json!({"continuation": token}))?))
}

fn read_comments(v: &Value) -> (Vec<Comment>, String) {
    let mut out = Vec::new();
    each(&v["frameworkUpdates"], &mut |k, x| {
        if k != "commentEntityPayload" {
            return false;
        }
        let p = &x["properties"];
        out.push(Comment {
            who: text(&x["author"]["displayName"]),
            when: text(&p["publishedTime"]),
            text: text(&p["content"]),
            likes: text(&x["toolbar"]["likeCountNotliked"]).trim().to_string(),
            replies: text(&x["toolbar"]["replyCount"]),
        });
        true
    });
    // the last item of the list itself; the replies have their own inside each thread
    let mut next = String::new();
    each(&v["onResponseReceivedEndpoints"], &mut |k, x| {
        if k == "commentThreadRenderer" {
            return true;
        }
        if k == "continuationItemRenderer" {
            next = first(x, "continuationCommand").and_then(|c| c["token"].as_str()).unwrap_or("").into();
        }
        false
    });
    (out, next)
}

// ---------------- what plays ----------------

static VISITOR: Mutex<String> = Mutex::new(String::new());

fn vision(ep: &str, mut body: Value, visitor: &str) -> Result<Value, String> {
    let (name, ver, num) = VISION;
    body["context"] = json!({"client": {"clientName": name, "clientVersion": ver, "deviceMake": "Apple", "deviceModel": "RealityDevice17,1",
        "osName": "visionOS", "osVersion": "26.5.23O471", "hl": "en", "gl": "US"}});
    let mut r = agent().post(&format!("https://www.youtube.com/youtubei/v1/{ep}?prettyPrint=false")).set("X-YouTube-Client-Name", num).set("X-YouTube-Client-Version", ver);
    if !visitor.is_empty() {
        body["context"]["client"]["visitorData"] = visitor.into();
        r = r.set("X-Goog-Visitor-Id", visitor);
    }
    r.send_json(body).map_err(err)?.into_json().map_err(|_| "YouTube's answer could not be read".into())
}

/// The addresses of a video. YouTube wants a visitor number with the question
/// ("sign in to confirm you're not a bot" without); one serves the whole session
pub fn streams(id: &str) -> Result<Streams, String> {
    let mut why = String::new();
    for _ in 0..2 {
        let mut vis = VISITOR.lock().map(|v| v.clone()).unwrap_or_default();
        if vis.is_empty() {
            vis = vision("visitor_id", json!({}), "")?["responseContext"]["visitorData"].as_str().unwrap_or("").to_string();
            if let Ok(mut v) = VISITOR.lock() {
                *v = vis.clone();
            }
        }
        let p = vision("player", json!({"videoId": id, "contentCheckOk": true, "racyCheckOk": true}), &vis)?;
        let st = &p["playabilityStatus"];
        if st["status"] == "OK" {
            let master = match p["streamingData"]["hlsManifestUrl"].as_str() {
                Some(u) => agent().get(u).call().map_err(err)?.into_string().unwrap_or_default(),
                None => String::new(),
            };
            let s = read_streams(&p, &master);
            if s.video.is_empty() && s.audio.is_empty() {
                return Err("YouTube gave nothing to play".into());
            }
            return Ok(s);
        }
        why = text(&st["reason"]);
        // a worn-out visitor number: once more with a new one
        if st["status"] != "LOGIN_REQUIRED" {
            break;
        }
        if let Ok(mut v) = VISITOR.lock() {
            v.clear();
        }
    }
    Err(if why.is_empty() { "This video is not available".into() } else { why })
}

fn attr<'a>(l: &'a str, k: &str) -> Option<&'a str> {
    let at = l.find(&format!("{k}=")).filter(|&i| i == 0 || matches!(l.as_bytes()[i - 1], b',' | b':'))? + k.len() + 1;
    let r = &l[at..];
    match r.strip_prefix('"') {
        Some(q) => q.split('"').next(),
        None => r.split(',').next(),
    }
}

fn read_streams(p: &Value, master: &str) -> Streams {
    let d = &p["videoDetails"];
    let mut s = Streams { live: d["isLive"] == true, ..Default::default() };
    let l: Vec<&str> = master.lines().collect();
    let sounds: Vec<&str> = l.iter().filter(|x| x.starts_with("#EXT-X-MEDIA:") && attr(x, "TYPE") == Some("AUDIO")).copied().collect();
    // dubbed voices come first in the list: the original one is marked
    let sound = |group: &str| {
        let mine: Vec<&&str> = sounds.iter().filter(|x| attr(x, "GROUP-ID") == Some(group)).collect();
        mine.iter().find(|x| attr(x, "URI").is_some_and(|u| u.contains("original"))).or(mine.iter().find(|x| attr(x, "DEFAULT") == Some("YES"))).or(mine.first()).map(|x| x.to_string())
    };
    let mut best: std::collections::BTreeMap<u32, (u64, String)> = Default::default();
    for w in l.windows(2) {
        let (i, url) = (w[0], w[1]);
        if !i.starts_with("#EXT-X-STREAM-INF:") || !url.starts_with("https://") {
            continue;
        }
        // H.264 only: VP9 and AV1 are too much for the CPU
        if !attr(i, "CODECS").is_some_and(|c| c.contains("avc1")) {
            continue;
        }
        let Some((w, h)) = attr(i, "RESOLUTION").and_then(|r| r.split_once('x')).and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))) else { continue };
        let side = w.min(h);
        let rate = attr(i, "BANDWIDTH").and_then(|b| b.parse().ok()).unwrap_or(0u64);
        let codecs = attr(i, "CODECS").unwrap_or("");
        let mut out = String::from("#EXTM3U\n#EXT-X-VERSION:6\n");
        let mut inf = format!("#EXT-X-STREAM-INF:BANDWIDTH={rate},CODECS=\"{codecs}\",RESOLUTION={w}x{h}");
        if let Some(a) = attr(i, "AUDIO").and_then(|g| sound(g).map(|x| (g, x))) {
            out.push_str(&a.1);
            out.push('\n');
            inf.push_str(&format!(",AUDIO=\"{}\"", a.0));
        }
        out.push_str(&format!("{inf}\n{url}\n"));
        // the better sound of the two at one height has the higher rate, but
        // a 60 fps copy has too: the CPU does not manage that one
        let fast = attr(i, "FRAME-RATE").and_then(|f| f.parse::<f32>().ok()).unwrap_or(30.0) > 31.0;
        let score = if fast { 0 } else { rate };
        if best.get(&side).is_none_or(|b| score >= b.0) {
            best.insert(side, (score, out));
        }
    }
    s.video = best.into_iter().map(|(h, (_, t))| (h, t)).collect();
    let best_sound = ["234", "233"].iter().find_map(|g| sound(g)).or(sounds.first().map(|x| x.to_string()));
    s.audio = best_sound.as_deref().and_then(|x| attr(x, "URI")).unwrap_or("").into();
    for f in p["streamingData"]["adaptiveFormats"].as_array().into_iter().flatten() {
        let (Some(u), Some(tag)) = (f["url"].as_str(), f["itag"].as_u64()) else { continue };
        match tag {
            140 if s.audio_file.is_empty() || f["audioTrack"]["audioIsDefault"] == true || f["audioTrack"]["displayName"].as_str().is_some_and(|n| n.contains("original")) => s.audio_file = u.into(),
            133..=137 | 160 => s.video_files.push((f["height"].as_u64().unwrap_or(0).min(f["width"].as_u64().unwrap_or(0)) as u32, u.into())),
            _ => {}
        }
    }
    s
}

// ---------------- the channels followed ----------------

/// The newest videos of a channel from its feed (15, small and quick)
pub fn feed(id: &str) -> Vec<(i64, Item)> {
    let r = agent().get("https://www.youtube.com/feeds/videos.xml").query("channel_id", id).timeout(Duration::from_secs(15)).call();
    r.ok().and_then(|r| r.into_string().ok()).map(|t| read_feed(&t)).unwrap_or_default()
}

fn read_feed(t: &str) -> Vec<(i64, Item)> {
    let tag = |s: &str, t: &str| -> String {
        let v = s.split_once(&format!("<{t}>")).and_then(|x| x.1.split_once(&format!("</{t}>"))).map(|x| x.0).unwrap_or("");
        v.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
    };
    t.split("<entry>")
        .skip(1)
        .filter_map(|e| {
            let id = tag(e, "yt:videoId");
            let at = chrono::DateTime::parse_from_rfc3339(&tag(e, "published")).ok()?.timestamp();
            // Shorts have their own address in the feed
            if id.is_empty() || e.contains("youtube.com/shorts/") {
                return None;
            }
            let views: u64 = e.split_once("<media:statistics views=\"").and_then(|x| x.1.split('"').next()).and_then(|x| x.parse().ok()).unwrap_or(0);
            Some((at, Item { kind: Kind::Video, title: tag(e, "title"), by: tag(e, "name"), by_id: tag(e, "yt:channelId"), sub: if views > 0 { format!("{} views", short(views)) } else { String::new() }, thumb: video_thumb(&id), id, ..Default::default() }))
        })
        .collect()
}

pub fn short(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1000..=999_999 => format!("{}K", n / 1000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

/// The video, playlist or channel an address points to
pub fn from_url(u: &str) -> Option<(Kind, String)> {
    let u = url::Url::parse(u.trim()).ok()?;
    let host = u.host_str()?.trim_start_matches("www.").trim_start_matches("m.").trim_start_matches("music.").to_string();
    let q = |k: &str| u.query_pairs().find(|p| p.0 == k).map(|p| p.1.to_string()).filter(|v| !v.is_empty());
    let seg: Vec<&str> = u.path_segments()?.filter(|s| !s.is_empty()).collect();
    let ok = |s: &str| s.len() == 11 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if host == "youtu.be" {
        return seg.first().filter(|s| ok(s)).map(|s| (Kind::Video, s.to_string()));
    }
    if host != "youtube.com" && host != "youtube-nocookie.com" {
        return None;
    }
    if let Some(v) = q("v").filter(|v| ok(v)) {
        return Some((Kind::Video, v));
    }
    match seg.as_slice() {
        ["shorts" | "embed" | "live" | "v", v, ..] if ok(v) => Some((Kind::Video, v.to_string())),
        ["playlist", ..] => q("list").map(|l| (Kind::Playlist, l)),
        ["channel", c, ..] => Some((Kind::Channel, c.to_string())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let v = |u: &str| from_url(u).map(|x| x.1);
        assert_eq!(v("https://youtu.be/jNQXAC9IVRw?t=3").as_deref(), Some("jNQXAC9IVRw"));
        assert_eq!(v("https://m.youtube.com/watch?v=jNQXAC9IVRw&list=x").as_deref(), Some("jNQXAC9IVRw"));
        assert_eq!(v("https://www.youtube.com/shorts/jNQXAC9IVRw").as_deref(), Some("jNQXAC9IVRw"));
        assert_eq!(from_url("https://www.youtube.com/playlist?list=PL123").unwrap().0, Kind::Playlist);
        assert!(v("https://example.org/watch?v=jNQXAC9IVRw").is_none());
        assert!(v("https://youtu.be/../x").is_none());
    }

    #[test]
    fn suggestion_list() {
        assert_eq!(suggestions(r#"window.google.ac.h(["n",[["nokia n95",0,[1]],["n (live)",0]],{}])"#), vec!["nokia n95", "n (live)"]);
        assert!(suggestions("<html>").is_empty());
    }

    #[test]
    fn original_sound_and_h264_only() {
        let m = "#EXTM3U\n#EXT-X-MEDIA:URI=\"https://x/dub\",TYPE=AUDIO,GROUP-ID=\"234\",NAME=\"de\",DEFAULT=NO\n#EXT-X-MEDIA:URI=\"https://x/original\",TYPE=AUDIO,GROUP-ID=\"234\",NAME=\"en, a\",DEFAULT=NO\n#EXT-X-STREAM-INF:BANDWIDTH=500,CODECS=\"avc1.4D401E,mp4a.40.2\",RESOLUTION=640x360,FRAME-RATE=25,AUDIO=\"234\"\nhttps://x/360\n#EXT-X-STREAM-INF:BANDWIDTH=900,CODECS=\"avc1.4D401E,mp4a.40.2\",RESOLUTION=640x360,FRAME-RATE=60,AUDIO=\"234\"\nhttps://x/360fast\n#EXT-X-STREAM-INF:BANDWIDTH=800,CODECS=\"vp09.00\",RESOLUTION=640x360,AUDIO=\"234\"\nhttps://x/vp9\n#EXT-X-STREAM-INF:BANDWIDTH=90,CODECS=\"avc1.4D400C\",RESOLUTION=144x256\nhttps://x/144\n";
        let s = read_streams(&Value::Null, m);
        assert_eq!(s.video.iter().map(|v| v.0).collect::<Vec<_>>(), vec![144, 360]);
        assert!(s.video[1].1.contains("https://x/original") && s.video[1].1.ends_with("https://x/360\n"));
        assert!(!s.video[1].1.contains("dub"));
        assert_eq!(s.audio, "https://x/original");
    }

    #[test]
    fn feed_entries() {
        let x = "<feed><title>c</title><entry><yt:videoId>abc</yt:videoId><yt:channelId>UC1</yt:channelId><title>A &amp; B</title><author><name>N</name></author><published>2026-12-23T17:01:26+00:00</published><media:statistics views=\"12345\"/></entry></feed>";
        let f = read_feed(x);
        assert_eq!((f[0].1.title.as_str(), f[0].1.sub.as_str(), f[0].1.by.as_str()), ("A & B", "12K views", "N"));
    }

    /// Against YouTube itself: `cargo test -- --ignored online`
    #[test]
    #[ignore]
    fn online() {
        let p = search("nokia n9 review", 1).unwrap();
        assert!(p.items.len() > 10 && !p.more.is_empty(), "{p:?}");
        assert!(!more("search", &p.more).unwrap().items.is_empty());
        let i = &p.items[0];
        println!("{i:?}");
        assert!(i.by_id.starts_with("UC") && !i.badge.is_empty() && !i.sub.is_empty());
        let d = details(&i.id).unwrap();
        println!("{} | {} | {} | {} | {} | {} rel {}", d.title, d.by, d.by_sub, d.views, d.date, d.likes, d.related.len());
        println!("{:?}", d.related[0]);
        assert!(!d.title.is_empty() && !d.by.is_empty() && d.related.len() > 5 && !d.about.is_empty());
        let (c, next) = comments(&d.comments).unwrap();
        println!("{:?} more={}", c[0], !next.is_empty());
        let s = streams(&i.id).unwrap();
        println!("{:?} audio={} file={} files={:?}", s.video.iter().map(|v| v.0).collect::<Vec<_>>(), !s.audio.is_empty(), !s.audio_file.is_empty(), s.video_files.iter().map(|v| v.0).collect::<Vec<_>>());
        assert!(s.video.iter().any(|v| v.0 == 360) && s.audio.starts_with("https"));
        for t in 0..3 {
            let c = channel("UCXuqSBlHAE6Xw-yeJA0Tunw", t).unwrap();
            println!("{} | {} | {} | {:?}", c.name, c.sub, c.page.items.len(), c.page.items.first());
            assert!(!c.page.items.is_empty());
        }
        let l = search("lofi", 3).unwrap();
        println!("{:?}", l.items[0]);
        let (t, by, p) = playlist(&l.items[0].id).unwrap();
        println!("{t} by {by}: {} {:?}", p.items.len(), p.items[0]);
        assert!(!p.items.is_empty());
        println!("{:?}", search("linus", 2).unwrap().items[0]);
        println!("live {:?}", live_now().unwrap().items[0]);
        assert!(!feed("UCXuqSBlHAE6Xw-yeJA0Tunw").is_empty());
        assert!(suggest("nokia").len() > 3);
    }
}
