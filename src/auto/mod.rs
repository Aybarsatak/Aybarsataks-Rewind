//! Clips that save themselves. Rewind learns what happens in a game, decides which of it is
//! worth a clip, and puts what belongs together into one.
//!
//! Each way to learn something is a file of its own in here, and only runs while its game does.
//! None of them touches the game: they listen to what it officially tells other programs, read
//! files it writes for the player, or look at Rewind's own recording. No game's memory is ever
//! read and nothing is put into it. Which game uses which way is in assets/games.json.

pub mod eyes;
mod fortnite;
mod league;
mod loud;
mod lzma;
mod minecraft;
mod osu;
mod plan;
mod rocket;
mod screen;
mod table;
mod valve;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tao::event_loop::EventLoopProxy;

use crate::apps::Front;
use crate::games::{self, Found};
use crate::recorder::Moment;
use crate::{apps, sound, util, App, UserEvent};
use plan::{Plan, Planner, WAIT};
use table::Game;

/// How much history a game usually needs: until a clip is saved at the latest, and a little more.
const REACH: u32 = WAIT as u32 + 20;
/// Never keep a whole match when the disk has less room than this left.
const ROOM: u64 = 10 << 30;

/// A clip Rewind saves by itself.
#[derive(Clone, Debug)]
pub struct Own {
    pub from: f64,
    pub game: Found,
    /// What to say about it, unless nothing.
    pub say: Option<String>,
    pub sound: bool,
}

type Listen = fn(&Watch) -> Result<()>;

/// The ways to learn what happens in a game, by their names in assets/games.json.
fn source(name: &str) -> Option<Listen> {
    Some(match name {
        "cs2" => valve::cs2,
        "dota" => valve::dota,
        "league" => league::listen,
        "rocket" => rocket::listen,
        "fortnite" => fortnite::listen,
        "minecraft" => minecraft::listen,
        "osu" => osu::listen,
        "screen" => screen::listen,
        "loud" => loud::listen,
        _ => return None,
    })
}

/// What a game has told on this PC so far.
#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
struct Seen {
    /// The last time, in milliseconds since 1970.
    last: u64,
    /// How often each kind of moment happened.
    kinds: BTreeMap<String, u32>,
}

/// A game that's running.
struct Running {
    id: &'static str,
    game: Found,
    /// Why something doesn't work right now, by the way it's listened to.
    trouble: BTreeMap<&'static str, String>,
    heard: Option<Instant>,
}

#[derive(Default)]
pub struct Auto {
    plans: Mutex<Planner>,
    /// Somebody is waiting for the next plan to be due.
    waiting: AtomicBool,
    /// Clips that are being saved right now, and how many of each game there were since Rewind
    /// started.
    saving: AtomicU32,
    saved: Mutex<HashMap<String, u32>>,
    running: Mutex<HashMap<u32, Running>>,
    seen: Mutex<Option<BTreeMap<String, Seen>>>,
}

/// What a game said, the oldest first: each moment and when it began, like the first kill
/// of three.
#[derive(Default)]
struct News {
    list: Vec<(Moment, f64)>,
    /// For so many seconds something may follow that belongs to these, like the next kill of a
    /// streak.
    more: f64,
    /// Nothing more will happen for now: the round is over, or the player is out.
    over: bool,
    /// It was over long ago, like when a game only tells after the match.
    past: bool,
}

impl News {
    fn add(&mut self, kind: &str, at: f64, since: f64) {
        self.list.push((moment(kind, at), since));
    }
}

/// Something that happened; what to call it is in assets/games.json.
fn moment(kind: &str, at: f64) -> Moment {
    Moment { at, kind: kind.into(), text: String::new() }
}

/// What so many kills in a row are.
fn streak(n: u32) -> &'static str {
    match n {
        0 | 1 => "",
        2 => "double",
        3 => "triple",
        4 => "quad",
        _ => "ace",
    }
}

/// One running game, for whoever listens to it.
#[derive(Clone)]
pub struct Watch {
    pub app: Arc<App>,
    proxy: EventLoopProxy<UserEvent>,
    pub table: &'static Game,
    pub game: Found,
    pub pid: u32,
    source: &'static str,
    stop: Arc<AtomicBool>,
}

impl Watch {
    /// Go on listening?
    pub fn on(&self) -> bool {
        !self.stop.load(Ordering::SeqCst)
    }

