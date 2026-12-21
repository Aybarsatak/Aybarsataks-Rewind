#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod apps;
mod audio;
mod config;
mod encoder;
mod library;
mod recorder;
mod render;
mod share;
mod sound;
mod ui;
mod uninstall;
mod upload;
mod util;

/// The name people see (window title, tray). Files and settings still use "Rewind".
pub const APP_NAME: &str = "Aybarsatak's Rewind";

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use global_hotkey::hotkey::{Code, HotKey};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use serde_json::json;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

pub enum UserEvent {
    SaveClip,
    OpenUi,
    Quit,
    Js(String),
    ClipSaved(String),
    SaveFailed(String),
    ConfigChanged(config::Config),
}

pub struct App {
    pub cfg: Mutex<config::Config>,
    pub rec: Arc<recorder::Recorder>,
    pub lib: Arc<library::Library>,
    pub share: Mutex<Sender<share::Job>>,
}

/// A simple round "record" icon, drawn in code so the app is a single file.
fn icon_rgba(size: u32) -> Vec<u8> {
    let mut px = vec![0u8; (size * size * 4) as usize];
    let c = (size as f32 - 1.0) / 2.0;
    for y in 0..size {
        for x in 0..size {
            let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
            let r = size as f32 / 2.0;
            let (col, a) = if d < r * 0.42 {
                ([255, 77, 94], 1.0)
            } else if d < r * 0.62 {
                ([20, 21, 27], 1.0)
            } else if d < r * 0.95 {
                ([240, 240, 245], 1.0)
            } else if d < r {
                ([240, 240, 245], r - d)
            } else {
                ([0, 0, 0], 0.0)
            };
            let i = ((y * size + x) * 4) as usize;
            px[i..i + 4].copy_from_slice(&[col[0], col[1], col[2], (a.clamp(0.0, 1.0) * 255.0) as u8]);
        }
    }
    px
}

pub fn window_icon() -> tao::window::Icon {
    tao::window::Icon::from_rgba(icon_rgba(64), 64, 64).unwrap()
}

fn parse_hotkey(s: &str) -> Option<HotKey> {
    s.parse().ok()
}

fn length_text(cfg: &config::Config) -> String {
    match cfg.clip_seconds {
        0 => "whole session".into(),
        s if s % 60 == 0 => format!("last {} min", s / 60),
        s => format!("last {s}s"),
    }
}

fn tooltip(cfg: &config::Config, hotkey_ok: bool) -> String {
    if hotkey_ok {
        format!("{APP_NAME}: recording. {} saves the {}", cfg.hotkey, length_text(cfg))
    } else {
        format!("{APP_NAME}: recording. ({} is taken by another app: pick another key in Settings)", cfg.hotkey)
    }
}

