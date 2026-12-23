//! Export and upload queue: one job at a time, in the background. The queue lives here,
//! not in the window, so it's still right after closing and reopening the window.
//! Uploads always send a single mixed audio track, since that's all the sites play.

use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tao::event_loop::EventLoopProxy;

use crate::library::{probe, share_title};
use crate::render::Cancel;
use crate::{lab, render, upload, util, youtube, App, UserEvent};

#[derive(Clone, PartialEq, Debug)]
pub enum Source {
    Clip(String),
    Project(String),
}

/// What to do: `target` is "medal", "streamable", "youtube", "export" (a file in the
/// Exports folder), "library" (a new clip), "discord" (a small file, ready to paste) or
/// "gif" (`piece` of a clip, ready to paste).
#[derive(Clone)]
pub struct Request {
    pub source: Source,
    pub target: String,
    pub title: String,
    pub description: String,
    /// "private", "unlisted" or "public"; empty = as in the settings.
    pub privacy: String,
    /// Who gets the clip as a message once it's on Medal: people, or "chat/<conversation>".
    pub send_to: Vec<String>,
    pub piece: Option<lab::Piece>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Stage {
    Waiting,
    Rendering,
    Uploading,
    /// Everything is sent; the site is confirming it.
    Finishing,
    Cancelling,
    Cancelled,
    Done,
    Error,
}

impl Stage {
    fn over(self) -> bool {
        matches!(self, Stage::Cancelled | Stage::Done | Stage::Error)
    }
}

struct Job {
    id: u64,
    req: Request,
    title: String,
    stage: Stage,
    progress: f64,
    sent: u64,
    total: u64,
    url: String,
    note: String,
    error: String,
    cancel: Arc<Cancel>,
}

#[derive(Default)]
struct State {
    jobs: Vec<Job>,
    next: u64,
}

#[derive(Default)]
pub struct Queue {
    state: Mutex<State>,
    wake: Condvar,
    proxy: Mutex<Option<EventLoopProxy<UserEvent>>>,
    told: Mutex<Option<Instant>>,
}

impl Queue {
    /// The queue as the page shows it.
    pub fn list(&self) -> Value {
        let s = self.state.lock().unwrap();
        json!(s
            .jobs
            .iter()
            .map(|j| json!({
                "id": j.id, "title": j.title, "target": j.req.target, "stage": format!("{:?}", j.stage).to_lowercase(), "over": j.stage.over(),
                "progress": j.progress, "sent": j.sent, "total": j.total, "url": j.url, "note": j.note, "error": j.error,
                "clip": if let Source::Clip(n) = &j.req.source { Some(n) } else { None },
            }))
            .collect::<Vec<_>>())
    }

    fn tell(&self, always: bool) {
        {
            // At most ~8 progress updates a second.
            let mut t = self.told.lock().unwrap();
            if !always && t.is_some_and(|t| t.elapsed() < Duration::from_millis(120)) {
                return;
            }
            *t = Some(Instant::now());
        }
        let js = format!("window.__event('jobs',{})", self.list());
        if let Some(p) = self.proxy.lock().unwrap().as_ref() {
            let _ = p.send_event(UserEvent::Js(js));
        }
    }

    fn change(&self, id: u64, always: bool, f: impl FnOnce(&mut Job)) {
        if let Some(j) = self.state.lock().unwrap().jobs.iter_mut().find(|j| j.id == id) {
            f(j);
        }
        self.tell(always);
    }

    pub fn add(&self, req: Request, title: String) -> u64 {
        let id = {
            let mut s = self.state.lock().unwrap();
            s.next += 1;
            let id = s.next;
            // Finished ones make room after a while.
            while s.jobs.len() >= 40 {
                match s.jobs.iter().position(|j| j.stage.over()) {
                    Some(i) => drop(s.jobs.remove(i)),
                    None => break,
                }
            }
            s.jobs.push(Job {
                id,
                req,
                title,
                stage: Stage::Waiting,
                progress: 0.0,
                sent: 0,
                total: 0,
                url: String::new(),
                note: String::new(),
                error: String::new(),
                cancel: Arc::default(),
            });
            id
        };
        self.wake.notify_all();
        self.tell(true);
        id
    }

