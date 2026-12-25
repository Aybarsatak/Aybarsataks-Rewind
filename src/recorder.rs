//! Instant-replay recorder.
//!
//! Video: each recorded monitor has its own pipeline. A plain monitor at its own size is
//! grabbed by FFmpeg (frames stay on the GPU); rotated or resized ones, or two at once, by
//! Rewind's own grabber (grab.rs). That one also takes over for a while after Windows took the
//! screen away from FFmpeg, which it does whenever a protected video starts or stops, say: it
//! gets over such a moment without a gap. FFmpeg encodes on the GPU (NVIDIA, AMD or Intel; the
//! CPU as a last resort) into 1-second MPEG-TS segments on disk. Rewind deletes
//! segments older than the buffer (2 minutes, or hours in full-session mode, or a whole match
//! when a game only tells afterwards what happened in it).
//! Audio: every app that plays sound gets its own disk-backed ring, plus the mic.
//! Saving stitches the segments together (no re-encode) and adds the audio tracks,
//! lined up on the shared performance-counter clock. With two monitors, both clips
//! cover exactly the same time.

use anyhow::{anyhow, bail, Result};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::apps;
use crate::audio::{self, AudioRing, Source, RATE};
use crate::config::Config;
use crate::display::{self, Display};
use crate::encoder::{self, Encoder, Feed};
use crate::games::Found;
use crate::grab::{self, Grabber, News, Out};
use crate::library::{game_note, Library, Mark, NewClip, TrackInfo};
use crate::trouble::{self, Trouble};
use crate::util;

/// After Windows took the screen away from FFmpeg's grabber, Rewind's own records for at least
/// this many seconds. It costs a little more, but doesn't mind.
const CALM: f64 = 20.0 * 60.0;

pub struct Recorder {
    root: PathBuf,
    cfg: Mutex<Config>,
    engine: Mutex<Arc<Engine>>,
    /// One save at a time; a second press waits its turn.
    saving: Mutex<()>,
    counter: AtomicU32,
    /// Moments to find again in the clips they end up in.
    marks: Mutex<VecDeque<Moment>>,
    /// See `reach`.
    reach: AtomicU32,
}

/// Something that happened, on the recording's clock.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Moment {
    pub at: f64,
    /// What to call it ("Triple kill"); empty: the player marked it with the key.
    pub text: String,
    /// What it was ("triple headshot"), in the words of assets/games.json.
    pub kind: String,
}

/// A clip that isn't just "the last minutes, because the key was pressed".
#[derive(Clone, Debug, Default)]
pub struct Wish {
    /// Where it starts.
    pub from: Option<f64>,
    /// What to call it, if not "untitled".
    pub name: Option<String>,
    pub game: Option<Found>,
    /// Rewind saves it by itself.
    pub auto: bool,
}

struct Engine {
    cfg: Config,
    dir: PathBuf,
    stop: Arc<AtomicBool>,
    /// How many seconds of history to keep, by the settings alone and at least.
    usual: f64,
    reach: AtomicU32,
    mic: Arc<AudioRing>,
    apps: Mutex<Vec<AppTrack>>,
    cams: Vec<Cam>,
    /// Who had a sound device to themselves (see `Sounds::alone`), and when.
    alone: Mutex<Vec<(String, f64, f64)>>,
    /// Saves in progress: nothing they need may be deleted.
    holding: AtomicU32,
}

/// One recorded monitor.
struct Cam {
    monitor: u32,
    video: Mutex<VState>,
    now: Mutex<Option<Run>>,
    /// What its grabbers went through, in all runs.
    news: Arc<News>,
    /// How much longer than `CALM` to wait: grows when going back to FFmpeg's grabber didn't last.
    wary: AtomicU32,
    /// The graphics card refused to encode, so something slower does it for now.
    refused: AtomicBool,
}

impl Cam {
    fn new(monitor: u32) -> Self {
        Self { monitor, video: Mutex::default(), now: Mutex::new(None), news: Default::default(), wary: AtomicU32::new(1), refused: AtomicBool::new(false) }
    }

    /// Hasn't Windows taken the screen away for a good while?
    fn calm(&self) -> bool {
        News::ago(&self.news.cut).is_none_or(|s| s > CALM * self.wary.load(Ordering::Relaxed) as f64)
    }
}

/// The pipeline currently recording a monitor.
struct Run {
    display: Display,
    feed: Feed,
    encoder: Encoder,
    ffmpeg: u32,
    stop: Arc<AtomicBool>,
    /// Why Rewind itself ended it: something was wrong, or (empty) another run takes over.
    why: Arc<Mutex<Option<String>>>,
}

impl Run {
    fn end(&self, why: &str) {
        self.why.lock().unwrap().get_or_insert(why.into());
        self.stop.store(true, Ordering::SeqCst);
        util::kill(self.ffmpeg);
    }

    /// Let another run take over. Rewind's own grabber closes the pipe, so FFmpeg still
    /// finishes the last piece; its own grabber can't be asked.
    fn hand_over(&self) {
        match self.feed {
            Feed::Desktop(_) => self.end(""),
            Feed::Raw { .. } => {
                self.why.lock().unwrap().get_or_insert(String::new());
                self.stop.store(true, Ordering::SeqCst);
            }
        }
    }
}

struct AppTrack {
    pid: u32,
    exe: String,
    label: String,
    ring: Arc<AudioRing>,
    stop: Arc<AtomicBool>,
    gone_since: Option<Instant>,
}

#[derive(Default)]
struct VState {
    segs: VecDeque<Seg>,
    runs: HashMap<u32, RunInfo>,
    /// How many segments there ever were.
    beat: u64,
    running: bool,
    error: String,
}

/// What a saved piece needs to know about the FFmpeg run that recorded it.
#[derive(Clone)]
struct RunInfo {
    w: u32,
    h: u32,
    /// Clock time of stream time 0, when Rewind's own grabber set it.
    exact: Option<f64>,
    /// Otherwise: (clock time we heard a segment finish) - (its end in the stream).
    /// The smallest is the best estimate.
    lag: VecDeque<f64>,
}

