//! The everyday apps on the screen: Tasks, Money, Convert, Codes, News and
//! Habits. The logic is in daily.rs; here the models, the files they are
//! kept in (one small JSON each, next to data.json) and the network.
use std::cell::RefCell;
use std::io::Read;
use std::path::PathBuf;
use std::rc::Rc;

use chrono::{Duration, Local, NaiveDate};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::controller::{self, toast};
use crate::daily::*;
use crate::i18n::tr;
use crate::{AppWindow, CodeRow, CodesG, ConvG, ConvRow, HabitDay, HabitRow, HabitsG, MoneyCat, MoneyG, MoneyRow, NewsFeed, NewsG, NewsRow, Shell, TaskRow, TasksG};

fn file(name: &str) -> PathBuf {
    crate::store::Store::data_dir().join(format!("{name}.json"))
}

fn load<T: DeserializeOwned + Default>(name: &str) -> T {
    let f = file(name);
    let Ok(t) = std::fs::read_to_string(&f) else { return T::default() };
    serde_json::from_str(&t).unwrap_or_else(|_| {
        // a file that can't be read is put aside, never written over
        let _ = std::fs::rename(&f, f.with_extension("json.bad"));
        T::default()
    })
}

/// Written whole or not at all, and on the disk before the old one goes
fn store<T: Serialize>(name: &str, v: &T) {
    let f = file(name);
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = f.with_extension("json.tmp");
    let done = serde_json::to_vec(v).map_err(std::io::Error::other).and_then(|b| {
        use std::io::Write;
        let mut o = std::fs::File::create(&tmp)?;
        o.write_all(&b)?;
        o.sync_all()?;
        std::fs::rename(&tmp, &f)
    });
    if done.is_err() {
        controller::toast_any(&tr("Not saved: the storage may be full"));
    }
}

fn today() -> NaiveDate {
    Local::now().date_naive()
}

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

fn words(v: impl IntoIterator<Item = String>) -> ModelRc<SharedString> {
    model(v.into_iter().map(SharedString::from).collect())
}

thread_local! {
    static TASKS: RefCell<Option<Tasks>> = const { RefCell::new(None) };
    static MONEY: RefCell<Option<Money>> = const { RefCell::new(None) };
    static MONTH: RefCell<String> = const { RefCell::new(String::new()) };
    static HABITS: RefCell<Option<Vec<Habit>>> = const { RefCell::new(None) };
    static NEWS: RefCell<Option<News>> = const { RefCell::new(None) };
    static NEWS_AT: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    static RATES: RefCell<Option<Rates>> = const { RefCell::new(None) };
    static CODES: RefCell<Option<Vec<Otp>>> = const { RefCell::new(None) };
    static CODE_ROWS: Rc<VecModel<CodeRow>> = Rc::new(VecModel::default());
}

/// The kept thing, read from its file the first time
fn with<T: DeserializeOwned + Default + 'static, R>(k: &'static std::thread::LocalKey<RefCell<Option<T>>>, name: &str, f: impl FnOnce(&mut T) -> R) -> R {
    k.with(|c| f(c.borrow_mut().get_or_insert_with(|| load(name))))
}

/// Changed and saved
fn change<T: DeserializeOwned + Serialize + Default + 'static, R>(k: &'static std::thread::LocalKey<RefCell<Option<T>>>, name: &str, f: impl FnOnce(&mut T) -> R) -> R {
    with(k, name, |t| {
        let r = f(t);
        store(name, t);
        r
    })
}

fn ui() -> Option<AppWindow> {
    controller::ui_handle()
}

/// The app was uninstalled: its data goes with it
pub fn forget(id: &str) {
    match id {
        "tasks" => TASKS.with(|x| *x.borrow_mut() = None),
        "money" => MONEY.with(|x| *x.borrow_mut() = None),
        "habits" => HABITS.with(|x| *x.borrow_mut() = None),
        "news" => NEWS.with(|x| *x.borrow_mut() = None),
        "convert" => RATES.with(|x| *x.borrow_mut() = None),
        "codes" => {
            CODES.with(|x| *x.borrow_mut() = None);
            crate::vault::set("codes", None);
            return;
        }
        _ => return,
    }
    let _ = std::fs::remove_file(file(id));
    // the screens are drawn again from the empty data (after the caller let go of the state)
    slint::Timer::single_shot(std::time::Duration::ZERO, || {
        if let Some(ui) = ui() {
            push_all(&ui);
        }
    });
}

fn push_all(ui: &AppWindow) {
    push_tasks(ui);
    push_money(ui);
    push_habits(ui);
    push_news(ui);
}

// ---------------------------------------------------------------- Tasks

