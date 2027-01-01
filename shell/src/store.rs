//! Note ed eventi salvati in JSON nella cartella dati dell'utente.

use crate::caldav::RemoteCal;
use crate::ics::IcsEvent;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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
    /// The calendar link (`CalLink::id`, read only) or the account's
    /// calendar (`AccountCal::id`) it comes from, replaced at every
    /// refresh. Empty: the phone's own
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
    /// Account calendars: the address of its resource on the server
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub href: String,
    /// Account calendars: one of a series (read only on the phone)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub repeats: bool,
    /// Account calendars: ends on another day (read only on the phone)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multi_day: bool,
}

fn default_remind() -> i32 {
    30
}

impl Event {
    pub fn new(date: &str, time: &str, title: &str) -> Self {
        Event { date: date.into(), time: time.into(), title: title.into(), id: 0, remind: 30, reminded: false, uid: String::new(), cal: String::new(), all_day: false, end: String::new(), place: String::new(), href: String::new(), repeats: false, multi_day: false }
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

/// An account on a server. The password is in the vault only
/// (`accounts::pass`)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Account {
    /// "a1", "a2"...: never given twice
    pub id: String,
    /// "caldav"
    pub kind: String,
    pub label: String,
    pub user: String,
    /// The address typed by the user, or the provider's
    pub server: String,
    /// Found on the server
    pub principal: String,
    pub home: String,
    /// What it is used for
    pub cal: bool,
    pub contacts: bool,
    /// Last good sync (Unix seconds), 0 never
    pub last_sync: i64,
    /// What went wrong the last time, empty when it worked
    pub error: String,
}

/// A calendar of an account
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct AccountCal {
    /// "a1/c1"...: never given twice
    pub id: String,
    pub account: String,
    /// Absolute URL
    pub href: String,
    pub name: String,
    /// `#RRGGBB`, or empty
    pub color: String,
    /// Where the last sync got to (`caldav::SyncOut`), not what the server
    /// says now. Good only together with the calendar's `calcache` file
    pub ctag: String,
    pub sync_token: String,
    pub writable: bool,
    #[serde(default = "yes")]
    pub shown: bool,
    /// The day (YYYY-MM-DD) of the last complete look at the whole window
    pub last_daily: String,
    /// Since when (Unix seconds) it is not in the server's list, though
    /// changes wait for it: they are held, and given up only if a later list
    /// lacks it too. 0: it is there
    #[serde(skip_serializing_if = "there")]
    pub missing_since: i64,
    /// The phone's zone when its events were last worked out. Empty: they
    /// must be worked out again from its file
    pub zone: String,
}

fn yes() -> bool {
    true
}

fn there(missing_since: &i64) -> bool {
    *missing_since == 0
}

impl AccountCal {
    /// The next sync asks for everything again. Needed whenever the
    /// calendar's `calcache` file is gone
    pub fn forget_sync(&mut self) {
        self.ctag.clear();
        self.sync_token.clear();
        self.last_daily.clear();
    }
}

/// A change made on the phone that the server does not have yet. One per
/// resource of a calendar at most (`Store::queue`)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Pending {
    /// Given by `Store::queue`: a new one each time the item changes
    pub seq: i64,
    /// `AccountCal::id`
    pub cal: String,
    /// Absolute URL
    pub href: String,
    /// "put" or "delete"
    pub op: String,
    pub uid: String,
    /// The version the change was made on
    pub etag_seen: String,
    pub body: String,
    /// For the messages to the user
    pub title: String,
    /// Not on the server yet, as far as we know (see `tried`)
    pub is_new: bool,
    /// Sent at least once (`Store::pending_tried`): the answer may have
    /// been lost, so the server may have it
    pub tried: bool,
    /// What was sent for this resource without an answer so far: the
    /// `calsync::ident` of each text and what the user sees of it, "delete"
    /// for a delete. If the server has one of these, the change there was
    /// our own
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sent: Vec<String>,
    /// The version of the event the change was made on, as the phone had
    /// it (`calsync::ident`). Empty: the server never had it
    pub base: String,
    /// The phone's own event, moved into the calendar: not lost with it as
    /// long as the server does not have it
    pub own: bool,
    /// The user was told that the server does not take it
    pub told: bool,
    /// A delete that is one half of a move: held back until the copy is
    /// on the server
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved: Option<Box<Move>>,
}

/// What went with an account
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Removed {
    /// The calendars whose files must go
    pub cals: Vec<String>,
    /// Events on their way into the account that are back where they were
    pub back: Vec<Event>,
}