impl RunInfo {
    fn origin(&self) -> Option<f64> {
        self.exact.or_else(|| self.lag.iter().copied().reduce(f64::min))
    }
}

#[derive(Clone)]
struct Seg {
    path: PathBuf,
    start: f64,
    end: f64,
    run: u32,
}

/// Continuous stretches of one monitor's recording, with everything to save them.
struct Take {
    cam: usize,
    groups: Vec<Vec<Seg>>,
    runs: HashMap<u32, RunInfo>,
}

impl Take {
    fn at(&self, s: &Seg) -> f64 {
        self.runs[&s.run].origin().unwrap_or(0.0)
    }
    fn starts(&self) -> f64 {
        let s = &self.groups[0][0];
        s.start + self.at(s)
    }
    fn ends(&self) -> f64 {
        let s = self.groups.last().unwrap().last().unwrap();
        s.end + self.at(s)
    }
    /// How many seconds into the finished clip a moment is, if it's in there.
    fn place(&self, moment: f64) -> Option<f64> {
        let mut before = 0.0;
        for g in &self.groups {
            let off = self.at(&g[0]);
            let (start, end) = (g[0].start + off, g[g.len() - 1].end + off);
            if moment >= start && moment <= end {
                return Some(before + moment - start);
            }
            before += end - start;
        }
        None
    }
}

impl Recorder {
    pub fn start(cfg: Config, data: &Path) -> Arc<Self> {
        let root = data.join("buffer");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::create_dir_all(&root);
        let engine = Engine::start(cfg.clone(), root.join("e1"), 0);
        Arc::new(Self { root, cfg: Mutex::new(cfg), engine: Mutex::new(engine), saving: Mutex::new(()), counter: AtomicU32::new(1), marks: Mutex::default(), reach: AtomicU32::new(0) })
    }

    /// Apply new settings; restarts recording only if a recording setting changed.
    pub fn apply(&self, cfg: Config) -> bool {
        let restart = self.cfg.lock().unwrap().recording_key() != cfg.recording_key();
        *self.cfg.lock().unwrap() = cfg.clone();
        if restart {
            let n = self.counter.fetch_add(1, Ordering::SeqCst) + 1;
            let new = Engine::start(cfg, self.root.join(format!("e{n}")), self.reach.load(Ordering::SeqCst));
            let old = std::mem::replace(&mut *self.engine.lock().unwrap(), new);
            old.shutdown();
        }
        restart
    }

    pub fn status(&self) -> serde_json::Value {
        let e = self.engine.lock().unwrap().clone();
        let mut recording = true;
        let mut buffered = f64::MAX;
        let mut error = String::new();
        let mut cams = Vec::new();
        for c in &e.cams {
            let v = c.video.lock().unwrap();
            recording &= v.running && !v.segs.is_empty();
            buffered = buffered.min(v.segs.iter().map(|s| s.end - s.start).sum());
            if !v.running && error.is_empty() {
                error = v.error.clone();
            }
            if let Some(r) = c.now.lock().unwrap().as_ref() {
                let (w, h) = display::target_size(r.display.w, r.display.h, e.cfg.resolution);
                cams.push(serde_json::json!({
                    "monitor": r.display.index, "label": r.display.label(), "name": r.display.name, "w": w, "h": h,
                    "encoder": r.encoder.label(),
                    "direct": matches!(r.feed, Feed::Desktop(_)),
                    // A protected video is on it right now, and stays black in clips.
                    "hidden": News::ago(&c.news.hidden).is_some_and(|s| s < 4.0),
                }));
            }
        }
        let limit = if e.cfg.clip_seconds == 0 { e.usual } else { e.cfg.clip_seconds as f64 };
        let mut apps: Vec<String> = e.apps.lock().unwrap().iter().filter(|a| a.gone_since.is_none()).map(|a| a.label.clone()).collect();
        apps.sort();
        apps.dedup();
        serde_json::json!({
            "recording": recording,
            "buffered": buffered.min(limit),
            "clipSeconds": e.cfg.clip_seconds,
            "fps": e.cfg.fps,
            "hotkey": self.cfg.lock().unwrap().hotkey,
            "apps": apps,
            // Nobody can record these right now, because they have a sound device to themselves.
            "alone": e.unheard(util::qpc_secs() - 4.0, f64::MAX),
            "cams": cams,
            "encoder": cams.first().map(|c| c["encoder"].clone()).unwrap_or_default(),
            "error": trouble::plain(&error),
            "detail": error,
        })
    }

    /// Save the buffer up to `until` (the clock time of the key press, usually) as new clips,
    /// one per recorded monitor: the usual length, or what was wished for. Returns their names.
    pub fn save_clip(&self, until: f64, wish: &Wish, lib: &Library) -> Result<Vec<String>> {
        let marks: Vec<Moment> = self.marks.lock().unwrap().iter().cloned().collect();
        let eng = self.engine.lock().unwrap().clone();
        eng.holding.fetch_add(1, Ordering::SeqCst);
        let result = {
            let _one = self.saving.lock().unwrap_or_else(|e| e.into_inner());
            eng.save(until, wish, &marks, lib)
        };
        eng.holding.fetch_sub(1, Ordering::SeqCst);
        result
    }

    /// Remember a moment. Clips that contain it get a mark there.
    pub fn mark(&self, m: Moment) {
        let mut l = self.marks.lock().unwrap();
        while l.len() >= 1000 {
            l.pop_front();
        }
        l.push_back(m);
    }

    /// Keep at least so many seconds of history from now on, whatever the settings say:
    /// some games only tell after the match what happened in it. 0 = as usual.
    pub fn reach(&self, secs: u32) {
        self.reach.store(secs, Ordering::SeqCst);
        self.engine.lock().unwrap().reach.store(secs, Ordering::SeqCst);
    }

