//! Calendar: .ics files and calendars added by their link.
//!
//! - An .ics file (from Files, or "Import an .ics file" in the Calendar)
//!   adds its events to the phone's own calendar, once.
//! - A calendar link (https:// or webcal://, as Google Calendar's "From
//!   URL") shows its events read only, and they come again by themselves:
//!   when the Calendar opens and its events are over an hour old, and every
//!   few hours while the screen is on. Never with the screen off.
//!
//! The link itself goes into the vault, as Mail's password: a private
//! calendar's link carries its key. Reading and the network stay off the
//! interface thread; the network goes through `perms.rs`.

use chrono::{Duration, Local, NaiveDate};
use slint::ComponentHandle;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::controller::{self, Shared};
use crate::with;
use crate::i18n::tr;
use crate::store::CalLink;
use crate::{AppWindow, Cal, CalLinkItem};

/// A link's events from this many days back...
const PAST_DAYS: i64 = 90;
/// ...to this many ahead
const AHEAD_DAYS: i64 = 400;
/// Most events kept from one link
const MAX_LINK_EVENTS: usize = 3000;
/// A file or a link's answer bigger than this is not read
const MAX_BYTES: u64 = 8 << 20;
/// Links refresh when the Calendar opens after this many seconds...
const STALE_OPEN: i64 = 3600;
/// ...and by themselves, screen on, after this many
const STALE_AUTO: i64 = 6 * 3600;

static BUSY: AtomicBool = AtomicBool::new(false);

fn vault_key(id: &str) -> String {
    format!("cal_link:{id}")
}

fn now() -> i64 {
    Local::now().timestamp()
}

/// The window of dates a link keeps
fn window(today: NaiveDate) -> (NaiveDate, NaiveDate) {
    (today - Duration::days(PAST_DAYS), today + Duration::days(AHEAD_DAYS))
}

/// "Updated 10:42", "Updated 3 Dec", the last error, or "Not updated yet"
fn status(l: &CalLink, now: i64) -> String {
    if !l.error.is_empty() {
        return l.error.clone();
    }
    if l.updated == 0 {
        return tr("Not updated yet");
    }
    let Some(t) = chrono::DateTime::from_timestamp(l.updated, 0).map(|t| t.with_timezone(&Local)) else { return String::new() };
    let when = if now - l.updated < 20 * 3600 && t.date_naive() == Local::now().date_naive() { t.format("%H:%M").to_string() } else { crate::calendar::short_label(t.date_naive()) };
    tr("Updated %1").replace("%1", &when)
}

/// The calendar links into the Calendar's sheet
pub fn push(ui: &AppWindow, st: &crate::controller::State) {
    let t = now();
    let items: Vec<CalLinkItem> = st
        .store
        .data
        .cal_links
        .iter()
        .map(|l| CalLinkItem {
            id: l.id.clone().into(),
            name: l.name.clone().into(),
            host: l.host.clone().into(),
            status: status(l, t).into(),
            failed: !l.error.is_empty(),
            events: st.store.data.events.iter().filter(|e| e.cal == l.id).count() as i32,
        })
        .collect();
    ui.global::<Cal>().set_links(controller::model(items));
}

/// The text of an .ics file or answer: UTF-8, or Latin-1 when it is not
fn text(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.trim_start_matches('\u{feff}').to_string(),
        Err(_) => b.iter().map(|&c| c as char).collect(),
    }
}