    /// Sleep, unless it's over. Returns whether to go on.
    pub fn nap(&self, ms: u64) -> bool {
        for _ in 0..ms.div_ceil(100) {
            if !self.on() {
                return false;
            }
            std::thread::sleep(Duration::from_millis(ms.min(100)));
        }
        self.on()
    }

    pub fn cfg(&self) -> crate::config::Auto {
        self.app.cfg.lock().unwrap().auto.clone()
    }

    /// The game said something, so listening to it works.
    pub fn heard(&self) {
        if let Some(r) = self.app.auto.running.lock().unwrap().get_mut(&self.pid) {
            r.heard = Some(Instant::now());
            r.trouble.remove(self.source);
        }
    }

    /// Something keeps it from working. Empty: not any more.
    pub fn trouble(&self, text: &str) {
        let new = match self.app.auto.running.lock().unwrap().get_mut(&self.pid) {
            None => false,
            Some(r) if text.is_empty() => {
                r.trouble.remove(self.source);
                false
            }
            Some(r) => r.trouble.insert(self.source, text.into()).as_deref() != Some(text),
        };
        if new {
            util::log(&format!("clips from {}: {text}", self.game.game));
        }
    }

    /// The game said this.
    fn news(&self, n: News) {
        let now = util::qpc_secs();
        if n.list.is_empty() {
            if n.over {
                self.app.auto.plans.lock().unwrap().over(&self.game.game, now + 0.5);
            }
            return;
        }
        let rules = self.table.rules(&self.cfg());
        let mut good = Vec::new();
        for (mut m, since) in n.list {
            if m.text.is_empty() {
                m.text = self.table.title_of(&m.kind);
            }
            self.note(&m);
            // The player looked at something else, and so does the recording; or it's gone.
            if !self.app.games.shown(&self.app.lib, &self.game, m.at) || self.app.rec.since().is_none_or(|t| m.at < t + 1.0) {
                continue;
            }
            self.app.rec.mark(m.clone());
            if let Some(since) = rules.wants(&m, since) {
                good.push((m, since));
            }
        }
        let more = if rules.streaks() { n.more } else { 0.0 };
        let ready = {
            let mut p = self.app.auto.plans.lock().unwrap();
            for (m, since) in good {
                p.add(&self.game, m, since, more, &rules, now);
            }
            if n.over || n.past {
                p.over(&self.game.game, if n.past { now } else { now + 0.5 });
            }
            p.due(now)
        };
        save(&self.app, &self.proxy, ready);
        wait(&self.app, &self.proxy);
    }

    /// Remember that this game really tells this, for the page about the games.
    fn note(&self, m: &Moment) {
        let auto = &self.app.auto;
        let mut s = auto.seen.lock().unwrap();
        let g = s.get_or_insert_with(read_seen).entry(self.table.id.clone()).or_default();
        g.last = util::now_ms();
        for k in m.kind.split(' ') {
            *g.kinds.entry(k.into()).or_default() += 1;
        }
        let text = serde_json::to_string(&*s).unwrap_or_default();
        drop(s);
        util::write_atomic(&seen_path(), text.as_bytes());
        self.heard();
    }
}

fn seen_path() -> PathBuf {
    util::data_dir().join("auto.json")
}