fn push_tasks(ui: &AppWindow) {
    let now = today();
    let g = ui.global::<TasksG>();
    with(&TASKS, "tasks", |t| {
        let rows: Vec<TaskRow> = t
            .shown()
            .into_iter()
            .map(|x| {
                let (due, late) = due_label(&x.due, now);
                let days = NaiveDate::parse_from_str(&x.due, "%Y-%m-%d").map(|d| (d - now).num_days());
                let due_kind = match days {
                    Err(_) => 0,
                    Ok(0) => 1,
                    Ok(1) => 2,
                    Ok(7) => 3,
                    _ => -1,
                };
                TaskRow { id: x.id, text: x.text.into(), done: x.done, star: x.star, due: tr(&due).into(), late, due_kind }
            })
            .collect();
        g.set_done_count(rows.iter().filter(|r| r.done).count() as i32);
        g.set_rows(model(rows));
        g.set_lists(words(t.lists.iter().map(|l| tr(&l.name).to_string())));
        g.set_list(t.cur as i32);
    });
}

fn tasks(f: impl FnOnce(&mut Tasks)) {
    change(&TASKS, "tasks", f);
    if let Some(ui) = ui() {
        push_tasks(&ui);
    }
}

fn wire_tasks(ui: &AppWindow) {
    let g = ui.global::<TasksG>();
    g.on_pick(|i| tasks(|t| t.cur = i.max(0) as usize));
    g.on_add(|s| {
        if !s.trim().is_empty() {
            tasks(|t| {
                t.add(&s);
            });
        }
    });
    g.on_toggle(|id| tasks(|t| t.edit(id, |x| x.done = !x.done)));
    g.on_star(|id| tasks(|t| t.edit(id, |x| x.star = !x.star)));
    g.on_due(|id, k| {
        let d = match k {
            1 => Some(0),
            2 => Some(1),
            3 => Some(7),
            _ => None,
        };
        let due = d.map(|n| (today() + Duration::days(n)).format("%Y-%m-%d").to_string()).unwrap_or_default();
        tasks(|t| t.edit(id, |x| x.due = due));
    });
    g.on_rename(|id, s| {
        let s = s.trim().to_string();
        if !s.is_empty() {
            tasks(|t| t.edit(id, |x| x.text = s));
        }
    });
    g.on_remove(|id| tasks(|t| t.list().items.retain(|x| x.id != id)));
    g.on_clear_done(|| tasks(|t| t.list().items.retain(|x| !x.done)));
    g.on_add_list(|s| {
        let s = s.trim().to_string();
        if !s.is_empty() {
            tasks(|t| {
                t.lists.push(TaskList { name: s, items: Vec::new() });
                t.cur = t.lists.len() - 1;
            });
        }
    });
    g.on_remove_list(|| {
        tasks(|t| {
            t.mend();
            if t.lists.len() > 1 && t.lists[t.cur].items.is_empty() {
                t.lists.remove(t.cur);
                t.cur = t.cur.saturating_sub(1);
            }
        })
    });
}

// ---------------------------------------------------------------- Money

pub const SIGNS: [&str; 6] = ["$", "€", "£", "₹", "¥", "None"];

/// The currency sign picked in the app's options
fn sign() -> &'static str {
    let i = controller::shared().and_then(|st| st.try_borrow().ok().and_then(|s| s.store.data.prefs.get("money_cur").and_then(|v| v.parse::<usize>().ok()))).unwrap_or(0);
    SIGNS.get(i).filter(|s| **s != "None").copied().unwrap_or("")
}

fn cash(c: i64) -> SharedString {
    format!("{}{}{}", if c < 0 { "-" } else { "" }, sign(), amount(c.abs())).into()
}

fn month() -> String {
    MONTH.with(|m| {
        let mut m = m.borrow_mut();
        if m.is_empty() {
            *m = today().format("%Y-%m").to_string();
        }
        m.clone()
    })
}