    /// Is this monitor (by Windows' name for it) being recorded?
    pub fn records(&self, device: &str) -> bool {
        let e = self.engine.lock().unwrap().clone();
        e.cams.iter().any(|c| c.now.lock().unwrap().as_ref().is_some_and(|r| r.display.device == device))
    }

    /// The newest finished piece of the recording of a monitor, if it's newer than `after`:
    /// its file, and when it begins. Its first picture is always a complete one.
    pub fn newest(&self, device: &str, after: f64) -> Option<(PathBuf, f64)> {
        let e = self.engine.lock().unwrap().clone();
        let c = e.cams.iter().find(|c| c.now.lock().unwrap().as_ref().is_some_and(|r| r.display.device == device))?;
        let v = c.video.lock().unwrap();
        let s = v.segs.back()?;
        let at = s.start + v.runs.get(&s.run)?.origin()?;
        (at > after).then(|| (s.path.clone(), at))
    }

    /// Since when there's a recording. What happened before can't be clipped any more.
    pub fn since(&self) -> Option<f64> {
        let e = self.engine.lock().unwrap().clone();
        let first = e.cams.iter().filter_map(|c| {
            let v = c.video.lock().unwrap();
            let s = v.segs.front()?;
            Some(s.start + v.runs.get(&s.run)?.origin()?)
        });
        first.min_by(f64::total_cmp)
    }

    /// What the microphone heard between two moments: 48000 samples a second.
    pub fn mic(&self, from: f64, secs: f64) -> Vec<i16> {
        let e = self.engine.lock().unwrap().clone();
        e.mic.read((from.max(0.0) * 1e7) as u64, (secs * RATE as f64) as u64)
    }
}

/// Is this a test that plays a film in place of the screen? Then nothing real is recorded,
/// except for the sound, if the test wants that.
fn staged(sound: bool) -> bool {
    #[cfg(feature = "live-ui")]
    return crate::apps::stage().is_some_and(|v| v["film"].is_string() && !(sound && v["sound"] == true));
    #[cfg(not(feature = "live-ui"))]
    {
        let _ = sound;
        false
    }
}

impl Engine {
    fn start(cfg: Config, dir: PathBuf, reach: u32) -> Arc<Self> {
        let _ = std::fs::create_dir_all(&dir);
        let usual = if cfg.clip_seconds == 0 { cfg.session_hours as f64 * 3600.0 } else { cfg.clip_seconds as f64 + 15.0 };
        let stop = Arc::new(AtomicBool::new(false));
        let mic = Arc::new(AudioRing::new(&dir.join("mic.pcm"), 1, usual.max(reach as f64) as u64 + 10).expect("mic buffer"));
        if !staged(true) {
            audio::spawn_capture(mic.clone(), Source::Mic, stop.clone());
        }
        // A second monitor that isn't plugged in is left out, instead of recording the first one twice.
        let count = display::list().len().max(1) as u32;
        let mut wanted: Vec<u32> = cfg.cameras().into_iter().map(|m| if m < count { m } else { 0 }).collect();
        wanted.dedup();
        let cams = wanted.into_iter().map(Cam::new).collect();
        let e = Arc::new(Self { cfg, dir, stop, usual, reach: AtomicU32::new(reach), mic, apps: Mutex::new(Vec::new()), cams, alone: Mutex::default(), holding: AtomicU32::new(0) });
        let a = e.clone();
        if !staged(true) {
            std::thread::spawn(move || a.watch_apps());
        }
        for i in 0..e.cams.len() {
            let v = e.clone();
            std::thread::spawn(move || v.supervise(i));
        }
        let d = e.clone();
        std::thread::spawn(move || d.watch_over());
        e
    }

    /// How many seconds of history to keep right now.
    fn keep(&self) -> f64 {
        self.usual.max(self.reach.load(Ordering::SeqCst) as f64)
    }

    /// Make the sound buffers as long as the picture's.
    fn fit_rings(&self) {
        let secs = self.keep() as u64 + 10;
        let rings: Vec<Arc<AudioRing>> = self.apps.lock().unwrap().iter().map(|a| a.ring.clone()).chain([self.mic.clone()]).collect();
        for r in rings {
            if let Err(e) = r.resize(secs) {
                util::log(&format!("couldn't change how much sound is kept: {e}"));
            }
        }
    }

