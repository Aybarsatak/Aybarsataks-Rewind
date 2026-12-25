//! The library/editor window. It only exists while it's open: closing it frees the
//! WebView entirely, so Rewind sits in the tray using very little memory.

use std::borrow::Cow;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Result};
use serde_json::{json, Value};
use tao::dpi::LogicalSize;
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::platform::windows::{IconExtWindows, WindowExtWindows};
use tao::window::{Icon, Window, WindowBuilder};
use wry::http::{header, Request, Response, StatusCode};
use wry::{WebContext, WebView, WebViewBuilder};

use crate::config::{self, Config};
use crate::share::{self, Request as ShareRequest, Source};
use crate::upload::{self, SignIn};
use crate::{archive, auto, chat, display, feedback, inbox, lab, shot, social, sound, update, util, youtube, App, UserEvent};

/// The page's own files, built into the program.
fn page(path: &str) -> Option<(&'static str, &'static [u8])> {
    Some(match path {
        "" => ("text/html; charset=utf-8", include_bytes!("../ui/index.html")),
        "app.css" => ("text/css; charset=utf-8", include_bytes!("../ui/app.css")),
        "app.js" => ("text/javascript; charset=utf-8", include_bytes!("../ui/app.js")),
        "settings.js" => ("text/javascript; charset=utf-8", include_bytes!("../ui/settings.js")),
        "sound.js" => ("text/javascript; charset=utf-8", include_bytes!("../ui/sound.js")),
        "games.js" => ("text/javascript; charset=utf-8", include_bytes!("../ui/games.js")),
        "lab.js" => ("text/javascript; charset=utf-8", include_bytes!("../ui/lab.js")),
        "auto.js" => ("text/javascript; charset=utf-8", include_bytes!("../ui/auto.js")),
        "friends.js" => ("text/javascript; charset=utf-8", include_bytes!("../ui/friends.js")),
        "social.css" => ("text/css; charset=utf-8", include_bytes!("../ui/social.css")),
        "social.js" => ("text/javascript; charset=utf-8", include_bytes!("../ui/social.js")),
        "chat.js" => ("text/javascript; charset=utf-8", include_bytes!("../ui/chat.js")),
        "theme.js" => ("text/javascript; charset=utf-8", include_bytes!("../ui/theme.js")),
        "editor.html" => ("text/html; charset=utf-8", include_bytes!("../ui/editor.html")),
        "editor.css" => ("text/css; charset=utf-8", include_bytes!("../ui/editor.css")),
        "editor.js" => ("text/javascript; charset=utf-8", include_bytes!("../ui/editor.js")),
        "icon.png" => ("image/png", include_bytes!("../assets/icon-256.png")),
        _ => return None,
    })
}