pub fn push_money(ui: &AppWindow) {
    let g = ui.global::<MoneyG>();
    let m = month();
    let now = today();
    with(&MONEY, "money", |d| {
        let (spent, income) = d.totals(&m);
        let name = NaiveDate::parse_from_str(&format!("{m}-01"), "%Y-%m-%d").map(|x| format!("{} {}", tr(&x.format("%B").to_string()), x.format("%Y"))).unwrap_or_default();
        g.set_month(name.into());
        g.set_spent(cash(spent));
        g.set_income(cash(income));
        // against the budget when there is one, else against what came in
        let of = if d.budget > 0 { d.budget } else { income };
        g.set_left_label(tr(if d.budget > 0 { "Budget left" } else { "Balance" }).into());
        g.set_left(cash(of - spent));
        g.set_used(if of > 0 { spent as f32 / of as f32 } else { 0.0 });
        g.set_over(of > 0 && spent > of);
        g.set_budget(if d.budget > 0 { format!("{}.{:02}", d.budget / 100, d.budget % 100).into() } else { "".into() });
        let rows: Vec<MoneyRow> = d
            .month(&m)
            .iter()
            .map(|e| {
                let kind = tr(if e.income { "Income" } else { CATS[e.cat.min(CATS.len() - 1)] }).to_string();
                let (on, _) = due_label(&e.date, now);
                let on = tr(&on);
                MoneyRow {
                    id: e.id,
                    title: if e.note.is_empty() { kind.clone().into() } else { e.note.clone().into() },
                    sub: if e.note.is_empty() { on.into() } else { format!("{kind}  ·  {on}").into() },
                    amount: if e.income { format!("+{}", cash(e.cents)).into() } else { cash(e.cents) },
                    income: e.income,
                    cat: e.cat as i32,
                    head: "".into(),
                }
            })
            .collect();
        g.set_rows(model(rows));
        let cats = d.by_cat(&m);
        let top = cats.first().map(|c| c.1).unwrap_or(1).max(1);
        g.set_shares(model(cats.iter().map(|(c, v)| MoneyCat { name: tr(CATS[*c]).into(), amount: format!("{}  ·  {}%", cash(*v), (*v * 100 + spent / 2) / spent.max(1)).into(), share: *v as f32 / top as f32 }).collect()));
    });
    g.set_cats(words(CATS.iter().map(|c| tr(c).to_string())));
}

fn wire_money(ui: &AppWindow) {
    let g = ui.global::<MoneyG>();
    g.on_move(|by| {
        let m = month_add(&month(), by);
        MONTH.with(|x| *x.borrow_mut() = m);
        if let Some(ui) = self::ui() {
            push_money(&ui);
        }
    });
    g.on_add(|a, income, cat, note| {
        let Some(ui) = self::ui() else { return false };
        let Some(c) = cents(&a).filter(|c| *c > 0) else {
            toast(&ui, &tr("Write an amount, like 12.50"));
            return false;
        };
        // looking at another month: the entry goes there, on its last day (or its first, when it is still to come)
        let now = today();
        let m = month();
        let first = NaiveDate::parse_from_str(&format!("{m}-01"), "%Y-%m-%d").unwrap_or(now);
        let date = if now.format("%Y-%m").to_string() == m {
            now
        } else if first > now {
            first
        } else {
            NaiveDate::parse_from_str(&format!("{}-01", month_add(&m, 1)), "%Y-%m-%d").ok().and_then(|d| d.pred_opt()).unwrap_or(first)
        };
        change(&MONEY, "money", |d| d.add(c, income, cat.max(0) as usize, &note, date));
        push_money(&ui);
        true
    });
    g.on_remove(|id| {
        change(&MONEY, "money", |d| d.entries.retain(|e| e.id != id));
        if let Some(ui) = self::ui() {
            push_money(&ui);
        }
    });
    g.on_set_budget(|a| {
        let Some(ui) = self::ui() else { return false };
        let c = if a.trim().is_empty() { Some(0) } else { cents(&a) };
        let Some(c) = c else {
            toast(&ui, &tr("Write an amount, like 12.50"));
            return false;
        };
        change(&MONEY, "money", |d| d.budget = c);
        push_money(&ui);
        true
    });
    g.on_export(|| {
        let Some(ui) = self::ui() else { return };
        let m = month();
        let text = with(&MONEY, "money", |d| d.csv(&m));
        let Some(home) = std::env::var_os("HOME") else { return };
        let dir = PathBuf::from(home).join("Documents");
        let ok = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(format!("Money {m}.csv")), text)).is_ok();
        toast(&ui, &if ok { format!("{} Documents/Money {m}.csv", tr("Saved in")) } else { tr("Not saved: the storage may be full").to_string() });
    });
}

// ---------------------------------------------------------------- Convert

/// How many of each currency one euro buys, as the European Central Bank says
#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
struct Rates {
    date: String,
    /// When it was asked, seconds since 1970
    got: i64,
    list: Vec<(String, f64)>,
}

fn get(app: &str, url: &str, most: u64) -> Result<Vec<u8>, String> {
    if !crate::perms::allowed(app, "net") {
        return Err(tr("The network is turned off for this app in Settings").to_string());
    }
    let r = ureq::get(url).set("User-Agent", "CheipOS").timeout(std::time::Duration::from_secs(20)).call().map_err(|e| e.to_string())?;
    let mut b = Vec::new();
    r.into_reader().take(most).read_to_end(&mut b).map_err(|e| e.to_string())?;
    Ok(b)
}

