//! Instant-replay recorder.
//!
//! Video: FFmpeg grabs the screen with Desktop Duplication (frames stay on the GPU)
//! and encodes on the GPU (NVIDIA, AMD or Intel; the CPU as a last resort) into
//! 1-second MPEG-TS segments on disk. Rewind deletes
//! segments older than the buffer (2 minutes, or hours in full-session mode).
//! Audio: every app that plays sound gets its own disk-backed ring, plus the mic.
//! Saving stitches the segments together (no re-encode) and adds the audio tracks,
//! lined up on the shared performance-counter clock.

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
use crate::library::{Library, TrackInfo};
use crate::util;

pub struct Recorder {
    root: PathBuf,
    cfg: Mutex<Config>,
    engine: Mutex<Arc<Engine>>,
    saving: AtomicBool,
    counter: AtomicU32,
}

struct Engine {
    cfg: Config,
    dir: PathBuf,
    stop: Arc<AtomicBool>,
    /// How many seconds of history to keep.
    keep: f64,
    mic: Arc<AudioRing>,
    apps: Mutex<Vec<AppTrack>>,
    video: Mutex<VState>,
    ffmpeg_pid: Mutex<Option<u32>>,
    encoder: Mutex<Option<crate::encoder::Encoder>>,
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
    /// Per FFmpeg run: (clock time we heard a segment finish) - (its end in the stream).
    /// The smallest is the best estimate of the clock time of that run's stream time 0.
    lag: HashMap<u32, VecDeque<f64>>,
    running: bool,
    error: String,
}

impl VState {
    fn origin(&self, run: u32) -> Option<f64> {
        self.lag.get(&run)?.iter().copied().reduce(f64::min)
    }
}

#[derive(Clone)]
struct Seg {
    path: PathBuf,
    start: f64,
    end: f64,
    run: u32,
}

impl Recorder {
    pub fn start(cfg: Config, data: &Path) -> Arc<Self> {
        let root = data.join("buffer");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::create_dir_all(&root);
        let engine = Engine::start(cfg.clone(), root.join("e1"));
        Arc::new(Self { root, cfg: Mutex::new(cfg), engine: Mutex::new(engine), saving: AtomicBool::new(false), counter: AtomicU32::new(1) })
    }

    /// Apply new settings; restarts recording only if a recording setting changed.
    pub fn apply(&self, cfg: Config) -> Result<bool> {
        let restart = self.cfg.lock().unwrap().recording_key() != cfg.recording_key();
        if restart && self.saving.load(Ordering::SeqCst) {
            bail!("a clip is being saved, try again in a moment");
        }
        *self.cfg.lock().unwrap() = cfg.clone();
        if restart {
            let n = self.counter.fetch_add(1, Ordering::SeqCst) + 1;
            let new = Engine::start(cfg, self.root.join(format!("e{n}")));
            let old = std::mem::replace(&mut *self.engine.lock().unwrap(), new);
            old.shutdown();
        }
        Ok(restart)
    }

    pub fn status(&self) -> serde_json::Value {
        let e = self.engine.lock().unwrap().clone();
        let v = e.video.lock().unwrap();
        let total: f64 = v.segs.iter().map(|s| s.end - s.start).sum();
        let limit = if e.cfg.clip_seconds == 0 { e.keep } else { e.cfg.clip_seconds as f64 };
        let apps: Vec<String> = {
            let mut l: Vec<String> = e.apps.lock().unwrap().iter().filter(|a| a.gone_since.is_none()).map(|a| a.label.clone()).collect();
            l.sort();
            l.dedup();
            l
        };
        serde_json::json!({
            "recording": v.running && !v.segs.is_empty(),
            "buffered": total.min(limit),
            "clipSeconds": e.cfg.clip_seconds,
            "hotkey": self.cfg.lock().unwrap().hotkey,
            "apps": apps,
            "encoder": e.encoder.lock().unwrap().map(|x| x.label()).unwrap_or(""),
            "error": if v.running { "" } else { v.error.as_str() },
        })
    }