/// "#rrggbb" as numbers.
pub fn rgb(c: &Value) -> Option<(u8, u8, u8)> {
    let h = c.as_str()?.strip_prefix('#').filter(|h| h.len() == 6)?;
    let n = u32::from_str_radix(h, 16).ok()?;
    Some(((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

pub struct Ui {
    // Field order matters: the WebView must be dropped before its window.
    pub webview: WebView,
    pub window: Window,
    _ctx: WebContext,
}

impl Ui {
    pub fn open(target: &EventLoopWindowTarget<UserEvent>, app: Arc<App>, proxy: EventLoopProxy<UserEvent>) -> Result<Self> {
        let (chrome, hidden) = {
            let c = app.cfg.lock().unwrap();
            (c.ui["chrome"].clone(), c.lab("hide_window"))
        };
        let window = WindowBuilder::new()
            .with_title(crate::APP_NAME)
            .with_inner_size(LogicalSize::new(1320.0, 840.0))
            .with_min_inner_size(LogicalSize::new(980.0, 640.0))
            .with_window_icon(Icon::from_resource(1, None).ok())
            .build(target)?;
        // In the middle of the screen, and never bigger than it.
        if let Some(m) = window.current_monitor().or(window.primary_monitor()) {
            let (screen, at, size) = (m.size(), m.position(), window.outer_size());
            let room = screen.height.saturating_sub((56.0 * m.scale_factor()) as u32); // the taskbar
            let (w, h) = (size.width.min(screen.width), size.height.min(room));
            if (w, h) != (size.width, size.height) {
                let inner = window.inner_size();
                window.set_inner_size(tao::dpi::PhysicalSize::new(inner.width.min(w), inner.height + h - size.height));
            }
            window.set_outer_position(tao::dpi::PhysicalPosition::new(at.x + (screen.width - w) as i32 / 2, at.y + (room - h) as i32 / 2));
        }
        let (r, g, b) = rgb(&chrome["bg"]).unwrap_or((17, 18, 20));
        let mut ctx = WebContext::new(Some(util::data_dir().join("webview")));
        let a = app.clone();
        let webview = WebViewBuilder::new_with_web_context(&mut ctx)
            .with_background_color((r, g, b, 255))
            .with_devtools(cfg!(debug_assertions))
            .with_asynchronous_custom_protocol("rewind".into(), move |_id, req, reply| {
                // Off the window's thread, so making a thumbnail or reading a slow disk can't freeze it.
                let a = a.clone();
                std::thread::spawn(move || reply.respond(serve(&a, req)));
            })
            .with_ipc_handler(move |req: Request<String>| {
                let msg = req.body().clone();
                let (app, proxy) = (app.clone(), proxy.clone());
                std::thread::spawn(move || handle(&app, &proxy, &msg));
            })
            // This window only ever shows Rewind's own pages.
            .with_navigation_handler(|url| ours(&url))
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_download_started_handler(|_, _| false)
            .with_url("rewind://localhost/")
            .build(&window)?;
        let ui = Self { webview, window, _ctx: ctx };
        ui.paint_title_bar(&chrome);
        if hidden {
            ui.keep_out_of_pictures(true);
        }
        Ok(ui)
    }

    /// One of the extras: leave this window out of clips, screenshots and shared screens.
    pub fn keep_out_of_pictures(&self, on: bool) {
        use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE};
        let _ = unsafe { SetWindowDisplayAffinity(windows::Win32::Foundation::HWND(self.window.hwnd() as _), if on { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE }) };
    }

    /// Give the title bar the theme's colors and corners.
    pub fn paint_title_bar(&self, c: &Value) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Dwm::*;
        let hwnd = HWND(self.window.hwnd() as _);
        let set = |attr: DWMWINDOWATTRIBUTE, v: u32| unsafe {
            let _ = DwmSetWindowAttribute(hwnd, attr, &v as *const u32 as _, 4);
        };
        let color = |k: &str, d: (u8, u8, u8)| {
            let (r, g, b) = rgb(&c[k]).unwrap_or(d);
            r as u32 | (g as u32) << 8 | (b as u32) << 16
        };
        set(DWMWA_USE_IMMERSIVE_DARK_MODE, c["dark"].as_bool().unwrap_or(true) as u32);
        set(DWMWA_CAPTION_COLOR, color("bg", (17, 18, 20)));
        set(DWMWA_TEXT_COLOR, color("text", (235, 236, 240)));
        set(DWMWA_BORDER_COLOR, color("line", (45, 47, 53)));
        set(DWMWA_WINDOW_CORNER_PREFERENCE, if c["round"] == true { DWMWCP_ROUND.0 as u32 } else { DWMWCP_DONOTROUND.0 as u32 });
    }
}

// ---------- local file server (rewind://localhost/...) ----------

fn ours(url: &str) -> bool {
    url == "about:blank" || ["rewind://localhost/", "http://rewind.localhost/", "https://rewind.localhost/"].iter().any(|p| url.starts_with(p))
}

/// What the pages may load. Names, comments and messages come from other people, so nothing
/// but Rewind's own files can ever run as a script here.
fn policy() -> String {
    let test = if upload::medal_api().starts_with("http://127.0.0.1:") { " http://127.0.0.1:*" } else { "" };
    format!("default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' https: data: blob:{test}; media-src 'self' https: blob:{test}; font-src 'self'; connect-src 'self'; frame-src 'self'; base-uri 'none'; form-action 'none'")
}

fn serve(app: &App, req: Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let path = req.uri().path().to_string();
    let range = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).map(str::to_string);
    if let Some((mime, data)) = page(path.trim_start_matches('/')) {
        #[cfg(feature = "live-ui")]
        if let Ok(d) = std::env::var("REWIND_UI") {
            let name = path.trim_start_matches('/');
            if let Ok(b) = std::fs::read(Path::new(&d).join(if name.is_empty() { "index.html" } else { name })) {
                return respond(StatusCode::OK, mime, b, None);
            }
        }
        return respond(StatusCode::OK, mime, data.to_vec(), None);
    }
    let mut parts = path.trim_start_matches('/').splitn(2, '/');
    let kind = parts.next().unwrap_or("");
    let name = util::pct_decode(parts.next().unwrap_or(""));
    let file = match kind {
        _ if !util::safe_name(&name) => None,
        "clip" => Some(app.lib.clips.join(&name)),
        "thumb" => Some(app.lib.thumb(&name)),
        "shot" => Some(shot::dir(&app.cfg.lock().unwrap()).join(&name)),
        "cache" => Some(app.lib.cache.join(&name)),
        "asset" => Some(app.lib.assets.join(&name)),
        "game" => Some(app.lib.games.join(&name)),
        _ => None,
    };
    match file {
        Some(f) if f.exists() => serve_file(&f, range.as_deref()),
        _ => respond(StatusCode::NOT_FOUND, "text/plain", b"not found".to_vec(), None),
    }
}

fn respond(code: StatusCode, mime: &str, body: Vec<u8>, extra: Option<(u64, u64, u64)>) -> Response<Cow<'static, [u8]>> {
    let mut r = Response::builder()
        .status(code)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if mime.starts_with("text/html") {
        r = r.header(header::CONTENT_SECURITY_POLICY, policy()).header(header::REFERRER_POLICY, "no-referrer");
    }
    if let Some((a, b, len)) = extra {
        r = r.header(header::CONTENT_RANGE, format!("bytes {a}-{b}/{len}"));
    }
    r.body(Cow::Owned(body)).unwrap()
}