fn parse_rates(b: &[u8], now: i64) -> Option<Rates> {
    let j: serde_json::Value = serde_json::from_slice(b).ok()?;
    let mut list: Vec<(String, f64)> = j["rates"].as_object()?.iter().filter_map(|(k, v)| v.as_f64().filter(|v| *v > 0.0).map(|v| (k.clone(), v))).collect();
    if list.is_empty() {
        return None;
    }
    list.push((j["base"].as_str().unwrap_or("EUR").to_string(), 1.0));
    list.sort_by_key(|c| currency_order(&c.0));
    Some(Rates { date: j["date"].as_str().unwrap_or("").into(), got: now, list })
}

fn push_conv(ui: &AppWindow) {
    let g = ui.global::<ConvG>();
    let kind = g.get_kind() as usize;
    let v = typed(&g.get_value()).unwrap_or(0.0);
    let from = g.get_from().max(0) as usize;
    let rows: Vec<ConvRow> = if kind == 0 {
        with(&RATES, "convert", |r| {
            g.set_note(if r.date.is_empty() { "".into() } else { format!("{} {}", tr("European Central Bank,"), r.date).into() });
            let base = r.list.get(from).map(|c| c.1).unwrap_or(1.0);
            r.list.iter().map(|(c, x)| ConvRow { short: c.into(), name: tr(currency_name(c)).into(), value: number(v / base * x).into() }).collect()
        })
    } else {
        g.set_note("".into());
        units(kind).iter().enumerate().map(|(i, u)| ConvRow { short: u.0.into(), name: tr(u.1).into(), value: number(convert(kind, v, from, i)).into() }).collect()
    };
    // same units, new numbers: only the changed rows are drawn again
    let old = g.get_rows();
    if old.row_count() == rows.len() && old.row_data(0).map(|r| r.short) == rows.first().map(|r| r.short.clone()) {
        for (i, r) in rows.into_iter().enumerate() {
            if old.row_data(i).as_ref() != Some(&r) {
                old.set_row_data(i, r);
            }
        }
    } else {
        g.set_rows(model(rows));
    }
}

/// New rates when the kept ones are half a day old
fn rates(ui: &AppWindow) {
    let g = ui.global::<ConvG>();
    let now = Local::now().timestamp();
    let fresh = with(&RATES, "convert", |r| !r.list.is_empty() && (now - r.got).abs() < 12 * 3600);
    if fresh || g.get_busy() {
        return;
    }
    g.set_busy(true);
    crate::bg(move || {
        let r = get("convert", "https://api.frankfurter.dev/v1/latest", 200_000).ok().and_then(|b| parse_rates(&b, now));
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = self::ui() else { return };
            ui.global::<ConvG>().set_busy(false);
            match r {
                Some(r) => change(&RATES, "convert", |x| *x = r),
                None if with(&RATES, "convert", |x| x.list.is_empty()) => toast(&ui, &tr("The rates could not be loaded")),
                None => {}
            }
            push_conv(&ui);
        });
    });
}

fn wire_conv(ui: &AppWindow) {
    let g = ui.global::<ConvG>();
    g.set_kinds(words(KINDS.iter().map(|k| tr(k).to_string())));
    // currencies only go online once they are asked for
    g.set_kind(1);
    let again = || {
        if let Some(ui) = self::ui() {
            if ui.global::<ConvG>().get_kind() == 0 {
                rates(&ui);
            }
            push_conv(&ui);
        }
    };
    g.on_opened(again);
    g.on_pick(move |k| {
        if let Some(ui) = self::ui() {
            let g = ui.global::<ConvG>();
            g.set_kind(k.clamp(0, KINDS.len() as i32 - 1));
            g.set_from(0);
        }
        again();
    });
    // the unit tapped becomes the one typed in, with the number as it is
    g.on_use(|i| {
        if let Some(ui) = self::ui() {
            ui.global::<ConvG>().set_from(i);
            push_conv(&ui);
        }
    });
    g.on_edited(|_| {
        if let Some(ui) = self::ui() {
            push_conv(&ui);
        }
    });
}

// ---------------------------------------------------------------- Codes

/// The accounts, from the vault once it is open
fn codes<R>(f: impl FnOnce(&mut Vec<Otp>) -> R) -> Option<R> {
    CODES.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_none() {
            if !crate::vault::unlocked() {
                return None;
            }
            *c = Some(match crate::vault::get("codes") {
                Some(t) => serde_json::from_str(&t).ok()?,
                None => Vec::new(),
            });
        }
        c.as_mut().map(f)
    })
}

fn save_codes(v: &[Otp]) -> bool {
    serde_json::to_string(v).is_ok_and(|t| crate::vault::set("codes", Some(&t)))
}