    /// Save the buffer as a new clip. Returns the clip's file name.
    pub fn save_clip(&self, lib: &Library) -> Result<String> {
        if self.saving.swap(true, Ordering::SeqCst) {
            bail!("already saving a clip");
        }
        struct Reset<'a>(&'a AtomicBool);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _reset = Reset(&self.saving);
        let pressed = util::qpc_secs();
        let game = apps::foreground_app();
        let eng = self.engine.lock().unwrap().clone();
        eng.save(pressed, game, lib)
    }
}

impl Engine {
    fn start(cfg: Config, dir: PathBuf) -> Arc<Self> {
        let _ = std::fs::create_dir_all(&dir);
        let keep = if cfg.clip_seconds == 0 { cfg.session_hours as f64 * 3600.0 } else { cfg.clip_seconds as f64 + 15.0 };
        let ring_secs = keep as u64 + 10;
        let stop = Arc::new(AtomicBool::new(false));
        let mic = Arc::new(AudioRing::new(&dir.join("mic.pcm"), 1, ring_secs).expect("mic buffer"));
        audio::spawn_capture(mic.clone(), Source::Mic, stop.clone());
        let e = Arc::new(Self {
            cfg,
            dir,
            stop,
            keep,
            mic,
            apps: Mutex::new(Vec::new()),
            video: Mutex::new(VState::default()),
            ffmpeg_pid: Mutex::new(None),
            encoder: Mutex::new(None),
        });
        let a = e.clone();
        std::thread::spawn(move || a.watch_apps(ring_secs));
        let v = e.clone();
        std::thread::spawn(move || v.supervise());
        e
    }

