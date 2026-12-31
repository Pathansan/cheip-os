//! Note ed eventi salvati in JSON nella cartella dati dell'utente.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Note {
    pub id: i32,
    pub title: String,
    pub body: String,
    pub pinned: bool,
    pub updated: i64,
    /// A checklist note: `items` hold the content, `body` stays empty
    #[serde(default)]
    pub checklist: bool,
    #[serde(default)]
    pub items: Vec<CheckItem>,
}

impl Note {
    /// A text note with nothing written in it
    pub fn blank(&self) -> bool {
        !self.checklist && self.title.trim().is_empty() && self.body.trim().is_empty()
    }
}

/// One line of a checklist note
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct CheckItem {
    pub text: String,
    #[serde(default)]
    pub done: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Event {
    /// AAAA-MM-GG
    pub date: String,
    /// HH:MM
    pub time: String,
    pub title: String,
    /// Stable id (edit, delete); 0 in files from before 0.5.8, set on open
    #[serde(default)]
    pub id: i64,
    /// Reminder, minutes before the start (0: none)
    #[serde(default = "default_remind")]
    pub remind: i32,
    /// The reminder was shown (it never comes twice)
    #[serde(default)]
    pub reminded: bool,
    /// The event's id in an .ics file or calendar link (an import seen
    /// twice is added once)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub uid: String,
    /// The calendar link it comes from (`CalLink::id`): read only, and
    /// replaced at every refresh. Empty: the phone's own
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cal: String,
    /// All day: `time` is empty
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all_day: bool,
    /// HH:MM, when known and on the same day
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub end: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub place: String,
}

fn default_remind() -> i32 {
    30
}

impl Event {
    pub fn new(date: &str, time: &str, title: &str) -> Self {
        Event { date: date.into(), time: time.into(), title: title.into(), id: 0, remind: 30, reminded: false, uid: String::new(), cal: String::new(), all_day: false, end: String::new(), place: String::new() }
    }
}

/// A calendar added by its link (an .ics address, like "From URL" in
/// Google Calendar): its events are read only and come again by themselves.
/// The link itself is kept in the vault: it often carries a private key
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct CalLink {
    /// "l1", "l2"...: the vault item is "cal_link:<id>"
    pub id: String,
    pub name: String,
    /// The site, shown instead of the link
    pub host: String,
    /// Last good refresh (Unix seconds), 0 never
    #[serde(default)]
    pub updated: i64,
    /// What went wrong the last time, empty when it worked
    #[serde(default)]
    pub error: String,
}

/// An alarm from a file, as one of the Calendar's reminder choices
fn snap_remind(m: i32) -> i32 {
    match m {
        ..=45 => 30,
        46..=90 => 60,
        _ => 120,
    }
}

/// One number of a contact. `label` is "mobile", "home", "work" or "other"
/// (the words shown are translated in the interface): an empty one is
/// "mobile", any other word (fax, pager... from an import) is "other"
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct PhoneNumber {
    pub number: String,
    #[serde(default = "mobile")]
    pub label: String,
}

fn mobile() -> String {
    "mobile".into()
}

impl PhoneNumber {
    pub fn new(number: &str, label: &str) -> Self {
        let label = match label {
            "mobile" | "home" | "work" | "other" => label,
            "" => "mobile",
            _ => "other",
        };
        PhoneNumber { number: number.into(), label: label.into() }
    }
}

/// A person or a place with one or more numbers. A number belongs to one
/// contact only: the first one is what Call and Message use from the list
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(from = "ContactOnDisk", into = "ContactOnDisk")]
pub struct Contact {
    pub name: String,
    pub numbers: Vec<PhoneNumber>,
    /// Starred: on top of the contacts list
    #[serde(default)]
    pub favorite: bool,
}

/// What the file holds. 0.6.42 and before read and write a single
/// `number`: it is still written (the first number), so a phone that goes
/// back to an older version keeps its contacts
#[derive(Serialize, Deserialize)]
struct ContactOnDisk {
    name: String,
    #[serde(default)]
    number: String,
    #[serde(default)]
    numbers: Vec<PhoneNumber>,
    #[serde(default)]
    favorite: bool,
}

impl From<ContactOnDisk> for Contact {
    fn from(d: ContactOnDisk) -> Self {
        let mut numbers = d.numbers;
        if numbers.is_empty() && !d.number.is_empty() {
            numbers.push(PhoneNumber::new(&d.number, "mobile"));
        }
        Contact { name: d.name, numbers, favorite: d.favorite }
    }
}

impl From<Contact> for ContactOnDisk {
    fn from(c: Contact) -> Self {
        ContactOnDisk { number: c.first().to_string(), name: c.name, numbers: c.numbers, favorite: c.favorite }
    }
}

impl Contact {
    pub fn new(name: &str, numbers: Vec<PhoneNumber>) -> Self {
        Contact { name: name.into(), numbers, favorite: false }
    }

    /// The number Call and Message use from the list ("" with none)
    pub fn first(&self) -> &str {
        self.numbers.first().map(|n| n.number.as_str()).unwrap_or("")
    }