fn push_codes(ui: &AppWindow) {
    let now = Local::now();
    let (unix, part) = (now.timestamp().max(0) as u64, now.timestamp_subsec_millis() as f32 / 1000.0);
    let g = ui.global::<CodesG>();
    let rows = codes(|v| {
        v.iter()
            .map(|o| {
                let secs = o.period - unix % o.period;
                CodeRow { issuer: o.issuer.clone().into(), account: o.account.clone().into(), code: spaced(&o.code(unix)).into(), left: ((secs as f32 - part) / o.period as f32).clamp(0.0, 1.0), secs: secs as i32 }
            })
            .collect::<Vec<_>>()
    });
    g.set_locked(rows.is_none());
    let rows = rows.unwrap_or_default();
    CODE_ROWS.with(|m| {
        if m.row_count() == rows.len() {
            for (i, r) in rows.into_iter().enumerate() {
                m.set_row_data(i, r);
            }
        } else {
            m.set_vec(rows);
        }
    });
}

fn wire_codes(ui: &AppWindow) {
    let g = ui.global::<CodesG>();
    CODE_ROWS.with(|m| g.set_rows(m.clone().into()));
    g.on_tick(|| {
        if let Some(ui) = self::ui() {
            push_codes(&ui);
        }
    });
    g.on_add(|name, account, key| {
        let Some(ui) = self::ui() else { return false };
        let g = ui.global::<CodesG>();
        let o = match Otp::new(&name, &account, &key) {
            Ok(o) => o,
            Err(e) => {
                g.set_error(tr(e).into());
                return false;
            }
        };
        let kept = codes(|v| {
            if v.iter().any(|x| x.secret == o.secret) {
                return Err("This account is already here");
            }
            v.push(o);
            if !save_codes(v) {
                v.pop();
                return Err("Not saved: the storage may be full");
            }
            Ok(())
        })
        .unwrap_or(Err("Locked"));
        g.set_error(kept.err().map(|e| tr(e).into()).unwrap_or_default());
        push_codes(&ui);
        kept.is_ok()
    });
    g.on_copy(|i| {
        let unix = Local::now().timestamp().max(0) as u64;
        if let (Some(ui), Some(Some(c))) = (self::ui(), codes(|v| v.get(i as usize).map(|o| o.code(unix)))) {
            controller::clip_copied(&c);
            toast(&ui, &tr("Code copied"));
        }
    });
    g.on_remove(|i| {
        let Some(ui) = self::ui() else { return };
        let ok = codes(|v| {
            let i = i.max(0) as usize;
            if i >= v.len() {
                return true;
            }
            let o = v.remove(i);
            let ok = save_codes(v);
            if !ok {
                v.insert(i, o);
            }
            ok
        });
        if ok != Some(true) {
            toast(&ui, &tr("Not removed, try again"));
        }
        push_codes(&ui);
    });
}

// ---------------------------------------------------------------- News

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
struct News {
    /// Offered sources that are on, by address
    on: Vec<String>,
    /// The user's own: (name, address, on)
    own: Vec<(String, String, bool)>,
    stories: Vec<Story>,
    read: Vec<String>,
    /// Last look, seconds since 1970
    at: i64,
}

impl News {
    fn sources(&self) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = FEEDS.iter().filter(|f| self.on.iter().any(|x| x == f.1)).map(|f| (f.0.to_string(), f.1.to_string())).collect();
        v.extend(self.own.iter().filter(|f| f.2).map(|f| (f.0.clone(), f.1.clone())));
        v
    }

    /// Stories of the sources that are on, and marks of the stories kept
    fn tidy(&mut self) {
        let on: Vec<String> = self.sources().into_iter().map(|s| s.0).collect();
        self.stories.retain(|s| on.contains(&s.source));
        let mut seen = std::collections::HashSet::new();
        self.stories.sort_by_key(|s| -s.at);
        self.stories.retain(|s| seen.insert(s.link.clone()));
        self.read.retain(|l| seen.contains(l));
    }
}

fn push_news(ui: &AppWindow) {
    let g = ui.global::<NewsG>();
    let now = Local::now().timestamp();
    with(&NEWS, "news", |n| {
        let on = n.sources();
        let tab = (g.get_tab().max(0) as usize).min(on.len());
        g.set_tab(tab as i32);
        g.set_any(!on.is_empty());
        let mut tabs = if on.len() > 1 { vec![tr("All").to_string()] } else { Vec::new() };
        tabs.extend(on.iter().map(|s| s.0.clone()));
        // one source: its chip is the first
        let only = if on.len() > 1 && tab > 0 { Some(on[tab - 1].0.clone()) } else { None };
        if on.len() <= 1 {
            g.set_tab(0);
        }
        g.set_tabs(words(tabs));
        let pick: Vec<usize> = n.stories.iter().enumerate().filter(|(_, s)| only.as_ref().is_none_or(|o| *o == s.source)).map(|(i, _)| i).take(120).collect();
        let rows = pick.iter().map(|i| row(&n.stories[*i], n.read.contains(&n.stories[*i].link), now, false)).collect();
        g.set_rows(model(rows));
        NEWS_AT.with(|a| *a.borrow_mut() = pick);
        let mut feeds: Vec<NewsFeed> = FEEDS.iter().map(|f| NewsFeed { name: f.0.into(), sub: host(f.1).into(), on: n.on.iter().any(|x| x == f.1), own: false }).collect();
        feeds.extend(n.own.iter().map(|f| NewsFeed { name: f.0.clone().into(), sub: host(&f.1).into(), on: f.2, own: true }));
        g.set_feeds(model(feeds));
    });
}