    fn shutdown(self: Arc<Self>) {
        self.stop.store(true, Ordering::SeqCst);
        for a in self.apps.lock().unwrap().iter() {
            a.stop.store(true, Ordering::SeqCst);
        }
        if let Some(pid) = *self.ffmpeg_pid.lock().unwrap() {
            util::kill(pid);
        }
        let dir = self.dir.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            drop(self);
            std::thread::sleep(Duration::from_millis(500));
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    /// Give every app that plays sound its own capture, and drop ones that have
    /// been gone longer than the buffer.
    fn watch_apps(&self, ring_secs: u64) {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let own = std::process::id();
        while !self.stop.load(Ordering::Relaxed) {
            let found: Vec<apps::AudioApp> =
                apps::audio_apps(own).into_iter().filter(|a| !self.cfg.ignore_apps.iter().any(|i| i.eq_ignore_ascii_case(&a.exe))).collect();
            {
                let mut list = self.apps.lock().unwrap();
                for a in &found {
                    if let Some(t) = list.iter_mut().find(|t| t.pid == a.pid) {
                        t.gone_since = None;
                        continue;
                    }
                    let path = self.dir.join(format!("app-{}.pcm", a.pid));
                    let Ok(ring) = AudioRing::new(&path, 2, ring_secs) else { continue };
                    let ring = Arc::new(ring);
                    let stop = Arc::new(AtomicBool::new(false));
                    audio::spawn_capture(ring.clone(), Source::App(a.pid), stop.clone());
                    list.push(AppTrack { pid: a.pid, exe: a.exe.clone(), label: a.label.clone(), ring, stop, gone_since: None });
                }
                let now = Instant::now();
                for t in list.iter_mut() {
                    if t.gone_since.is_none() && !found.iter().any(|a| a.pid == t.pid) {
                        t.gone_since = Some(now);
                    }
                }
                list.retain(|t| match t.gone_since {
                    Some(g) if now.duration_since(g).as_secs_f64() > self.keep + 30.0 => {
                        t.stop.store(true, Ordering::SeqCst);
                        false
                    }
                    _ => true,
                });
            }
            for _ in 0..7 {
                if self.stop.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        for t in self.apps.lock().unwrap().iter() {
            t.stop.store(true, Ordering::SeqCst);
        }
    }

    /// Run FFmpeg, restarting it if it stops (e.g. a resolution change).
    fn supervise(&self) {
        let mut run = 0u32;
        while !self.stop.load(Ordering::Relaxed) {
            run += 1;
            let dir = self.dir.join(format!("r{run}"));
            let _ = std::fs::create_dir_all(&dir);
            let enc = crate::encoder::resolve(&self.cfg.encoder, self.cfg.monitor);
            *self.encoder.lock().unwrap() = Some(enc);
            if self.stop.load(Ordering::Relaxed) {
                break;
            }
            let mut cmd = util::ffmpeg();
            cmd.current_dir(&dir)
                .args(["-loglevel", "warning", "-nostats"])
                .args(["-f", "lavfi", "-i"])
                .arg(format!("ddagrab=output_idx={}:framerate={}:draw_mouse=1", self.cfg.monitor, self.cfg.fps));
            if let Some(f) = enc.capture_filter() {
                cmd.args(["-vf", f]);
            }
            let child = cmd
                .args(enc.capture_args(self.cfg.quality, self.cfg.fps))
                .args(["-force_key_frames", "expr:gte(t,n_forced*1)"])
                .args(["-f", "segment", "-segment_time", "1", "-segment_format", "mpegts"])
                // Each finished segment is reported as a CSV line on stdout.
                .args(["-segment_list", "pipe:1", "-segment_list_type", "csv"])
                .arg("seg%06d.ts")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn();
            let mut child = match child {
                Ok(c) => c,
                Err(e) => {
                    self.video.lock().unwrap().error = format!("Couldn't start FFmpeg: {e}");
                    std::thread::sleep(Duration::from_secs(5));
                    continue;
                }
            };
            util::tie_to_app(&child);
            *self.ffmpeg_pid.lock().unwrap() = Some(child.id());
            {
                let mut v = self.video.lock().unwrap();
                v.running = true;
                v.error.clear();
            }
            let tail = Arc::new(Mutex::new(Vec::<String>::new()));
            let err_thread = child.stderr.take().map(|err| {
                let tail = tail.clone();
                std::thread::spawn(move || {
                    for line in BufReader::new(err).lines().map_while(|l| l.ok()) {
                        let mut t = tail.lock().unwrap();
                        t.push(line);
                        if t.len() > 6 {
                            t.remove(0);
                        }
                    }
                })
            });
            if let Some(out) = child.stdout.take() {
                for line in BufReader::new(out).lines().map_while(|l| l.ok()) {
                    let heard = util::qpc_secs();
                    let Some((file, start, end)) = parse_seg(&line) else { continue };
                    let mut v = self.video.lock().unwrap();
                    let lag = v.lag.entry(run).or_default();
                    lag.push_back(heard - end);
                    if lag.len() > 30 {
                        lag.pop_front();
                    }
                    v.segs.push_back(Seg { path: dir.join(file), start, end, run });
                    // Drop history older than the buffer.
                    let mut total: f64 = v.segs.iter().map(|s| s.end - s.start).sum();
                    while total > self.keep {
                        let Some(old) = v.segs.pop_front() else { break };
                        total -= old.end - old.start;
                        let _ = std::fs::remove_file(&old.path);
                    }
                    let live: std::collections::HashSet<u32> = v.segs.iter().map(|s| s.run).collect();
                    v.lag.retain(|r, _| live.contains(r) || *r == run);
                }
            }
            let _ = child.wait();
            *self.ffmpeg_pid.lock().unwrap() = None;
            if let Some(t) = err_thread {
                let _ = t.join();
            }
            let tail = tail.lock().unwrap().join("\n");
            {
                let mut v = self.video.lock().unwrap();
                v.running = false;
                v.error = if tail.is_empty() { "FFmpeg stopped".into() } else { tail };
            }
            for _ in 0..20 {
                if self.stop.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    fn save(&self, pressed: f64, game: Option<(String, String)>, lib: &Library) -> Result<String> {
        // Wait for the segment containing the key press to be finished (≤ ~1s).
        let deadline = Instant::now() + Duration::from_secs(3);
        let (segs, origins) = loop {
            let (segs, origins) = {
                let v = self.video.lock().unwrap();
                let origins: HashMap<u32, f64> = v.lag.keys().filter_map(|r| Some((*r, v.origin(*r)?))).collect();
                (v.segs.clone(), origins)
            };
            let covered = segs.back().and_then(|s| Some(s.end + origins.get(&s.run)? >= pressed)).unwrap_or(false);
            if covered || Instant::now() > deadline {
                break (segs, origins);
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let from = if self.cfg.clip_seconds == 0 { f64::MIN } else { pressed - self.cfg.clip_seconds as f64 };
        let chosen: Vec<Seg> = segs
            .into_iter()
            .filter(|s| origins.get(&s.run).map(|o| s.end + o > from + 0.05 && s.start + o < pressed + 1.5).unwrap_or(false))
            .collect();
        if chosen.is_empty() {
            bail!("nothing recorded yet");
        }
        // Consecutive segments of the same FFmpeg run form one continuous piece.
        let mut groups: Vec<Vec<Seg>> = Vec::new();
        for s in chosen {
            match groups.last_mut() {
                Some(g) if g[0].run == s.run => g.push(s),
                _ => groups.push(vec![s]),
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
        let tmp = self.dir.join(format!("save-{}", util::qpc_hns()));
        std::fs::create_dir_all(&tmp)?;
        let result = self.save_groups(&groups, &origins, &by_exe, &tmp, lib, game);
        let _ = std::fs::remove_dir_all(&tmp);
        result
    }

    fn save_groups(
        &self,
        groups: &[Vec<Seg>],
        origins: &HashMap<u32, f64>,
        by_exe: &[(String, String, Vec<Arc<AudioRing>>)],
        tmp: &Path,
        lib: &Library,
        game: Option<(String, String)>,
    ) -> Result<String> {
        // 1. Write every track's audio for every piece; find which apps actually made sound.
        let mut app_peak = vec![0i32; by_exe.len()];
        let mut spans = Vec::new();
        for (gi, g) in groups.iter().enumerate() {
            let o = origins[&g[0].run];
            let v_start = g[0].start + o;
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

        // 2. Mux each piece: video stream-copied straight from the segments.
        let name = lib.new_clip_name(game.as_ref().map(|g| g.1.as_str()));
        let out = lib.clips.join(&name);
        let total: f64 = spans.iter().map(|s| s.2).sum();
        let mut pieces = Vec::new();
        for (gi, g) in groups.iter().enumerate() {
            let piece = if groups.len() == 1 { out.clone() } else { tmp.join(format!("piece{gi}.mp4")) };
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
            c.args(["-t", &format!("{dur:.3}"), "-movflags", "+faststart"]).arg(&piece);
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
            let list: String = pieces.iter().map(|p| format!("file '{}'\n", p.to_string_lossy().replace('\'', "'\\''"))).collect();
            let lp = tmp.join("pieces.txt");
            std::fs::write(&lp, list)?;
            let o = util::ffmpeg()
                .args(["-loglevel", "error", "-y", "-f", "concat", "-safe", "0", "-i"])
                .arg(&lp)
                .args(["-map", "0", "-c", "copy", "-movflags", "+faststart"])
                .arg(&out)
                .output()?;
            if !o.status.success() {
                let _ = std::fs::remove_file(&out);
                bail!("joining failed: {}", String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or(""));
            }
        }
        lib.register(&name, total, tracks, game);
        lib.make_thumb(&name);
        Ok(name)
    }
}

/// "seg000012.ts,12.000000,13.000000"
fn parse_seg(l: &str) -> Option<(String, f64, f64)> {
    let mut p = l.trim().split(',');
    let file = p.next()?.trim_matches('"').to_string();
    let start = p.next()?.parse().ok()?;
    let end = p.next()?.parse().ok()?;
    Some((file, start, end))
}