    pub fn has(&self, number: &str) -> bool {
        self.numbers.iter().any(|n| same_number(&n.number, number))
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CallLog {
    pub number: String,
    pub ts: i64,
    /// "out", "in", "missed"
    pub dir: String,
    pub secs: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Message {
    pub number: String,
    pub text: String,
    pub ts: i64,
    pub outgoing: bool,
    #[serde(default)]
    pub read: bool,
    /// Sent messages: "sending", "failed", or "" once the modem took it
    #[serde(default)]
    pub state: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Bookmark {
    pub title: String,
    pub url: String,
}

/// A folder on the home grid; its id ("folder.N") sits in app_order
#[derive(Serialize, Deserialize, Default, Debug, Clone)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub apps: Vec<String>,
}

#[derive(Serialize, Deserialize, Default, Debug)]
pub struct Data {
    #[serde(default)]
    pub notes: Vec<Note>,
    #[serde(default)]
    pub events: Vec<Event>,
    #[serde(default)]
    pub contacts: Vec<Contact>,
    #[serde(default)]
    pub calls: Vec<CallLog>,
    #[serde(default)]
    pub messages: Vec<Message>,
    #[serde(default)]
    pub bookmarks: Vec<Bookmark>,
    /// Ordine delle icone nella griglia della home
    #[serde(default)]
    pub app_order: Vec<String>,
    /// App fisse nel dock, al massimo 4
    #[serde(default = "default_dock")]
    pub dock: Vec<String>,
    /// Folders on the home: an app dropped on another makes one
    #[serde(default)]
    pub folders: Vec<Folder>,
    /// Aspetto: tema, sfondo, colori, icone
    #[serde(default)]
    pub style: StyleCfg,
    /// Impostazioni semplici chiave valore
    #[serde(default)]
    pub prefs: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub alarms: Vec<Alarm>,
    #[serde(default = "default_cities")]
    pub cities: Vec<String>,
    /// Blocked numbers: their calls are rejected, their texts kept hidden
    #[serde(default)]
    pub blocked: Vec<String>,
    /// Calendars added by their link
    #[serde(default)]
    pub cal_links: Vec<CalLink>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct StyleCfg {
    /// 0 scuro, 1 chiaro, 2 automatico
    pub theme_mode: i32,
    pub wallpaper: i32,
    /// 0..2 colori dallo sfondo, poi colori base
    pub palette: i32,
    /// 0 tonal spot, 1 vibrante, 2 espressivo, 3 neutro, 4 monocromo
    pub scheme: i32,
    pub icon_shape: i32,
    pub icon_pack: i32,
    /// Dark theme with black instead of grey, wallpaper and colours as chosen
    pub black: bool,
}

impl Default for StyleCfg {
    fn default() -> Self {
        StyleCfg { theme_mode: 0, wallpaper: 1, palette: 0, scheme: 0, icon_shape: 2, icon_pack: 0, black: false }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Alarm {
    pub id: i32,
    pub h: u32,
    pub m: u32,
    #[serde(default)]
    pub label: String,
    /// Bit 0 lunedi ... bit 6 domenica. 0 = una volta sola
    #[serde(default)]
    pub days: u8,
    pub on: bool,
}

/// No other cities at first: the Clock shows the phone's own time zone (the
/// one chosen at the first start) and the owner adds the others
pub fn default_cities() -> Vec<String> {
    Vec::new()
}

/// The three cities every phone got until 0.6.25: dropped if never changed
const OLD_CITIES: [&str; 3] = ["New York", "London", "Tokyo"];

pub fn default_dock() -> Vec<String> {
    ["phone", "messages", "browser", "camera"].iter().map(|s| s.to_string()).collect()
}

/// The three-icon dock of 0.6.14 to 0.6.21: a phone still on it gets the
/// four again, anything the owner changed stays as it is
const OLD_DOCK: [&str; 3] = ["phone", "messages", "camera"];

impl Data {
    /// A phone started for the first time: the big clock widget on the
    /// first page, the most useful system apps right under it, and Phone,
    /// Messages, the browser and Camera in the dock
    pub fn first_start() -> Data {
        let mut d = Data { dock: default_dock(), cities: default_cities(), ..Default::default() };
        d.app_order = ["settings", "files", "store", "weather"].iter().map(|s| s.to_string()).collect();
        d.prefs.insert("w_hero".into(), "1".into());
        // no small widgets yet (without the key the old memory and battery ones came back)
        d.prefs.insert("widgets".into(), String::new());
        d
    }
}

pub const DOCK_MAX: usize = 4;

/// Sposta un elemento da `from` a `to` (indici nella lista visibile)
pub fn move_item(list: &mut Vec<String>, from: usize, to: usize) {
    if from >= list.len() || to >= list.len() || from == to {
        return;
    }
    let x = list.remove(from);
    list.insert(to, x);
}

/// Confronto numeri ignorando spazi e prefisso internazionale italiano
pub fn same_number(a: &str, b: &str) -> bool {
    let (x, y) = (number_key(a), number_key(b));
    // senders written in letters (a bank, the operator) have no digits: the
    // same name is the same sender, or each text made its own conversation
    if x.is_empty() && y.is_empty() {
        let (a, b) = (a.trim(), b.trim());
        return !a.is_empty() && a.eq_ignore_ascii_case(b);
    }
    !x.is_empty() && x == y
}

/// What two ways of writing one number have in common: the digits, without
/// the country in front where the networks leave it out (Italy, +1)
fn number_key(s: &str) -> String {
    let d: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    if d.len() == 11 && d.starts_with('1') {
        return d[1..].to_string();
    }
    d.strip_prefix("0039").or_else(|| d.strip_prefix("39").filter(|r| r.len() >= 9)).unwrap_or(&d).to_string()
}

/// What an import did
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Imported {
    /// new contacts
    pub added: usize,
    /// contacts already here that got more numbers
    pub updated: usize,
    /// contacts already here with all their numbers
    pub known: usize,
}

pub struct Store {
    path: Option<PathBuf>,
    pub data: Data,
}

impl Store {
    pub fn data_dir() -> PathBuf {
        if let Some(x) = std::env::var_os("XDG_DATA_HOME") {
            return PathBuf::from(x).join("cheip");
        }
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
        home.join(".local/share/cheip")
    }

    pub fn open(dir: PathBuf) -> Self {
        let path = dir.join("data.json");
        let mut data: Data = match fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s).unwrap_or_default(),
            Err(_) => Data::first_start(),
        };
        if data.cities.iter().map(String::as_str).eq(OLD_CITIES.iter().copied()) {
            data.cities.clear();
        }
        if data.dock.iter().map(String::as_str).eq(OLD_DOCK.iter().copied()) {
            data.dock = default_dock();
        }
        let mut st = Store { path: Some(path), data };
        st.ensure_ids();
        st
    }

    /// Events without an id (older files) get one
    pub fn ensure_ids(&mut self) {
        let mut next = self.data.events.iter().map(|e| e.id).max().unwrap_or(0) + 1;
        for e in self.data.events.iter_mut().filter(|e| e.id == 0) {
            e.id = next;
            next += 1;
        }
    }

    /// Solo in memoria, per gli screenshot e i test
    pub fn memory(data: Data) -> Self {
        let mut st = Store { path: None, data };
        st.ensure_ids();
        st
    }

    pub fn save(&self) {
        let Some(path) = &self.path else { return };
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        // Scrittura atomica: un crash a metà non corrompe le note
        let tmp = path.with_extension("json.tmp");
        // and on the card for real before the rename (sync): settings survive
        // a power off or a crash right after a change
        if let Ok(s) = serde_json::to_string_pretty(&self.data) {
            let ok = fs::File::create(&tmp).and_then(|mut f| {
                use std::io::Write;
                f.write_all(s.as_bytes())?;
                f.sync_all()
            });
            if ok.is_ok() && fs::rename(&tmp, path).is_ok() {
                if let Some(dir) = path.parent().and_then(|d| fs::File::open(d).ok()) {
                    let _ = dir.sync_all();
                }
            }
        }
    }

    pub fn upsert_note(&mut self, id: i32, title: &str, body: &str, now: i64) -> i32 {
        if let Some(n) = self.data.notes.iter_mut().find(|n| n.id == id) {
            n.title = title.to_string();
            n.body = body.to_string();
            n.updated = now;
            return id;
        }
        self.data.notes.retain(|n| !n.blank());
        let new_id = self.data.notes.iter().map(|n| n.id).max().unwrap_or(0) + 1;
        self.data.notes.push(Note { id: new_id, title: title.to_string(), body: body.to_string(), pinned: false, updated: now, checklist: false, items: vec![] });
        new_id
    }

    /// The text of a note as it is being typed: its id, or -1 while a new
    /// note has nothing written in it. A note whose text was all erased stays
    /// (its pin with it) until it is closed or another one is started
    pub fn draft_note(&mut self, id: i32, title: &str, body: &str, now: i64) -> i32 {
        let blank = title.trim().is_empty() && body.trim().is_empty();
        if blank && self.note(id).is_none() {
            return -1;
        }
        let title = if blank || !title.trim().is_empty() { title } else { "Untitled" };
        self.upsert_note(id, title, body, now)
    }

    /// A new, empty checklist note; its id
    pub fn new_checklist(&mut self, now: i64) -> i32 {
        // a list left empty earlier (the app closed while it was open) goes
        self.data.notes.retain(|n| !(n.checklist && n.title.trim().is_empty() && n.items.is_empty()));
        let new_id = self.data.notes.iter().map(|n| n.id).max().unwrap_or(0) + 1;
        self.data.notes.push(Note { id: new_id, title: String::new(), body: String::new(), pinned: false, updated: now, checklist: true, items: vec![] });
        new_id
    }

    pub fn note(&self, id: i32) -> Option<&Note> {
        self.data.notes.iter().find(|n| n.id == id)
    }

    /// Checklist edits: add, tick, rename, delete one item (by its index in `items`)
    pub fn check_add(&mut self, id: i32, text: &str, now: i64) {
        let t = text.trim();
        if t.is_empty() {
            return;
        }
        if let Some(n) = self.data.notes.iter_mut().find(|n| n.id == id) {
            n.items.push(CheckItem { text: t.to_string(), done: false });
            n.updated = now;
        }
    }

    pub fn check_toggle(&mut self, id: i32, idx: usize, now: i64) {
        if let Some(it) = self.data.notes.iter_mut().find(|n| n.id == id).and_then(|n| {
            n.updated = now;
            n.items.get_mut(idx)
        }) {
            it.done = !it.done;
        }
    }

    pub fn check_edit(&mut self, id: i32, idx: usize, text: &str, now: i64) {
        if let Some(n) = self.data.notes.iter_mut().find(|n| n.id == id) {
            if text.trim().is_empty() {
                if idx < n.items.len() {
                    n.items.remove(idx);
                }
            } else if let Some(it) = n.items.get_mut(idx) {
                it.text = text.trim().to_string();
            }
            n.updated = now;
        }
    }

    pub fn check_remove(&mut self, id: i32, idx: usize, now: i64) {
        if let Some(n) = self.data.notes.iter_mut().find(|n| n.id == id) {
            if idx < n.items.len() {
                n.items.remove(idx);
                n.updated = now;
            }
        }
    }

    /// Only the title of a checklist changes
    pub fn set_note_title(&mut self, id: i32, title: &str, now: i64) {
        if let Some(n) = self.data.notes.iter_mut().find(|n| n.id == id) {
            if n.title != title {
                n.title = title.to_string();
                n.updated = now;
            }
        }
    }

    pub fn toggle_pin(&mut self, id: i32) {
        if let Some(n) = self.data.notes.iter_mut().find(|n| n.id == id) {
            n.pinned = !n.pinned;
        }
    }

    pub fn remove_note(&mut self, id: i32) {
        self.data.notes.retain(|n| n.id != id);
    }

    /// Fissate prima, poi le più recenti
    pub fn sorted_notes(&self, only_pinned: bool) -> Vec<Note> {
        let mut v: Vec<Note> = self.data.notes.iter().filter(|n| (!only_pinned || n.pinned) && !n.blank()).cloned().collect();
        v.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.updated.cmp(&a.updated)));
        v
    }

    pub fn add_event(&mut self, date: &str, time: &str, title: &str) -> i64 {
        self.add_event_full(date, time, title, 30)
    }

    pub fn add_event_full(&mut self, date: &str, time: &str, title: &str, remind: i32) -> i64 {
        let id = self.data.events.iter().map(|e| e.id).max().unwrap_or(0) + 1;
        self.data.events.push(Event { id, remind, ..Event::new(date, time, title) });
        id
    }

    /// Change an event: title, time, reminder (the reminder can come again)
    pub fn update_event(&mut self, id: i64, time: &str, title: &str, remind: i32) -> bool {
        let Some(e) = self.data.events.iter_mut().find(|e| e.id == id) else { return false };
        e.time = time.into();
        e.title = title.into();
        e.remind = remind;
        e.reminded = false;
        true
    }

    pub fn delete_event(&mut self, id: i64) -> bool {
        let n = self.data.events.len();
        self.data.events.retain(|e| e.id != id);
        self.data.events.len() != n
    }

    /// The next events from this date on (date, time order)
    pub fn upcoming(&self, from: &str, n: usize) -> Vec<Event> {
        let mut v: Vec<Event> = self.data.events.iter().filter(|e| e.date.as_str() >= from).cloned().collect();
        v.sort_by(|a, b| (a.date.as_str(), a.time.as_str()).cmp(&(b.date.as_str(), b.time.as_str())));
        v.truncate(n);
        v
    }

    pub fn events_on(&self, date: &str) -> Vec<Event> {
        let mut v: Vec<Event> = self.data.events.iter().filter(|e| e.date == date).cloned().collect();
        v.sort_by(|a, b| a.time.cmp(&b.time));
        v
    }

    pub fn has_events(&self, date: &str) -> bool {
        self.data.events.iter().any(|e| e.date == date)
    }

    /// The contact that has this number, among all its numbers
    pub fn contact(&self, number: &str) -> Option<&Contact> {
        self.data.contacts.iter().find(|c| c.has(number))
    }

    fn next_event_id(&self) -> i64 {
        self.data.events.iter().map(|e| e.id).max().unwrap_or(0) + 1
    }

    fn from_ics(e: &crate::ics::IcsEvent, id: i64, cal: &str, remind: i32) -> Event {
        Event {
            id,
            remind,
            uid: e.uid.clone(),
            cal: cal.into(),
            all_day: e.all_day,
            end: e.end.clone(),
            place: e.place.clone(),
            ..Event::new(&e.date, &e.time, &e.title)
        }
    }

    /// Events of an .ics file into the phone's own calendar. One already
    /// there (same id and start, or same title and start) is not added
    /// again. `remind`: for events with no alarm of their own. How many
    /// were added
    pub fn import_events(&mut self, list: &[crate::ics::IcsEvent], remind: i32) -> usize {
        let mut id = self.next_event_id();
        let mut added = 0;
        for e in list {
            let dup = self.data.events.iter().any(|x| {
                x.cal.is_empty() && x.date == e.date && x.time == e.time && if e.uid.is_empty() { x.title == e.title } else { x.uid == e.uid }
            });
            if dup {
                continue;
            }
            let r = if e.all_day { 0 } else { e.alarm.map(|m| if m == 0 { 0 } else { snap_remind(m) }).unwrap_or(remind) };
            self.data.events.push(Self::from_ics(e, id, "", r));
            id += 1;
            added += 1;
        }
        added
    }

    /// A calendar link's events, in place of what it had (no reminders:
    /// holidays and team calendars should not ring)
    pub fn set_link_events(&mut self, link: &str, list: &[crate::ics::IcsEvent]) {
        self.data.events.retain(|e| e.cal != link);
        let id = self.next_event_id();
        let new: Vec<Event> = list.iter().enumerate().map(|(i, e)| Self::from_ics(e, id + i as i64, link, 0)).collect();
        self.data.events.extend(new);
    }

    /// A new calendar link (its events come with the first refresh)
    pub fn add_link(&mut self, name: &str, host: &str) -> String {
        let n = self.data.cal_links.iter().filter_map(|l| l.id.strip_prefix('l')?.parse::<u32>().ok()).max().unwrap_or(0) + 1;
        let id = format!("l{n}");
        self.data.cal_links.push(CalLink { id: id.clone(), name: name.into(), host: host.into(), ..Default::default() });
        id
    }

    /// A calendar link and all its events
    pub fn remove_link(&mut self, id: &str) -> bool {
        let n = self.data.cal_links.len();
        self.data.cal_links.retain(|l| l.id != id);
        self.data.events.retain(|e| e.cal != id);
        self.data.cal_links.len() != n
    }

    pub fn contact_name(&self, number: &str) -> Option<String> {
        self.contact(number).map(|c| c.name.clone())
    }

    pub fn add_contact(&mut self, name: &str, number: &str) {
        if let Some(c) = self.data.contacts.iter_mut().find(|c| c.has(number)) {
            c.name = name.to_string();
            return;
        }
        self.data.contacts.push(Contact::new(name, vec![PhoneNumber::new(number, "mobile")]));
        self.data.contacts.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    }

    /// Edit the contact that has the `old` number (or add one when there is
    /// none). Empty numbers and repeats are dropped; a number that belonged
    /// to another contact moves here, and a contact left with no number goes.
    /// Gives the names of the contacts that went, to tell the person
    pub fn save_contact(&mut self, old: &str, name: &str, numbers: &[PhoneNumber]) -> Vec<String> {
        let mut list: Vec<PhoneNumber> = Vec::new();
        for n in numbers {
            let num = n.number.trim();
            if !num.is_empty() && !list.iter().any(|x| same_number(&x.number, num)) {
                list.push(PhoneNumber::new(num, &n.label));
            }
        }
        if list.is_empty() {
            return Vec::new();
        }
        let at = if old.is_empty() { None } else { self.data.contacts.iter().position(|c| c.has(old)) };
        let at = match at {
            Some(i) => {
                let c = &mut self.data.contacts[i];
                c.name = name.to_string();
                c.numbers = list.clone();
                i
            }
            None => {
                self.data.contacts.push(Contact::new(name, list.clone()));
                self.data.contacts.len() - 1
            }
        };
        for (i, c) in self.data.contacts.iter_mut().enumerate() {
            if i != at {
                c.numbers.retain(|n| !list.iter().any(|x| same_number(&x.number, &n.number)));
            }
        }
        let gone = self.data.contacts.iter().filter(|c| c.numbers.is_empty()).map(|c| c.name.clone()).collect();
        self.data.contacts.retain(|c| !c.numbers.is_empty());
        self.data.contacts.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        gone
    }

    /// Contacts from a file. Nothing here is changed or lost: a number that
    /// is already saved stays with its contact, and the new numbers of the
    /// same person are added to it
    pub fn import_contacts(&mut self, cards: &[crate::vcard::Card], prefix: &str) -> Imported {
        let mut done = Imported::default();
        // number to contact: thousands of them are compared at once
        let mut at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for (i, c) in self.data.contacts.iter().enumerate() {
            for n in &c.numbers {
                at.entry(number_key(&n.number)).or_insert(i);
            }
        }
        // one person is often there twice, with the country and without: the
        // number that has it tells the country of the other
        let mut whole: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        for n in self.data.contacts.iter().flat_map(|c| &c.numbers).chain(cards.iter().flat_map(|c| &c.numbers)) {
            if n.number.starts_with('+') {
                if let Some(t) = crate::vcard::tail(&n.number) {
                    whole.entry(t).or_insert_with(|| n.number.clone());
                }
            }
        }
        let before = self.data.contacts.len();
        let mut grown = std::collections::HashSet::new();
        for card in cards {
            let mut new: Vec<PhoneNumber> = Vec::new();
            let mut keys: Vec<String> = Vec::new();
            let mut owner = None;
            for n in &card.numbers {
                let twin = if n.number.starts_with('+') { None } else { crate::vcard::tail(&n.number).and_then(|t| whole.get(&t)) };
                let full = twin.cloned().unwrap_or_else(|| crate::vcard::with_country(prefix, &n.number));
                let key = number_key(&full);
                if let Some(i) = at.get(&key) {
                    owner = owner.or(Some(*i));
                } else if !key.is_empty() && !keys.contains(&key) {
                    keys.push(key);
                    new.push(PhoneNumber::new(&full, &n.label));
                }
            }
            let i = match owner {
                Some(i) if new.is_empty() => {
                    if i < before {
                        done.known += 1;
                    }
                    continue;
                }
                Some(i) => {
                    self.data.contacts[i].numbers.extend(new);
                    if i < before {
                        grown.insert(i);
                    }
                    i
                }
                None if new.is_empty() => continue,
                None => {
                    self.data.contacts.push(Contact::new(&card.name, new));
                    done.added += 1;
                    self.data.contacts.len() - 1
                }
            };
            at.extend(keys.into_iter().map(|k| (k, i)));
        }
        done.updated = grown.len();
        self.data.contacts.sort_by_cached_key(|c| c.name.to_lowercase());
        done
    }

    /// Removes the whole contact that has this number
    pub fn remove_contact(&mut self, number: &str) {
        self.data.contacts.retain(|c| !c.has(number));
    }

    pub fn toggle_favorite(&mut self, number: &str) -> bool {
        match self.data.contacts.iter_mut().find(|c| c.has(number)) {
            Some(c) => {
                c.favorite = !c.favorite;
                c.favorite
            }
            None => false,
        }
    }

    pub fn is_blocked(&self, number: &str) -> bool {
        self.data.blocked.iter().any(|b| same_number(b, number))
    }

    pub fn block(&mut self, number: &str) {
        if !number.trim().is_empty() && !self.is_blocked(number) {
            self.data.blocked.push(number.trim().to_string());
        }
    }

    pub fn unblock(&mut self, number: &str) {
        self.data.blocked.retain(|b| !same_number(b, number));
    }

    /// Deletes a whole conversation
    pub fn remove_thread(&mut self, number: &str) {
        self.data.messages.retain(|m| !same_number(&m.number, number));
    }

    /// Marks a conversation read, or unread: unread puts back only its
    /// newest received message, so the badge says 1, not the whole history
    pub fn set_thread_read(&mut self, number: &str, read: bool) {
        if read {
            for m in self.data.messages.iter_mut().filter(|m| same_number(&m.number, number)) {
                m.read = true;
            }
        } else if let Some(m) = self
            .data
            .messages
            .iter_mut()
            .filter(|m| same_number(&m.number, number) && !m.outgoing)
            .max_by_key(|m| m.ts)
        {
            m.read = false;
        }
    }

    /// Deletes these messages (multi-select in a conversation)
    pub fn remove_messages(&mut self, gone: &[Message]) {
        self.data.messages.retain(|m| !gone.contains(m));
    }

    pub fn log_call(&mut self, number: &str, ts: i64, dir: &str, secs: i64) {
        self.data.calls.insert(0, CallLog { number: number.into(), ts, dir: dir.into(), secs });
        self.data.calls.truncate(200);
    }

    /// Aggiunge un messaggio se non c'è già (lo stesso SMS può essere letto due volte dal modem)
    pub fn add_message(&mut self, m: Message) -> bool {
        let dup = self.data.messages.iter().any(|x| x.ts == m.ts && x.text == m.text && same_number(&x.number, &m.number));
        if !dup {
            self.data.messages.push(m);
        }
        !dup
    }

    /// Conversazioni: (numero, ultimo messaggio, non letti), dalla più recente
    pub fn threads(&self) -> Vec<(String, Message, usize)> {
        let mut out: Vec<(String, Message, usize)> = Vec::new();
        for m in &self.data.messages {
            match out.iter_mut().find(|(n, _, _)| same_number(n, &m.number)) {
                Some(t) => {
                    if m.ts >= t.1.ts {
                        t.1 = m.clone();
                    }
                    if !m.outgoing && !m.read {
                        t.2 += 1;
                    }
                }
                None => out.push((m.number.clone(), m.clone(), usize::from(!m.outgoing && !m.read))),
            }
        }
        out.retain(|(n, _, _)| !self.is_blocked(n));
        out.sort_by(|a, b| b.1.ts.cmp(&a.1.ts));
        out
    }

    pub fn conversation(&mut self, number: &str) -> Vec<Message> {
        for m in self.data.messages.iter_mut().filter(|m| same_number(&m.number, number)) {
            m.read = true;
        }
        let mut v: Vec<Message> = self.data.messages.iter().filter(|m| same_number(&m.number, number)).cloned().collect();
        v.sort_by_key(|m| m.ts);
        v
    }

    pub fn toggle_bookmark(&mut self, title: &str, url: &str) -> bool {
        if let Some(i) = self.data.bookmarks.iter().position(|b| b.url == url) {
            self.data.bookmarks.remove(i);
            false
        } else {
            self.data.bookmarks.insert(0, Bookmark { title: title.into(), url: url.into() });
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sms(number: &str, text: &str, ts: i64, outgoing: bool) -> Message {
        Message { number: number.into(), text: text.into(), ts, outgoing, read: outgoing, ..Default::default() }
    }

    #[test]
    fn block_unblock() {
        let mut s = Store::memory(Data::default());
        assert!(!s.is_blocked("+39 333 1234567"));
        s.block("+39 333 1234567");
        s.block("3331234567");
        s.block("  ");
        assert_eq!(s.data.blocked.len(), 1);
        assert!(s.is_blocked("333 123 4567"));
        assert!(!s.is_blocked("3339999999"));
        s.add_message(sms("3331234567", "spam", 1, false));
        s.add_message(sms("3339999999", "hi", 2, false));
        assert_eq!(s.threads().len(), 1);
        s.unblock("00393331234567");
        assert!(s.data.blocked.is_empty());
        assert_eq!(s.threads().len(), 2);
    }

    #[test]
    fn thread_read_unread() {
        let mut s = Store::memory(Data::default());
        s.add_message(sms("+391", "a", 1, false));
        s.add_message(sms("+391", "b", 2, false));
        s.add_message(sms("+391", "me", 3, true));
        s.add_message(sms("+392", "x", 4, false));
        s.set_thread_read("+391", true);
        assert_eq!(s.threads().iter().find(|t| t.0 == "+391").unwrap().2, 0);
        // unread: only the newest received one comes back
        s.set_thread_read("+391", false);
        assert_eq!(s.threads().iter().find(|t| t.0 == "+391").unwrap().2, 1);
        assert!(!s.data.messages.iter().find(|m| m.text == "b").unwrap().read);
        // the other conversation is not touched
        assert_eq!(s.threads().iter().find(|t| t.0 == "+392").unwrap().2, 1);
    }

    #[test]
    fn remove_some_messages() {
        let mut s = Store::memory(Data::default());
        s.add_message(sms("+391", "a", 1, false));
        s.add_message(sms("+391", "b", 2, true));
        s.add_message(sms("+391", "c", 3, false));
        let gone: Vec<Message> = s.data.messages.iter().filter(|m| m.text != "b").cloned().collect();
        s.remove_messages(&gone);
        assert_eq!(s.data.messages.len(), 1);
        assert_eq!(s.data.messages[0].text, "b");
    }

    #[test]
    fn checklist_notes() {
        let mut s = Store::memory(Data::default());
        let id = s.new_checklist(1);
        s.check_add(id, "Milk", 2);
        s.check_add(id, "  ", 2);
        s.check_add(id, "Bread", 3);
        assert_eq!(s.note(id).unwrap().items.len(), 2);
        s.check_toggle(id, 0, 4);
        assert!(s.note(id).unwrap().items[0].done);
        s.check_edit(id, 1, "Rye bread", 5);
        assert_eq!(s.note(id).unwrap().items[1].text, "Rye bread");
        s.check_remove(id, 0, 6);
        assert_eq!(s.note(id).unwrap().items.len(), 1);
        // old files: no checklist fields
        let d: Data = serde_json::from_str(r#"{"notes":[{"id":1,"title":"a","body":"b","pinned":false,"updated":1}]}"#).unwrap();
        assert!(!d.notes[0].checklist && d.notes[0].items.is_empty());
    }

    #[test]
    fn contacts_edit_favorite_remove() {
        let mut s = Store::memory(Data::default());
        s.add_contact("Bea", "+39 333 1");
        s.add_contact("Ada", "+39 333 2");
        assert_eq!(s.data.contacts[0].name, "Ada");
        s.save_contact("+39 333 1", "Beatrice", &[PhoneNumber::new("+39 333 9", "mobile")]);
        assert_eq!(s.contact_name("+39 333 9").as_deref(), Some("Beatrice"));
        assert!(s.toggle_favorite("+39 333 9"));
        s.save_contact("", "Carlo", &[PhoneNumber::new("+39 333 7", "work")]);
        assert_eq!(s.data.contacts.len(), 3);
        s.remove_contact("+39 333 2");
        assert_eq!(s.data.contacts.len(), 2);
        let old: Data = serde_json::from_str(r#"{"contacts":[{"name":"a","number":"1"}]}"#).unwrap();
        assert!(!old.contacts[0].favorite);
    }

    #[test]
    fn import_adds_without_losing() {
        use crate::vcard::Card;
        let mut s = Store::memory(Data::default());
        s.save_contact("", "Mum", &[PhoneNumber::new("+15552100001", "mobile")]);
        let card = |name: &str, n: &[&str]| Card { name: name.into(), numbers: n.iter().map(|x| PhoneNumber::new(x, "mobile")).collect() };
        let file = [
            card("Mother", &["(555) 210-0001", "5552100002"]),
            card("bob", &["5552100003", "+1 555 210 0003"]),
            card("Bob again", &["15552100003"]),
            card("Al", &["+393331234567"]),
        ];
        let d = s.import_contacts(&file, "+1");
        assert_eq!(d, Imported { added: 2, updated: 1, known: 0 });
        // her name here stays, the second number comes in
        let mum = s.contact("+15552100002").unwrap();
        assert_eq!((mum.name.as_str(), mum.numbers.len()), ("Mum", 2));
        assert_eq!(s.contact("5552100003").unwrap().numbers.len(), 1);
        assert_eq!(s.data.contacts.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Al", "bob", "Mum"]);
        // the same file again changes nothing
        let saved = s.data.contacts.clone();
        assert_eq!(s.import_contacts(&file, "+1"), Imported { added: 0, updated: 0, known: 4 });
        assert_eq!(s.data.contacts, saved);
        // the same number without its country, or with a 0 in front
        s.save_contact("", "Ravi", &[PhoneNumber::new("+919812345678", "mobile")]);
        assert_eq!(s.import_contacts(&[card("Ravi", &["09812345678", "9812345678"])], "+1"), Imported { added: 0, updated: 0, known: 1 });
    }

    #[test]
    fn contact_with_many_numbers() {
        let mut s = Store::memory(Data::default());
        let nums = [
            PhoneNumber::new("+39 333 1", "mobile"),
            PhoneNumber::new("  ", "home"),
            PhoneNumber::new("02 555 1", "work"),
            PhoneNumber::new("+39 333 1", "other"),
        ];
        s.save_contact("", "Ada", &nums);
        // the empty one and the repeat are dropped, the order is kept
        assert_eq!(s.data.contacts.len(), 1);
        assert_eq!(s.data.contacts[0].numbers, vec![PhoneNumber::new("+39 333 1", "mobile"), PhoneNumber::new("02 555 1", "work")]);
        // any of its numbers finds it
        assert_eq!(s.contact_name("025551").as_deref(), Some("Ada"));
        assert_eq!(s.contact("+39 333 1").map(|c| c.first()), Some("+39 333 1"));
        // edited through its second number: the first one can go
        s.save_contact("02 555 1", "Ada L.", &[PhoneNumber::new("02 555 1", "work"), PhoneNumber::new("+39 333 3", "home")]);
        assert_eq!(s.contact_name("+39 333 3").as_deref(), Some("Ada L."));
        assert!(s.contact_name("+39 333 1").is_none());
        // a number taken from another contact moves; that contact keeps its other numbers
        assert!(s.save_contact("", "Bea", &[PhoneNumber::new("+39 333 3", "mobile")]).is_empty());
        assert_eq!(s.contact_name("+39 333 3").as_deref(), Some("Bea"));
        assert_eq!(s.contact("02 555 1").map(|c| c.numbers.len()), Some(1));
        // ...and one left with no number is gone
        assert_eq!(s.save_contact("", "Carlo", &[PhoneNumber::new("02 555 1", "work")]), vec!["Ada L.".to_string()]);
        assert_eq!(s.data.contacts.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["Bea", "Carlo"]);
        // nothing to save without a number
        s.save_contact("", "Nobody", &[PhoneNumber::new("", "mobile")]);
        assert_eq!(s.data.contacts.len(), 2);
        // removing through any number removes the whole contact
        s.save_contact("02 555 1", "Carlo", &[PhoneNumber::new("02 555 1", "work"), PhoneNumber::new("+1 555 0100", "x")]);
        assert_eq!(s.contact("+1 555 0100").map(|c| c.numbers[1].label.as_str()), Some("other"));
        s.remove_contact("+1 555 0100");
        assert!(s.contact_name("02 555 1").is_none());
    }

    #[test]
    fn contacts_file_old_and_new() {
        // 0.6.41: one number per contact
        let old: Data = serde_json::from_str(r#"{"contacts":[{"name":"a","number":"+39 1","favorite":true}]}"#).unwrap();
        assert_eq!(old.contacts[0].numbers, vec![PhoneNumber::new("+39 1", "mobile")]);
        assert!(old.contacts[0].favorite);
        // written back with the list, and read again the same
        let text = serde_json::to_string(&old).unwrap();
        assert!(text.contains(r#""numbers":[{"number":"+39 1","label":"mobile"}]"#));
        let again: Data = serde_json::from_str(&text).unwrap();
        assert_eq!(again.contacts, old.contacts);
        // a new file still reads on 0.6.42 and before: `number` is the first one
        #[derive(Deserialize)]
        struct OldContact {
            name: String,
            number: String,
            #[serde(default)]
            favorite: bool,
        }
        #[derive(Deserialize)]
        struct OldData {
            #[serde(default)]
            contacts: Vec<OldContact>,
        }
        let mut s = Store::memory(Data::default());
        s.save_contact("", "Ada", &[PhoneNumber::new("02 555 1", "work"), PhoneNumber::new("+39 333 1", "mobile")]);
        s.add_contact("Bea", "+39 333 2");
        s.toggle_favorite("+39 333 2");
        let text = serde_json::to_string(&s.data).unwrap();
        let back: OldData = serde_json::from_str(&text).unwrap();
        let got: Vec<(&str, &str, bool)> = back.contacts.iter().map(|c| (c.name.as_str(), c.number.as_str(), c.favorite)).collect();
        assert_eq!(got, vec![("Ada", "02 555 1", false), ("Bea", "+39 333 2", true)]);
    }

    #[test]
    fn notes_roundtrip_and_order() {
        let mut s = Store::memory(Data::default());
        let a = s.upsert_note(-1, "Spesa", "Latte", 1);
        let b = s.upsert_note(-1, "Idee", "Gesture", 2);
        assert_eq!((a, b), (1, 2));
        s.toggle_pin(a);
        let v = s.sorted_notes(false);
        assert_eq!(v[0].id, a, "le fissate vanno in cima");
        s.upsert_note(b, "Idee OS", "Gesture", 3);
        assert_eq!(s.data.notes.iter().find(|n| n.id == b).unwrap().title, "Idee OS");
        s.remove_note(a);
        assert_eq!(s.sorted_notes(true).len(), 0);
    }

    #[test]
    fn notes_kept_as_typed() {
        let mut s = Store::memory(Data::default());
        // opened and left with nothing written: no note
        assert_eq!(s.draft_note(-1, "", "", 1), -1);
        assert_eq!(s.draft_note(-1, " ", "\n", 1), -1);
        assert!(s.data.notes.is_empty());
        // the first letter makes it, the next ones stay in it
        let a = s.draft_note(-1, "", "M", 2);
        assert!(a > 0);
        assert_eq!(s.draft_note(a, "", "Milk", 3), a);
        assert_eq!((s.data.notes.len(), s.note(a).unwrap().body.as_str(), s.note(a).unwrap().title.as_str()), (1, "Milk", "Untitled"));
        assert_eq!(s.draft_note(a, "Shopping", "Milk", 4), a);
        assert_eq!(s.note(a).unwrap().title, "Shopping");
        // all erased: not in the list, still the same pinned note when
        // something is written again
        s.toggle_pin(a);
        assert_eq!(s.draft_note(a, "", "", 5), a);
        assert!(s.sorted_notes(false).is_empty());
        assert_eq!(s.draft_note(a, "", "Bread", 6), a);
        assert!(s.sorted_notes(true).iter().any(|n| n.id == a && n.body == "Bread"));
        // left erased: gone once another note is started
        s.draft_note(a, "", "", 7);
        let b = s.draft_note(-1, "B", "", 8);
        assert_eq!(s.data.notes.iter().map(|n| n.id).collect::<Vec<_>>(), vec![b]);
        // an empty checklist is not a blank note: it is on the screen
        let c = s.new_checklist(9);
        assert!(s.sorted_notes(false).iter().any(|n| n.id == c));
    }

    #[test]
    fn events_edit_delete_upcoming() {
        let mut s = Store::memory(Data::default());
        let a = s.add_event("2026-12-03", "09:00", "A");
        let b = s.add_event_full("2026-12-02", "18:00", "B", 120);
        assert_ne!(a, b);
        assert!(s.update_event(a, "10:00", "A2", 60));
        let up = s.upcoming("2026-12-01", 5);
        assert_eq!(up[0].title, "B");
        assert_eq!(up[1].time, "10:00");
        assert!(s.delete_event(b));
        assert_eq!(s.data.events.len(), 1);
    }

    #[test]
    fn ics_import_once_and_links_replace() {
        use crate::ics::IcsEvent;
        let ev = |uid: &str, date: &str, time: &str, title: &str| IcsEvent { uid: uid.into(), date: date.into(), time: time.into(), title: title.into(), ..Default::default() };
        let mut s = Store::memory(Data::default());
        s.add_event("2026-12-01", "09:00", "Mine");
        let list = vec![ev("a", "2026-12-02", "10:00", "A"), IcsEvent { alarm: Some(15), ..ev("b", "2026-12-03", "11:00", "B") }, IcsEvent { all_day: true, ..ev("c", "2026-12-04", "", "C") }];
        assert_eq!(s.import_events(&list, 60), 3);
        assert_eq!(s.import_events(&list, 60), 0, "the same file twice adds nothing");
        let by = |s: &Store, t: &str| s.data.events.iter().find(|e| e.title == t).unwrap().clone();
        assert_eq!(by(&s, "A").remind, 60);
        assert_eq!(by(&s, "B").remind, 30);
        assert_eq!(by(&s, "C").remind, 0);
        assert!(by(&s, "C").all_day);
        let ids: std::collections::HashSet<i64> = s.data.events.iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), 4, "every event its own id");

        let l = s.add_link("Holidays", "example.com");
        assert_eq!(l, "l1");
        s.set_link_events(&l, &[ev("h1", "2026-12-25", "", "Christmas"), ev("h2", "2026-12-26", "", "Boxing Day")]);
        assert_eq!(s.data.events.iter().filter(|e| e.cal == l).count(), 2);
        s.set_link_events(&l, &[ev("h1", "2026-12-25", "", "Christmas")]);
        assert_eq!(s.data.events.iter().filter(|e| e.cal == l).count(), 1, "a refresh replaces");
        assert!(s.data.events.iter().filter(|e| e.cal == l).all(|e| e.remind == 0));
        assert_eq!(s.add_link("Team", "x.org"), "l2");
        assert!(s.remove_link(&l));
        assert!(s.data.events.iter().all(|e| e.cal != l));
        assert_eq!(s.data.events.len(), 4);
        let json = serde_json::to_string(&s.data.events[0]).unwrap();
        assert!(!json.contains("uid"), "own events stay as they were written: {json}");
    }

    #[test]
    fn events_sorted_by_time() {
        let mut s = Store::memory(Data::default());
        s.add_event("2026-11-25", "23:00", "Review");
        s.add_event("2026-11-25", "18:00", "Spesa");
        let v = s.events_on("2026-11-25");
        assert_eq!(v[0].title, "Spesa");
        assert!(s.has_events("2026-11-25"));
        assert!(!s.has_events("2026-11-26"));
    }

    #[test]
    fn numbers_and_threads() {
        assert!(same_number("+39 333 123 4567", "3331234567"));
        assert!(same_number("0039 333 1234567", "333-1234567"));
        assert!(!same_number("3331234567", "3331234568"));
        let mut s = Store::memory(Data::default());
        s.add_contact("Marco", "+39 333 1234567");
        assert_eq!(s.contact_name("3331234567").as_deref(), Some("Marco"));
        let m = |n: &str, t: &str, ts, o| Message { number: n.into(), text: t.into(), ts, outgoing: o, read: false, ..Default::default() };
        assert!(s.add_message(m("3331234567", "Ciao", 10, false)));
        assert!(!s.add_message(m("+393331234567", "Ciao", 10, false)), "duplicato");
        s.add_message(m("+393331234567", "Ehi", 20, true));
        s.add_message(m("3489999999", "Pacco in consegna", 15, false));
        let t = s.threads();
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].1.text, "Ehi");
        assert_eq!(t[0].2, 1, "un non letto");
        assert_eq!(s.conversation("3331234567").len(), 2);
        assert_eq!(s.threads()[0].2, 0, "letti dopo l'apertura");
    }

    #[test]
    fn old_data_file_still_loads() {
        let d: Data = serde_json::from_str(r#"{"notes":[],"events":[]}"#).unwrap();
        assert!(d.contacts.is_empty());
        assert_eq!(d.dock.len(), 4, "dock predefinito");
    }

    #[test]
    fn reorder() {
        let mut v: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        move_item(&mut v, 0, 2);
        assert_eq!(v, ["b", "c", "a", "d"]);
        move_item(&mut v, 3, 0);
        assert_eq!(v, ["d", "b", "c", "a"]);
        move_item(&mut v, 9, 0);
        assert_eq!(v.len(), 4);
    }

    #[test]
    fn save_and_reload() {
        let dir = std::env::temp_dir().join(format!("cheip-test-{}", std::process::id()));
        let mut s = Store::open(dir.clone());
        s.upsert_note(-1, "Prova", "Corpo", 5);
        s.save();
        let r = Store::open(dir.clone());
        assert_eq!(r.data.notes.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