/// The text only for the story that is open: the list stays light
fn row(s: &Story, read: bool, now: i64, text: bool) -> NewsRow {
    let when = ago(s.at, now);
    NewsRow {
        title: s.title.clone().into(),
        sub: if when.is_empty() { s.source.clone().into() } else { format!("{}  ·  {when}", s.source).into() },
        read,
        text: if text { s.text.clone().into() } else { "".into() },
    }
}

fn host(u: &str) -> String {
    url::Url::parse(u).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string())).unwrap_or_default()
}

fn refresh_news(ui: &AppWindow) {
    let g = ui.global::<NewsG>();
    if g.get_busy() {
        return;
    }
    let list = with(&NEWS, "news", |n| n.sources());
    if list.is_empty() {
        return;
    }
    g.set_busy(true);
    g.set_note("".into());
    crate::bg(move || {
        let mut missed: Vec<String> = Vec::new();
        let mut got: Vec<(String, String, Vec<Story>)> = Vec::new();
        for (name, url) in list {
            let r = get("news", &url, 3_000_000).map(|b| feed(&String::from_utf8_lossy(&b), &name));
            match r {
                Ok((own, v)) if !v.is_empty() => got.push((url, own, v)),
                _ => missed.push(name),
            }
        }
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = self::ui() else { return };
            let g = ui.global::<NewsG>();
            g.set_busy(false);
            change(&NEWS, "news", |n| {
                if !got.is_empty() {
                    n.at = Local::now().timestamp();
                }
                for (url, own, mut v) in got {
                    let old = v[0].source.clone();
                    // a feed the user added takes its own name once it is known
                    let taken = |x: &str, n: &News| FEEDS.iter().any(|f| f.0 == x) || n.own.iter().any(|f| f.0 == x && f.1 != url);
                    let name = if own.is_empty() || taken(&own, n) { old.clone() } else { own.chars().take(40).collect() };
                    if let Some(f) = n.own.iter_mut().find(|f| f.1 == url) {
                        f.0 = name.clone();
                        v.iter_mut().for_each(|s| s.source = name.clone());
                    }
                    n.stories.retain(|s| s.source != old && s.source != v[0].source);
                    n.stories.extend(v);
                }
                n.tidy();
            });
            g.set_note(if missed.is_empty() { "".into() } else { format!("{} {}", tr("No answer from"), missed.join(", ")).into() });
            push_news(&ui);
        });
    });
}

