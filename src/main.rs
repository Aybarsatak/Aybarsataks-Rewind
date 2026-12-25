#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod apps;
mod archive;
mod audio;
mod auto;
mod chat;
mod config;
mod crypto;
mod display;
mod encoder;
mod feedback;
mod games;
mod grab;
mod hotkeys;
mod inbox;
mod lab;
mod library;
mod notify;
mod recorder;
mod render;
mod share;
mod shot;
mod sign;
mod social;
mod socket;
mod sound;
mod toast;
mod trouble;
mod ui;
mod uninstall;
mod update;
mod upload;
mod util;
mod youtube;

/// The name people see (window title, tray). Files and settings still use "Rewind".
pub const APP_NAME: &str = "Aybarsatak's Rewind";

use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::windows::WindowExtWindows;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

use hotkeys::{Hotkeys, Key};

pub enum UserEvent {
    /// Save a clip that ends at this clock time; `Own` when Rewind does it by itself.
    SaveClip(f64, Option<auto::Own>),
    /// Remember this clock time.
    Mark(f64),
    /// Take a screenshot; `from_app`: with the button, so hide Rewind's window for it.
    Screenshot { from_app: bool },
    ShotDone(Result<Vec<String>, String>),
    OpenUi,
    Quit,
    Js(String),
    /// The new clips; `Own` if Rewind saved them by itself.
    ClipSaved(Vec<String>, Option<auto::Own>),
    SaveFailed(String, bool),
    ConfigChanged,
    /// The window's title bar should match the theme.
    Chrome(Value),
    Notify { title: String, text: String },
    /// A new version is out.
    UpdateFound(String),
    /// Show what the clip pop-up looks like.
    TestPopup,
    /// News from friends; a click opens the window at `goto`.
    Popup { title: String, text: String, secs: f32, goto: String },
    /// Open the window at a page ("updates", "highlights", "mine/<clip>", "chat/<id>"…).
    GoTo(String),
}

pub struct App {
    pub cfg: Mutex<config::Config>,
    pub rec: Arc<recorder::Recorder>,
    pub lib: Arc<library::Library>,
    pub jobs: share::Queue,
    pub update: update::Updater,
    pub hotkeys: Hotkeys,
    /// The clip open in the editor right now.
    pub open_clip: Mutex<Option<String>>,
    /// The page the window should start with, if not the library.
    pub start_page: Mutex<Option<String>>,
    /// The window's handle while it's open, or 0.
    pub window: AtomicIsize,
    pub social: social::Social,
    pub chat: chat::Chat,
    pub inbox: inbox::Inbox,
    pub games: games::Games,
    pub auto: auto::Auto,
    /// How loud clips are, as far as it was measured already.
    pub loud: lab::Known,
}

impl App {
    pub fn window_open(&self) -> bool {
        self.window.load(Ordering::SeqCst) != 0
    }