thread_local! {
    /// The events of the .ics file waiting for Add
    static PENDING: std::cell::RefCell<Vec<crate::ics::IcsEvent>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Is this an iCalendar file (by its name)?
pub fn is_ics(name: &str) -> bool {
    let n = name.to_lowercase();
    n.ends_with(".ics") || n.ends_with(".ical") || n.ends_with(".icalendar")
}

/// What an .ics file holds, for the question before it is added: its
/// first events, one per line
fn summary(list: &[crate::ics::IcsEvent]) -> String {
    let mut lines: Vec<String> = list
        .iter()
        .take(4)
        .map(|e| {
            let day = NaiveDate::parse_from_str(&e.date, "%Y-%m-%d").map(crate::calendar::short_label).unwrap_or_default();
            let when = if e.all_day { tr("all day") } else { e.time.clone() };
            let title = if e.title.is_empty() { tr("No title") } else { e.title.lines().next().unwrap_or_default().to_string() };
            format!("{title}  ·  {day}, {when}")
        })
        .collect();
    if list.len() > 4 {
        lines.push(tr("and %1 more").replace("%1", &(list.len() - 4).to_string()));
    }
    lines.join("\n")
}

/// An .ics file: read off the interface thread, then the Calendar opens
/// and asks before its events are added
pub fn open_path(path: std::path::PathBuf) {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    crate::bg(move || {
        let bytes = std::fs::metadata(&path).ok().filter(|m| m.len() <= MAX_BYTES).and_then(|_| std::fs::read(&path).ok());
        let today = Local::now().date_naive();
        let list = bytes.map(|b| crate::ics::parse(&text(&b), today - Duration::days(365), today + Duration::days(2 * 365)).events);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = controller::ui_handle() else { return };
            let Some(list) = list else {
                controller::toast(&ui, "This file could not be read");
                return;
            };
            if list.is_empty() {
                controller::toast(&ui, "No events in this file");
                return;
            }
            let c = ui.global::<Cal>();
            c.set_import_name(name.into());
            c.set_import_count(list.len() as i32);
            c.set_import_text(summary(&list).into());
            PENDING.with(|p| *p.borrow_mut() = list);
            c.set_import_open(true);
            // from Files (or anywhere else): the Calendar comes up under the question
            let sh = ui.global::<crate::Shell>();
            if !(sh.get_app_open() && sh.get_app_id() == "calendar") {
                let sz = ui.window().size().to_logical(ui.window().scale_factor());
                sh.invoke_open_app("calendar".into(), sz.width / 2.0 - 28.0, sz.height / 2.0, 56.0);
            }
        });
    });
}

/// Add the waiting file's events (already there ones are not added twice)
fn import_pending(ui: &AppWindow, st: &mut crate::controller::State) {
    let list = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
    ui.global::<Cal>().set_import_open(false);
    if list.is_empty() {
        return;
    }
    let remind = controller::REMIND_MINUTES[st.store.data.prefs.get("cal_remind").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).min(3)];
    let added = st.store.import_events(&list, remind);
    if added > 0 {
        // the calendar on the first event of the file
        if let Some(d) = list.first().and_then(|e| NaiveDate::parse_from_str(&e.date, "%Y-%m-%d").ok()) {
            use chrono::Datelike;
            (st.cal_year, st.cal_month, st.cal_sel) = (d.year(), d.month(), d.day());
        }
        st.store.save();
        controller::push_calendar(ui, st);
    }
    let msg = match added {
        0 => tr("These events are already in your calendar"),
        1 => tr("1 event added to your calendar"),
        n => tr("%1 events added to your calendar").replace("%1", &n.to_string()),
    };
    controller::toast(ui, &msg);
}

/// Download a calendar link (off the interface thread)
#[cfg(feature = "native")]
fn fetch(url: &str) -> Result<String, String> {
    use std::io::Read;
    if !crate::perms::allowed("calendar", "net") {
        return Err(tr("Network is turned off for Calendar in Settings > Apps"));
    }
    let r = ureq::get(url).set("User-Agent", "CheipOS (calendar)").timeout(std::time::Duration::from_secs(30)).call().map_err(|e| match e {
        ureq::Error::Status(401 | 403, _) => tr("The site refused this link"),
        ureq::Error::Status(404 | 410, _) => tr("This calendar is no longer there"),
        ureq::Error::Status(code, _) => tr("The site returned %1").replace("%1", &code.to_string()),
        _ => tr("Could not reach the site"),
    })?;
    let mut b = Vec::new();
    r.into_reader().take(MAX_BYTES).read_to_end(&mut b).map_err(|_| tr("Could not reach the site"))?;
    let t = text(&b);
    if !t.contains("BEGIN:VCALENDAR") {
        return Err(tr("This link is not a calendar (.ics)"));
    }
    Ok(t)
}