    /// Stop a job. One that's still waiting is gone at once; a running one has its
    /// programs ended and its connection cut, and is "cancelled" when that's done.
    pub fn cancel(&self, id: u64) {
        let mut stop = None;
        self.change(id, true, |j| {
            if j.stage == Stage::Waiting {
                j.stage = Stage::Cancelled;
            } else if !j.stage.over() {
                j.stage = Stage::Cancelling;
                stop = Some(j.cancel.clone());
            }
        });
        if let Some(c) = stop {
            c.cancel();
        }
    }

    /// Forget finished jobs (one, or all of them).
    pub fn dismiss(&self, id: Option<u64>) {
        self.state.lock().unwrap().jobs.retain(|j| !(j.stage.over() && id.is_none_or(|i| i == j.id)));
        self.tell(true);
    }

    /// Try a failed or cancelled job again.
    pub fn retry(&self, id: u64) {
        let again = {
            let mut s = self.state.lock().unwrap();
            let i = s.jobs.iter().position(|j| j.id == id && matches!(j.stage, Stage::Error | Stage::Cancelled));
            i.map(|i| s.jobs.remove(i))
        };
        if let Some(j) = again {
            self.add(j.req, j.title);
        }
    }

    /// Is a clip being exported or uploaded, or about to be?
    pub fn uses(&self, name: &str) -> bool {
        self.state.lock().unwrap().jobs.iter().any(|j| !j.stage.over() && j.req.source == Source::Clip(name.into()))
    }

    pub fn busy(&self) -> bool {
        self.state.lock().unwrap().jobs.iter().any(|j| !j.stage.over())
    }

    pub fn cancel_all(&self) {
        let ids: Vec<u64> = self.state.lock().unwrap().jobs.iter().filter(|j| !j.stage.over()).map(|j| j.id).collect();
        for id in ids {
            self.cancel(id);
        }
    }
}

/// The title a job goes by when the user didn't type one.
pub fn default_title(app: &App, s: &Source) -> Result<String> {
    Ok(match s {
        Source::Clip(n) => {
            app.lib.clip_path(n)?;
            share_title(n)
        }
        Source::Project(id) => app.lib.project(id)?.name,
    })
}

pub fn run(app: Arc<App>, proxy: EventLoopProxy<UserEvent>) {
    *app.jobs.proxy.lock().unwrap() = Some(proxy.clone());
    std::thread::spawn(move || loop {
        let (id, req, title, cancel) = {
            let mut s = app.jobs.state.lock().unwrap();
            loop {
                if let Some(j) = s.jobs.iter_mut().find(|j| j.stage == Stage::Waiting) {
                    j.stage = Stage::Rendering;
                    break (j.id, j.req.clone(), j.title.clone(), j.cancel.clone());
                }
                s = app.jobs.wake.wait(s).unwrap();
            }
        };
        app.jobs.tell(true);
        let r = one(&app, id, &req, &title, &cancel);
        let cfg = app.cfg.lock().unwrap().clone();
        match r {
            Ok(done) => {
                let copied = !done.url.is_empty() && cfg.copy_link && util::set_clipboard(&done.url);
                let mut note = done.note;
                if cancel.is_set() {
                    note = "It had already finished before it could be cancelled".into();
                } else if copied && note.is_empty() {
                    note = "Link copied".into();
                }
                let place = site(&req.target);
                app.jobs.change(id, true, |j| {
                    (j.stage, j.progress) = (Stage::Done, 1.0);
                    (j.url, j.note) = (done.url.clone(), note.clone());
                });
                if !done.url.is_empty() {
                    let _ = proxy.send_event(UserEvent::Notify { title: format!("Uploaded to {place}"), text: format!("{title}{}", if copied { "\nThe link is on your clipboard." } else { "" }) });
                }
                let _ = proxy.send_event(UserEvent::Js("window.__event('library',null)".into()));
            }
            Err(_) if cancel.is_set() => app.jobs.change(id, true, |j| (j.stage, j.progress) = (Stage::Cancelled, 0.0)),
            Err(e) => {
                let text = format!("{e:#}");
                util::log(&format!("{} job failed: {text}", req.target));
                app.jobs.change(id, true, |j| {
                    j.stage = Stage::Error;
                    j.error = text.clone();
                });
                let what = match req.target.as_str() {
                    "export" | "library" => "Export failed".into(),
                    "discord" => "The copy for Discord wasn't made".into(),
                    "gif" => "The GIF wasn't made".into(),
                    t => format!("Upload to {} failed", site(t)),
                };
                let _ = proxy.send_event(UserEvent::Notify { title: what, text: format!("{title}: {text}") });
            }
        }
    });
}

pub fn site(target: &str) -> &'static str {
    match target {
        "medal" => "Medal",
        "streamable" => "Streamable",
        "youtube" => "YouTube",
        _ => "your PC",
    }
}