fn wire_news(ui: &AppWindow) {
    let g = ui.global::<NewsG>();
    g.on_opened(|| {
        let Some(ui) = self::ui() else { return };
        push_news(&ui);
        if with(&NEWS, "news", |n| (Local::now().timestamp() - n.at).abs() > 1800) {
            refresh_news(&ui);
        }
    });
    g.on_refresh(|| {
        if let Some(ui) = self::ui() {
            refresh_news(&ui);
        }
    });
    g.on_pick(|i| {
        if let Some(ui) = self::ui() {
            ui.global::<NewsG>().set_tab(i);
            push_news(&ui);
        }
    });
    g.on_read(|i| {
        let Some(ui) = self::ui() else { return };
        let g = ui.global::<NewsG>();
        let Some(k) = NEWS_AT.with(|a| a.borrow().get(i.max(0) as usize).copied()) else { return };
        let now = Local::now().timestamp();
        let open = change(&NEWS, "news", |n| {
            let s = n.stories.get(k)?;
            if !n.read.contains(&s.link) {
                n.read.push(s.link.clone());
            }
            Some((row(s, true, now, true), row(s, true, now, false)))
        });
        if let Some((full, light)) = open {
            g.set_cur(full);
            g.get_rows().set_row_data(i as usize, light);
            g.set_reading(true);
            OPEN.with(|o| *o.borrow_mut() = with(&NEWS, "news", |n| n.stories.get(k).map(|s| s.link.clone()).unwrap_or_default()));
        }
    });
    g.on_web(|| {
        let Some(ui) = self::ui() else { return };
        let url = OPEN.with(|o| o.borrow().clone());
        if url.is_empty() {
            return;
        }
        ui.global::<crate::WebG>().invoke_go(url.into());
        let w = ui.window().size().to_logical(ui.window().scale_factor());
        ui.global::<Shell>().invoke_open_app("browser".into(), w.width / 2.0 - 28.0, w.height / 2.0 - 28.0, 56.0);
    });
    g.on_switch(|i, on| {
        let Some(ui) = self::ui() else { return };
        let i = i.max(0) as usize;
        change(&NEWS, "news", |n| {
            match FEEDS.get(i) {
                Some(f) => {
                    n.on.retain(|x| x != f.1);
                    if on {
                        n.on.push(f.1.into());
                    }
                }
                None => {
                    if let Some(f) = n.own.get_mut(i - FEEDS.len()) {
                        f.2 = on;
                    }
                }
            }
            n.tidy();
        });
        push_news(&ui);
    });
    g.on_add(|s| {
        let Some(ui) = self::ui() else { return false };
        let s = s.trim();
        let s = if s.contains("://") { s.to_string() } else { format!("https://{s}") };
        let ok = url::Url::parse(&s).ok().filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some_and(|h| h.contains('.')));
        let Some(u) = ok else {
            toast(&ui, &tr("This is not a web address"));
            return false;
        };
        let u = u.to_string();
        let new = change(&NEWS, "news", |n| {
            if FEEDS.iter().any(|f| f.1 == u) || n.own.iter().any(|f| f.1 == u) {
                return false;
            }
            // two feeds of one site need two names
            let h = host(&u);
            let k = n.own.iter().filter(|f| f.0.starts_with(&h)).count();
            n.own.push((if k == 0 { h } else { format!("{h} {}", k + 1) }, u, true));
            true
        });
        toast(&ui, &tr(if new { "Added" } else { "Already in the list" }));
        push_news(&ui);
        new
    });
    g.on_remove(|i| {
        let Some(ui) = self::ui() else { return };
        change(&NEWS, "news", |n| {
            if let Some(k) = (i.max(0) as usize).checked_sub(FEEDS.len()).filter(|k| *k < n.own.len()) {
                n.own.remove(k);
            }
            n.tidy();
        });
        push_news(&ui);
    });
}

thread_local! {
    /// The page of the story being read
    static OPEN: RefCell<String> = const { RefCell::new(String::new()) };
}

// ---------------------------------------------------------------- Habits

fn push_habits(ui: &AppWindow) {
    let g = ui.global::<HabitsG>();
    let now = today();
    with(&HABITS, "habits", |v| {
        let done = v.iter().filter(|h| h.done(now)).count();
        g.set_summary(if done == v.len() { tr("All done today").into() } else { format!("{done} / {} {}", v.len(), tr("done today")).into() });
        g.set_share(done as f32 / v.len().max(1) as f32);
        let rows = v
            .iter()
            .map(|h| HabitRow {
                id: h.id,
                name: h.name.clone().into(),
                streak: h.streak(now),
                days: model(
                    (0..7)
                        .rev()
                        .map(|k| {
                            use chrono::Datelike;
                            let d = now - Duration::days(k);
                            let w = tr(crate::calendar::WEEKDAYS[d.weekday().num_days_from_monday() as usize]);
                            HabitDay { label: w.chars().take(3).collect::<String>().into(), num: d.day().to_string().into(), done: h.done(d), today: k == 0 }
                        })
                        .collect(),
                ),
            })
            .collect();
        g.set_rows(model(rows));
    });
}

fn wire_habits(ui: &AppWindow) {
    let g = ui.global::<HabitsG>();
    g.on_opened(|| {
        if let Some(ui) = self::ui() {
            push_habits(&ui);
        }
    });
    g.on_add(|s| {
        if s.trim().is_empty() {
            return false;
        }
        change(&HABITS, "habits", |v| add_habit(v, &s));
        if let Some(ui) = self::ui() {
            push_habits(&ui);
        }
        true
    });
    g.on_toggle(|id, back| {
        let d = today() - Duration::days(back.clamp(0, 6) as i64);
        change(&HABITS, "habits", |v| {
            if let Some(h) = v.iter_mut().find(|h| h.id == id) {
                h.toggle(d);
            }
        });
        if let Some(ui) = self::ui() {
            push_habits(&ui);
        }
    });
    g.on_remove(|id| {
        change(&HABITS, "habits", |v| v.retain(|h| h.id != id));
        if let Some(ui) = self::ui() {
            push_habits(&ui);
        }
    });
}

pub fn wire(ui: &AppWindow) {
    wire_tasks(ui);
    wire_money(ui);
    wire_conv(ui);
    wire_codes(ui);
    wire_news(ui);
    wire_habits(ui);
}

/// One of these apps is being opened: its data as of today (the files are
/// not read at start, that would slow every start for apps not in use)
pub fn opened(id: &str) {
    let Some(ui) = ui() else { return };
    match id {
        "tasks" => push_tasks(&ui),
        "money" => push_money(&ui),
        _ => {}
    }
}