#[cfg(not(feature = "native"))]
fn fetch(_url: &str) -> Result<String, String> {
    Err(tr("Could not reach the site"))
}

#[cfg(feature = "native")]
fn link_url(id: &str) -> Option<String> {
    crate::vault::get(&vault_key(id))
}

#[cfg(not(feature = "native"))]
fn link_url(_id: &str) -> Option<String> {
    None
}

#[cfg(feature = "native")]
fn keep_url(id: &str, url: Option<&str>) -> bool {
    crate::vault::set(&vault_key(id), url)
}

#[cfg(not(feature = "native"))]
fn keep_url(_id: &str, _url: Option<&str>) -> bool {
    false
}

/// Refresh the links older than `older` seconds (0: all). `loud`: say so
/// when one fails, or when the vault is still locked
pub fn refresh(st: &Shared, older: i64, loud: bool) {
    let t = now();
    let todo: Vec<(String, String)> = {
        let Ok(s) = st.try_borrow() else { return };
        s.store.data.cal_links.iter().filter(|l| older == 0 || t - l.updated >= older).map(|l| (l.id.clone(), l.name.clone())).collect()
    };
    if todo.is_empty() || BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    // the links are in the vault: still locked until the first unlock
    let with_url: Vec<(String, String, Option<String>)> = todo.into_iter().map(|(id, name)| {
        let url = link_url(&id);
        (id, name, url)
    }).collect();
    if with_url.iter().all(|(_, _, u)| u.is_none()) {
        BUSY.store(false, Ordering::SeqCst);
        if loud {
            if let Some(ui) = controller::ui_handle() {
                controller::toast(&ui, "Unlock the phone to update your calendars");
            }
        }
        return;
    }
    if let Some(ui) = controller::ui_handle() {
        ui.global::<Cal>().set_syncing(true);
    }
    let today = Local::now().date_naive();
    crate::bg(move || {
        let (from, to) = window(today);
        let mut done: Vec<(String, Result<(String, Vec<crate::ics::IcsEvent>), String>)> = Vec::new();
        for (id, _name, url) in with_url {
            let Some(url) = url else { continue };
            let r = fetch(&url).map(|text| {
                let c = crate::ics::parse(&text, from, to);
                let (f, t) = (from.format("%Y-%m-%d").to_string(), to.format("%Y-%m-%d").to_string());
                let mut ev: Vec<_> = c.events.into_iter().filter(|e| e.date >= f && e.date <= t).collect();
                ev.truncate(MAX_LINK_EVENTS);
                (c.name, ev)
            });
            done.push((id, r));
        }
        let _ = slint::invoke_from_event_loop(move || {
            BUSY.store(false, Ordering::SeqCst);
            let (Some(ui), Some(st)) = (controller::ui_handle(), controller::shared()) else { return };
            ui.global::<Cal>().set_syncing(false);
            let Ok(mut s) = st.try_borrow_mut() else { return };
            let mut failed = None;
            for (id, r) in done {
                // removed while it was downloading
                if !s.store.data.cal_links.iter().any(|l| l.id == id) {
                    continue;
                }
                match r {
                    Ok((name, events)) => {
                        s.store.set_link_events(&id, &events);
                        if let Some(l) = s.store.data.cal_links.iter_mut().find(|l| l.id == id) {
                            l.updated = now();
                            l.error.clear();
                            // a link added without a name takes the calendar's own
                            if l.name.is_empty() || l.name == l.host {
                                if !name.is_empty() {
                                    l.name = name;
                                }
                            }
                        }
                    }
                    Err(e) => {
                        if let Some(l) = s.store.data.cal_links.iter_mut().find(|l| l.id == id) {
                            failed = Some(format!("{}: {e}", l.name));
                            l.error = e;
                        }
                    }
                }
            }
            s.store.save();
            controller::push_calendar(&ui, &s);
            push(&ui, &s);
            drop(s);
            if loud {
                if let Some(f) = failed {
                    controller::toast(&ui, &f);
                }
            }
        });
    });
}

/// The Calendar opened: links over an hour old come again
pub fn opened(st: &Shared) {
    refresh(st, STALE_OPEN, false);
}