fn mime_for(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("mp4" | "m4v" | "mov") => "video/mp4",
        Some("webm") => "video/webm",
        Some("m4a") | Some("aac") => "audio/mp4",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") | Some("opus") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        _ => "application/octet-stream",
    }
}

/// Serve a file in pieces (HTTP range requests) so a 300 MB clip never sits in RAM.
fn serve_file(path: &Path, range: Option<&str>) -> Response<Cow<'static, [u8]>> {
    const CHUNK: u64 = 2 * 1024 * 1024;
    let mime = mime_for(path);
    let Ok(mut f) = std::fs::File::open(path) else {
        return respond(StatusCode::NOT_FOUND, "text/plain", Vec::new(), None);
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if len == 0 {
        return respond(StatusCode::OK, mime, Vec::new(), None);
    }
    let (mut a, mut b) = (0u64, len - 1);
    let ranged = range.is_some() || len > CHUNK;
    if let Some(r) = range.and_then(|r| r.strip_prefix("bytes=")) {
        let mut it = r.splitn(2, '-');
        a = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
        b = it.next().and_then(|x| x.parse().ok()).unwrap_or(len - 1);
    }
    if a >= len {
        return respond(StatusCode::RANGE_NOT_SATISFIABLE, mime, Vec::new(), None);
    }
    b = b.min(len - 1).min(a + CHUNK - 1);
    let mut buf = vec![0u8; (b - a + 1) as usize];
    if f.seek(SeekFrom::Start(a)).is_err() || f.read_exact(&mut buf).is_err() {
        return respond(StatusCode::INTERNAL_SERVER_ERROR, "text/plain", Vec::new(), None);
    }
    if ranged {
        respond(StatusCode::PARTIAL_CONTENT, mime, buf, Some((a, b, len)))
    } else {
        respond(StatusCode::OK, mime, buf, None)
    }
}

