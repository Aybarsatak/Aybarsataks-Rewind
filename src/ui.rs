//! The library/editor window. It only exists while it's open: closing it frees the
//! WebView entirely, so Rewind sits in the tray using very little memory.

use std::borrow::Cow;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use tao::dpi::LogicalSize;
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Theme, Window, WindowBuilder};
use wry::http::{header, Request, Response, StatusCode};
use wry::{WebContext, WebView, WebViewBuilder};

use crate::config::{self, Config};
use crate::share::Job;
use crate::upload::{self, SignIn};
use crate::{sound, util, App, UserEvent};

const INDEX: &str = include_str!("../ui/index.html");

pub struct Ui {
    // Field order matters: the WebView must be dropped before its window.
    pub webview: WebView,
    pub window: Window,
    _ctx: WebContext,
}

impl Ui {
    pub fn open(target: &EventLoopWindowTarget<UserEvent>, app: Arc<App>, proxy: EventLoopProxy<UserEvent>) -> Result<Self> {
        let window = WindowBuilder::new()
            .with_title(crate::APP_NAME)
            .with_inner_size(LogicalSize::new(1280.0, 820.0))
            .with_min_inner_size(LogicalSize::new(960.0, 620.0))
            .with_theme(Some(Theme::Dark))
            .with_window_icon(Some(crate::window_icon()))
            .build(target)?;
        let mut ctx = WebContext::new(Some(util::data_dir().join("webview")));
        let a = app.clone();
        let webview = WebViewBuilder::new_with_web_context(&mut ctx)
            .with_background_color((14, 15, 19, 255))
            .with_devtools(cfg!(debug_assertions))
            .with_custom_protocol("rewind".into(), move |_id, req| serve(&a, req))
            .with_ipc_handler(move |req: Request<String>| {
                let msg = req.body().clone();
                let (app, proxy) = (app.clone(), proxy.clone());
                std::thread::spawn(move || handle(&app, &proxy, &msg));
            })
            .with_url("rewind://localhost/")
            .build(&window)?;
        Ok(Self { webview, window, _ctx: ctx })
    }
}

// ---------- local file server (rewind://localhost/...) ----------

fn serve(app: &App, req: Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let path = req.uri().path().to_string();
    let range = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).map(str::to_string);
    let mut parts = path.trim_start_matches('/').splitn(2, '/');
    let kind = parts.next().unwrap_or("");
    let name = util::pct_decode(parts.next().unwrap_or(""));
    let file = match kind {
        "" => return respond(StatusCode::OK, "text/html; charset=utf-8", INDEX.as_bytes().to_vec(), None),
        _ if !util::safe_name(&name) => None,
        "clip" => Some(app.lib.clips.join(&name)),
        "thumb" => Some(app.lib.thumbs.join(&name)),
        "cache" => Some(app.lib.cache.join(&name)),
        "asset" => Some(app.lib.assets.join(&name)),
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
        .header(header::CACHE_CONTROL, "no-cache");
    if let Some((a, b, len)) = extra {
        r = r.header(header::CONTENT_RANGE, format!("bytes {a}-{b}/{len}"));
    }
    r.body(Cow::Owned(body)).unwrap()
}

fn mime_for(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("mp4") => "video/mp4",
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
        Err(e) => format!("window.__reply({id},false,{})", json!(e.to_string())),
    };
    let _ = proxy.send_event(UserEvent::Js(js));
}