/// Where an event was moved to, and what brings it back
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Move {
    /// The copy: `Pending::cal` and `Pending::href` of its put
    pub cal: String,
    pub href: String,
    /// The event before the move
    pub event: Event,
    /// and the change to it that was still waiting then
    #[serde(default)]
    pub change: Option<Pending>,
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

/// A starred radio station: enough to list and play it without the
/// stations' directory
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct RadioStation {
    pub name: String,
    #[serde(default)]
    pub sub: String,
    pub url: String,
    #[serde(default)]
    pub logo: String,
}

#[derive(Serialize, Deserialize, Default, Debug)]
pub struct Data {
    #[serde(default)]
    pub radio_favorites: Vec<RadioStation>,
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
    /// Accounts on a server, their calendars and the changes to send
    #[serde(default)]
    pub accounts: Vec<Account>,
    #[serde(default)]
    pub account_cals: Vec<AccountCal>,
    #[serde(default)]
    pub pending: Vec<Pending>,
    /// The last numbers given. Kept, so that none is given twice: an answer
    /// still on its way must not land on a newer account, calendar or change
    #[serde(default)]
    pub last_account: i64,
    #[serde(default)]
    pub last_account_cal: i64,
    #[serde(default)]
    pub last_pending: i64,
    /// So that a reminder or an open sheet never means another event
    #[serde(default)]
    pub last_event: i64,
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

impl Data {
    /// The Calendar's data: events, links and unsent changes go. Accounts
    /// go too, or (they belong to Settings) stay, and then their calendars
    /// come again from nothing. The numbers given so far are kept. The
    /// secrets and files: `controller::wipe_calendar`
    pub fn wipe_calendar(&mut self, accounts: bool) {
        self.events.clear();
        self.cal_links.clear();
        self.pending.clear();
        if accounts {
            self.accounts.clear();
            self.account_cals.clear();
        }
        for c in &mut self.account_cals {
            c.forget_sync();
            c.missing_since = 0;
        }
        for a in &mut self.accounts {
            a.last_sync = 0;
        }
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

/// The same number, however it is written: with spaces, with the country code
/// (+90 532..., 0090 532...) or as it is dialled at home (0532..., 532...).
/// A sender with letters (a bank, the operator) is compared by its name
pub fn same_number(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    if [a, b].iter().any(|s| s.chars().any(char::is_alphabetic)) {
        return a.to_lowercase() == b.to_lowercase();
    }
    // the digits, and whether they begin with a country code
    let parse = |s: &str| {
        let d: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
        if let Some(r) = d.strip_prefix("00") {
            return (r.to_string(), true);
        }
        // Italy's code also comes without the +
        let code = s.starts_with('+') || (d.starts_with("39") && d.len() >= 11);
        (d, code)
    };
    // without the 0 dialled before it at home; short codes stay as they are
    let home = |d: &str| d.strip_prefix('0').filter(|r| r.len() >= 7).unwrap_or(d).to_string();
    let ((x, xc), (y, yc)) = (parse(a), parse(b));
    if x.is_empty() || y.is_empty() {
        return false;
    }
    match (xc, yc) {
        (true, true) => x == y,
        (false, false) => home(&x) == home(&y),
        _ => {
            let (full, short) = if xc { (&x, home(&y)) } else { (&y, home(&x)) };
            // a country code has one to three digits
            short.len() >= 7 && full.strip_suffix(short.as_str()).is_some_and(|c| (1..=3).contains(&c.len()))
        }
    }
}

pub struct Store {
    path: Option<PathBuf>,
    pub data: Data,
    /// how often it was saved
    #[cfg(test)]
    pub saves: std::cell::Cell<usize>,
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
        let mut st = Store {
            path: Some(path),
            data,
            #[cfg(test)]
            saves: Default::default(),
        };
        st.ensure_ids();
        // an older version in between drops the accounts it does not know,
        // but keeps their events
        let d = &mut st.data;
        d.events.retain(|e| e.cal.is_empty() || d.cal_links.iter().any(|l| l.id == e.cal) || d.account_cals.iter().any(|c| c.id == e.cal));
        st
    }

    /// Events without an id (older files) get one
    pub fn ensure_ids(&mut self) {
        let mut last = self.data.events.iter().map(|e| e.id).max().unwrap_or(0).max(self.data.last_event);
        for e in self.data.events.iter_mut().filter(|e| e.id == 0) {
            last += 1;
            e.id = last;
        }
        self.data.last_event = last;
    }

    /// Solo in memoria, per gli screenshot e i test
    pub fn memory(data: Data) -> Self {
        let mut st = Store {
            path: None,
            data,
            #[cfg(test)]
            saves: Default::default(),
        };
        st.ensure_ids();
        st
    }

    pub fn save(&self) {
        #[cfg(test)]
        self.saves.set(self.saves.get() + 1);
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

    /// Stars a station, or takes the star away; the caller saves
    pub fn toggle_radio_favorite(&mut self, s: RadioStation) {
        let list = &mut self.data.radio_favorites;
        match list.iter().position(|x| x.url == s.url && x.name == s.name) {
            Some(i) => {
                list.remove(i);
            }
            None => list.push(s),
        }
    }

    pub fn upsert_note(&mut self, id: i32, title: &str, body: &str, now: i64) -> i32 {
        if let Some(n) = self.data.notes.iter_mut().find(|n| n.id == id) {
            n.title = title.to_string();
            n.body = body.to_string();
            n.updated = now;
            return id;
        }
        let new_id = self.data.notes.iter().map(|n| n.id).max().unwrap_or(0) + 1;
        self.data.notes.push(Note { id: new_id, title: title.to_string(), body: body.to_string(), pinned: false, updated: now, checklist: false, items: vec![] });
        new_id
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
        let mut v: Vec<Note> = self.data.notes.iter().filter(|n| !only_pinned || n.pinned).cloned().collect();
        v.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.updated.cmp(&a.updated)));
        v
    }

    pub fn add_event(&mut self, date: &str, time: &str, title: &str) -> i64 {
        self.add_event_full(date, time, title, 30)
    }

    pub fn add_event_full(&mut self, date: &str, time: &str, title: &str, remind: i32) -> i64 {
        let id = self.new_event_id();
        self.data.events.push(Event { id, remind, ..Event::new(date, time, title) });
        id
    }

    /// Change an event: title, time, reminder (the reminder can come again)
    #[cfg(test)]
    pub fn update_event(&mut self, id: i64, time: &str, title: &str, remind: i32) -> bool {
        let Some(e) = self.data.events.iter_mut().find(|e| e.id == id) else { return false };
        e.time = time.into();
        e.title = title.into();
        e.remind = remind;
        e.reminded = false;
        true
    }

    #[cfg(test)]
    pub fn delete_event(&mut self, id: i64) -> bool {
        let n = self.data.events.len();
        self.data.events.retain(|e| e.id != id);
        self.data.events.len() != n
    }

    /// The events to draw: all but those of hidden calendars
    fn drawn(&self) -> impl Iterator<Item = &Event> {
        let hidden = crate::calview::hidden(&self.data.account_cals);
        self.data.events.iter().filter(move |e| !hidden.contains(e.cal.as_str()))
    }

    /// The next events from this date on (date, time order)
    pub fn upcoming(&self, from: &str, n: usize) -> Vec<Event> {
        // only the first few are kept on the way: accounts bring thousands
        let mut v: Vec<&Event> = Vec::with_capacity(n + 1);
        for e in self.drawn().filter(|e| e.date.as_str() >= from) {
            let after = |x: &&Event| (x.date.as_str(), x.time.as_str()) <= (e.date.as_str(), e.time.as_str());
            v.insert(v.partition_point(after), e);
            v.truncate(n);
        }
        v.into_iter().cloned().collect()
    }

    pub fn events_on(&self, date: &str) -> Vec<Event> {
        let mut v: Vec<Event> = self.drawn().filter(|e| e.date == date).cloned().collect();
        v.sort_by(|a, b| a.time.cmp(&b.time));
        v
    }

    /// The days (1 to 31) of a month ("YYYY-MM-") with something on
    pub fn days_with_events(&self, month: &str) -> [bool; 32] {
        let mut days = [false; 32];
        for e in self.drawn() {
            if let Some(on) = e.date.strip_prefix(month).and_then(|d| d.parse::<usize>().ok()).and_then(|d| days.get_mut(d)) {
                *on = true;
            }
        }
        days
    }

    /// The contact that has this number, among all its numbers
    pub fn contact(&self, number: &str) -> Option<&Contact> {
        self.data.contacts.iter().find(|c| c.has(number))
    }

    /// An id for a new event, never given before
    fn new_event_id(&mut self) -> i64 {
        self.data.last_event += 1;
        self.data.last_event
    }

    fn from_ics(e: &IcsEvent, id: i64, cal: &str, remind: i32) -> Event {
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
    pub fn import_events(&mut self, list: &[IcsEvent], remind: i32) -> usize {
        let mut added = 0;
        for e in list {
            let dup = self.data.events.iter().any(|x| {
                x.cal.is_empty() && x.date == e.date && x.time == e.time && if e.uid.is_empty() { x.title == e.title } else { x.uid == e.uid }
            });
            if dup {
                continue;
            }
            let r = if e.all_day { 0 } else { e.alarm.map(|m| if m == 0 { 0 } else { snap_remind(m) }).unwrap_or(remind) };
            let id = self.new_event_id();
            self.data.events.push(Self::from_ics(e, id, "", r));
            added += 1;
        }
        added
    }

    /// A calendar link's events, in place of what it had (no reminders:
    /// holidays and team calendars should not ring)
    pub fn set_link_events(&mut self, link: &str, list: &[IcsEvent]) {
        self.data.events.retain(|e| e.cal != link);
        let new: Vec<Event> = list.iter().map(|e| Self::from_ics(e, self.new_event_id(), link, 0)).collect();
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

    /// A new account, under an id of its own (`a.id` is not looked at). Its
    /// password goes in the vault next: if `accounts::set_pass` says false,
    /// take the account out again
    pub fn add_account(&mut self, a: Account) -> String {
        let used = self.data.accounts.iter().filter_map(|a| a.id.strip_prefix('a')?.parse().ok()).max().unwrap_or(0);
        self.data.last_account = self.data.last_account.max(used) + 1;
        let id = format!("a{}", self.data.last_account);
        self.data.accounts.push(Account { id: id.clone(), ..a });
        id
    }

    /// An account with its calendars, events and unsent changes. The caller
    /// drops the files of its calendars (`calcache::forget`, in the
    /// background) and the password (`accounts::set_pass`), and tells the
    /// user which events came back
    #[must_use = "the calcache files are the caller's to remove, and the user has to know what came back"]
    pub fn remove_account(&mut self, id: &str) -> Removed {
        self.data.accounts.retain(|a| a.id != id);
        self.drop_account_cals(|c| c.account == id)
    }

    /// Drops these calendars with their events and unsent changes. An
    /// event on its way to one of them from another calendar, or from the
    /// phone, goes back
    fn drop_account_cals(&mut self, gone: impl Fn(&AccountCal) -> bool) -> Removed {
        let ids: Vec<String> = self.data.account_cals.iter().filter(|c| gone(c)).map(|c| c.id.clone()).collect();
        let mut back = Vec::new();
        if !ids.is_empty() {
            let copies: Vec<(String, String)> = self.data.pending.iter().filter(|p| ids.contains(&p.cal) && p.moved.is_none()).map(|p| (p.cal.clone(), p.href.clone())).collect();
            self.data.pending.retain(|p| p.moved.is_none() || !ids.contains(&p.cal));
            for (cal, href) in copies {
                back.extend(self.undo_move(&cal, &href));
            }
            let own: Vec<&Pending> = self.data.pending.iter().filter(|p| p.own && p.is_new && ids.contains(&p.cal)).collect();
            for e in self.data.events.iter_mut().filter(|e| own.iter().any(|p| p.cal == e.cal && p.href == e.href)) {
                e.cal.clear();
                e.href.clear();
                back.push(e.clone());
            }
            self.data.account_cals.retain(|c| !ids.contains(&c.id));
            self.data.events.retain(|e| !ids.contains(&e.cal));
            self.data.pending.retain(|p| !ids.contains(&p.cal));
        }
        Removed { cals: ids, back }
    }

    /// The account's calendars as the server lists them now. A known one
    /// (same href) keeps its id, `shown` and where its sync got to; one no
    /// longer listed goes with its events and unsent changes, or stays when
    /// it is marked (`missing_since`). An empty list changes nothing: a bad answer
    /// must not cost the calendars.
    ///
    /// Gives the ids whose file must go (`calcache::forget`, in the
    /// background, before the next sync): the calendars dropped, and the new
    /// ones, as a lost data.json starts the ids again and an old file may be
    /// in their place
    #[must_use = "their calcache files are the caller's to remove"]
    pub fn set_account_cals(&mut self, account: &str, list: &[RemoteCal]) -> Vec<String> {
        // the account may have been removed in the meantime
        if list.is_empty() || !self.data.accounts.iter().any(|a| a.id == account) {
            return Vec::new();
        }
        let used = self.data.account_cals.iter().filter_map(|c| c.id.rsplit_once("/c")?.1.parse().ok()).max().unwrap_or(0);
        self.data.last_account_cal = self.data.last_account_cal.max(used);
        let mut stale = self.drop_account_cals(|c| c.account == account && c.missing_since == 0 && !list.iter().any(|r| r.href == c.href)).cals;
        for r in list {
            let at = match self.data.account_cals.iter().position(|c| c.account == account && c.href == r.href) {
                Some(i) => i,
                None => {
                    self.data.last_account_cal += 1;
                    let id = format!("{account}/c{}", self.data.last_account_cal);
                    stale.push(id.clone());
                    self.data.account_cals.push(AccountCal { id, account: account.into(), href: r.href.clone(), shown: true, ..Default::default() });
                    self.data.account_cals.len() - 1
                }
            };
            // the server's ctag and token of now are not ours: nothing was synced up to them
            let c = &mut self.data.account_cals[at];
            c.name = r.name.clone();
            c.color = r.color.clone();
            c.writable = r.writable;
            c.missing_since = 0;
        }
        stale
    }

    /// All the events of an account's calendar (href, event), in place of
    /// what it had. An event already there keeps its id, and `reminded` if
    /// its time is the same (a new time rings again). A
    /// resource with an unsent change is left alone: a put keeps the
    /// phone's version, a delete keeps it hidden
    pub fn set_account_events(&mut self, cal: &str, list: &[(String, IcsEvent)]) {
        // removed while it was syncing
        if !self.data.account_cals.iter().any(|c| c.id == cal) {
            return;
        }
        let waiting: HashMap<&str, bool> = self.data.pending.iter().filter(|p| p.cal == cal).map(|p| (p.href.as_str(), p.op == "delete")).collect();
        // what was there, by (href, date, uid); two of a series can fall on one day
        let mut old: HashMap<(String, String, String), Vec<Event>> = HashMap::new();
        let mut events = Vec::with_capacity(self.data.events.len());
        for e in std::mem::take(&mut self.data.events) {
            if e.cal != cal || waiting.get(e.href.as_str()) == Some(&false) {
                events.push(e);
            } else if !waiting.contains_key(e.href.as_str()) {
                old.entry((e.href.clone(), e.date.clone(), e.uid.clone())).or_default().push(e);
            }
        }
        let list: Vec<&(String, IcsEvent)> = list.iter().filter(|(href, _)| !waiting.contains_key(href.as_str())).collect();
        let mut take = |(href, e): &(String, IcsEvent), same_time: bool| {
            let v = old.get_mut(&(href.clone(), e.date.clone(), e.uid.clone()))?;
            let i = v.iter().position(|o| !same_time || o.time == e.time)?;
            Some(v.remove(i))
        };
        // same time first, for all of them, then whatever is left
        let mut found: Vec<Option<Event>> = list.iter().map(|x| take(x, true)).collect();
        for (f, x) in found.iter_mut().zip(&list) {
            if f.is_none() {
                *f = take(x, false);
            }
        }
        for ((href, e), was) in list.into_iter().zip(found) {
            // the alarm's own minutes: rounded, an edit would change it on the server
            let remind = if e.all_day { 0 } else { e.alarm.unwrap_or(0) };
            let mut new = Event { href: href.clone(), repeats: e.repeats, multi_day: e.multi_day, ..Self::from_ics(e, 0, cal, remind) };
            match was {
                Some(o) => (new.id, new.reminded) = (o.id, o.reminded && o.time == new.time),
                None => new.id = self.new_event_id(),
            }
            events.push(new);
        }
        self.data.events = events;
    }

    /// Adds a change to send, under a new `seq` (`p.seq` is not looked at).
    /// False, and nothing queued, when its calendar is no longer there.
    ///
    /// It takes the place of a waiting one for the same resource, and keeps
    /// what that one knew of the server (`etag_seen`, `is_new`, `tried`). A
    /// new event deleted before it was ever sent leaves nothing to send; one
    /// sent without an answer may be on the server, so its delete stays,
    /// with no etag. No etag and not `is_new`: send it without `If-Match`
    pub fn queue(&mut self, mut p: Pending) -> bool {
        if !self.data.account_cals.iter().any(|c| c.id == p.cal) {
            return false;
        }
        let used = self.data.pending.iter().map(|p| p.seq).max().unwrap_or(0);
        self.data.last_pending = self.data.last_pending.max(used);
        if let Some(i) = self.data.pending.iter().position(|w| w.cal == p.cal && w.href == p.href) {
            let first = self.data.pending.remove(i);
            let delete = p.op == "delete";
            if delete && first.is_new && !first.tried {
                return true;
            }
            p.is_new = first.is_new && !delete;
            p.etag_seen = first.etag_seen;
            p.tried = first.tried;
            p.sent = first.sent;
            p.base = first.base;
            p.told = first.told;
            p.own = first.own;
        }
        self.data.last_pending += 1;
        p.seq = self.data.last_pending;
        self.data.pending.push(p);
        true
    }

    /// The deletes held back until the copy at (cal, href) is on the server
    fn held_for<'a>(&'a mut self, cal: &'a str, href: &'a str) -> impl Iterator<Item = &'a mut Pending> {
        self.data.pending.iter_mut().filter(move |p| p.moved.as_ref().is_some_and(|m| m.cal == cal && m.href == href))
    }

    /// The copy at (cal, href) is safe, or not wanted any more: what was
    /// held back for it can go. Gives the accounts concerned
    pub fn release_move(&mut self, cal: &str, href: &str) -> Vec<String> {
        let cals: Vec<String> = self
            .held_for(cal, href)
            .map(|p| {
                p.moved = None;
                p.cal.clone()
            })
            .collect();
        self.data.account_cals.iter().filter(|c| cals.contains(&c.id)).map(|c| c.account.clone()).collect()
    }

    /// The copy waits under another address now, or was itself moved on
    pub fn follow_move(&mut self, cal: &str, href: &str, to_cal: &str, to_href: &str) {
        for m in self.held_for(cal, href).filter_map(|p| p.moved.as_mut()) {
            (m.cal, m.href) = (to_cal.into(), to_href.into());
        }
    }

    /// The copy at (cal, href) will never be on the server: the event is
    /// back where it was, with the change that waited there. What the user
    /// changed with the move or after it is in the copy's waiting put only:
    /// it becomes a change of the event there. Moved more than once, it goes
    /// back one step, and that move goes on. Gives the event, None when
    /// nothing was moved there
    pub fn undo_move(&mut self, cal: &str, href: &str) -> Option<Event> {
        let seq = self.held_for(cal, href).map(|p| p.seq).max()?;
        let at = self.data.pending.iter().position(|p| p.seq == seq)?;
        let held = self.data.pending.remove(at);
        let m = *held.moved?;
        // the server's copy may be another by now: the calendar's file has
        // it, the list left it out while its delete waited
        if let Some(c) = self.data.account_cals.iter_mut().find(|c| c.id == held.cal) {
            c.zone.clear();
        }
        let put = self.data.pending.iter().find(|p| p.cal == cal && p.href == href && p.op == "put").cloned();
        let copy = self.data.events.iter().find(|e| e.cal == cal && e.href == href).cloned();
        self.data.pending.retain(|p| !(p.cal == cal && p.href == href));
        self.data.events.retain(|e| !(e.cal == cal && e.href == href) && e.id != m.event.id);
        let (mut event, mut change) = (m.event, m.change);
        if let (Some(put), Some(c)) = (put, copy) {
            let now = Event { cal: event.cal.clone(), href: event.href.clone(), uid: event.uid.clone(), ..c };
            if (Event { reminded: event.reminded, ..now.clone() }) != event {
                // the copy's text is the event's own under another UID
                let body = crate::ics::set_uid(&put.body, &put.uid, &event.uid);
                let old = change.unwrap_or(Pending { cal: held.cal, href: held.href, op: "put".into(), uid: held.uid, etag_seen: held.etag_seen, base: held.base, sent: held.sent, tried: held.tried, ..Default::default() });
                change = Some(Pending { body, title: now.title.clone(), ..old });
                event = now;
            }
        }
        self.data.events.push(event.clone());
        match change {
            Some(mut p) => {
                if p.is_new {
                    self.follow_move(cal, href, &p.cal, &p.href);
                } else {
                    // the event is on the server there already: whether this
                    // change is taken or not, where it was before can go
                    self.release_move(cal, href);
                }
                self.data.last_pending += 1;
                p.seq = self.data.last_pending;
                self.data.pending.push(p);
            }
            None => {
                self.release_move(cal, href);
            }
        }
        Some(event)
    }

    /// The change `seq` is about to be sent. Save the store before sending:
    /// if the answer is lost, the server may have it all the same
    pub fn pending_tried(&mut self, seq: i64) {
        if let Some(p) = self.data.pending.iter_mut().find(|p| p.seq == seq) {
            p.tried = true;
        }
    }

    /// The change `seq` is dealt with. False when it is no longer waiting:
    /// it was changed, deleted or wiped while it was being sent
    pub fn pending_done(&mut self, seq: i64) -> bool {
        let n = self.data.pending.len();
        self.data.pending.retain(|p| p.seq != seq);
        self.data.pending.len() != n
    }

    /// Can the event not be changed on the phone? Link calendars, calendars
    /// the server does not let us write, series and events over more days
    pub fn event_readonly(&self, e: &Event) -> bool {
        e.repeats || e.multi_day || !(e.cal.is_empty() || self.data.account_cals.iter().any(|c| c.id == e.cal && c.writable))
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

    /// Adds contacts from a file (vCard import). A contact that shares a
    /// number with one already here is merged into it: its other numbers are
    /// added, the name already here stays. Gives (added, merged)
    pub fn import_contacts(&mut self, list: Vec<Contact>) -> (usize, usize) {
        let (mut added, mut merged) = (0, 0);
        for c in list {
            let fresh: Vec<PhoneNumber> = c
                .numbers
                .iter()
                .filter(|n| !n.number.trim().is_empty() && !self.data.contacts.iter().any(|x| x.has(&n.number)))
                .cloned()
                .collect();
            match self.data.contacts.iter_mut().find(|x| c.numbers.iter().any(|n| x.has(&n.number))) {
                Some(x) => {
                    x.numbers.extend(fresh);
                    merged += 1;
                }
                None if !fresh.is_empty() => {
                    let name = if c.name.trim().is_empty() { fresh[0].number.clone() } else { c.name.trim().to_string() };
                    self.data.contacts.push(Contact { name, numbers: fresh, favorite: c.favorite });
                    added += 1;
                }
                None => {}
            }
        }
        self.data.contacts.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        (added, merged)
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
    fn radio_favorites_toggle_and_persist() {
        let mut s = Store::memory(Data::default());
        let a = RadioStation { name: "A".into(), url: "http://a".into(), ..Default::default() };
        s.toggle_radio_favorite(a.clone());
        let back: Data = serde_json::from_str(&serde_json::to_string(&s.data).unwrap()).unwrap();
        assert_eq!(back.radio_favorites.len(), 1);
        s.toggle_radio_favorite(a);
        assert!(s.data.radio_favorites.is_empty());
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
    fn import_merges_by_number() {
        let mut s = Store::memory(Data::default());
        s.save_contact("", "Ada", &[PhoneNumber::new("+39 333 1", "mobile")]);
        let file = vec![
            // same number written another way: merged, the work number added, the name kept
            Contact::new("Ada Lovelace", vec![PhoneNumber::new("+393331", "mobile"), PhoneNumber::new("02 1", "work")]),
            Contact::new("Bea", vec![PhoneNumber::new("06 2", "home")]),
            // twice in the same file: the second is a merge
            Contact::new("Bea B.", vec![PhoneNumber::new("06 2", "home")]),
        ];
        assert_eq!(s.import_contacts(file), (1, 2));
        assert_eq!(s.data.contacts.len(), 2);
        assert_eq!(s.contact("02 1").map(|c| c.name.as_str()), Some("Ada"));
        assert_eq!(s.contact("+39 333 1").map(|c| c.numbers.len()), Some(2));
        assert_eq!(s.contact("06 2").map(|c| c.name.as_str()), Some("Bea"));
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
    fn events_of_calendars_that_are_not_there_go() {
        // an older version in between dropped the accounts, not their events
        let dir = std::env::temp_dir().join(format!("cheip-orphans-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let e = |id: i64, cal: &str| Event { id, cal: cal.into(), ..Event::new("2026-12-28", "09:00", &format!("E{id}")) };
        let d = Data { events: vec![e(1, ""), e(2, "l1"), e(3, "a1/c1"), e(4, "a1/c2")], cal_links: vec![CalLink { id: "l1".into(), ..Default::default() }], account_cals: vec![AccountCal { id: "a1/c1".into(), ..Default::default() }], ..Default::default() };
        fs::write(dir.join("data.json"), serde_json::to_string(&d).unwrap()).unwrap();
        let s = Store::open(dir.clone());
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(s.data.events.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["E1", "E2", "E3"]);
        assert_eq!(s.data.last_event, 4, "its number is not given again");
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
        let days = s.days_with_events("2026-11-");
        assert!(days[25] && !days[26]);
    }

    #[test]
    fn numbers_of_every_country() {
        // Turkey, Spain, Germany, the United States, a landline in Italy
        assert!(same_number("+90 532 123 45 67", "0532 123 45 67"));
        assert!(same_number("00905321234567", "5321234567"));
        assert!(same_number("0532 123 45 67", "532 123 45 67"));
        assert!(same_number("+34 612 345 678", "612345678"));
        assert!(same_number("+49 1512 3456789", "01512 3456789"));
        assert!(same_number("+1 (212) 555-0123", "212-555-0123"));
        assert!(same_number("+39 02 1234567", "02 1234567"));
        assert!(same_number("393331234567", "+39 333 1234567"));
        // another country, another person, a short code
        assert!(!same_number("+90 532 123 45 67", "+49 532 123 45 67"));
        assert!(!same_number("+90 532 123 45 67", "0532 123 45 68"));
        assert!(!same_number("7000", "17000") && !same_number("+90 7000", "7000") && !same_number("0112", "112"));
        // a sender in letters may have digits too
        assert!(same_number("INFO1", "info1") && !same_number("INFO1", "1") && !same_number("A101", "B101"));
        assert!(!same_number("", "") && !same_number("+", "+"));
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
    fn an_event_id_is_never_given_twice() {
        let mut s = Store::memory(Data::default());
        let a = s.add_event("2026-12-02", "10:00", "A");
        s.delete_event(a);
        let b = s.add_event("2026-12-02", "10:00", "B");
        assert_ne!(a, b);
        s.data.wipe_calendar(true);
        // also over a restart, and from a file of before
        let mut again = Store::memory(serde_json::from_str(&serde_json::to_string(&s.data).unwrap()).unwrap());
        assert!(again.add_event("2026-12-02", "10:00", "C") > b);
        let mut old = Store::memory(serde_json::from_str(r#"{"events":[{"date":"2026-12-02","time":"10:00","title":"A","id":7}]}"#).unwrap());
        old.delete_event(7);
        assert_eq!(old.add_event("2026-12-02", "10:00", "B"), 8);
    }

    // ---- accounts ----

    fn remote(href: &str, name: &str) -> RemoteCal {
        RemoteCal { href: href.into(), name: name.into(), color: "#336699".into(), ctag: "server-ctag".into(), sync_token: "server-token".into(), writable: true }
    }

    const CAL: &str = "https://dav.example.org/ada/home/";

    /// One account with one calendar: "a1/c1"
    fn with_account() -> Store {
        let mut s = Store::memory(Data::default());
        assert_eq!(s.add_account(Account { kind: "caldav".into(), user: "ada".into(), cal: true, ..Default::default() }), "a1");
        assert_eq!(s.set_account_cals("a1", &[remote(CAL, "Home")]), ["a1/c1"]);
        s
    }

    fn href(n: &str) -> String {
        format!("{CAL}{n}.ics")
    }

    fn on_server(n: &str, date: &str, time: &str, title: &str) -> (String, IcsEvent) {
        (href(n), IcsEvent { uid: format!("uid-{n}"), date: date.into(), time: time.into(), title: title.into(), alarm: Some(15), ..Default::default() })
    }

    fn put(n: &str, etag: &str, body: &str, is_new: bool) -> Pending {
        Pending { cal: "a1/c1".into(), href: href(n), op: "put".into(), uid: format!("uid-{n}"), etag_seen: etag.into(), body: body.into(), title: body.into(), is_new, ..Default::default() }
    }

    fn del(n: &str, etag: &str) -> Pending {
        Pending { op: "delete".into(), body: String::new(), ..put(n, etag, "", false) }
    }

    fn titles(s: &Store) -> Vec<&str> {
        let mut v: Vec<&str> = s.data.events.iter().map(|e| e.title.as_str()).collect();
        v.sort();
        v
    }

    #[test]
    fn resync_keeps_ids_and_reminded() {
        let mut s = with_account();
        let phone = s.add_event("2026-12-01", "09:00", "Mine");
        let list = [on_server("a", "2026-12-02", "10:00", "A"), on_server("b", "2026-12-03", "11:00", "B")];
        s.set_account_events("a1/c1", &list);
        let a = s.data.events.iter_mut().find(|e| e.title == "A").unwrap();
        assert_eq!((a.cal.as_str(), a.href.as_str(), a.uid.as_str(), a.remind), ("a1/c1", href("a").as_str(), "uid-a", 15));
        a.reminded = true;
        let before = s.data.events.clone();
        s.set_account_events("a1/c1", &list);
        assert_eq!(s.data.events, before);
        // a new title and a new event: the ids known stay, the new one is its own
        let more = [on_server("c", "2026-12-03", "08:00", "C"), on_server("a", "2026-12-02", "10:00", "A2"), list[1].clone()];
        s.set_account_events("a1/c1", &more);
        let find = |t: &str| s.data.events.iter().find(|e| e.title == t).unwrap();
        let old = |t: &str| before.iter().find(|e| e.title == t).unwrap().id;
        assert_eq!((find("A2").id, find("A2").reminded), (old("A"), true));
        assert_eq!(find("B").id, old("B"));
        assert!(!find("C").reminded);
        let ids: std::collections::HashSet<i64> = s.data.events.iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), 4);
        assert_eq!(find("Mine").id, phone);
        // gone from the list, gone from the phone
        s.set_account_events("a1/c1", &list[..1]);
        assert_eq!(titles(&s), ["A", "Mine"]);
    }

    #[test]
    fn two_on_one_day_keep_their_own_ids() {
        // a series twice a day: the same address, date and uid
        let mut s = with_account();
        let (morning, evening) = (on_server("a", "2026-12-02", "08:00", "Pill"), on_server("a", "2026-12-02", "20:00", "Pill"));
        s.set_account_events("a1/c1", &[morning.clone(), evening.clone()]);
        let id = |s: &Store, t: &str| s.data.events.iter().find(|e| e.time == t).map(|e| (e.id, e.reminded));
        s.data.events.iter_mut().find(|e| e.time == "08:00").unwrap().reminded = true;
        let (m, e) = (id(&s, "08:00").unwrap(), id(&s, "20:00").unwrap());
        assert_ne!(m.0, e.0);
        // the other way round, and with a third one before them
        let third = on_server("a", "2026-12-02", "06:00", "Pill");
        s.set_account_events("a1/c1", &[third, evening, morning]);
        assert_eq!((id(&s, "08:00"), id(&s, "20:00")), (Some(m), Some(e)));
        let t = id(&s, "06:00").unwrap();
        assert!(t.0 != m.0 && t.0 != e.0 && !t.1);
        // moved within the day: still the same event
        s.set_account_events("a1/c1", &[on_server("a", "2026-12-02", "21:00", "Pill")]);
        assert_eq!(s.data.events.len(), 1);
        assert!([m.0, e.0, t.0].contains(&s.data.events[0].id));
        assert!(!s.data.events[0].reminded);
    }

    #[test]
    fn a_new_time_rings_again() {
        let mut s = with_account();
        s.set_account_events("a1/c1", &[on_server("a", "2026-12-02", "10:00", "A")]);
        let id = s.data.events[0].id;
        s.data.events[0].reminded = true;
        s.set_account_events("a1/c1", &[on_server("a", "2026-12-02", "10:00", "Another title")]);
        assert_eq!((s.data.events[0].id, s.data.events[0].reminded), (id, true));
        s.set_account_events("a1/c1", &[on_server("a", "2026-12-02", "15:00", "Another title")]);
        assert_eq!((s.data.events[0].id, s.data.events[0].reminded), (id, false));
    }

    #[test]
    fn account_events_without_alarm_have_no_reminder() {
        let mut s = with_account();
        let (h, e) = on_server("a", "2026-12-02", "10:00", "A");
        let (h2, day) = on_server("b", "2026-12-02", "", "B");
        s.set_account_events("a1/c1", &[(h, IcsEvent { alarm: None, ..e }), (h2, IcsEvent { all_day: true, ..day })]);
        assert_eq!(s.data.events.len(), 2);
        assert!(s.data.events.iter().all(|e| e.remind == 0), "nor does an all-day one, as for an imported file");
    }

    #[test]
    fn events_of_an_unknown_calendar_are_not_kept() {
        // the account was removed while it was syncing
        let mut s = with_account();
        let _ = s.remove_account("a1");
        s.set_account_events("a1/c1", &[on_server("a", "2026-12-02", "10:00", "A")]);
        assert!(s.data.events.is_empty());
        assert!(s.set_account_cals("a1", &[remote(CAL, "Home")]).is_empty());
        assert!(s.data.account_cals.is_empty());
    }

    #[test]
    fn a_waiting_put_keeps_the_phones_version() {
        let mut s = with_account();
        let list = [on_server("a", "2026-12-02", "10:00", "A"), on_server("b", "2026-12-03", "11:00", "B")];
        s.set_account_events("a1/c1", &list);
        // edited here (moved to another day), and one made here
        let e = s.data.events.iter_mut().find(|e| e.title == "A").unwrap();
        (e.title, e.date) = ("A here".into(), "2026-12-09".into());
        let id = s.new_event_id();
        s.data.events.push(Event { id, cal: "a1/c1".into(), href: href("new"), uid: "uid-new".into(), ..Event::new("2026-12-05", "12:00", "New here") });
        s.queue(put("a", "1", "A here", false));
        s.queue(put("new", "", "New here", true));
        let kept: Vec<Event> = s.data.events.iter().filter(|e| e.title.ends_with("here")).cloned().collect();
        s.set_account_events("a1/c1", &list);
        assert_eq!(titles(&s), ["A here", "B", "New here"]);
        assert!(kept.iter().all(|k| s.data.events.contains(k)));
        // also when the server lists nothing at all
        s.set_account_events("a1/c1", &[]);
        assert_eq!(titles(&s), ["A here", "New here"]);
        // sent: the server's word counts again
        for q in s.data.pending.iter().map(|p| p.seq).collect::<Vec<_>>() {
            assert!(s.pending_done(q));
        }
        s.set_account_events("a1/c1", &list);
        assert_eq!(titles(&s), ["A", "B"]);
    }

    #[test]
    fn a_waiting_delete_stays_hidden() {
        let mut s = with_account();
        let list = [on_server("a", "2026-12-02", "10:00", "A"), on_server("b", "2026-12-03", "11:00", "B")];
        s.set_account_events("a1/c1", &list);
        let id = s.data.events.iter().find(|e| e.title == "A").unwrap().id;
        s.delete_event(id);
        s.queue(del("a", "1"));
        s.set_account_events("a1/c1", &list);
        assert_eq!(titles(&s), ["B"]);
        let q = s.data.pending[0].seq;
        assert!(s.pending_done(q));
        s.set_account_events("a1/c1", &list);
        assert_eq!(titles(&s), ["A", "B"]);
    }

    #[test]
    fn queue_merges() {
        let mut s = with_account();
        s.queue(put("a", "1", "first", false));
        s.queue(put("b", "7", "other", false));
        s.queue(put("a", "2", "second", false));
        assert_eq!(s.data.pending.len(), 2);
        let p = s.data.pending.iter().find(|p| p.href == href("a")).unwrap();
        assert_eq!((p.op.as_str(), p.etag_seen.as_str(), p.body.as_str(), p.is_new), ("put", "1", "second", false));
        // put, then delete: one delete with the first etag
        s.queue(del("a", "2"));
        assert_eq!(s.data.pending.len(), 2);
        let p = s.data.pending.iter().find(|p| p.href == href("a")).unwrap();
        assert_eq!((p.op.as_str(), p.etag_seen.as_str(), p.body.as_str(), p.is_new), ("delete", "1", "", false));
        // new, changed, deleted: the server never needs to know
        s.queue(put("n", "", "new", true));
        s.queue(put("n", "", "new again", false));
        let p = s.data.pending.iter().find(|p| p.href == href("n")).unwrap();
        assert!(p.is_new);
        assert_eq!(p.body, "new again");
        s.queue(del("n", ""));
        assert!(s.data.pending.iter().all(|p| p.href != href("n")));
        assert_eq!(s.data.pending.len(), 2);
        assert!(s.data.pending.windows(2).all(|w| w[0].seq < w[1].seq), "oldest first");
    }

    #[test]
    fn an_edit_during_the_upload_is_not_lost() {
        let mut s = with_account();
        s.queue(put("a", "1", "first", false));
        let sent = s.data.pending[0].seq;
        s.queue(put("a", "1", "second", false));
        assert!(!s.pending_done(sent), "the item sent is no longer the one waiting");
        assert_eq!(s.data.pending.len(), 1);
        let newer = s.data.pending[0].seq;
        assert!(s.pending_done(newer));
        assert!(!s.pending_done(newer));
        // a number is not used twice, not even once the queue is empty
        s.queue(put("n", "", "new", true));
        let sent = s.data.pending[0].seq;
        s.queue(del("n", ""));
        s.queue(put("b", "1", "b", false));
        assert!(!s.pending_done(sent));
        assert_eq!(s.data.pending.len(), 1);
    }

    #[test]
    fn calendars_follow_the_server_list() {
        let mut s = with_account();
        let work = "https://dav.example.org/ada/work/";
        assert_eq!(s.set_account_cals("a1", &[remote(work, "Work"), remote(CAL, "Home")]), ["a1/c2"]);
        assert!(s.set_account_cals("a1", &[remote(work, "Work"), remote(CAL, "Home")]).is_empty(), "nothing new, nothing gone");
        let c = s.data.account_cals.iter_mut().find(|c| c.id == "a1/c1").unwrap();
        assert!(c.shown);
        assert_eq!((c.sync_token.as_str(), c.ctag.as_str()), ("", ""), "nothing is synced yet, whatever the server's token is");
        (c.shown, c.sync_token, c.ctag, c.last_daily) = (false, "t1".into(), "g1".into(), "2026-12-26".into());
        s.data.events.push(Event { cal: "a1/c2".into(), href: format!("{work}x.ics"), ..Event::new("2026-12-02", "10:00", "Work thing") });
        s.set_account_events("a1/c1", &[on_server("a", "2026-12-02", "10:00", "A")]);
        s.queue(put("a", "1", "A", false));
        s.queue(Pending { cal: "a1/c2".into(), href: format!("{work}x.ics"), op: "put".into(), ..Default::default() });
        // an empty answer is no answer
        assert!(s.set_account_cals("a1", &[]).is_empty());
        assert_eq!((s.data.account_cals.len(), s.data.events.len(), s.data.pending.len()), (2, 2, 2));
        // renamed and made read only: what the phone knows about it stays
        let home = RemoteCal { writable: false, ..remote(CAL, "Family") };
        assert_eq!(s.set_account_cals("a1", &[home]), ["a1/c2"]);
        assert_eq!(s.data.account_cals.len(), 1);
        let c = &s.data.account_cals[0];
        assert_eq!((c.id.as_str(), c.name.as_str(), c.writable, c.shown), ("a1/c1", "Family", false, false));
        assert_eq!((c.sync_token.as_str(), c.ctag.as_str(), c.last_daily.as_str()), ("t1", "g1", "2026-12-26"));
        assert_eq!(titles(&s), ["A"]);
        assert_eq!(s.data.pending.len(), 1);
        // it comes back: a calendar of its own, not the old name again
        assert_eq!(s.set_account_cals("a1", &[remote(CAL, "Home"), remote(work, "Work")]), ["a1/c3"]);
    }

    #[test]
    fn remove_account_drops_its_data() {
        let mut s = with_account();
        s.add_event("2026-12-01", "09:00", "Mine");
        assert_eq!(s.add_account(Account::default()), "a2");
        let _ = s.set_account_cals("a2", &[remote("https://other.example/c/", "Other")]);
        let other = s.data.account_cals[1].id.clone();
        s.set_account_events("a1/c1", &[on_server("a", "2026-12-02", "10:00", "A")]);
        s.set_account_events(&other, &[("https://other.example/c/z.ics".into(), IcsEvent { date: "2026-12-02".into(), title: "Z".into(), ..Default::default() })]);
        s.queue(put("a", "1", "A", false));
        s.queue(Pending { cal: other.clone(), href: "https://other.example/c/z.ics".into(), op: "delete".into(), ..Default::default() });
        assert_eq!(s.remove_account("a1"), Removed { cals: vec!["a1/c1".into()], back: vec![] });
        assert_eq!(s.data.accounts.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["a2"]);
        assert_eq!(s.data.account_cals.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), [other.as_str()]);
        assert_eq!(titles(&s), ["Mine", "Z"]);
        assert_eq!(s.data.pending.len(), 1);
        // an id is not given twice: a late answer or an old password would
        // end up in the wrong account
        let _ = s.remove_account("a2");
        assert_eq!(s.add_account(Account::default()), "a3");
    }

    #[test]
    fn readonly_rules() {
        let mut s = with_account();
        let _ = s.set_account_cals("a1", &[remote(CAL, "Home"), RemoteCal { writable: false, ..remote("https://dav.example.org/holidays/", "Holidays") }]);
        let link = s.add_link("Team", "x.org");
        let ev = |cal: &str| Event { cal: cal.into(), ..Event::new("2026-12-02", "10:00", "E") };
        assert!(!s.event_readonly(&ev("")));
        assert!(!s.event_readonly(&ev("a1/c1")));
        assert!(s.event_readonly(&ev("a1/c2")));
        assert!(s.event_readonly(&ev(&link)));
        assert!(s.event_readonly(&ev("a9/c9")), "a calendar no longer there");
        assert!(s.event_readonly(&Event { repeats: true, ..ev("a1/c1") }));
        assert!(s.event_readonly(&Event { multi_day: true, ..ev("a1/c1") }));
        // from the server the two marks come along...
        let (h, e) = on_server("a", "2026-12-02", "10:00", "A");
        s.set_account_events("a1/c1", &[(h, IcsEvent { repeats: true, multi_day: true, ..e.clone() })]);
        assert!(s.data.events[0].repeats && s.data.events[0].multi_day);
        // ...but a file's events are the phone's own, each one to change
        s.import_events(&[IcsEvent { repeats: true, multi_day: true, ..e }], 0);
        let own = s.data.events.iter().find(|e| e.cal.is_empty()).unwrap();
        assert!(!s.event_readonly(own));
    }

    #[test]
    fn a_file_from_before_accounts_loads() {
        let d: Data = serde_json::from_str(r#"{"events":[{"date":"2026-12-02","time":"10:00","title":"A","id":3,"cal":"l1"}],"cal_links":[{"id":"l1","name":"L","host":"x.org"}]}"#).unwrap();
        assert!(d.accounts.is_empty() && d.account_cals.is_empty() && d.pending.is_empty());
        let e = &d.events[0];
        assert!(e.href.is_empty() && !e.repeats && !e.multi_day);
        let text = serde_json::to_string(e).unwrap();
        assert!(!text.contains("href") && !text.contains("repeats") && !text.contains("multi_day"), "{text}");
        // half-written records of a version in between load too
        let d: Data = serde_json::from_str(r#"{"accounts":[{"id":"a4"}],"account_cals":[{"id":"a4/c7","account":"a4"}],"pending":[{"seq":9,"href":"h"}]}"#).unwrap();
        assert!(!d.pending[0].tried);
        assert!(d.account_cals[0].shown);
        let mut s = Store::memory(d);
        // and the numbers go on from what is there
        assert_eq!(s.add_account(Account::default()), "a5");
        let _ = s.set_account_cals("a5", &[remote(CAL, "Home")]);
        assert_eq!(s.data.account_cals[1].id, "a5/c8");
        s.queue(Pending { cal: "a5/c8".into(), ..put("a", "1", "A", false) });
        assert_eq!(s.data.pending[1].seq, 10);
        let again: Data = serde_json::from_str(&serde_json::to_string(&s.data).unwrap()).unwrap();
        assert_eq!((again.accounts, again.account_cals, again.pending), (s.data.accounts, s.data.account_cals, s.data.pending));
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

    /// The waiting change for `a`: op, etag, body, is_new, tried
    fn waiting(s: &Store) -> (&str, &str, &str, bool, bool) {
        assert_eq!(s.data.pending.len(), 1);
        let p = &s.data.pending[0];
        (&p.op, &p.etag_seen, &p.body, p.is_new, p.tried)
    }

    #[test]
    fn a_change_sent_without_an_answer_is_not_forgotten() {
        let mut s = with_account();
        s.queue(put("a", "", "new", true));
        let q = s.data.pending[0].seq;
        s.pending_tried(q + 1);
        assert!(!s.data.pending[0].tried, "only the one named");
        s.pending_tried(q);
        assert_eq!(waiting(&s), ("put", "", "new", true, true));
        // changed again: still maybe on the server
        s.queue(put("a", "", "newer", false));
        assert_eq!(waiting(&s), ("put", "", "newer", true, true));
        // so its delete has to be sent
        s.queue(del("a", ""));
        assert_eq!(waiting(&s), ("delete", "", "", false, true));
        assert!(s.data.pending[0].seq > q);
        // and brought back, it is no longer surely new
        s.queue(put("a", "", "back", true));
        assert_eq!(waiting(&s), ("put", "", "back", false, true));
    }

    #[test]
    fn deleted_then_put_back() {
        let mut s = with_account();
        s.queue(del("a", "1"));
        s.queue(put("a", "9", "back", true));
        assert_eq!(waiting(&s), ("put", "1", "back", false, false), "the server still has the old one");
        // an edit that was tried, then deleted, keeps its etag
        let q = s.data.pending[0].seq;
        s.pending_tried(q);
        s.queue(del("a", "9"));
        assert_eq!(waiting(&s), ("delete", "1", "", false, true));
    }

    #[test]
    fn the_same_address_in_two_accounts() {
        // a shared calendar, seen by two people
        let mut s = with_account();
        s.add_account(Account::default());
        let _ = s.set_account_cals("a2", &[remote(CAL, "Home")]);
        assert_eq!(s.data.account_cals[1].id, "a2/c2");
        let list = [on_server("a", "2026-12-02", "10:00", "A")];
        s.set_account_events("a1/c1", &list);
        s.queue(del("a", "1"));
        s.queue(Pending { cal: "a2/c2".into(), ..put("a", "1", "theirs", false) });
        assert_eq!(s.data.pending.iter().map(|p| (p.cal.as_str(), p.op.as_str())).collect::<Vec<_>>(), [("a1/c1", "delete"), ("a2/c2", "put")]);
        let q = s.data.pending[1].seq;
        s.pending_done(q);
        // the first one's delete hides the event there only
        s.set_account_events("a1/c1", &list);
        s.set_account_events("a2/c2", &list);
        assert_eq!(s.data.events.iter().map(|e| e.cal.as_str()).collect::<Vec<_>>(), ["a2/c2"]);
    }

    #[test]
    fn a_change_for_a_calendar_no_longer_there_is_refused() {
        let mut s = with_account();
        assert!(s.queue(put("a", "1", "A", false)));
        assert!(s.queue(put("n", "", "new", true)));
        assert!(s.queue(del("n", "")), "nothing left to send is fine");
        let _ = s.remove_account("a1");
        assert!(!s.queue(put("a", "1", "A", false)));
        assert!(!s.queue(Pending { cal: String::new(), ..put("a", "1", "A", false) }));
        assert!(s.data.pending.is_empty());
    }

    /// An account that has synced, with a link, events and an unsent change
    fn full_calendar() -> Store {
        let mut s = with_account();
        s.add_event("2026-12-01", "09:00", "Mine");
        s.add_link("Team", "x.org");
        s.data.accounts[0].last_sync = 5;
        let c = &mut s.data.account_cals[0];
        (c.shown, c.ctag, c.sync_token, c.last_daily) = (false, "g".into(), "t".into(), "2026-12-26".into());
        c.missing_since = 7;
        s.set_account_events("a1/c1", &[on_server("a", "2026-12-02", "10:00", "A")]);
        s.queue(put("a", "1", "A", false));
        s
    }

    #[test]
    fn a_missing_calendar_in_the_file() {
        // a file of before has no such mark, and it is written only when set
        let old: AccountCal = serde_json::from_str(r#"{"id":"a1/c1","account":"a1","href":"https://dav.example.test/c/"}"#).unwrap();
        assert!(old.missing_since == 0 && old.shown && !serde_json::to_string(&old).unwrap().contains("missing"));
        let new = AccountCal { missing_since: 7, ..old };
        assert_eq!(serde_json::from_str::<AccountCal>(&serde_json::to_string(&new).unwrap()).unwrap(), new);
    }

    #[test]
    fn wiping_the_calendar_keeps_the_accounts() {
        let mut s = full_calendar();
        s.data.wipe_calendar(false);
        assert!(s.data.events.is_empty() && s.data.pending.is_empty() && s.data.cal_links.is_empty());
        assert_eq!((s.data.accounts.len(), s.data.accounts[0].last_sync), (1, 0));
        let c = &s.data.account_cals[0];
        assert_eq!((c.ctag.as_str(), c.sync_token.as_str(), c.last_daily.as_str(), c.shown), ("", "", "", false), "all comes again");
        assert_eq!(c.missing_since, 0, "nothing waits for it any more");
    }

    #[test]
    fn erasing_everything_takes_the_accounts_too() {
        let mut s = full_calendar();
        let seq = s.data.last_pending;
        s.data.wipe_calendar(true);
        assert!(s.data.events.is_empty() && s.data.pending.is_empty() && s.data.cal_links.is_empty());
        assert!(s.data.accounts.is_empty() && s.data.account_cals.is_empty());
        // the numbers go on
        assert_eq!(s.add_account(Account::default()), "a2");
        let _ = s.set_account_cals("a2", &[remote(CAL, "Home")]);
        assert_eq!(s.data.account_cals[0].id, "a2/c2");
        s.queue(Pending { cal: "a2/c2".into(), ..put("a", "1", "A", false) });
        assert_eq!(s.data.pending[0].seq, seq + 1);
    }
}