/// Sample data for the screenshots
pub fn preview(ui: &AppWindow) {
    let now = today();
    let on = |n: i64| (now + Duration::days(n)).format("%Y-%m-%d").to_string();
    let mut t = Tasks::default();
    for (x, due, star) in [("Pay the electricity bill", on(0), true), ("Book the dentist", on(1), false), ("Return the library books", on(-1), false), ("Call grandma", String::new(), false), ("Water the plants", String::new(), false)] {
        t.add(x);
        let id = t.lists[0].items.len() as i32;
        t.edit(id, |k| {
            k.due = due;
            k.star = star;
            k.done = id == 5;
        });
    }
    TASKS.with(|x| *x.borrow_mut() = Some(t));
    push_tasks(ui);
    let mut m = Money { budget: 120000, ..Default::default() };
    m.add(245000, true, 0, "Salary", now);
    for (c, k, n) in [(4350, 0, "Groceries"), (62000, 6, "Rent share"), (1890, 5, "Cinema"), (3500, 2, "Bus pass"), (1275, 0, ""), (8999, 3, "Winter shoes")] {
        m.add(c, false, k, n, now);
    }
    MONEY.with(|x| *x.borrow_mut() = Some(m));
    push_money(ui);
    let mut h = Vec::new();
    for (n, d) in [("Walk 30 minutes", vec![0, 1, 2, 3, 5, 6]), ("Read ten pages", vec![1, 2, 4]), ("No sugar", vec![0, 1])] {
        add_habit(&mut h, n);
        for k in d {
            h.last_mut().unwrap().toggle(now - Duration::days(k));
        }
    }
    HABITS.with(|x| *x.borrow_mut() = Some(h));
    push_habits(ui);
    let o = |a: &str, b: &str, k: &str| Otp::new(a, b, k).unwrap();
    CODES.with(|x| *x.borrow_mut() = Some(vec![o("GitHub", "ann", "JBSWY3DPEHPK3PXP"), o("Mail", "ann@example.com", "GEZDGNBVGY3TQOJQ"), o("Bank", "", "KRSXG5CTMVRXEZLU")]));
    push_codes(ui);
    let story = |t: &str, s: &str, mins: i64, x: &str| Story { title: t.into(), link: format!("https://example.com/{mins}"), text: x.into(), at: Local::now().timestamp() - mins * 60, source: s.into() };
    let long = "The city opened its new river path this morning, two years after work began.\n\nIt links the old harbour with the station and is lit at night. Bikes and walkers have a lane each.\n\nA second part, up to the university, is planned for next summer.";
    let n = News {
        on: FEEDS[..3].iter().map(|f| f.1.to_string()).collect(),
        stories: vec![
            story("New river path opens after two years of work", "BBC World", 12, long),
            story("Sample headline that is long enough to need a second line on a small phone", "The Guardian", 47, long),
            story("Scientists map the floor of a mountain lake", "Al Jazeera", 95, long),
            story("Library lends tools and instruments", "BBC World", 300, long),
            story("A quiet year for storms", "The Guardian", 1500, long),
        ],
        at: Local::now().timestamp(),
        ..Default::default()
    };
    NEWS.with(|x| *x.borrow_mut() = Some(n));
    push_news(ui);
    RATES.with(|x| *x.borrow_mut() = parse_rates(br#"{"base":"EUR","date":"2026-12-24","rates":{"USD":1.0695,"GBP":0.8372,"INR":99.35,"CAD":1.5362,"JPY":173.2,"CHF":0.9249}}"#, Local::now().timestamp()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_text() {
        let r = parse_rates(br#"{"base":"EUR","date":"2026-12-24","rates":{"CHF":0.9,"USD":1.1,"BAD":0}}"#, 5).unwrap();
        assert_eq!(r.list.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["USD", "EUR", "CHF"]);
        assert!(parse_rates(b"<html>", 5).is_none());
        assert!(parse_rates(br#"{"rates":{}}"#, 5).is_none());
    }

    #[test]
    fn news_keeps_what_is_on() {
        let s = |l: &str, src: &str, at| Story { link: l.into(), source: src.into(), at, title: "t".into(), text: String::new() };
        let mut n = News { on: vec![FEEDS[0].1.into()], stories: vec![s("a", "BBC World", 1), s("b", "NPR", 9), s("c", "BBC World", 5), s("a", "BBC World", 1)], read: vec!["a".into(), "b".into()], ..Default::default() };
        n.tidy();
        assert_eq!(n.stories.iter().map(|x| x.link.as_str()).collect::<String>(), "ca");
        assert_eq!(n.read, ["a"]);
    }
}
