//! Export and upload queue: one job at a time, in the background, with progress
//! sent to the window. Uploads always send a single mixed audio track, since
//! that's all Medal's and Streamable's players play.

use anyhow::{bail, Result};
use serde_json::json;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use tao::event_loop::EventLoopProxy;

use crate::library::probe;
use crate::{render, upload, util, App, UserEvent};

pub enum Job {
    /// Upload to "medal" or "streamable".
    Upload { name: String, target: String },
    /// Export finished files to the Exports folder.
    Export { names: Vec<String> },
}

pub fn channel_pair() -> (Sender<Job>, Receiver<Job>) {
    channel()
}

pub fn run(app: Arc<App>, proxy: EventLoopProxy<UserEvent>, rx: Receiver<Job>) {
    std::thread::spawn(move || {
        for job in rx {
            match job {
                Job::Upload { name, target } => {
                    let r = upload_one(&app, &proxy, &name, &target);
                    match r {
                        Ok(url) => {
                            app.lib.add_upload(&name, &target, &url);
                            let copied = app.cfg.lock().unwrap().copy_link && util::set_clipboard(&url);
                            send(&proxy, json!({ "name": name, "target": target, "stage": "done", "url": url, "copied": copied }));
                        }
                        Err(e) => send(&proxy, json!({ "name": name, "target": target, "stage": "error", "error": e.to_string() })),
                    }
                }
                Job::Export { names } => {
                    let mut done = Vec::new();
                    let enc = encoder_for(&app);
                    for name in &names {
                        let out = app.lib.ready.join(name);
                        let p2 = proxy.clone();
                        let n2 = name.clone();
                        let r = render::render(&app.lib, enc, name, &out, None, &move |p| {
                            send(&p2, json!({ "name": n2, "target": "export", "stage": "rendering", "progress": p }));
                        });
                        match r {
                            Ok(()) => {
                                app.lib.mark_sent(name);
                                send(&proxy, json!({ "name": name, "target": "export", "stage": "done" }));
                                done.push(out);
                            }
                            Err(e) => send(&proxy, json!({ "name": name, "target": "export", "stage": "error", "error": e.to_string() })),
                        }
                    }
                    if !done.is_empty() {
                        util::reveal(&app.lib.ready, &done);
                    }
                }
            }
        }
    });
}

fn encoder_for(app: &App) -> crate::encoder::Encoder {
    let cfg = app.cfg.lock().unwrap().clone();
    crate::encoder::resolve(&cfg.encoder, cfg.monitor)
}

fn send(proxy: &EventLoopProxy<UserEvent>, v: serde_json::Value) {
    let _ = proxy.send_event(UserEvent::Js(format!("window.__event('share',{v})")));
}

fn upload_one(app: &App, proxy: &EventLoopProxy<UserEvent>, name: &str, target: &str) -> Result<String> {
    let meta = app.lib.meta(name);
    let cfg = app.cfg.lock().unwrap().clone();
    let tmp: PathBuf = app.lib.exports.join(format!("{:x}.mp4", util::qpc_hns()));
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _cleanup = Cleanup(tmp.clone());

    let progress = |stage: &str, p: f64| send(proxy, json!({ "name": name, "target": target, "stage": stage, "progress": p }));
    let streamable = target == "streamable";
    let enc = encoder_for(app);
    render::render(&app.lib, enc, name, &tmp, None, &|p| progress("rendering", p * if streamable { 0.5 } else { 1.0 }))?;
    let info = probe(&tmp);
    if streamable {
        if info.duration > upload::STREAMABLE_MAX_SECS {
            bail!("Streamable takes clips up to 10 minutes: trim this one first");
        }
        let mb = std::fs::metadata(&tmp)?.len() as f64 / 1e6;
        if mb > upload::STREAMABLE_MAX_MB {
            // Too big for a free account: encode again to fit.
            render::render(&app.lib, enc, name, &tmp, Some(upload::STREAMABLE_MAX_MB - 15.0), &|p| progress("rendering", 0.5 + p * 0.5))?;
        }
    }
    let title = name.trim_end_matches(".mp4").to_string();
    let up = |p: f64| progress("uploading", p);
    match target {
        "medal" => upload::medal_upload(&tmp, &title, meta.game.as_deref(), info.duration, cfg.medal_public, &cfg.client_id, &up),
        "streamable" => upload::streamable_upload(&tmp, &title, &up),
        _ => bail!("pick Medal or Streamable in Settings"),
    }
}