fn main() {
    // Commands the installer and uninstaller run; they don't start Rewind itself.
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--cleanup") {
        uninstall::cleanup_cli();
        return;
    }
    if let Some(v) = args.iter().find_map(|a| a.strip_prefix("--autostart=")) {
        let data = util::data_dir();
        let _ = std::fs::create_dir_all(&data);
        let mut cfg = config::load(&data);
        cfg.start_with_windows = v == "on";
        config::save(&data, &cfg);
        util::set_autostart(cfg.start_with_windows);
        return;
    }
    if !util::single_instance() {
        return;
    }
    let data = util::data_dir();
    let _ = std::fs::create_dir_all(&data);
    let cfg = config::load(&data);
    let clips = if cfg.clips_dir.trim().is_empty() { util::videos_dir().join("Clips") } else { PathBuf::from(cfg.clips_dir.trim()) };
    let lib = Arc::new(library::Library::new(clips, &data));
    let rec = recorder::Recorder::start(cfg.clone(), &data);
    let (share_tx, share_rx) = share::channel_pair();
    let app = Arc::new(App { cfg: Mutex::new(cfg.clone()), rec, lib, share: Mutex::new(share_tx) });
    {
        let c = cfg.clone();
        std::thread::spawn(move || sound::prepare(&c));
    }
    if cfg.start_with_windows {
        util::set_autostart(true); // keeps the path current if Rewind was moved
    }

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    share::run(app.clone(), proxy.clone(), share_rx);

    // Global hotkey (F8 by default), changeable in Settings.
    let hk_manager = GlobalHotKeyManager::new().expect("hotkey manager");
    let mut hotkey: HotKey = parse_hotkey(&cfg.hotkey).unwrap_or(HotKey::new(None, Code::F8));
    let mut hotkey_ok = hk_manager.register(hotkey).is_ok();
    {
        let p = proxy.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            if e.state == HotKeyState::Pressed {
                let _ = p.send_event(UserEvent::SaveClip);
            }
        }));
    }

    // Tray icon and menu.
    let menu = Menu::new();
    let open_item = MenuItem::new("Open Rewind", true, None);
    let save_item = MenuItem::new(format!("Save clip now ({})", cfg.hotkey), true, None);
    let quit_item = MenuItem::new("Quit Rewind", true, None);
    let _ = menu.append_items(&[&open_item, &save_item, &PredefinedMenuItem::separator(), &quit_item]);
    let (open_id, save_id, quit_id) = (open_item.id().clone(), save_item.id().clone(), quit_item.id().clone());
    {
        let p = proxy.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let ev = if e.id == open_id {
                UserEvent::OpenUi
            } else if e.id == save_id {
                UserEvent::SaveClip
            } else if e.id == quit_id {
                UserEvent::Quit
            } else {
                return;
            };
            let _ = p.send_event(ev);
        }));
        let p = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                let _ = p.send_event(UserEvent::OpenUi);
            }
        }));
    }
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip(tooltip(&cfg, hotkey_ok))
        .with_icon(tray_icon::Icon::from_rgba(icon_rgba(32), 32, 32).unwrap())
        .build()
        .expect("tray icon");

    {
        let p = proxy.clone();
        util::on_open_request(move || {
            let _ = p.send_event(UserEvent::OpenUi);
        });
        let p = proxy.clone();
        util::on_quit_request(move || {
            let _ = p.send_event(UserEvent::Quit);
        });
    }
    // Start hidden in the tray only when launched with --tray (e.g. at Windows sign-in).
    if !std::env::args().any(|a| a == "--tray") {
        let _ = proxy.send_event(UserEvent::OpenUi);
    }

    let mut window: Option<ui::Ui> = None;
    let mut cur = cfg;

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;
        let _keep_alive = &hk_manager;
        let notify = |w: &Option<ui::Ui>, js: String| {
            if let Some(w) = w {
                let _ = w.webview.evaluate_script(&js);
            }
        };
        match event {
            Event::UserEvent(UserEvent::SaveClip) => {
                let (app, p) = (app.clone(), proxy.clone());
                let _ = tray.set_tooltip(Some(format!("{APP_NAME}: saving clip...")));
                notify(&window, "window.__event('saving',null)".into());
                std::thread::spawn(move || match app.rec.save_clip(&app.lib) {
                    Ok(name) => {
                        let _ = p.send_event(UserEvent::ClipSaved(name));
                    }
                    Err(e) => {
                        let _ = p.send_event(UserEvent::SaveFailed(e.to_string()));
                    }
                });
            }
            Event::UserEvent(UserEvent::ClipSaved(name)) => {
                if cur.beep {
                    sound::play();
                }
                let _ = tray.set_tooltip(Some(format!("{APP_NAME}: saved \"{}\"", name.trim_end_matches(".mp4"))));
                notify(&window, format!("window.__event('clipSaved',{})", json!(name)));
                if cur.auto_upload && cur.upload_target != "none" {
                    let _ = app.share.lock().unwrap().send(share::Job::Upload { name, target: cur.upload_target.clone() });
                }
            }
            Event::UserEvent(UserEvent::SaveFailed(err)) => {
                let _ = tray.set_tooltip(Some(format!("{APP_NAME}: couldn't save clip: {err}")));
                notify(&window, format!("window.__event('error',{})", json!(err)));
            }
            Event::UserEvent(UserEvent::ConfigChanged(new)) => {
                if new.hotkey != cur.hotkey {
                    match parse_hotkey(&new.hotkey) {
                        Some(hk) => {
                            let _ = hk_manager.unregister(hotkey);
                            if hk_manager.register(hk).is_ok() {
                                hotkey = hk;
                                hotkey_ok = true;
                            } else {
                                hotkey_ok = hk_manager.register(hotkey).is_ok();
                                notify(&window, format!("window.__event('error',{})", json!(format!("{} is already used by another app; kept {}", new.hotkey, cur.hotkey))));
                                let mut c = app.cfg.lock().unwrap();
                                c.hotkey = cur.hotkey.clone();
                                config::save(&util::data_dir(), &c);
                            }
                        }
                        None => notify(&window, format!("window.__event('error',{})", json!(format!("Rewind can't use \"{}\" as a hotkey", new.hotkey)))),
                    }
                }
                cur = app.cfg.lock().unwrap().clone();
                save_item.set_text(format!("Save clip now ({})", cur.hotkey));
                let _ = tray.set_tooltip(Some(tooltip(&cur, hotkey_ok)));
                notify(&window, "window.__event('settings',null)".into());
            }
            Event::UserEvent(UserEvent::OpenUi) => match &window {
                Some(w) => {
                    w.window.set_visible(true);
                    w.window.set_minimized(false);
                    w.window.set_focus();
                }
                None => match ui::Ui::open(target, app.clone(), proxy.clone()) {
                    Ok(w) => window = Some(w),
                    Err(e) => eprintln!("window error: {e}"),
                },
            },
            Event::UserEvent(UserEvent::Js(js)) => notify(&window, js),
            Event::UserEvent(UserEvent::Quit) => *control_flow = ControlFlow::Exit,
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                // Drop the whole WebView so it stops using memory; Rewind keeps recording in the tray.
                window = None;
            }
            _ => {}
        }
    });
}