// ---------- commands from the page ----------

fn handle(app: &App, proxy: &EventLoopProxy<UserEvent>, msg: &str) {
    let Ok(v) = serde_json::from_str::<Value>(msg) else { return };
    let id = v["id"].as_u64().unwrap_or(0);
    let cmd = v["cmd"].as_str().unwrap_or("");
    let args = &v["args"];
    let res = run(app, proxy, cmd, args);
    let js = match res {
        Ok(data) => format!("window.__reply({id},true,{data})"),
        Err(e) => format!("window.__reply({id},false,{})", json!(format!("{e:#}"))),
    };
    let _ = proxy.send_event(UserEvent::Js(js));
}

fn names(args: &Value) -> Vec<String> {
    args["names"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// The id a clip has on Medal, if it was uploaded there (the last time, if more than once).
fn on_medal(app: &App, name: &str) -> Option<String> {
    let u = app.lib.meta(name).uploads.into_iter().rev().find(|u| u.target == "medal")?;
    // Uploads from before version 3 only kept the link, which ends with the id.
    Some(if u.id.is_empty() { u.url.rsplit('/').next().unwrap_or("").to_string() } else { u.id })
}

fn str_arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args[key].as_str().unwrap_or("")
}

fn settings(app: &App) -> Value {
    let cfg = app.cfg.lock().unwrap().clone();
    let monitors: Vec<Value> = display::list()
        .into_iter()
        .map(|d| {
            json!({
                "index": d.index, "label": d.label(), "name": d.name, "w": d.w, "h": d.h, "hz": d.hz, "primary": d.primary,
                "sizes": config::RESOLUTIONS.map(|r| { let (w, h) = display::target_size(d.w, d.h, r); json!([w, h]) }),
            })
        })
        .collect();
    json!({
        "config": cfg,
        "clipsDir": app.lib.clips.to_string_lossy(),
        "shotsDir": shot::dir(&cfg).to_string_lossy(),
        "monitors": monitors,
        "medal": upload::medal_account(),
        "streamable": upload::streamable_account(),
        "youtube": youtube::account(),
        "youtubeClient": youtube::has_client(),
        "customSound": sound::custom_path().exists(),
        "feedbackTo": feedback::recipient(&cfg).is_some(),
        "feedbackBad": !cfg.feedback_email.trim().is_empty() && !feedback::valid(cfg.feedback_email.trim()),
        "kinds": auto::kinds(),
        "version": env!("CARGO_PKG_VERSION"),
        "profile": std::env::var("REWIND_PROFILE").unwrap_or_default(),
    })
}

/// Take over the given settings (any subset of them) and apply what changed.
fn change_settings(app: &App, proxy: &EventLoopProxy<UserEvent>, part: &Value) -> Result<bool> {
    let (old, new) = {
        let mut cfg = app.cfg.lock().unwrap();
        let old = cfg.clone();
        let mut v = serde_json::to_value(&old)?;
        for (k, x) in part.as_object().into_iter().flatten() {
            if k != "client_id" && v.get(k).is_some() {
                v[k] = x.clone();
            }
        }
        let mut new: Config = serde_json::from_value(v)?;
        new.sanitize();
        *cfg = new.clone();
        config::save(&util::data_dir(), &new);
        (old, new)
    };
    if new == old {
        return Ok(false);
    }
    let restarted = app.rec.apply(new.clone());
    if new.start_with_windows != old.start_with_windows {
        util::set_autostart(new.start_with_windows);
    }
    if (new.sound_volume, new.custom_sound, new.beep) != (old.sound_volume, old.custom_sound, old.beep) {
        sound::prepare(&new);
    }
    let _ = proxy.send_event(UserEvent::ConfigChanged);
    Ok(restarted)
}

fn sign_in_reply(r: SignIn) -> Value {
    match r {
        SignIn::Done { user } => json!({ "done": true, "user": user }),
        SignIn::NeedsCode { challenge, factors } => json!({ "done": false, "challenge": challenge, "factors": factors }),
    }
}

fn pick_files(title: &str, filters: &[(&str, &[&str])], many: bool) -> Vec<PathBuf> {
    // For automatic tests: the "chosen" files, one per line, come from a text file.
    #[cfg(feature = "live-ui")]
    if let Some(t) = std::env::var("REWIND_PICK").ok().and_then(|p| std::fs::read_to_string(p).ok()) {
        return t.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect();
    }
    let mut d = rfd::FileDialog::new().set_title(title);
    for (name, ext) in filters {
        d = d.add_filter(*name, ext);
    }
    if many {
        d.pick_files().unwrap_or_default()
    } else {
        d.pick_file().into_iter().collect()
    }
}

fn pick_folder(title: &str) -> Value {
    match rfd::FileDialog::new().set_title(title).pick_folder() {
        Some(p) => json!(p.to_string_lossy()),
        None => json!(null),
    }
}

fn run(app: &App, proxy: &EventLoopProxy<UserEvent>, cmd: &str, args: &Value) -> Result<Value> {
    let name = str_arg(args, "name");
    // Long commands report how far they are; the page matches them by "op".
    let progress = |p: f64| {
        let _ = proxy.send_event(UserEvent::Js(format!("window.__event('progress',{})", json!({ "op": args["op"], "p": p }))));
    };
    let config = || app.cfg.lock().unwrap().clone();
    let id = || args["id"].as_u64().unwrap_or(0);
    let edit = || if args["edit"].is_null() { None } else { Some(args["edit"].clone()) };
    match cmd {
        // library
        "list" => return Ok(app.lib.list()),
        "status" => {
            let mut s = app.rec.status();
            s["soundLatency"] = json!(sound::last_latency_ms());
            return Ok(s);
        }
        "rename" => {
            if app.jobs.uses(name) {
                bail!("this clip is being exported or uploaded; wait for that or cancel it first");
            }
            let new = app.lib.rename(name, str_arg(args, "title"))?;
            let mut open = app.open_clip.lock().unwrap();
            if open.as_deref() == Some(name) {
                *open = Some(new.clone());
            }
            return Ok(json!(new));
        }
        "delete" => {
            let l = names(args);
            if l.iter().any(|n| app.jobs.uses(n)) {
                bail!("a clip is still being exported or uploaded; wait for that or cancel it first");
            }
            app.lib.delete(&l)?
        }
        "importVideos" => {
            let files = pick_files("Add videos to your library", &[("Videos", &crate::library::VIDEO_EXTS)], true);
            let mut added = Vec::new();
            for f in files {
                added.push(app.lib.import_video(&f, &progress)?);
            }
            return Ok(json!(added));
        }
        "favorite" => app.lib.set_favorite(&names(args), args["on"].as_bool().unwrap_or(true)),
        "deleteEverything" => {
            crate::uninstall::delete_everything(app, args["clips"].as_bool().unwrap_or(false))?;
            // Reply first, then quit; the removal script finishes after Rewind exits.
            let p = proxy.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(1500));
                let _ = p.send_event(UserEvent::Quit);
            });
        }
        "saveNow" => {
            sound::play();
            let _ = proxy.send_event(UserEvent::SaveClip(util::qpc_secs(), None));
        }
        "openFolder" => {
            let dir = match str_arg(args, "which") {
                "exports" => app.lib.ready.clone(),
                "shots" => shot::dir(&config()),
                _ => app.lib.clips.clone(),
            };
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::process::Command::new("explorer").arg(dir).spawn();
        }
        "showInFolder" => util::reveal(&app.lib.clips, &[app.lib.clip_path(name)?]),

        // categories
        "addCategory" => app.lib.add_category(str_arg(args, "category"))?,
        "renameCategory" => app.lib.rename_category(str_arg(args, "old"), str_arg(args, "new"))?,
        "deleteCategory" => app.lib.delete_category(str_arg(args, "category")),
        "setCategory" => app.lib.set_category(&names(args), str_arg(args, "category"), args["on"].as_bool().unwrap_or(true)),

        // games
        "setGame" => app.lib.set_game(&names(args), str_arg(args, "game"), args["always"] == true)?,
        "addGame" => return Ok(json!(app.lib.add_game(str_arg(args, "game"))?)),
        "renameGame" => app.lib.rename_game(str_arg(args, "old"), str_arg(args, "new"))?,
        "removeGame" => app.lib.remove_game(str_arg(args, "game"), args["never"] == true),
        "forgetProgram" => app.lib.forget_program(str_arg(args, "exe")),
        "gameIcon" => {
            let Some(p) = pick_files("Choose a picture", &[("Pictures", &crate::library::IMAGE_EXTS)], false).pop() else { return Ok(json!(false)) };
            app.lib.set_game_icon(str_arg(args, "game"), &p)?;
        }
        "gameSeen" => return Ok(app.games.last(&app.lib).map(|(f, ago)| json!({ "game": f.game, "exe": f.exe(), "ago": ago })).unwrap_or_default()),

        // screenshots
        "screenshot" => {
            let _ = proxy.send_event(UserEvent::Screenshot { from_app: true });
        }
        "shots" => return Ok(shot::list(&config())),
        "deleteShots" => shot::delete(&config(), &names(args))?,
        "showShot" => {
            let dir = shot::dir(&config());
            if !util::safe_name(name) || !dir.join(name).exists() {
                bail!("that screenshot is gone");
            }
            util::reveal(&dir, &[dir.join(name)]);
        }

        // archive
        "archiveInfo" => return Ok(archive::summary(app, config().archive_months)),
        "archiveNow" => {
            let c = config();
            let r = archive::run(app, c.archive_months, c.archive_shrink, &|i, n| progress(i as f64 / n.max(1) as f64));
            let _ = proxy.send_event(UserEvent::Js("window.__event('library',null)".into()));
            return r;
        }
        "archiveStop" => archive::STOP.store(true, std::sync::atomic::Ordering::SeqCst),
        "restore" => return Ok(json!(archive::restore(app, name)?)),
        "locateArchive" => archive::locate(app, name)?,
        "deleteArchived" => archive::delete(app, name)?,

        // sharing
        "share" => {
            let target = match str_arg(args, "target") {
                "" => config().upload_target,
                t => t.to_string(),
            };
            let target = if target == "none" { "export".into() } else { target };
            let mut sources: Vec<Source> = names(args).into_iter().map(Source::Clip).collect();
            if let Some(p) = args["project"].as_str() {
                sources.push(Source::Project(p.into()));
            }
            if sources.is_empty() {
                bail!("pick at least one clip");
            }
            let send_to: Vec<String> = args["sendTo"].as_array().into_iter().flatten().filter_map(|u| u.as_str()).filter(|u| upload::plain_id(u.trim_start_matches("chat/"))).take(25).map(String::from).collect();
            let p = &args["piece"];
            let piece = p.is_object().then(|| lab::Piece { from: p["from"].as_f64().unwrap_or(0.0), secs: p["secs"].as_f64().unwrap_or(5.0), lines: p["lines"].as_u64().unwrap_or(360) as u32 });
            let mut ids = Vec::new();
            for s in sources {
                let title = match str_arg(args, "title").trim() {
                    "" => share::default_title(app, &s)?,
                    t => t.chars().take(200).collect(),
                };
                let req = ShareRequest { source: s, target: target.clone(), title: title.clone(), description: str_arg(args, "description").into(), privacy: str_arg(args, "privacy").into(), send_to: send_to.clone(), piece: piece.clone() };
                ids.push(app.jobs.add(req, title));
            }
            return Ok(json!(ids));
        }
        // extra clip settings
        "moments" => return lab::moments(&app.lib, &app.loud, name),
        "reel" => return Ok(json!(lab::reel(&app.lib, &app.loud, &names(args), &progress)?)),
        // clips that save themselves
        "autoInfo" => return Ok(auto::info(app)),
        "seen" => app.lib.seen(&names(args), args["keep"].as_bool().unwrap_or(false)),
        "clipWords" => return Ok(json!(auto::words_in(app, name, args["at"].as_f64().unwrap_or(0.0))?)),
        "jobs" => return Ok(app.jobs.list()),
        "cancelJob" => app.jobs.cancel(id()),
        "retryJob" => app.jobs.retry(id()),
        "dismissJob" => app.jobs.dismiss(args["id"].as_u64()),
        // Everything about people; most of it is asked from Medal.
        "social" => {
            let what = str_arg(args, "do");
            if what == "inbox" {
                return Ok(inbox::state(app));
            }
            if what == "picture" {
                let Some(p) = pick_files("Choose a picture", &[("Pictures", &["png", "jpg", "jpeg", "webp", "bmp"])], false).pop() else { return Ok(json!(false)) };
                social::picture(app, str_arg(args, "which"), &p)?;
                return Ok(json!(true));
            }
            return if chat::knows(what) { app.chat.run(app, args) } else { social::run(app, args) };
        }
        // Which clip on Medal is this one of the library?
        "medalId" => return Ok(json!(on_medal(app, name))),
        "tagFriend" => {
            let friend: crate::library::Friend = serde_json::from_value(args["friend"].clone())?;
            let on = args["on"].as_bool().unwrap_or(true);
            for n in names(args) {
                // On Medal already: it has to know too. Otherwise the tag goes along with the upload.
                if let Some(id) = on_medal(app, &n) {
                    social::tag(app, &id, &friend.id, on)?;
                }
                app.lib.set_tagged(&n, &friend, on)?;
            }
        }
        "copyText" => return Ok(json!(util::set_clipboard(str_arg(args, "text")))),
        "openUrl" => {
            let url = str_arg(args, "url");
            let ok = ["https://medal.tv/", "https://streamable.com/", "https://youtu.be/", "https://github.com/Aybarsatak/", "https://console.cloud.google.com/", "https://formsubmit.co/"];
            // Other addresses come from messages and comments; the page shows them in full and asks first.
            let asked = args["asked"] == true && (url.starts_with("https://") || url.starts_with("http://")) && !url.contains(|c: char| c.is_control() || c.is_whitespace() || c == '"');
            if !asked && !ok.iter().any(|p| url.starts_with(p)) {
                bail!("Rewind only opens links to its own page and to the sites it uploads to");
            }
            util::open_url(url);
        }

        // accounts
        "medalSignIn" | "medalCode" => {
            let r = if cmd == "medalSignIn" {
                upload::medal_sign_in(str_arg(args, "login"), str_arg(args, "password"), &config().client_id)?
            } else {
                upload::medal_verify_code(str_arg(args, "challenge"), str_arg(args, "code"), args["recovery"].as_bool().unwrap_or(false), &config().client_id)?
            };
            if matches!(r, SignIn::Done { .. }) {
                social::changed_account(app);
            }
            return Ok(sign_in_reply(r));
        }
        "medalSignOut" => {
            upload::medal_sign_out();
            social::changed_account(app);
        }
        "streamableSignIn" => upload::streamable_sign_in(str_arg(args, "email"), str_arg(args, "password"))?,
        "streamableSignOut" => upload::streamable_sign_out(),
        "youtubeClient" => youtube::set_client(str_arg(args, "clientId"), str_arg(args, "secret"))?,
        "youtubeForgetClient" => {
            youtube::sign_out();
            youtube::forget_client();
        }
        "youtubeSignIn" => youtube::sign_in(&|u| {
            util::open_url(u);
        })?,
        "youtubeCancelSignIn" => youtube::cancel_sign_in(),
        "youtubeSignOut" => youtube::sign_out(),

        // settings
        "getSettings" => return Ok(settings(app)),
        "setSettings" => {
            let restarted = change_settings(app, proxy, &args["config"])?;
            return Ok(json!({ "restarted": restarted, "settings": settings(app) }));
        }
        // Colors and layout: only stored, nothing else reacts to them.
        "setUi" => {
            let mut cfg = app.cfg.lock().unwrap();
            cfg.ui = args["ui"].clone();
            config::save(&util::data_dir(), &cfg);
            let _ = proxy.send_event(UserEvent::Chrome(cfg.ui["chrome"].clone()));
        }
        "chooseSound" => {
            let Some(p) = pick_files("Choose a clip sound", &[("Sounds", &crate::library::AUDIO_EXTS)], false).pop() else {
                return Ok(json!(false));
            };
            sound::set_custom(&p)?;
            if !change_settings(app, proxy, &json!({ "custom_sound": true }))? {
                sound::prepare(&config()); // same setting, other file
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
            sound::play_always();
        }
        "testSound" => sound::play_always(),
        "testPopup" => {
            let _ = proxy.send_event(UserEvent::TestPopup);
        }
        "chooseFolder" => return Ok(pick_folder(if str_arg(args, "which") == "shots" { "Folder for screenshots" } else { "Folder for clips" })),

        // updates and feedback
        "startPage" => return Ok(json!(app.start_page.lock().unwrap().take())),
        "update" => return Ok(app.update.view()),
        "updateCheck" => return Ok(json!(update::check(app, proxy, false)?)),
        "updateDownload" => update::download(app, proxy)?,
        "updateCancel" => app.update.cancel(),
        "updateInstall" => {
            update::install(app, proxy)?;
            let p = proxy.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(400));
                let _ = p.send_event(UserEvent::Quit);
            });
        }
        "diagnostics" => return Ok(json!(feedback::diagnostics(app))),
        "feedback" => return feedback::send(app, str_arg(args, "kind"), str_arg(args, "message"), str_arg(args, "replyTo").trim(), args["diagnostics"].as_bool().unwrap_or(false)),
        "feedbackIssue" => {
            // The user sees and sends it themselves on GitHub.
            let details = args["diagnostics"].as_bool().unwrap_or(false).then(|| feedback::diagnostics(app));
            if !util::open_url(&feedback::issue_url(str_arg(args, "kind"), str_arg(args, "message"), details.as_deref())) {
                bail!("couldn't open your browser");
            }
        }

        // editor
        "openClip" => *app.open_clip.lock().unwrap() = Some(name.to_string()).filter(|n| !n.is_empty()),
        "prepare" => return app.lib.prepare(name, &progress),
        "saveEdit" => app.lib.save_edit(name, edit())?,
        "setVolumes" => app.lib.set_volumes(name, args["volumes"].clone())?,
        "newProject" => return Ok(json!(app.lib.new_project(str_arg(args, "title"), args["edit"].clone()))),
        "project" => return Ok(json!(app.lib.project(str_arg(args, "project"))?)),
        "saveProject" => app.lib.save_project(str_arg(args, "project"), args["title"].as_str(), edit())?,
        "deleteProject" => app.lib.delete_project(str_arg(args, "project")),
        "importAssets" => {
            use crate::library::{AUDIO_EXTS, IMAGE_EXTS, VIDEO_EXTS};
            let pictures: Vec<&str> = IMAGE_EXTS.iter().copied().chain(["gif"]).collect();
            let all: Vec<&str> = VIDEO_EXTS.iter().chain(&pictures).chain(&AUDIO_EXTS).copied().collect();
            let filters: &[(&str, &[&str])] = &[("Videos, pictures, GIFs and sounds", &all), ("Videos", &VIDEO_EXTS), ("Pictures and GIFs", &pictures), ("Sounds and music", &AUDIO_EXTS)];
            let (mut out, mut failed) = (Vec::new(), Vec::new());
            for f in pick_files("Import into the editor", filters, true) {
                match app.lib.import_asset(&f, &progress) {
                    Ok(v) => out.push(v),
                    Err(e) => failed.push(format!("{e:#}")),
                }
            }
            return Ok(json!({ "added": out, "failed": failed }));
        }
        "textAsset" => return Ok(json!(app.lib.save_png_asset(str_arg(args, "dataUrl"))?)),
        _ => bail!("unknown command {cmd}"),
    }
    Ok(json!(true))
}