    fn shutdown(self: Arc<Self>) {
        self.stop.store(true, Ordering::SeqCst);
        for a in self.apps.lock().unwrap().iter() {
            a.stop.store(true, Ordering::SeqCst);
        }
        for c in &self.cams {
            if let Some(r) = c.now.lock().unwrap().as_ref() {
                r.end("");
            }
        }
        let dir = self.dir.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            while self.holding.load(Ordering::SeqCst) > 0 {
                std::thread::sleep(Duration::from_millis(200));
            }
            drop(self);
            std::thread::sleep(Duration::from_millis(500));
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    /// Look after the recordings: follow the monitors, restart what got stuck, and go back to
    /// the cheaper way once Windows leaves the screen alone.
    fn watch_over(&self) {
        #[derive(Default, Clone)]
        struct Eye {
            ffmpeg: u32,
            /// Segments when the run began, and at the last look.
            first: u64,
            beat: u64,
            /// Looks in a row without a new segment, and with another monitor or size.
            still: u32,
            odd: u32,
            /// Runs in a row that never brought a picture.
            empty: u32,
        }
        let mut watch = display::Watch::new();
        let mut eyes = vec![Eye::default(); self.cams.len()];
        let mut looks = 0u32;
        while !self.nap(2000) {
            looks += 1;
            let all = watch.poll();
            for (cam, eye) in self.cams.iter().zip(&mut eyes) {
                let beat = cam.video.lock().unwrap().beat;
                let Some((old, feed, enc, ffmpeg)) = cam.now.lock().unwrap().as_ref().map(|r| (r.display.clone(), r.feed, r.encoder, r.ffmpeg)) else { continue };
                // Only this run: by the time something was decided there may be another one.
                let with = |f: &dyn Fn(&Run)| {
                    if let Some(r) = cam.now.lock().unwrap().as_ref().filter(|r| r.ffmpeg == ffmpeg) {
                        f(r);
                    }
                };
                if eye.ffmpeg != ffmpeg {
                    *eye = Eye { ffmpeg, first: beat, beat, empty: eye.empty, ..Default::default() };
                }

                // A game may switch the resolution for a moment; only follow if it stays.
                let here = all.iter().find(|d| d.device == old.device);
                let size = |d: &Display| display::target_size(d.w, d.h, self.cfg.resolution);
                // The monitor that should be recorded was unplugged, or is back again.
                let other = self.cams.len() == 1 && all.get(cam.monitor as usize).or(all.first()).is_some_and(|d| d.device != old.device);
                eye.odd = if other || here.is_some_and(|d| size(d) != size(&old)) { eye.odd + 1 } else { 0 };
                if eye.odd == 3 || here.is_some_and(|d| d.rotated != old.rotated) {
                    with(&|r| r.hand_over());
                    continue;
                }

                // Counted in looks, not in time, so a PC that slept isn't taken for a stuck one.
                eye.still = if beat != eye.beat || cam.news.waiting.load(Ordering::Relaxed) { 0 } else { eye.still + 1 };
                eye.beat = beat;
                if beat != eye.first {
                    eye.empty = 0;
                }
                if eye.still >= if beat != eye.first { 6 } else { 10 << eye.empty.min(5) } {
                    eye.empty += (beat == eye.first) as u32;
                    with(&|r| r.end(&format!("no picture for {} seconds", eye.still * 2)));
                    continue;
                }

                let cheaper = matches!(feed, Feed::Raw { twin: true, .. }) && News::ago(&cam.news.cut).is_some() && cam.calm();
                // Is the graphics card back in business?
                let better = looks % 300 == 0 && cam.refused.load(Ordering::Relaxed) && encoder::recovered(enc);
                // Not in the middle of a game or a save: it leaves a gap of a second.
                if (cheaper || better) && self.holding.load(Ordering::SeqCst) == 0 && !util::game_in_front() {
                    cam.refused.store(false, Ordering::Relaxed);
                    with(&|r| r.hand_over());
                }
            }
        }
    }

    /// Sleep, but wake up early when recording stops. Returns whether it did.
    fn nap(&self, ms: u64) -> bool {
        for _ in 0..ms.div_ceil(100) {
            if self.stop.load(Ordering::Relaxed) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        self.stop.load(Ordering::Relaxed)
    }

    /// Give every app that plays sound its own capture, and drop ones that have
    /// been gone longer than the buffer.
    fn watch_apps(&self) {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let mut sounds = apps::Sounds::default();
        let mut made = 0u32;
        let ignored = |exe: &str| self.cfg.ignore_apps.iter().any(|i| i.eq_ignore_ascii_case(exe));
        while !self.stop.load(Ordering::Relaxed) {
            self.fit_rings();
            let found = sounds.now(ignored);
            self.note_alone(sounds.alone(ignored), util::qpc_secs());
            {
                let mut list = self.apps.lock().unwrap();
                for a in &found {
                    let capture = |ring: &Arc<AudioRing>| {
                        let stop = Arc::new(AtomicBool::new(false));
                        audio::spawn_capture(ring.clone(), Source::App(a.pid, a.label.clone()), stop.clone());
                        stop
                    };
                    match list.iter_mut().find(|t| t.pid == a.pid && t.exe == a.exe) {
                        Some(t) => {
                            // Its sound was in another program's recording for a while.
                            if t.stop.load(Ordering::SeqCst) {
                                t.stop = capture(&t.ring);
                            }
                            t.gone_since = if a.here { None } else { t.gone_since.or(Some(Instant::now())) };
                        }
                        None if !a.here => {}
                        None => {
                            made += 1;
                            let Ok(ring) = AudioRing::new(&self.dir.join(format!("app-{}-{made}.pcm", a.pid)), 2, self.keep() as u64 + 10) else { continue };
                            let ring = Arc::new(ring);
                            let stop = capture(&ring);
                            list.push(AppTrack { pid: a.pid, exe: a.exe.clone(), label: a.label.clone(), ring, stop, gone_since: None });
                        }
                    }
                }
                let now = Instant::now();
                for t in list.iter_mut() {
                    if !found.iter().any(|a| a.pid == t.pid && a.exe == t.exe) {
                        t.gone_since.get_or_insert(now);
                        t.stop.store(true, Ordering::SeqCst);
                    }
                }
                list.retain(|t| match t.gone_since {
                    Some(g) if now.duration_since(g).as_secs_f64() > self.keep() + 30.0 => {
                        t.stop.store(true, Ordering::SeqCst);
                        false
                    }
                    _ => true,
                });
            }
            self.nap(700);
        }
        for t in self.apps.lock().unwrap().iter() {
            t.stop.store(true, Ordering::SeqCst);
        }
    }

    /// Remember who has a sound device to themselves right now.
    fn note_alone(&self, who: Vec<String>, now: f64) {
        let mut l = self.alone.lock().unwrap();
        for w in who {
            match l.iter_mut().find(|(n, _, to)| *n == w && now - *to < 30.0) {
                Some((_, _, to)) => *to = now,
                None => {
                    util::log(&format!("{w} has a sound device to itself (exclusive mode), so its sound can't be recorded, and other programs can't play there"));
                    l.push((w, now, now));
                }
            }
        }
        let old = now - self.keep() - 60.0;
        l.retain(|(_, _, to)| *to > old);
    }

    /// Who had a sound device to themselves in that time?
    fn unheard(&self, from: f64, to: f64) -> Vec<String> {
        let mut l: Vec<String> = self.alone.lock().unwrap().iter().filter(|(_, a, b)| *b >= from && *a <= to).map(|(w, _, _)| w.clone()).collect();
        l.sort();
        l.dedup();
        l
    }

    /// How to record a monitor: the cheapest way that gets the picture right.
    fn choose_feed(&self, d: &Display, avoid_direct: bool) -> Feed {
        let (w, h) = display::target_size(d.w, d.h, self.cfg.resolution);
        let plain = !d.rotated && d.adapter == 0 && (w, h) == (d.w, d.h) && self.cams.len() == 1;
        if plain && !avoid_direct {
            Feed::Desktop(d.output)
        } else {
            Feed::Raw { w, h, twin: plain }
        }
    }

    /// Run one monitor's pipeline, and start it again whenever it stops.
    fn supervise(&self, i: usize) {
        let cam = &self.cams[i];
        let mut run = 0u32;
        let (mut quick_fails, mut refusals) = (0, 0);
        let mut told: Option<(Trouble, Instant)> = None;
        while !self.stop.load(Ordering::Relaxed) {
            run += 1;
            let Some(d) = display::get(cam.monitor) else {
                cam.video.lock().unwrap().error = "the monitor was unplugged".into();
                self.nap(3000);
                continue;
            };
            let feed = self.choose_feed(&d, quick_fails >= 2 || !cam.calm());
            let feed = if staged(false) { Feed::Desktop(0) } else { feed };
            let direct = matches!(feed, Feed::Desktop(_));
            // An encoder that was picked by hand but doesn't work: any other is better than none.
            let enc = encoder::resolve(if cam.refused.load(Ordering::Relaxed) { "auto" } else { &self.cfg.encoder }, &feed);
            let started = Instant::now();
            let Err(said) = self.run_once(cam, i, run, d, feed, enc) else {
                quick_fails = 0;
                continue;
            };
            if self.stop.load(Ordering::Relaxed) {
                return;
            }
            let (lived, kind) = (started.elapsed(), Trouble::of(&said));
            quick_fails = if lived < Duration::from_secs(5) { quick_fails + 1 } else { 0 };
            if told.is_none_or(|(k, at)| k != kind || at.elapsed() > Duration::from_secs(600)) {
                told = Some((kind, Instant::now()));
                util::log(&format!("recording monitor {} stopped after {:.1} s ({kind:?}): {said}", cam.monitor + 1, lived.as_secs_f32()));
            }
            if kind == Trouble::Encoder {
                refusals += 1;
                if refusals % 2 == 0 {
                    encoder::forget();
                    if !cam.refused.swap(true, Ordering::Relaxed) {
                        util::log(&format!("{} doesn't take recordings right now; trying the others", enc.label()));
                    }
                }
            } else if lived > Duration::from_secs(60) {
                refusals = 0;
            }
            // FFmpeg's grabber was cut off, so Rewind's own takes over, and at once.
            let hop = direct && kind.only_direct();
            if hop {
                let again = News::ago(&cam.news.cut).is_some() && lived < Duration::from_secs(120);
                cam.wary.store(if again { (cam.wary.load(Ordering::Relaxed) * 2).min(24) } else { 1 }, Ordering::Relaxed);
                News::note(&cam.news.cut);
                continue;
            }
            {
                let mut v = cam.video.lock().unwrap();
                v.running = false;
                v.error = said;
            }
            self.nap(if quick_fails > 3 { 5000 } else { 700 });
        }
    }

    /// One run of a monitor's pipeline, until it stops: because something went wrong, or
    /// because another one shall take over.
    fn run_once(&self, cam: &Cam, i: usize, run: u32, d: Display, feed: Feed, enc: Encoder) -> Result<(), String> {
        let dir = self.dir.join(format!("m{i}r{run}"));
        let _ = std::fs::create_dir_all(&dir);
        if self.stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let fps = self.cfg.fps;
        let (w, h) = display::target_size(d.w, d.h, self.cfg.resolution);
        let mut pipe = None;
        let mut cmd = util::ffmpeg_stdin();
        cmd.current_dir(&dir).args(["-loglevel", "warning", "-nostats"]);
        match feed {
            Feed::Desktop(_) => cmd.stdin(Stdio::null()),
            Feed::Raw { .. } => match util::big_pipe((w * h) as usize * 3) {
                Ok((r, w)) => {
                    pipe = Some(w);
                    cmd.stdin(Stdio::from(r))
                }
                Err(e) => return Err(format!("Couldn't make a pipe: {e}")),
            },
        };
        let input = enc.input_args(&feed, fps);
        #[cfg(feature = "live-ui")]
        let input = match crate::apps::stage().and_then(|v| Some(v["film"].as_str()?.to_string())) {
            Some(film) => ["-threads", "2", "-re", "-stream_loop", "-1", "-i", &film, "-an", "-vf", &format!("fps={fps},scale={w}:{h},format=yuv420p")].map(String::from).to_vec(),
            None => input,
        };
        let child = cmd
            .args(input)
            .args(enc.capture_args(&feed, self.cfg.quality, fps))
            .args(["-force_key_frames", "expr:gte(t,n_forced*1)"])
            .args(["-f", "segment", "-segment_time", "1", "-segment_format", "mpegts"])
            // Each finished segment is reported as a CSV line on stdout.
            .args(["-segment_list", "pipe:1", "-segment_list_type", "csv"])
            .arg("seg%06d.ts")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        drop(cmd); // also closes our copy of the pipe's reading end
        let mut child = match child {
            Ok(c) => c,
            Err(e) => return Err(format!("Couldn't start FFmpeg: {e}")),
        };
        util::tie_to_app(&child);
        let stop = Arc::new(AtomicBool::new(false));
        let why = Arc::new(Mutex::new(None));
        {
            let mut v = cam.video.lock().unwrap();
            v.running = true;
            v.error.clear();
            v.runs.insert(run, RunInfo { w, h, exact: None, lag: VecDeque::new() });
        }
        *cam.now.lock().unwrap() = Some(Run { display: d.clone(), feed, encoder: enc, ffmpeg: child.id(), stop: stop.clone(), why: why.clone() });
        if self.stop.load(Ordering::Relaxed) {
            util::kill(child.id()); // stopped while we were starting
        }

        std::thread::scope(|s| {
            let grab = pipe.map(|mut pipe| {
                let stop = stop.clone();
                let d = &d;
                s.spawn(move || {
                    unsafe {
                        use windows::Win32::System::Threading::*;
                        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                    }
                    let r = Grabber::open(d, w, h, Out::Nv12(enc.colors(&feed))).and_then(|mut g| {
                        g.news = cam.news.clone();
                        g.pump(fps, self.cams.len() > 1, &mut pipe, &stop, &mut |t0| {
                            if let Some(r) = cam.video.lock().unwrap().runs.get_mut(&run) {
                                r.exact = Some(t0);
                            }
                        })
                    });
                    // Closing the pipe lets FFmpeg finish the last segment and exit.
                    drop(pipe);
                    r.err().map(|e| format!("{e:#}"))
                })
            });
            let err = child.stderr.take();
            let tail = s.spawn(move || {
                let mut t = VecDeque::new();
                for line in err.into_iter().flat_map(|e| BufReader::new(e).lines().map_while(|l| l.ok())) {
                    t.push_back(line);
                    if t.len() > 6 {
                        t.pop_front();
                    }
                }
                Vec::from(t).join("\n")
            });
            if let Some(out) = child.stdout.take() {
                for line in BufReader::new(out).lines().map_while(|l| l.ok()) {
                    let heard = util::qpc_secs();
                    let Some((file, start, end)) = parse_seg(&line) else { continue };
                    self.add_segment(cam, Seg { path: dir.join(file), start, end, run }, heard);
                }
            }
            stop.store(true, Ordering::SeqCst);
            let _ = child.wait();
            *cam.now.lock().unwrap() = None;
            let tail = tail.join().unwrap_or_default();
            let grab = grab.and_then(|g| g.join().unwrap_or(Some("the screen grabber crashed".into())));
            match (why.lock().unwrap().take(), grab) {
                (Some(w), _) if w.is_empty() => Ok(()),
                (Some(w), _) => Err(w),
                // Our end of the pipe only broke because FFmpeg gave up, and that says why.
                (_, Some(e)) if e.starts_with("the encoder stopped") && !tail.is_empty() => Err(tail),
                (_, Some(e)) => Err(e),
                _ if tail.is_empty() => Err("FFmpeg stopped".into()),
                _ => Err(tail),
            }
        })
    }

    fn add_segment(&self, cam: &Cam, seg: Seg, heard: f64) {
        let mut v = cam.video.lock().unwrap();
        let run = seg.run;
        if let Some(r) = v.runs.get_mut(&run) {
            r.lag.push_back(heard - seg.end);
            if r.lag.len() > 30 {
                r.lag.pop_front();
            }
        }
        v.segs.push_back(seg);
        v.beat += 1;
        if self.holding.load(Ordering::SeqCst) > 0 {
            return;
        }
        // Drop history older than the buffer.
        let (mut total, keep) = (v.segs.iter().map(|s| s.end - s.start).sum::<f64>(), self.keep());
        while total > keep {
            let Some(old) = v.segs.pop_front() else { break };
            total -= old.end - old.start;
            let _ = std::fs::remove_file(&old.path);
        }
        let live: std::collections::HashSet<u32> = v.segs.iter().map(|s| s.run).collect();
        v.runs.retain(|r, _| live.contains(r) || *r == run);
    }

    /// The stretch of one monitor's recording that ends at the key press.
    fn take(&self, cam: usize, from: f64, pressed: f64) -> Option<Take> {
        // Wait for the segment containing the key press to be finished (≤ ~1s).
        let deadline = Instant::now() + Duration::from_secs(3);
        let (segs, runs) = loop {
            let (segs, runs) = {
                let v = self.cams[cam].video.lock().unwrap();
                (v.segs.clone(), v.runs.clone())
            };
            let covered = segs.back().and_then(|s| Some(s.end + runs.get(&s.run)?.origin()? >= pressed)).unwrap_or(false);
            if covered || Instant::now() > deadline {
                break (segs, runs);
            }
            std::thread::sleep(Duration::from_millis(30));
        };
        let mut t = Take { cam, groups: Vec::new(), runs };
        for s in segs {
            let Some(o) = t.runs.get(&s.run).and_then(|r| r.origin()) else { continue };
            if s.end + o <= from + 0.05 || s.start + o >= pressed {
                continue;
            }
            // Consecutive segments of the same run form one continuous piece.
            match t.groups.last_mut() {
                Some(g) if g[0].run == s.run => g.push(s),
                _ => t.groups.push(vec![s]),
            }
        }
        (!t.groups.is_empty()).then_some(t)
    }

    fn save(&self, pressed: f64, wish: &Wish, marks: &[Moment], lib: &Library) -> Result<Vec<String>> {
        let from = wish.from.unwrap_or(if self.cfg.clip_seconds == 0 { f64::MIN } else { pressed - self.cfg.clip_seconds as f64 });
        let mut takes: Vec<Take> = (0..self.cams.len()).filter_map(|c| self.take(c, from, pressed)).collect();
        if takes.is_empty() {
            let why = self.cams.iter().map(|c| c.video.lock().unwrap().error.clone()).find(|e| !e.is_empty());
            bail!("nothing recorded yet{}", why.map(|w| format!(". {}", trouble::plain(&w))).unwrap_or_default());
        }
        if takes.len() > 1 {
            // Both clips show the same time: from when both had a picture, to the same end.
            let start = takes.iter().map(|t| t.starts()).fold(f64::MIN, f64::max);
            let end = takes.iter().map(|t| t.ends()).fold(f64::MAX, f64::min);
            if end - start >= 1.0 {
                for t in &mut takes {
                    let runs = t.runs.clone();
                    let mid = |s: &Seg| (s.start + s.end) / 2.0 + runs[&s.run].origin().unwrap_or(0.0);
                    for g in &mut t.groups {
                        g.retain(|s| mid(s) > start && mid(s) < end);
                    }
                    t.groups.retain(|g| !g.is_empty());
                }
                takes.retain(|t| !t.groups.is_empty());
            }
        }

        // Tracks: microphone + one per app (all instances of the same app merged).
        let mut by_exe: Vec<(String, String, Vec<Arc<AudioRing>>)> = Vec::new();
        for t in self.apps.lock().unwrap().iter() {
            match by_exe.iter_mut().find(|(e, _, _)| *e == t.exe) {
                Some((_, _, rings)) => rings.push(t.ring.clone()),
                None => by_exe.push((t.exe.clone(), t.label.clone(), vec![t.ring.clone()])),
            }
        }
        let monitors: Vec<u32> = takes.iter().map(|t| self.cams[t.cam].monitor + 1).collect();
        let names = lib.new_clip_names(if self.cams.len() > 1 { &monitors } else { &[] }, wish.name.as_deref());
        let session = if names.len() > 1 { format!("s{}", util::now_ms()) } else { String::new() };
        let mut saved = Vec::new();
        let mut failed = None;
        for (k, (t, name)) in takes.iter().zip(&names).enumerate() {
            let hidden = self.hid_something(t);
            let tmp = self.dir.join(format!("save-{}", util::qpc_hns()));
            std::fs::create_dir_all(&tmp)?;
            let r = self.save_take(t, &by_exe, wish.game.as_ref().map(|g| g.game.as_str()), &tmp, &lib.clips.join(name));
            let _ = std::fs::remove_dir_all(&tmp);
            match r {
                Ok((duration, tracks, info)) => {
                    lib.register(NewClip {
                        name,
                        duration,
                        tracks,
                        game: wish.game.clone(),
                        marks: marks.iter().filter_map(|m| Some(Mark { at: (t.place(m.at)? * 10.0).round() / 10.0, text: m.text.clone(), kind: m.kind.clone() })).collect(),
                        auto: wish.auto,
                        session: session.clone(),
                        monitor: if self.cams.len() > 1 { monitors[k] } else { 0 },
                        width: info.w,
                        height: info.h,
                        fps: self.cfg.fps,
                        hidden: hidden.join().unwrap_or(false),
                        unheard: self.unheard(t.starts(), t.ends()),
                    });
                    saved.push(name.clone());
                }
                Err(e) => failed = Some(e),
            }
        }
        match failed {
            Some(e) if saved.is_empty() => Err(e),
            _ => Ok(saved),
        }
    }

    /// Did Windows black out a protected video in this clip? Rewind's own grabber notices it.
    /// FFmpeg's doesn't tell, so then a quick look has to do, while the clip is being saved.
    fn hid_something(&self, t: &Take) -> std::thread::JoinHandle<bool> {
        let cam = &self.cams[t.cam];
        let seen = cam.news.hidden.load(Ordering::Relaxed) as f64 / 1e7 >= t.starts();
        let look = cam.now.lock().unwrap().as_ref().filter(|r| !seen && matches!(r.feed, Feed::Desktop(_))).map(|r| r.display.clone());
        std::thread::spawn(move || seen || look.is_some_and(|d| grab::hides_something(&d)))
    }

    /// Write one monitor's clip file.
    fn save_take(&self, take: &Take, by_exe: &[(String, String, Vec<Arc<AudioRing>>)], game: Option<&str>, tmp: &Path, out: &Path) -> Result<(f64, Vec<TrackInfo>, RunInfo)> {
        let groups = &take.groups;
        // 1. Write every track's audio for every piece; find which apps actually made sound.
        let mut app_peak = vec![0i32; by_exe.len()];
        let mut spans = Vec::new();
        for (gi, g) in groups.iter().enumerate() {
            let v_start = g[0].start + take.at(&g[0]);
            let dur = g.last().unwrap().end - g[0].start;
            let frames = (dur * RATE as f64).round() as u64;
            let start_hns = (v_start * 1e7) as u64;
            audio::write_range(&tmp.join(format!("g{gi}-mic.pcm")), &[self.mic.clone()], start_hns, frames, 1)?;
            for (ai, (_, _, rings)) in by_exe.iter().enumerate() {
                let p = audio::write_range(&tmp.join(format!("g{gi}-app{ai}.pcm")), rings, start_hns, frames, 2)?;
                app_peak[ai] = app_peak[ai].max(p);
            }
            spans.push((start_hns, frames, dur));
        }
        let used: Vec<usize> = (0..by_exe.len()).filter(|&i| app_peak[i] > 40).collect();
        // "PC audio" = all the apps mixed: plays in any player, and is what gets shared.
        for (gi, (start_hns, frames, _)) in spans.iter().enumerate() {
            let rings: Vec<Arc<AudioRing>> = used.iter().flat_map(|&i| by_exe[i].2.clone()).collect();
            audio::write_range(&tmp.join(format!("g{gi}-pc.pcm")), &rings, *start_hns, *frames, 2)?;
        }
        let mut tracks = vec![TrackInfo { id: "pc".into(), label: "PC audio".into() }, TrackInfo { id: "mic".into(), label: "Microphone".into() }];
        let mut files = vec![("pc".to_string(), 2u16), ("mic".to_string(), 1u16)];
        for &i in &used {
            tracks.push(TrackInfo { id: format!("app:{}", by_exe[i].0), label: by_exe[i].1.clone() });
            files.push((format!("app{i}"), 2));
        }

        // 2. Mux each piece: video stream-copied straight from the segments. The file gets
        // its final name only when it's complete.
        let part = out.with_extension("saving");
        let kinds: Vec<&RunInfo> = groups.iter().map(|g| &take.runs[&g[0].run]).collect();
        let info = (*kinds.last().unwrap()).clone();
        let total: f64 = spans.iter().map(|s| s.2).sum();
        let mut pieces = Vec::new();
        for (gi, g) in groups.iter().enumerate() {
            let piece = if groups.len() == 1 { part.clone() } else { tmp.join(format!("piece{gi}.mp4")) };
            let mut c = util::ffmpeg_stdin();
            c.args(["-loglevel", "error", "-y", "-f", "mpegts", "-i", "pipe:0"]);
            for (f, ch) in &files {
                c.args(["-f", "s16le", "-ar", "48000", "-ac", &ch.to_string(), "-i"]).arg(tmp.join(format!("g{gi}-{f}.pcm")));
            }
            c.args(["-map", "0:v:0"]);
            for i in 0..files.len() {
                c.args(["-map", &format!("{}:a:0", i + 1)]);
            }
            c.args(["-c:v", "copy", "-c:a", "aac", "-b:a", "192k"]);
            for (i, t) in tracks.iter().enumerate() {
                // MP4 keeps track names in the handler name; other formats use the title.
                c.arg(format!("-metadata:s:a:{i}")).arg(format!("title={}", t.label));
                c.arg(format!("-metadata:s:a:{i}")).arg(format!("handler_name={}", t.label));
                c.arg(format!("-disposition:a:{i}")).arg(if i == 0 { "default" } else { "0" });
            }
            let dur = spans[gi].2;
            c.args(game_note(game));
            c.args(["-t", &format!("{dur:.3}"), "-movflags", "+faststart", "-f", "mp4"]).arg(&piece);
            c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
            let mut child = c.spawn()?;
            let mut stdin = child.stdin.take().unwrap();
            let paths: Vec<PathBuf> = g.iter().map(|s| s.path.clone()).collect();
            let feeder = std::thread::spawn(move || -> std::io::Result<()> {
                let mut buf = vec![0u8; 1 << 20];
                for p in paths {
                    let mut f = std::fs::File::open(&p)?;
                    loop {
                        let n = f.read(&mut buf)?;
                        if n == 0 {
                            break;
                        }
                        stdin.write_all(&buf[..n])?;
                    }
                }
                Ok(())
            });
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                let _ = e.read_to_string(&mut err);
            }
            let st = child.wait()?;
            let fed = feeder.join().map_err(|_| anyhow!("copy thread crashed"))?;
            if !st.success() || fed.is_err() {
                let _ = std::fs::remove_file(&piece);
                bail!("saving failed: {}", err.lines().last().unwrap_or("video segments were missing"));
            }
            pieces.push(piece);
        }
        if pieces.len() > 1 {
            // Without encoding again, if all pieces have exactly the same kind of picture.
            let first = picture_format(&pieces[0]);
            let same = first.is_some() && pieces.iter().all(|p| picture_format(p) == first);
            let o = if same { self.join_same(&pieces, game, tmp, &part) } else { self.join_mixed(&pieces, &kinds, tracks.len(), game, &part) }?;
            if !o.status.success() {
                let _ = std::fs::remove_file(&part);
                bail!("joining failed: {}", String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or(""));
            }
        }
        std::fs::rename(&part, out)?;
        Ok((total, tracks, info))
    }

    fn join_same(&self, pieces: &[PathBuf], game: Option<&str>, tmp: &Path, out: &Path) -> Result<std::process::Output> {
        let list: String = pieces.iter().map(|p| format!("file '{}'\n", p.to_string_lossy().replace('\'', "'\\''"))).collect();
        let lp = tmp.join("pieces.txt");
        std::fs::write(&lp, list)?;
        Ok(util::ffmpeg()
            .args(["-loglevel", "error", "-y", "-f", "concat", "-safe", "0", "-i"])
            .arg(&lp)
            .args(["-map", "0", "-c", "copy"])
            .args(game_note(game))
            .args(["-movflags", "+faststart", "-f", "mp4"])
            .arg(out)
            .output()?)
    }

    /// The recording changed in the middle of the clip (another resolution): fit every
    /// piece to the last one's shape. This one has to re-encode.
    fn join_mixed(&self, pieces: &[PathBuf], kinds: &[&RunInfo], tracks: usize, game: Option<&str>, out: &Path) -> Result<std::process::Output> {
        let last = kinds.last().unwrap();
        let mut c = util::ffmpeg();
        c.args(["-loglevel", "error", "-y"]);
        for p in pieces {
            c.arg("-i").arg(p);
        }
        let mut f = String::new();
        for i in 0..kinds.len() {
            f += &format!(
                "[{i}:v:0]scale={w}:{h}:force_original_aspect_ratio=decrease:out_color_matrix=bt709:out_range=tv,pad={w}:{h}:-1:-1,setsar=1,fps={},format=yuv420p[v{i}];",
                self.cfg.fps,
                w = last.w,
                h = last.h
            );
        }
        for i in 0..pieces.len() {
            f += &format!("[v{i}]");
            for t in 0..tracks {
                f += &format!("[{i}:a:{t}]");
            }
        }
        f += &format!("concat=n={}:v=1:a={tracks}[v]", pieces.len());
        for t in 0..tracks {
            f += &format!("[a{t}]");
        }
        let enc = encoder::for_export(&self.cfg.encoder);
        c.args(["-filter_complex", &f, "-map", "[v]"]);
        for t in 0..tracks {
            c.args(["-map", &format!("[a{t}]")]);
        }
        c.args(enc.export_args(None)).args(crate::render::SDR_TAGS).args(game_note(game));
        Ok(c.args(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", "-f", "mp4"]).arg(out).output()?)
    }
}

/// What an MP4 file says about its H.264 picture (size, colors, coding), as it's written there.
fn picture_format(p: &Path) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    std::fs::File::open(p).ok()?.take(1 << 20).read_to_end(&mut head).ok()?;
    let at = head.windows(4).position(|w| w == b"avcC")?;
    let size = u32::from_be_bytes(head.get(at.checked_sub(4)?..at)?.try_into().ok()?) as usize;
    head.get(at + 4..at - 4 + size).map(|b| b.to_vec())
}

/// "seg000012.ts,12.000000,13.000000"
fn parse_seg(l: &str) -> Option<(String, f64, f64)> {
    let mut p = l.trim().split(',');
    let file = p.next()?.trim_matches('"').to_string();
    let start = p.next()?.parse().ok()?;
    let end = p.next()?.parse().ok()?;
    Some((file, start, end))
}
