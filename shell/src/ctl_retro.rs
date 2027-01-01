//! Native Lemuroid-style Retro launcher controller inside the Cheip OS shell.
//! Intercepts RetroArch so users see a clean, phone-first game list grouped by
//! console instead of RetroArch's menu, and jumps straight into gameplay.

use std::cell::RefCell;

use slint::{ComponentHandle, ModelRc, VecModel};

use crate::retro;
use crate::{AppWindow, Retro, RetroGame, Shell};

#[derive(Default)]
struct State {
    active_id: String,
    games: Vec<retro::Entry>,
    filter: i32,
    next_args: Option<Vec<String>>,
    open_menu: bool,
}

thread_local! {
    static ST: RefCell<State> = RefCell::new(State::default());
}

fn st<R>(f: impl FnOnce(&mut State) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

pub fn active_on_ui(ui: &AppWindow) -> bool {
    let id = ui.global::<Shell>().get_app_id();
    retro::is_retro_app(id.as_str())
}

/// Intercept launching RetroArch: show the native Retro library first.
pub fn takes(ui: &AppWindow, app: &str) -> bool {
    if !retro::is_retro_app(app) {
        return false;
    }
    if st(|s| s.next_args.is_some() || s.open_menu) {
        return false;
    }
    #[cfg(feature = "native")]
    if crate::ctl_wl::app_pids().iter().any(|(a, _)| a == app) {
        return false;
    }
    st(|s| s.active_id = app.to_string());
    show_library(ui);
    true
}

fn show_library(ui: &AppWindow) {
    let g = ui.global::<Shell>();
    g.set_wl_app(false);
    g.set_wl_full(false);
    g.set_wl_has_frame(false);
    ui.global::<Retro>().set_playing(false);
    refresh(ui);
}

pub fn args(app: &str) -> Vec<String> {
    if !retro::is_retro_app(app) {
        return Vec::new();
    }
    st(|s| {
        if s.open_menu {
            s.open_menu = false;
            return Vec::new();
        }
        s.next_args.take().unwrap_or_default()
    })
}

pub fn ended(ui: &AppWindow) -> bool {
    if !active_on_ui(ui) || !ui.global::<Retro>().get_playing() {
        return false;
    }
    show_library(ui);
    true
}

fn push_filtered(ui: &AppWindow) {
    let filter = st(|s| s.filter);
    let wanted = match filter {
        1 => Some("PS1"),
        2 => Some("SNES"),
        3 => Some("NES"),
        4 => Some("Sega"),
        5 => Some("GBA"),
        6 => Some("DS"),
        7 => Some("Dreamcast"),
        _ => None,
    };
    let rows: Vec<RetroGame> = st(|s| {
        s.games
            .iter()
            .enumerate()
            .filter(|(_, g)| wanted.is_none_or(|w| g.console == w))
            .map(|(idx, g)| RetroGame {
                idx: idx as i32,
                title: g.title.clone().into(),
                console: g.console.into(),
                letter: g.title.chars().next().unwrap_or('G').to_ascii_uppercase().to_string().into(),
            })
            .collect()
    });
    let r = ui.global::<Retro>();
    r.set_filter(filter);
    r.set_count(rows.len() as i32);
    r.set_games(ModelRc::new(VecModel::from(rows)));
}

pub fn refresh(ui: &AppWindow) {
    let r = ui.global::<Retro>();
    r.set_scanning(true);
    std::thread::spawn(|| {
        let found = retro::roms_root().map(|p| retro::scan(&p)).unwrap_or_default();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = crate::controller::ui_handle() else { return };
            st(|s| s.games = found);
            ui.global::<Retro>().set_scanning(false);
            push_filtered(&ui);
        });
    });
}

fn launch_with(ui: &AppWindow, args: Vec<String>, open_menu: bool) {
    let app = st(|s| {
        s.next_args = if open_menu { None } else { Some(args) };
        s.open_menu = open_menu;
        if s.active_id.is_empty() {
            ui.global::<Shell>().get_app_id().to_string()
        } else {
            s.active_id.clone()
        }
    });
    ui.global::<Retro>().set_playing(true);
    #[cfg(feature = "native")]
    crate::ctl_wl::open(ui, &app, false);
}

pub fn wire(ui: &AppWindow) {
    let r = ui.global::<Retro>();
    r.on_filter_changed(|idx| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        st(|s| s.filter = idx);
        push_filtered(&ui);
    });
    r.on_refresh(|| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        refresh(&ui);
    });
    r.on_play(|idx| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        let Some(entry) = st(|s| s.games.get(idx as usize).cloned()) else { return };
        launch_with(&ui, retro::launch_args(&entry), false);
    });
    r.on_open_settings(|| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        launch_with(&ui, Vec::new(), true);
    });
}