fn read_seen() -> BTreeMap<String, Seen> {
    std::fs::read(seen_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

impl Auto {
    /// The player saved a clip themself. What's in it doesn't need another one.
    pub fn saved_by_hand(&self, from: f64, to: f64) {
        self.plans.lock().unwrap().shown(from, to);
    }

    /// The clip Rewind wanted is there, or couldn't be made.
    pub fn saved(&self, own: &Own, ok: bool) {
        *self.saved.lock().unwrap().entry(own.game.game.clone()).or_default() += ok as u32;
        self.saving.fetch_sub(1, Ordering::SeqCst);
    }

    fn count(&self, game: &str) -> u32 {
        self.saved.lock().unwrap().get(game).copied().unwrap_or(0)
    }

    fn busy(&self) -> bool {
        self.saving.load(Ordering::SeqCst) > 0 || self.plans.lock().unwrap().next().is_some()
    }
}

/// Save these clips. Several at once get one message together.
fn save(app: &App, proxy: &EventLoopProxy<UserEvent>, plans: Vec<Plan>) {
    let how = app.cfg.lock().unwrap().auto.notify.clone();
    let n = plans.len();
    for (i, p) in plans.into_iter().enumerate() {
        app.auto.saving.fetch_add(1, Ordering::SeqCst);
        let last = i + 1 == n;
        let say = match how.as_str() {
            "all" | "popup" if n > 1 && last => Some(format!("Rewind clipped {n} highlights")),
            "all" | "popup" if last => Some(format!("{}! Rewind clipped it", p.best())),
            _ => None,
        };
        let _ = proxy.send_event(UserEvent::SaveClip(p.to, Some(Own { from: p.from, game: p.game, say, sound: how == "all" && last })));
    }
}

/// Wait until the next plan is due, if nobody does yet.
fn wait(app: &Arc<App>, proxy: &EventLoopProxy<UserEvent>) {
    if app.auto.plans.lock().unwrap().next().is_none() || app.auto.waiting.swap(true, Ordering::SeqCst) {
        return;
    }
    let (app, proxy) = (app.clone(), proxy.clone());
    std::thread::spawn(move || loop {
        let ready = {
            let mut p = app.auto.plans.lock().unwrap();
            let ready = p.due(util::qpc_secs());
            if ready.is_empty() && p.next().is_none() {
                app.auto.waiting.store(false, Ordering::SeqCst);
                return;
            }
            ready
        };
        for r in ready {
            save(&app, &proxy, vec![r]);
        }
        // It can become due earlier meanwhile, when the round is over.
        std::thread::sleep(Duration::from_millis(400));
    });
}

/// This game is in front right now. If it's new, start to listen to it.
pub fn playing(app: &Arc<App>, proxy: &EventLoopProxy<UserEvent>, game: &Found, front: &Front) {
    // The user may have given the game another name, but its program tells what it is.
    let table = table::game(games::known(&front.exe).unwrap_or(&game.game));
    if app.auto.running.lock().unwrap().contains_key(&front.pid) || !table.on(&app.cfg.lock().unwrap().auto) && !app.cfg.lock().unwrap().auto.loud {
        return;
    }
    app.auto.running.lock().unwrap().insert(front.pid, Running { id: &table.id, game: game.clone(), trouble: BTreeMap::new(), heard: None });
    let w = Watch { app: app.clone(), proxy: proxy.clone(), table, game: game.clone(), pid: front.pid, source: "", stop: Default::default() };
    std::thread::spawn(move || follow(w));
}

/// Look after one running game: start whatever listens to it, and end that with the game.
fn follow(w: Watch) {
    let (app, name) = (&w.app, &w.game.game);
    util::log(&format!("{name} is running"));
    let before = app.auto.count(name);
    let mut jobs: Vec<(Watch, std::thread::JoinHandle<()>)> = Vec::new();
    let end = |jobs: &mut Vec<(Watch, std::thread::JoinHandle<()>)>, which: &dyn Fn(&str) -> bool| {
        let (gone, stay): (Vec<_>, Vec<_>) = jobs.drain(..).partition(|(j, _)| which(j.source));
        *jobs = stay;
        gone.iter().for_each(|(j, _)| j.stop.store(true, Ordering::SeqCst));
        for (j, h) in gone {
            let _ = h.join();
            j.trouble("");
        }
    };
    loop {
        let cfg = w.cfg();
        let mut want = Vec::new();
        if w.table.on(&cfg) {
            if w.table.source != "screen" {
                want.push(w.table.source.as_str());
            }
            if !w.table.phrases(&cfg).is_empty() {
                want.push("screen");
            }
        }
        if cfg.on && cfg.loud {
            want.push("loud");
        }
        end(&mut jobs, &|s| !want.contains(&s));
        for s in want {
            if jobs.iter().any(|(j, _)| j.source == s) {
                continue;
            }
            let Some(listen) = source(s) else { continue };
            let j = Watch { source: s, stop: Default::default(), ..w.clone() };
            let k = j.clone();
            jobs.push((j, std::thread::spawn(move || {
                while k.on() {
                    match listen(&k) {
                        Ok(()) => {}
                        Err(e) => k.trouble(&format!("{e:#}")),
                    }
                    k.nap(15_000);
                }
            })));
        }
        // How much of the recording has to stay.
        let whole = jobs.iter().any(|(j, _)| j.source == "fortnite");
        let tight = whole && util::free_space(&util::data_dir()).is_some_and(|b| b < ROOM);
        if let Some((j, _)) = jobs.iter().find(|_| tight) {
            j.trouble("there's too little space on your disk to keep the recording of a whole match");
        }
        reach(app, w.pid, if jobs.is_empty() { 0 } else if whole && !tight { fortnite::MATCH } else { REACH });
        if !apps::alive(w.pid) {
            break;
        }
        std::thread::sleep(Duration::from_secs(3));
    }
    end(&mut jobs, &|_| true);
    // The pieces are needed until the last clip is there.
    app.auto.plans.lock().unwrap().over(name, util::qpc_secs() + 0.5);
    let t = Instant::now();
    while app.auto.busy() && t.elapsed() < Duration::from_secs(180) {
        std::thread::sleep(Duration::from_millis(500));
    }
    reach(app, w.pid, 0);
    app.auto.running.lock().unwrap().remove(&w.pid);
    let n = app.auto.count(name) - before;
    util::log(&format!("{name} was closed; highlights saved: {n}"));
    if n > 0 && w.cfg().notify == "after" {
        let title = if n == 1 { "Rewind clipped a highlight".into() } else { format!("Rewind clipped {n} highlights") };
        let _ = w.proxy.send_event(UserEvent::Popup { title, text: format!("{name}. Click to look at them"), secs: 8.0, goto: "highlights".into() });
    }
}

/// How many seconds each running game wants to be kept; the recorder keeps the most of it.
fn reach(app: &App, pid: u32, secs: u32) {
    static WANT: Mutex<BTreeMap<u32, u32>> = Mutex::new(BTreeMap::new());
    let mut w = WANT.lock().unwrap();
    if secs == 0 {
        w.remove(&pid);
    } else {
        w.insert(pid, secs);
    }
    app.rec.reach(w.values().copied().max().unwrap_or(0));
}

/// Some games only talk to other programs once a small file tells them to. Put it there for
/// the games the user wants clips of, and take it back for the others.
pub fn prepare(app: &Arc<App>) {
    let app = app.clone();
    std::thread::spawn(move || {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = app.cfg.lock().unwrap().auto.clone();
        let on = |id: &str| table::table().games.iter().any(|g| g.id == id && g.on(&cfg));
        for (what, r) in [("Counter-Strike 2", valve::set_up("cs2", on("cs2")).map(|_| ())), ("Dota 2", valve::set_up("dota", on("dota")).map(|_| ())), ("Rocket League", rocket::set_up(on("rocket")))] {
            if let Err(e) = r {
                util::log(&format!("clips from {what}: {e:#}"));
            }
        }
    });
}

/// Take back everything `prepare` left in games' folders.
pub fn forget() {
    let _ = valve::set_up("cs2", false);
    let _ = valve::set_up("dota", false);
    let _ = rocket::set_up(false);
}

/// Clips nobody asked for may only take so much space. The oldest ones go to the Recycle Bin,
/// but none that the user did anything with, and none that's in use.
pub fn tidy_up(app: &App) {
    let limit = app.cfg.lock().unwrap().auto.max_gb as u64 * 1_000_000_000;
    if limit == 0 {
        return;
    }
    let (used, open) = (app.lib.referenced(), app.open_clip.lock().unwrap().clone());
    let mut all: Vec<(u64, u64, String)> = app
        .lib
        .all()
        .into_iter()
        .filter(|(n, m)| m.loose() && !used.contains(n) && open.as_deref() != Some(n) && !app.jobs.uses(n))
        .filter_map(|(n, _)| {
            let d = app.lib.clip_path(&n).ok()?.metadata().ok()?;
            Some((util::modified_ms(&d), d.len(), n))
        })
        .collect();
    let gone = too_much(&mut all, limit);
    if !gone.is_empty() {
        match app.lib.delete(&gone) {
            Ok(()) => util::log(&format!("old automatic clips that went to the Recycle Bin, because they may only take {} GB: {}", limit / 1_000_000_000, gone.len())),
            Err(e) => util::log(&format!("couldn't make room for automatic clips: {e}")),
        }
    }
}

/// Which clips (time, size, name) have to go so that the rest fits. The newest always stays.
fn too_much(all: &mut [(u64, u64, String)], limit: u64) -> Vec<String> {
    all.sort();
    let mut total: u64 = all.iter().map(|c| c.1).sum();
    let mut gone = Vec::new();
    for (_, size, name) in all.iter().take(all.len().saturating_sub(1)) {
        if total <= limit {
            break;
        }
        total -= size;
        gone.push(name.clone());
    }
    gone
}

/// Everything the page about the games shows.
pub fn info(app: &App) -> Value {
    let cfg = app.cfg.lock().unwrap().auto.clone();
    // Also the ones it isn't listening to.
    let open: Vec<&str> = apps::running().iter().filter_map(|exe| games::known(exe)).collect();
    let seen = app.auto.seen.lock().unwrap().get_or_insert_with(read_seen).clone();
    let mut games: Vec<Value> = Vec::new();
    for g in &table::table().games {
        let s = seen.get(&g.id);
        let mut v = g.view(s.is_some_and(|s| !s.kinds.is_empty()));
        let running = app.auto.running.lock().unwrap();
        let r: Vec<_> = running.values().filter(|r| r.id == g.id).collect();
        v["wanted"] = json!(g.on(&cfg));
        v["open"] = json!(!r.is_empty() || open.contains(&g.name.as_str()));
        v["running"] = json!(r.iter().map(|r| &r.game.game).collect::<Vec<_>>());
        v["trouble"] = json!(r.iter().flat_map(|r| r.trouble.values()).collect::<Vec<_>>());
        v["heard"] = json!(r.iter().filter_map(|r| r.heard).map(|t| t.elapsed().as_secs()).min());
        v["seen"] = json!(s);
        v["here"] = json!(match g.source.as_str() {
            "cs2" | "dota" => Some(valve::installed(&g.source)),
            "rocket" => Some(rocket::installed()),
            _ => None,
        });
        games.push(v);
    }
    let clips: Vec<u64> = app.lib.all().into_iter().filter(|(_, m)| m.loose()).filter_map(|(n, _)| Some(app.lib.clip_path(&n).ok()?.metadata().ok()?.len())).collect();
    json!({ "games": games, "clips": clips.len(), "bytes": clips.iter().sum::<u64>() })
}

/// Every kind of moment by its usual name, for the page.
pub fn kinds() -> Value {
    table::kinds()
}

/// What's written on the screen at one moment of a clip, the largest first. The user picks
/// from it what should save a clip.
pub fn words_in(app: &App, name: &str, at: f64) -> Result<Vec<String>> {
    let clip = app.lib.clip_path(name)?;
    let piece = util::data_dir().join(format!("words{}.ts", std::process::id()));
    let made = util::ffmpeg()
        .args(["-v", "error", "-y", "-ss", &format!("{:.2}", at.max(0.0)), "-i"])
        .arg(&clip)
        .args(["-map", "0:v:0", "-frames:v", "1", "-vf", "format=yuv420p", "-c:v", "libx264", "-preset", "ultrafast", "-crf", "12", "-f", "mpegts"])
        .arg(&piece)
        .output()?;
    let read = if made.status.success() { eyes::Eyes::open().and_then(|mut e| e.read(&piece, [0.0, 0.0, 1.0, 1.0], || true)) } else { Err(anyhow::anyhow!("{}", String::from_utf8_lossy(&made.stderr).trim())) };
    let _ = std::fs::remove_file(&piece);
    Ok(screen::pickable(read?))
}

/// The sound for a clip Rewind saves by itself.
pub fn chime(own: &Own) {
    if own.sound {
        sound::play();
    }
}

/// A folder for tests: a test copy of Rewind never looks into the real games' folders.
/// The outer `Option` says whether this is a test copy.
fn test_folder(name: &str) -> Option<Option<PathBuf>> {
    std::env::var("REWIND_PROFILE").ok().map(|_| std::env::var(name).ok().map(PathBuf::from))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_clips_make_room() {
        let c = |at: u64, size: u64| (at, size, format!("{at}.mp4"));
        assert!(too_much(&mut [c(1, 4), c(2, 4)], 10).is_empty());
        assert_eq!(too_much(&mut [c(3, 4), c(1, 4), c(2, 4)], 10), ["1.mp4"]);
        assert_eq!(too_much(&mut [c(3, 4), c(1, 4), c(2, 4)], 5), ["1.mp4", "2.mp4"]);
        assert!(too_much(&mut [c(1, 400)], 10).is_empty(), "the newest one stays");
        assert!(too_much(&mut [], 10).is_empty());
    }
}