#[derive(Default)]
struct Done {
    url: String,
    note: String,
}

/// Move a finished file into the Exports folder, under a name that's still free.
fn keep(app: &App, tmp: &Path, title: &str, ext: &str) -> Result<PathBuf> {
    let clean: String = title.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c }).collect();
    let mut out = app.lib.ready.join(format!("{clean}.{ext}"));
    let mut k = 2;
    while out.exists() {
        out = app.lib.ready.join(format!("{clean} ({k}).{ext}"));
        k += 1;
    }
    let _ = std::fs::create_dir_all(&app.lib.ready);
    if std::fs::rename(tmp, &out).is_err() {
        std::fs::copy(tmp, &out)?;
    }
    Ok(out)
}

/// What to say about a file that's ready to be pasted somewhere.
fn ready(out: &Path, what: &str) -> Done {
    let copied = util::set_clipboard_file(out);
    Done { note: if copied { format!("{what}. Copied: paste it with Ctrl+V") } else { format!("{what}. It's in the Exports folder") }, ..Default::default() }
}

fn one(app: &App, id: u64, req: &Request, title: &str, cancel: &Cancel) -> Result<Done> {
    let cfg = app.cfg.lock().unwrap().clone();
    // Fail before the long part when the account is missing.
    match req.target.as_str() {
        "medal" if upload::medal_account().is_none() => bail!("sign in to Medal first (Settings → Sharing and accounts)"),
        "streamable" if upload::streamable_account().is_none() => bail!("sign in to Streamable first (Settings → Sharing and accounts)"),
        "youtube" if youtube::account().is_none() => bail!("connect your YouTube account first (Settings → Sharing and accounts)"),
        "medal" | "streamable" | "youtube" | "export" | "library" | "discord" | "gif" => {}
        _ => bail!("pick where to upload in Settings → Sharing and accounts"),
    }
    let (project, clip, meta) = match &req.source {
        Source::Clip(n) => (render::clip_project(&app.lib, n)?, Some(n.clone()), app.lib.meta(n)),
        Source::Project(p) => (app.lib.project(p)?.edit, None, Default::default()),
    };
    let tagged: Vec<String> = meta.tagged.into_iter().map(|f| f.id).collect();
    if let Some(n) = &clip {
        app.lib.touch(n);
    }
    // Removed on every way out: done, failed or cancelled.
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let tmp = Temp(app.lib.exports.join(format!("{:x}.{}", util::qpc_hns(), if req.target == "gif" { "gif" } else { "mp4" })));
    let stage = |s: Stage, p: f64, sent: u64, total: u64| {
        app.jobs.change(id, false, |j| {
            if j.stage != Stage::Cancelling {
                (j.stage, j.progress, j.sent, j.total) = (s, p, sent, total);
            }
        })
    };
    if req.target == "gif" {
        let (Some(n), Some(p)) = (&clip, &req.piece) else { bail!("GIFs are made from a clip") };
        let what = lab::gif(&app.lib.clip_path(n)?, &tmp.0, p, 10e6, cancel, &|p| stage(Stage::Rendering, p, 0, 0))?;
        return Ok(ready(&keep(app, &tmp.0, title, "gif")?, &format!("GIF, {what}")));
    }
    let streamable = req.target == "streamable";
    let discord = req.target == "discord";
    let enc = crate::encoder::for_export(&cfg.encoder);
    let mut game = meta.game;
    let half = if streamable { 0.5 } else if discord { 0.3 } else { 1.0 };
    let made = render::render(&app.lib, enc, &project, &tmp.0, None, cancel, &|p| stage(Stage::Rendering, p * half, 0, 0))?;
    if streamable {
        if made.duration > upload::STREAMABLE_MAX_SECS {
            bail!("Streamable takes videos up to 10 minutes: trim this one first");
        }
        if std::fs::metadata(&tmp.0)?.len() as f64 / 1e6 > upload::STREAMABLE_MAX_MB {
            // Too big for a free account: encode again to fit.
            render::render(&app.lib, enc, &project, &tmp.0, Some(upload::STREAMABLE_MAX_MB - 15.0), cancel, &|p| stage(Stage::Rendering, 0.5 + p * 0.5, 0, 0))?;
        }
    }
    cancel.check()?;
    game = game.or(made.game);

    if discord {
        let small = Temp(tmp.0.with_extension("small.mp4"));
        let what = lab::squeeze(&tmp.0, &small.0, cfg.discord_mb as f64 * 1e6, enc, cancel, &|p| stage(Stage::Rendering, 0.3 + p * 0.7, 0, 0))?;
        return Ok(ready(&keep(app, &small.0, &format!("{title} (Discord)"), "mp4")?, &what));
    }
    if req.target == "export" {
        let out = keep(app, &tmp.0, title, "mp4")?;
        util::reveal(&app.lib.ready, &[out.clone()]);
        return Ok(Done { note: format!("Saved as {}", out.file_name().unwrap_or_default().to_string_lossy()), ..Default::default() });
    }
    if req.target == "library" {
        let name = app.lib.adopt_export(&tmp.0, title, game)?;
        return Ok(Done { note: format!("Added to your library as \"{}\"", name.trim_end_matches(".mp4")), ..Default::default() });
    }

    let length = probe(&tmp.0).duration;
    let up = |sent: u64, total: u64| {
        let s = if sent >= total { Stage::Finishing } else { Stage::Uploading };
        stage(s, sent as f64 / total.max(1) as f64, sent, total)
    };
    up(0, 1);
    let who = |d: &str| if req.privacy.is_empty() { d.to_string() } else { req.privacy.clone() };
    let done = match req.target.as_str() {
        "medal" => upload::medal_upload(&tmp.0, title, &req.description, game.as_deref(), length, &who(&cfg.medal_privacy), &tagged, &cfg.client_id, cancel, &up)?,
        "streamable" => upload::streamable_upload(&tmp.0, title, cancel, &up)?,
        _ => youtube::upload(&tmp.0, title, &req.description, &who(&cfg.youtube_privacy), cancel, &up)?,
    };
    if let Some(n) = &clip {
        app.lib.add_upload(n, &req.target, &done.url, &done.id);
    }
    let mut note = done.note;
    if req.target == "medal" && !req.send_to.is_empty() {
        let (all, failed): (usize, Vec<_>) = (req.send_to.len(), req.send_to.iter().filter_map(|u| app.chat.send_clip(app, u, &done.id).err()).collect());
        note = match failed.last() {
            Some(e) if failed.len() == all => format!("Uploaded, but sending it didn't work: {e:#}"),
            Some(e) => format!("Uploaded, but only sent to {} of {all}: {e:#}", all - failed.len()),
            None if all == 1 => "Uploaded and sent to your friend".into(),
            None => format!("Uploaded and sent to {all} friends"),
        };
    }
    Ok(Done { url: done.url, note })
}