fn names(args: &Value) -> Vec<String> {
    args["names"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

fn str_arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args[key].as_str().unwrap_or("")
}

fn settings(app: &App) -> Value {
    let cfg = app.cfg.lock().unwrap().clone();
    let monitors: Vec<Value> = util::monitors().into_iter().map(|(label, w, h)| json!({ "label": label, "w": w, "h": h })).collect();
    json!({
        "config": cfg,
        "clipsDir": app.lib.clips.to_string_lossy(),
        "monitors": monitors,
        "medal": upload::medal_account(),
        "streamable": upload::streamable_account(),
        "customSound": sound::custom_path().exists(),
    })
}

fn sign_in_reply(r: SignIn) -> Value {
    match r {
        SignIn::Done { user } => json!({ "done": true, "user": user }),
        SignIn::NeedsCode { challenge, factors } => json!({ "done": false, "challenge": challenge, "factors": factors }),
    }
}

fn pick_files(title: &str, filters: &[(&str, &[&str])], many: bool) -> Vec<PathBuf> {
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

fn run(app: &App, proxy: &EventLoopProxy<UserEvent>, cmd: &str, args: &Value) -> Result<Value> {
    let name = str_arg(args, "name");
    Ok(match cmd {
        // library
        "list" => app.lib.list(),
        "status" => app.rec.status(),
        "prepare" => app.lib.prepare(name)?,
        "saveEdit" => {
            let edit = if args["edit"].is_null() { None } else { Some(args["edit"].clone()) };
            app.lib.save_edit(name, edit)?;
            json!(true)
        }
        "rename" => json!(app.lib.rename(name, str_arg(args, "title"))?),
        "delete" => {
            app.lib.delete(&names(args))?;
            json!(true)
        }
        "deleteEverything" => {
            crate::uninstall::delete_everything(app, args["clips"].as_bool().unwrap_or(false))?;
            // Reply first, then quit; the removal script finishes after Rewind exits.
            let p = proxy.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(1500));
                let _ = p.send_event(UserEvent::Quit);
            });
            json!(true)
        }
        "saveNow" => {
            let _ = proxy.send_event(UserEvent::SaveClip);
            json!(true)
        }
        "openFolder" => {
            let dir = if args["which"] == "exports" { &app.lib.ready } else { &app.lib.clips };
            let _ = std::process::Command::new("explorer").arg(dir).spawn();
            json!(true)
        }
        "showInFolder" => {
            util::reveal(&app.lib.clips, &[app.lib.clips.join(name)]);
            json!(true)
        }

        // categories
        "addCategory" => {
            app.lib.add_category(str_arg(args, "category"))?;
            json!(true)
        }
        "renameCategory" => {
            app.lib.rename_category(str_arg(args, "old"), str_arg(args, "new"))?;
            json!(true)
        }
        "deleteCategory" => {
            app.lib.delete_category(str_arg(args, "category"));
            json!(true)
        }
        "setCategory" => {
            app.lib.set_category(&names(args), str_arg(args, "category"), args["on"].as_bool().unwrap_or(true));
            json!(true)
        }

        // sharing
        "share" => {
            let list = names(args);
            if list.is_empty() {
                bail!("pick at least one clip");
            }
            let target = match str_arg(args, "target") {
                "" => app.cfg.lock().unwrap().upload_target.clone(),
                t => t.to_string(),
            };
            for n in &list {
                app.lib.clip_path(n)?;
            }
            let tx = app.share.lock().unwrap();
            if target == "none" || target == "export" {
                let _ = tx.send(Job::Export { names: list.clone() });
            } else {
                for n in &list {
                    let _ = tx.send(Job::Upload { name: n.clone(), target: target.clone() });
                }
            }
            json!(list.len())
        }
        "copyText" => json!(util::set_clipboard(str_arg(args, "text"))),
        "openUrl" => {
            let url = str_arg(args, "url");
            if !(url.starts_with("https://medal.tv/") || url.starts_with("https://streamable.com/")) {
                bail!("only Medal and Streamable links can be opened");
            }
            let _ = std::process::Command::new("explorer").arg(url).spawn();
            json!(true)
        }

        // accounts
        "medalSignIn" => {
            let cid = app.cfg.lock().unwrap().client_id.clone();
            sign_in_reply(upload::medal_sign_in(str_arg(args, "login"), str_arg(args, "password"), &cid)?)
        }
        "medalCode" => {
            let cid = app.cfg.lock().unwrap().client_id.clone();
            sign_in_reply(upload::medal_verify_code(str_arg(args, "challenge"), str_arg(args, "code"), args["recovery"].as_bool().unwrap_or(false), &cid)?)
        }
        "medalSignOut" => {
            upload::medal_sign_out();
            json!(true)
        }
        "streamableSignIn" => {
            upload::streamable_sign_in(str_arg(args, "email"), str_arg(args, "password"))?;
            json!(true)
        }
        "streamableSignOut" => {
            upload::streamable_sign_out();
            json!(true)
        }

        // settings
        "getSettings" => settings(app),
        "setSettings" => {
            let mut new: Config = serde_json::from_value(args["config"].clone())?;
            let old = app.cfg.lock().unwrap().clone();
            new.client_id = old.client_id.clone();
            new.sanitize();
            let restarted = app.rec.apply(new.clone())?;
            *app.cfg.lock().unwrap() = new.clone();
            config::save(&util::data_dir(), &new);
            if new.start_with_windows != old.start_with_windows {
                util::set_autostart(new.start_with_windows);
            }
            if new.sound_volume != old.sound_volume || new.custom_sound != old.custom_sound {
                sound::prepare(&new);
            }
            let _ = proxy.send_event(UserEvent::ConfigChanged(new));
            json!({ "restarted": restarted, "settings": settings(app) })
        }
        "chooseSound" => {
            let Some(p) = pick_files("Choose a clip sound", &[("Sounds", &["mp3", "wav", "ogg", "m4a", "flac", "opus", "aac"])], false).pop() else {
                return Ok(json!(false));
            };
            sound::set_custom(&p)?;
            let mut cfg = app.cfg.lock().unwrap();
            cfg.custom_sound = true;
            config::save(&util::data_dir(), &cfg);
            sound::prepare(&cfg);
            drop(cfg);
            sound::play();
            json!(true)
        }
        "testSound" => {
            sound::play();
            json!(true)
        }
        "chooseClipsFolder" => match rfd::FileDialog::new().set_title("Folder for clips").pick_folder() {
            Some(p) => json!(p.to_string_lossy()),
            None => json!(null),
        },

        // editor assets
        "importAssets" => {
            let kind = str_arg(args, "kind");
            let filters: &[(&str, &[&str])] = if kind == "audio" {
                &[("Sounds and music", &["mp3", "wav", "ogg", "m4a", "aac", "flac", "opus"])]
            } else {
                &[("Pictures", &["png", "jpg", "jpeg", "webp", "gif", "bmp"])]
            };
            let files = pick_files(if kind == "audio" { "Add sounds" } else { "Add pictures" }, filters, true);
            let mut out = Vec::new();
            for f in files {
                out.push(app.lib.import_asset(&f)?);
            }
            json!(out)
        }
        "textAsset" => json!(app.lib.save_png_asset(str_arg(args, "dataUrl"))?),
        _ => return Err(anyhow!("unknown command {cmd}")),
    })
}