    /// Is Rewind's window the one in front? (The window itself only knows whether it has
    /// the keyboard, and it doesn't once somebody clicks into the page.)
    pub fn in_front(&self) -> bool {
        let w = self.window.load(Ordering::SeqCst);
        w != 0 && unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }.0 as isize == w
    }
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
    // What Rewind, its installer and its uninstaller run; none of it starts Rewind itself.
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == auto::eyes::FLAG) {
        auto::eyes::main();
        return;
    }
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
    sound::prepare(&cfg);

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    // Hotkeys first, so they answer as early as possible.
    let hotkeys = {
        let p = Mutex::new(proxy.clone());
        let last = Mutex::new(f64::MIN);
        Hotkeys::start(move |k| {
            let now = util::qpc_secs();
            match k {
                Key::Clip => {
                    let mut last = last.lock().unwrap();
                    if now - *last < 0.7 {
                        return; // a double tap isn't two clips
                    }
                    *last = now;
                    sound::play();
                    let _ = p.lock().unwrap().send_event(UserEvent::SaveClip(now, None));
                }
                Key::Mark => {
                    let _ = p.lock().unwrap().send_event(UserEvent::Mark(now));
                }
                Key::Screenshot => {
                    let _ = p.lock().unwrap().send_event(UserEvent::Screenshot { from_app: false });
                }
            }
        })
    };
    let hotkey_ok = hotkeys.set(Key::Clip, &cfg.hotkey).is_ok();
    if let Err(e) = hotkeys.set(Key::Screenshot, &cfg.shot_hotkey) {
        util::log(&format!("screenshot hotkey: {e}"));
    }
    if let Err(e) = hotkeys.set(Key::Mark, &cfg.mark_hotkey) {
        util::log(&format!("marking hotkey: {e}"));
    }

    let clips = if cfg.clips_dir.trim().is_empty() { util::videos_dir().join("Clips") } else { PathBuf::from(cfg.clips_dir.trim()) };
    let app = Arc::new(App {
        cfg: Mutex::new(cfg.clone()),
        rec: recorder::Recorder::start(cfg.clone(), &data),
        lib: Arc::new(library::Library::new(clips, &data)),
        jobs: Default::default(),
        update: Default::default(),
        hotkeys,
        open_clip: Mutex::new(None),
        start_page: Mutex::new(None),
        window: AtomicIsize::new(0),
        social: social::Social::new(&data),
        chat: Default::default(),
        inbox: Default::default(),
        games: Default::default(),
        auto: Default::default(),
        loud: Default::default(),
    });
    if cfg.start_with_windows {
        util::set_autostart(true); // keeps the path current if Rewind was moved
    }
    share::run(app.clone(), proxy.clone());
    update::schedule(app.clone(), proxy.clone());
    archive::schedule(app.clone(), proxy.clone());
    chat::run(app.clone(), proxy.clone());
    inbox::run(app.clone(), proxy.clone());
    games::watch(app.clone(), proxy.clone());
    auto::prepare(&app);

    // Tray icon and menu.
    let menu = Menu::new();
    let open_item = MenuItem::new("Open Rewind", true, None);
    let save_item = MenuItem::new(format!("Save clip now ({})", cfg.hotkey), true, None);
    let shot_item = MenuItem::new("Take screenshot", true, None);
    let quit_item = MenuItem::new("Quit Rewind", true, None);
    let _ = menu.append_items(&[&open_item, &save_item, &shot_item, &PredefinedMenuItem::separator(), &quit_item]);
    let ids = [open_item.id().clone(), save_item.id().clone(), shot_item.id().clone(), quit_item.id().clone()];
    {
        let p = proxy.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let ev = match ids.iter().position(|i| *i == e.id) {
                Some(0) => UserEvent::OpenUi,
                Some(1) => {
                    sound::play();
                    UserEvent::SaveClip(util::qpc_secs(), None)
                }
                Some(2) => UserEvent::Screenshot { from_app: false },
                Some(3) => UserEvent::Quit,
                _ => return,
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
        .with_icon(tray_icon::Icon::from_resource(1, Some((32, 32))).expect("icon"))
        .build()
        .expect("tray icon");
    let tray_window = tray.window_handle() as isize;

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
    if !args.iter().any(|a| a == "--tray") {
        let _ = proxy.send_event(UserEvent::OpenUi);
    }
    if args.iter().any(|a| a == "--updated") {
        let _ = proxy.send_event(UserEvent::Notify { title: format!("Rewind is now version {}", env!("CARGO_PKG_VERSION")), text: "The update is installed.".into() });
    }

    let mut window: Option<ui::Ui> = None;
    let mut cur = cfg;

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;
        let notify = |w: &Option<ui::Ui>, js: String| {
            if let Some(w) = w {
                let _ = w.webview.evaluate_script(&js);
            }
        };
        let error = |w: &Option<ui::Ui>, text: &str| notify(w, format!("window.__event('error',{})", json!(text)));
        // Rewind's own pop-up, unless its window is in front (that says it by itself).
        let popup = |on: bool, title: &str, text: &str, secs: f32, click: Option<Box<dyn Fn()>>| {
            if on && !app.in_front() {
                let chrome = app.cfg.lock().unwrap().ui["chrome"].clone();
                toast::show(title, text, &chrome, secs, click);
            }
        };
        match event {
            Event::UserEvent(UserEvent::Mark(at)) => {
                app.rec.mark(recorder::Moment { at, ..Default::default() });
                if app.in_front() {
                    notify(&window, "window.__event('marked',null)".into());
                } else {
                    popup(cur.popup, "Moment marked", "Your next clip shows where it is", 1.6, None);
                }
            }
            Event::UserEvent(UserEvent::SaveClip(pressed, own)) => {
                match &own {
                    Some(o) => auto::chime(o),
                    None => app.auto.saved_by_hand(if cur.clip_seconds == 0 { f64::MIN } else { pressed - cur.clip_seconds as f64 }, pressed),
                }
                let (app, p) = (app.clone(), proxy.clone());
                let _ = tray.set_tooltip(Some(format!("{APP_NAME}: saving clip...")));
                notify(&window, "window.__event('saving',null)".into());
                std::thread::spawn(move || {
                    let cfg = app.cfg.lock().unwrap().clone();
                    // Rewind's own clips are about a certain game, whatever was in front since.
                    let game = own.as_ref().map(|o| o.game.clone()).or_else(|| app.games.of_clip(&cfg, &app.lib, pressed));
                    let name = cfg.lab("name_by_game").then(|| format!("{} {}", game.as_ref().map(|g| g.game.as_str()).unwrap_or("Clip"), &util::local_stamp()[..16]));
                    let wish = recorder::Wish { from: own.as_ref().map(|o| o.from), name, game: game.clone(), auto: own.is_some() };
                    let r = app.rec.save_clip(pressed, &wish, &app.lib);
                    if let Some(o) = &own {
                        app.auto.saved(o, r.is_ok());
                    }
                    let ok = r.is_ok();
                    let auto = own.is_some();
                    let _ = p.send_event(match r {
                        Ok(names) => {
                            if let Some(g) = &game {
                                games::keep_icon(&app.lib.games, g);
                            }
                            UserEvent::ClipSaved(names, own)
                        }
                        Err(e) => UserEvent::SaveFailed(e.to_string(), auto),
                    });
                    if ok && auto {
                        auto::tidy_up(&app);
                    }
                });
            }
            Event::UserEvent(UserEvent::ClipSaved(names, Some(own))) => {
                // Clips nobody asked for stay on this PC until somebody shares them.
                let _ = tray.set_tooltip(Some(format!("{APP_NAME}: saved a highlight of {}", own.game.game)));
                notify(&window, "window.__event('library',null)".into());
                if let Some(say) = &own.say {
                    notify(&window, format!("window.__event('clipSaved',{})", json!(say)));
                    let (p, clip) = (proxy.clone(), names.first().cloned().unwrap_or_default());
                    let click = move || {
                        let _ = p.send_event(UserEvent::GoTo(format!("mine/{clip}")));
                    };
                    popup(true, say, &own.game.game, 3.5, Some(Box::new(click)));
                }
            }
            Event::UserEvent(UserEvent::ClipSaved(names, None)) => {
                let titles: Vec<&str> = names.iter().map(|n| n.trim_end_matches(".mp4")).collect();
                let _ = tray.set_tooltip(Some(format!("{APP_NAME}: saved \"{}\"", titles.join("\", \""))));
                let clip = names.first().map(|n| app.lib.meta(n)).unwrap_or_default();
                let upload = cur.auto_upload && cur.upload_target != "none";
                let head = toast::clipped(cur.clip_seconds, clip.duration);
                let text = match (upload, names.len(), clip.game) {
                    (true, ..) => format!("Uploading it to {}", share::site(&cur.upload_target)),
                    (_, 2.., _) => "One clip for each monitor".into(),
                    (_, _, Some(game)) => game,
                    _ => "It's in your library".into(),
                };
                notify(&window, format!("window.__event('clipSaved',{})", json!(head)));
                popup(cur.popup, &head, &text, 3.5, None);
                if upload {
                    for n in names {
                        let title = library::share_title(&n);
                        let source = share::Source::Clip(n);
                        app.jobs.add(share::Request { source, target: cur.upload_target.clone(), title: String::new(), description: String::new(), privacy: String::new(), send_to: Vec::new(), piece: None }, title);
                    }
                }
            }
            // Nobody waits for this one, so it's only written down.
            Event::UserEvent(UserEvent::SaveFailed(err, true)) => {
                util::log(&format!("saving a highlight failed: {err}"));
                let _ = tray.set_tooltip(Some(format!("{APP_NAME}: couldn't save a highlight: {err}")));
                notify(&window, "window.__event('library',null)".into());
            }
            Event::UserEvent(UserEvent::SaveFailed(err, false)) => {
                util::log(&format!("saving a clip failed: {err}"));
                let _ = tray.set_tooltip(Some(format!("{APP_NAME}: couldn't save clip: {err}")));
                error(&window, &format!("The clip wasn't saved: {err}"));
                popup(true, "The clip wasn't saved", &err, 6.0, None);
            }
            Event::UserEvent(UserEvent::Screenshot { from_app }) => {
                let hide = from_app && window.is_some();
                if let (true, Some(w)) = (hide, &window) {
                    w.window.set_visible(false);
                }
                let (app, p) = (app.clone(), proxy.clone());
                std::thread::spawn(move || {
                    if hide {
                        // Give Windows time to fade the window out.
                        std::thread::sleep(std::time::Duration::from_millis(350));
                    }
                    let cfg = app.cfg.lock().unwrap().clone();
                    let _ = p.send_event(UserEvent::ShotDone(shot::take(&cfg).map_err(|e| format!("{e:#}"))));
                });
            }
            Event::UserEvent(UserEvent::ShotDone(r)) => {
                if let Some(w) = &window {
                    if !w.window.is_visible() {
                        w.window.set_visible(true);
                        w.window.set_focus();
                    }
                }
                match r {
                    Ok(names) => {
                        notify(&window, format!("window.__event('shot',{})", json!(names)));
                        popup(cur.popup, if names.len() > 1 { "Rewind saved your screenshots" } else { "Rewind saved your screenshot" }, if names.len() > 1 { "They're in your screenshots folder" } else { "It's in your screenshots folder" }, 3.0, None);
                    }
                    Err(e) => {
                        util::log(&format!("screenshot failed: {e}"));
                        error(&window, &format!("The screenshot failed: {e}"));
                        popup(true, "The screenshot failed", &e, 6.0, None);
                    }
                }
            }
            Event::UserEvent(UserEvent::Notify { title, text }) => {
                if cur.notifications && !app.in_front() {
                    notify::show(tray_window, &title, &text);
                }
            }
            Event::UserEvent(UserEvent::UpdateFound(version)) => {
                let p = proxy.clone();
                let click = move || {
                    let _ = p.send_event(UserEvent::GoTo("updates".into()));
                };
                popup(true, &format!("Rewind {version} is out"), "Click here to see what's new and install it", 15.0, Some(Box::new(click)));
            }
            Event::UserEvent(UserEvent::TestPopup) => {
                let secs = if cur.clip_seconds == 0 { 1800 } else { cur.clip_seconds };
                toast::show(&toast::clipped(cur.clip_seconds, secs as f64), "This is how it looks", &app.cfg.lock().unwrap().ui["chrome"], 3.5, None);
            }
            // While Rewind is in front, the page shows the news itself.
            Event::UserEvent(UserEvent::Popup { title, text, goto, .. }) if app.in_front() => {
                notify(&window, format!("window.__event('note',{})", json!({ "title": title, "text": text, "goto": goto })));
            }
            Event::UserEvent(UserEvent::Popup { title, text, secs, goto }) => {
                let p = proxy.clone();
                let click = move || {
                    let _ = p.send_event(UserEvent::GoTo(goto.clone()));
                };
                popup(true, &title, &text, secs, Some(Box::new(click)));
            }
            Event::UserEvent(UserEvent::GoTo(place)) => {
                if window.is_none() {
                    *app.start_page.lock().unwrap() = Some(place.clone());
                }
                notify(&window, format!("window.__event('goto',{})", json!(place)));
                let _ = proxy.send_event(UserEvent::OpenUi);
            }
            Event::UserEvent(UserEvent::ConfigChanged) => {
                let mut c = app.cfg.lock().unwrap();
                let mut kept = false;
                let mut hotkey_ok = true;
                if let Err(e) = app.hotkeys.set(Key::Clip, &c.hotkey) {
                    error(&window, &format!("{e}; kept {}", cur.hotkey));
                    c.hotkey = cur.hotkey.clone();
                    kept = true;
                    hotkey_ok = app.hotkeys.set(Key::Clip, &c.hotkey).is_ok();
                }
                if let Err(e) = app.hotkeys.set(Key::Screenshot, &c.shot_hotkey) {
                    error(&window, &e);
                    c.shot_hotkey = cur.shot_hotkey.clone();
                    kept = true;
                    let _ = app.hotkeys.set(Key::Screenshot, &c.shot_hotkey);
                }
                if let Err(e) = app.hotkeys.set(Key::Mark, &c.mark_hotkey) {
                    error(&window, &e);
                    c.mark_hotkey = cur.mark_hotkey.clone();
                    kept = true;
                    let _ = app.hotkeys.set(Key::Mark, &c.mark_hotkey);
                }
                if kept {
                    config::save(&util::data_dir(), &c);
                }
                let auto = c.auto != cur.auto;
                cur = c.clone();
                drop(c);
                if auto {
                    auto::prepare(&app);
                }
                if let Some(w) = &window {
                    w.keep_out_of_pictures(cur.lab("hide_window"));
                }
                save_item.set_text(format!("Save clip now ({})", cur.hotkey));
                let _ = tray.set_tooltip(Some(tooltip(&cur, hotkey_ok)));
                app.chat.poke(&app);
                app.inbox.poke();
                notify(&window, "window.__event('settings',null)".into());
            }
            Event::UserEvent(UserEvent::Chrome(c)) => {
                if let Some(w) = &window {
                    w.paint_title_bar(&c);
                }
            }
            Event::UserEvent(UserEvent::OpenUi) => match &window {
                Some(w) => {
                    w.window.set_visible(true);
                    w.window.set_minimized(false);
                    w.window.set_focus();
                }
                None => match ui::Ui::open(target, app.clone(), proxy.clone()) {
                    Ok(w) => {
                        app.window.store(w.window.hwnd(), Ordering::SeqCst);
                        window = Some(w);
                        app.chat.poke(&app);
                        app.inbox.poke();
                    }
                    Err(e) => util::log(&format!("window error: {e}")),
                },
            },
            Event::UserEvent(UserEvent::Js(js)) => notify(&window, js),
            Event::UserEvent(UserEvent::Quit) => {
                app.jobs.cancel_all();
                archive::STOP.store(true, std::sync::atomic::Ordering::SeqCst);
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                // Drop the whole WebView so it stops using memory; Rewind keeps recording in the tray.
                window = None;
                app.window.store(0, Ordering::SeqCst);
                app.chat.look_at("");
                app.chat.poke(&app);
                *app.open_clip.lock().unwrap() = None;
                *app.start_page.lock().unwrap() = None;
                youtube::cancel_sign_in();
            }
            _ => {}
        }
    });
}