/// From the shell's clock, now and then with the screen on: links over a
/// few hours old come again. Nothing when there are none
pub fn tick(st: &Shared) {
    #[cfg(feature = "native")]
    if crate::ctl_wl::standby() {
        return;
    }
    let any = st.try_borrow().map(|s| !s.store.data.cal_links.is_empty()).unwrap_or(false);
    if any {
        refresh(st, STALE_AUTO, false);
    }
}

pub fn wire(ui: &AppWindow, st: &Shared) {
    let c = ui.global::<Cal>();
    c.on_add_link(with!(ui, st, |ui, s, name, url| {
        let Some(url) = crate::ics::link(&url) else {
            drop(s);
            controller::toast(&ui, "Paste the calendar's link (https:// or webcal://)");
            return;
        };
        let host = crate::ics::host(&url);
        let name = name.trim();
        let id = s.store.add_link(if name.is_empty() { &host } else { name }, &host);
        if !keep_url(&id, Some(&url)) {
            s.store.remove_link(&id);
            drop(s);
            controller::toast(&ui, "Unlock the phone to add a calendar");
            return;
        }
        s.store.save();
        push(&ui, &s);
        ui.global::<Cal>().set_link_added(true);
        drop(s);
        if let Some(st) = controller::shared() {
            refresh(&st, 0, true);
        }
    }));
    c.on_remove_link(with!(ui, st, |ui, s, id| {
        if s.store.remove_link(&id) {
            keep_url(&id, None);
            s.store.save();
            controller::push_calendar(&ui, &s);
            push(&ui, &s);
            drop(s);
            controller::toast(&ui, "Calendar removed");
        }
    }));
    c.on_refresh_links({
        let st = st.clone();
        move || refresh(&st, 0, true)
    });
    c.on_import_file(with!(ui, st, |ui, _s| {
        #[cfg(feature = "native")]
        crate::ctl_pick::ask(&ui, &tr("Import an .ics file"), false, false, "Downloads", |files| {
            for f in files.unwrap_or_default() {
                if is_ics(&f) {
                    open_path(f.into());
                } else if let Some(ui) = controller::ui_handle() {
                    controller::toast(&ui, "Pick an .ics file");
                }
            }
        });
        #[cfg(not(feature = "native"))]
        let _ = ui;
    }));
    c.on_import_confirm(with!(ui, st, |ui, s| {
        import_pending(&ui, &mut s);
    }));
    c.on_import_cancel(with!(ui, st, |ui, _s| {
        PENDING.with(|p| p.borrow_mut().clear());
        ui.global::<Cal>().set_import_open(false);
    }));
    c.on_open_links(with!(ui, st, |ui, s| {
        push(&ui, &s);
        ui.global::<Cal>().set_links_open(true);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_lines() {
        let l = CalLink { id: "l1".into(), name: "A".into(), host: "x.org".into(), updated: 0, error: String::new() };
        assert_eq!(status(&l, 100), "Not updated yet");
        let bad = CalLink { error: "Could not reach the site".into(), ..l.clone() };
        assert_eq!(status(&bad, 100), "Could not reach the site");
        let t = now();
        assert!(status(&CalLink { updated: t, ..l }, t).starts_with("Updated "));
    }

    #[test]
    fn text_of_files() {
        assert_eq!(text("\u{feff}BEGIN:VCALENDAR".as_bytes()), "BEGIN:VCALENDAR");
        assert_eq!(text(&[b'C', 0xe9]), "Cé");
        assert!(is_ics("Invite.ICS"));
        assert!(!is_ics("notes.txt"));
    }

    #[test]
    fn summary_lines() {
        use crate::ics::IcsEvent;
        let e = |t: &str| IcsEvent { date: "2026-12-13".into(), time: "10:00".into(), title: t.into(), ..Default::default() };
        let list: Vec<IcsEvent> = (0..6).map(|i| e(&format!("E{i}"))).collect();
        let s = summary(&list);
        assert_eq!(s.lines().count(), 5);
        assert!(s.starts_with("E0  ·  "));
        assert!(s.ends_with("and 2 more"));
    }
}
