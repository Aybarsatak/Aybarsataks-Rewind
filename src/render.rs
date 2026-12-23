//! Turn an editor project into a finished MP4 (one mixed audio track, which is what
//! upload sites play), encoded on the GPU (or the CPU as a last resort).

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::encoder::Encoder;
use crate::library::{probe, Library, Meta, Probe};
use crate::util;

/// Lets a running job be stopped at once, including the programs it started.
#[derive(Default)]
pub struct Cancel {
    flag: AtomicBool,
    children: Mutex<Vec<u32>>,
}

impl Cancel {
    pub fn cancel(&self) {
        let c = self.children.lock().unwrap();
        self.flag.store(true, Ordering::SeqCst);
        for pid in c.iter() {
            util::kill(*pid);
        }
    }

    pub fn is_set(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    pub fn check(&self) -> Result<()> {
        if self.is_set() {
            bail!("cancelled");
        }
        Ok(())
    }

    fn watch(&self, pid: u32) {
        let mut c = self.children.lock().unwrap();
        c.push(pid);
        if self.is_set() {
            util::kill(pid);
        }
    }

    fn unwatch(&self, pid: u32) {
        self.children.lock().unwrap().retain(|p| *p != pid);
    }
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Project {
    /// "auto" (the first item's shape), "16:9", "9:16", "1:1" or "4:3".
    pub aspect: String,
    /// The main track: clips and videos, one after the other.
    pub items: Vec<Item>,
    /// Volume per audio track id of the recorded clips (1 = 100%).
    pub volumes: HashMap<String, f64>,
    pub overlays: Vec<Overlay>,
    pub sounds: Vec<Sound>,
    pub fade_in: f64,
    pub fade_out: f64,
}

/// A stretch of a clip (or imported video or picture) on the main track.
#[derive(Deserialize, Default, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct Item {
    /// "clip" (from the library, by `name`) or "asset" (imported, by `asset`).
    pub kind: String,
    pub name: String,
    pub asset: String,
    #[serde(rename = "in")]
    pub from: f64,
    #[serde(rename = "out")]
    pub to: f64,
    pub speed: Option<f64>,
    pub volume: Option<f64>,
    pub muted: bool,
    /// "fit" (black bars) or "fill" (cropped) when its shape differs from the project's.
    pub fit: String,
}

impl Item {
    fn speed(&self) -> f64 {
        self.speed.unwrap_or(1.0).clamp(0.25, 4.0)
    }
    /// Length on the timeline.
    fn len(&self) -> f64 {
        (self.to - self.from) / self.speed()
    }
}

/// A picture, GIF, video or rendered text on top. Position and size are fractions of
/// the frame; times are on the edited timeline.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Overlay {
    pub asset: String,
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub start: f64,
    pub end: f64,
    /// Videos: where in the file to start.
    pub offset: f64,
    pub volume: Option<f64>,
    pub muted: bool,
    pub opacity: Option<f64>,
    pub hidden: bool,
}

/// An added sound placed at `at` seconds on the edited timeline.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Sound {
    pub asset: String,
    pub at: f64,
    /// Where in the sound file to start.
    pub offset: f64,
    pub duration: f64,
    pub volume: Option<f64>,
    pub muted: bool,
    pub fade_in: f64,
    pub fade_out: f64,
}

/// Says "these are ordinary SDR colors" in the file, so every player agrees.
pub const SDR_TAGS: &[&str] = &["-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"];

/// Makes a sound track stereo. Left alone, FFmpeg makes a mono one (the microphone) 3 dB quieter
/// on the way, so it would sound different from the preview.
fn stereo(info: &Probe, track: usize) -> &'static str {
    if info.mono.get(track) == Some(&true) { "pan=stereo|c0=c0|c1=c0" } else { "aformat=channel_layouts=stereo" }
}

/// HDR -> normal colors, for HDR videos people import: white stays white, brighter parts
/// roll off.
pub const TONE_MAP: &str = "zscale=transfer=linear:npl=203,format=gbrpf32le,zscale=primaries=bt709,tonemap=tonemap=mobius:param=0.85:desat=0:peak=4.93,zscale=transfer=iec61966-2-1:matrix=bt709:range=tv:dither=ordered,format=yuv420p";

fn atempo(speed: f64) -> String {
    let mut s = speed;
    let mut v = Vec::new();
    while s < 0.5 {
        v.push("atempo=0.5".to_string());
        s /= 0.5;
    }
    v.push(format!("atempo={s:.4}"));
    v.join(",")
}

/// The project a clip is exported with: its saved edit, or just the whole clip.
pub fn clip_project(lib: &Library, name: &str) -> Result<Value> {
    lib.clip_path(name)?;
    let m = lib.meta(name);
    Ok(m.edit.unwrap_or_else(|| json!({ "v": 3, "items": [{ "kind": "clip", "name": name, "in": 0.0, "out": m.duration }] })))
}

struct Media {
    path: PathBuf,
    info: Probe,
    meta: Option<Meta>,
    still: bool,
}

fn open_media(lib: &Library, it: &Item) -> Result<Media> {
    if it.kind == "asset" {
        let path = asset(lib, &it.asset).with_context(|| format!("\"{}\" is missing", it.name))?;
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let still = crate::library::IMAGE_EXTS.contains(&ext.as_str());
        Ok(Media { info: probe(&path), path, meta: None, still })
    } else {
        let path = lib.clip_path(&it.name)?;
        Ok(Media { info: probe(&path), path, meta: Some(lib.meta(&it.name)), still: false })
    }
}

fn asset(lib: &Library, id: &str) -> Option<PathBuf> {
    (util::safe_name(id) && lib.assets.join(id).exists()).then(|| lib.assets.join(id))
}

/// Which recorded tracks make up the mix: per-app tracks + mic when there are any,
/// otherwise the combined PC track + mic.
fn mix_of(meta: &Meta, info: &Probe, volumes: &HashMap<String, f64>) -> Vec<(usize, f64)> {
    let has_apps = meta.tracks.iter().any(|t| t.id.starts_with("app:"));
    meta.tracks
        .iter()
        .enumerate()
        .filter(|(i, t)| (!has_apps || t.id != "pc") && *i < info.audio_streams)
        .map(|(i, t)| (i, volumes.get(&t.id).copied().unwrap_or(1.0)))
        .collect()
}

/// HD videos that don't name their colors are BT.709, as every player assumes. FFmpeg
/// would take them for old TV colors, and reds and greens would shift.
fn from_colors(p: &Probe) -> &'static str {
    if p.unlabelled_hd {
        ":in_color_matrix=bt709"
    } else {
        ""
    }
}

pub struct Rendered {
    pub duration: f64,
    /// The game it's about, if all of it is about one.
    pub game: Option<String>,
}

pub fn render(lib: &Library, enc: Encoder, project: &Value, out: &Path, max_mb: Option<f64>, cancel: &Cancel, progress: &dyn Fn(f64)) -> Result<Rendered> {
    let p: Project = serde_json::from_value(project.clone()).context("this project can't be read")?;
    let mut items: Vec<Item> = Vec::new();
    let mut media: Vec<Media> = Vec::new();
    for it in &p.items {
        cancel.check()?;
        let m = open_media(lib, it)?;
        let mut it = it.clone();
        it.from = it.from.max(0.0);
        if !m.still && m.info.duration > 0.0 {
            it.to = it.to.min(m.info.duration);
        }
        if it.len() > 0.04 {
            items.push(it);
            media.push(m);
        }
    }
    if items.is_empty() {
        bail!("there's nothing on the timeline");
    }
    let total: f64 = items.iter().map(|i| i.len()).sum();

    // The finished video's size and frame rate.
    let first = &media[0].info;
    let (fw, fh) = (first.width.max(2), first.height.max(2));
    let short = fw.min(fh) as f64;
    let shape = |a: f64, b: f64| if a >= b { (short * a / b, short) } else { (short, short * b / a) };
    let (w, h) = match p.aspect.as_str() {
        "16:9" => shape(16.0, 9.0),
        "9:16" => shape(9.0, 16.0),
        "1:1" => shape(1.0, 1.0),
        "4:3" => shape(4.0, 3.0),
        _ => (fw as f64, fh as f64),
    };
    let even = |v: f64| ((v / 2.0).round() as u32 * 2).max(2);
    let (w, h) = (even(w), even(h));
    let fps = if media.iter().any(|m| m.info.fps > 45.0) { 60 } else { 30 };

    let m0 = &media[0];
    let simple = items.len() == 1
        && m0.meta.is_some()
        && items[0].from < 0.05
        && items[0].to > m0.info.duration - 0.05
        && items[0].speed() == 1.0
        && (w, h) == (fw, fh)
        && p.overlays.iter().all(|o| o.hidden)
        && p.fade_in <= 0.0
        && p.fade_out <= 0.0
        && max_mb.is_none()
        && !m0.info.hdr
        && m0.info.codec == "h264";

    let mut c = util::ffmpeg();
    c.args(["-loglevel", "error", "-y", "-progress", "pipe:1", "-nostats", "-stats_period", "0.25"]);
    let mut f: Vec<String> = Vec::new();
    let mut inputs = 0;

    // The main track: every item becomes a video and a sound stretch of the same length.
    let mut cat = String::new();
    for (i, (it, m)) in items.iter().zip(&media).enumerate() {
        let len = it.len();
        if m.still {
            c.args(["-loop", "1", "-framerate", &fps.to_string(), "-t", &format!("{len:.3}")]);
        } else if !simple {
            if items.len() > 4 {
                c.args(["-threads", "2"]);
            }
            c.args(["-ss", &format!("{:.3}", it.from), "-t", &format!("{:.3}", it.to - it.from)]);
        }
        c.arg("-i").arg(&m.path);
        if !simple {
            let mut v = Vec::new();
            if m.info.hdr {
                v.push(TONE_MAP.to_string());
            }
            v.push(format!("setpts=(PTS-STARTPTS)/{:.4}", it.speed()));
            let from = from_colors(&m.info);
            v.push(if it.fit == "fill" {
                format!("scale={w}:{h}:force_original_aspect_ratio=increase{from}:out_color_matrix=bt709:out_range=tv,crop={w}:{h}")
            } else {
                format!("scale={w}:{h}:force_original_aspect_ratio=decrease{from}:out_color_matrix=bt709:out_range=tv,pad={w}:{h}:-1:-1")
            });
            v.push(format!("setsar=1,fps={fps},format=yuv420p,tpad=stop_mode=clone:stop_duration=1,trim=duration={len:.3},setpts=PTS-STARTPTS"));
            f.push(format!("[{inputs}:v:0]{}[v{i}]", v.join(",")));
        }
        // Its sound: the recorded tracks mixed together, or the video's own.
        let vol = if it.muted { 0.0 } else { it.volume.unwrap_or(1.0) };
        let mix = match &m.meta {
            _ if vol <= 0.0 => Vec::new(),
            Some(meta) => mix_of(meta, &m.info, &p.volumes),
            None if m.info.audio_streams > 0 => vec![(0, 1.0)],
            None => Vec::new(),
        };
        let mix: Vec<_> = mix.into_iter().filter(|(_, v)| *v > 0.0).collect();
        let mut join = String::new();
        for (k, (t, v)) in mix.iter().enumerate() {
            f.push(format!("[{inputs}:a:{t}]volume={:.3},aresample=48000,{}[c{i}t{k}]", v * vol, stereo(&m.info, *t)));
            join += &format!("[c{i}t{k}]");
        }
        match mix.len() {
            0 => f.push(format!("anullsrc=r=48000:cl=stereo,atrim=duration={len:.3}[a{i}]")),
            n => {
                let mix = if n > 1 { format!("amix=inputs={n}:duration=longest:normalize=0,") } else { String::new() };
                let tempo = if it.speed() == 1.0 { String::new() } else { atempo(it.speed()) + "," };
                f.push(format!("{join}{mix}{tempo}asetpts=PTS-STARTPTS,apad=whole_dur={len:.3},atrim=duration={len:.3}[a{i}]"));
            }
        }
        cat += &if simple { format!("[a{i}]") } else { format!("[v{i}][a{i}]") };
        inputs += 1;
    }
    f.push(if simple { "[a0]anull[acat]".into() } else { format!("{cat}concat=n={}:v=1:a=1[vcat][acat]", items.len()) });

    // Pictures, GIFs, videos and text on top.
    let mut extra: Vec<String> = Vec::new();
    let mut vlast = "vcat".to_string();
    for (i, o) in p.overlays.iter().enumerate().filter(|(_, o)| !o.hidden) {
        let Some(path) = asset(lib, &o.asset) else { continue };
        let (start, end) = (o.start.max(0.0), o.end.min(total));
        if end - start < 0.02 {
            continue;
        }
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let len = format!("{:.3}", end - start);
        let is_video = crate::library::VIDEO_EXTS.contains(&ext.as_str());
        if ext == "gif" {
            c.args(["-ignore_loop", "0", "-t", &len]);
        } else if is_video {
            c.args(["-ss", &format!("{:.3}", o.offset.max(0.0)), "-t", &len]);
        } else {
            c.args(["-loop", "1", "-framerate", &fps.to_string(), "-t", &len]);
        }
        c.arg("-i").arg(&path);
        let ow = ((o.w * w as f64).round() as i64).max(2);
        let oh = ((o.h * h as f64).round() as i64).max(2);
        let op = o.opacity.unwrap_or(1.0).clamp(0.0, 1.0);
        let fade = if op < 1.0 { format!(",colorchannelmixer=aa={op:.3}") } else { String::new() };
        let info = if is_video { probe(&path) } else { Probe::default() };
        let from = from_colors(&info);
        f.push(format!("[{inputs}:v:0]scale={ow}:{oh}{from},format=rgba{fade},setpts=PTS-STARTPTS+{start:.3}/TB[ov{i}]"));
        f.push(format!(
            "[{vlast}][ov{i}]overlay=x={:.0}:y={:.0}:enable='between(t,{start:.3},{end:.3})':eof_action=pass[vo{i}]",
            o.x * w as f64,
            o.y * h as f64
        ));
        vlast = format!("vo{i}");
        let vol = if o.muted { 0.0 } else { o.volume.unwrap_or(1.0) };
        if is_video && vol > 0.0 && info.audio_streams > 0 {
            f.push(format!(
                "[{inputs}:a:0]asetpts=PTS-STARTPTS,aresample=48000,{},volume={vol:.3},adelay=delays={:.0}:all=1[oa{i}]",
                stereo(&info, 0),
                start * 1000.0
            ));
            extra.push(format!("[oa{i}]"));
        }
        inputs += 1;
    }

    // Fades over everything on the picture and the main sound.
    let mut vf = Vec::new();
    let mut af = Vec::new();
    if p.fade_in > 0.0 {
        vf.push(format!("fade=t=in:st=0:d={:.3}", p.fade_in));
        af.push(format!("afade=t=in:st=0:d={:.3}", p.fade_in));
    }
    if p.fade_out > 0.0 {
        let st = (total - p.fade_out).max(0.0);
        vf.push(format!("fade=t=out:st={st:.3}:d={:.3}", p.fade_out));
        af.push(format!("afade=t=out:st={st:.3}:d={:.3}", p.fade_out));
    }
    vf.push(format!("format={}", enc.export_pix_fmt()));
    if !simple {
        f.push(format!("[{vlast}]{}[vout]", vf.join(",")));
    }
    let mut alast = "acat".to_string();
    if !af.is_empty() {
        f.push(format!("[acat]{}[afaded]", af.join(",")));
        alast = "afaded".into();
    }

    // Added sounds, mixed over it.
    for (i, s) in p.sounds.iter().enumerate().filter(|(_, s)| !s.muted && s.duration > 0.0 && s.at < total) {
        let Some(path) = asset(lib, &s.asset) else { continue };
        let wide = stereo(&probe(&path), 0);
        c.arg("-i").arg(path);
        let mut chain = format!(
            "[{inputs}:a:0]atrim=start={:.3}:duration={:.3},asetpts=PTS-STARTPTS,aresample=48000,{wide},volume={:.3}",
            s.offset.max(0.0),
            s.duration,
            s.volume.unwrap_or(1.0)
        );
        if s.fade_in > 0.0 {
            chain.push_str(&format!(",afade=t=in:st=0:d={:.3}", s.fade_in));
        }
        if s.fade_out > 0.0 {
            chain.push_str(&format!(",afade=t=out:st={:.3}:d={:.3}", (s.duration - s.fade_out).max(0.0), s.fade_out));
        }
        chain.push_str(&format!(",adelay=delays={:.0}:all=1[sx{i}]", s.at.max(0.0) * 1000.0));
        f.push(chain);
        extra.push(format!("[sx{i}]"));
        inputs += 1;
    }
    if !extra.is_empty() {
        f.push(format!("[{alast}]{}amix=inputs={}:duration=first:normalize=0[amixed]", extra.concat(), extra.len() + 1));
        alast = "amixed".into();
    }
    f.push(format!("[{alast}]alimiter=limit=0.97:level=disabled,aresample=48000[aout]"));

    // Long timelines make long filter texts; a file has no length limit.
    let script = out.with_extension("filters.txt");
    std::fs::write(&script, f.join(";\n"))?;
    c.arg("-/filter_complex").arg(&script);
    if simple {
        // Nothing changes the picture: keep the original video untouched (fast).
        c.args(["-map", "0:v:0", "-map", "[aout]", "-c:v", "copy"]);
    } else {
        c.args(["-map", "[vout]", "-map", "[aout]"]);
        // To fit an upload size limit: bitrate = size / length, minus the audio.
        let kbps = max_mb.map(|mb| ((mb * 8000.0 * 0.92) / total.max(1.0) - 192.0).clamp(800.0, 40000.0));
        c.args(enc.export_args(kbps)).args(SDR_TAGS);
    }
    let mut games: Vec<&String> = media.iter().filter_map(|m| m.meta.as_ref()?.game.as_ref()).collect();
    games.dedup();
    let game = (games.len() == 1).then(|| games[0].clone());
    c.args(crate::library::game_note(game.as_deref()));
    c.args(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", "-t", &format!("{total:.3}")]);
    c.arg(out);
    let r = run(c, total, Some(cancel), progress);
    let _ = std::fs::remove_file(&script);
    if r.is_err() {
        let _ = std::fs::remove_file(out);
    }
    r.context("export failed").map_err(|e| if cancel.is_set() { anyhow::anyhow!("cancelled") } else { e })?;
    Ok(Rendered { duration: total, game })
}

/// Run FFmpeg to the end, reporting how far it is (0-1). It must have `-progress pipe:1`.
pub fn run(mut c: Command, total: f64, cancel: Option<&Cancel>, progress: &dyn Fn(f64)) -> Result<()> {
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().context("FFmpeg is missing")?;
    util::tie_to_app(&child);
    let pid = child.id();
    if let Some(x) = cancel {
        x.watch(pid);
    }
    let err = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut s = Vec::new();
            let _ = e.read_to_end(&mut s);
            String::from_utf8_lossy(&s).into_owned()
        })
    });
    if let Some(o) = child.stdout.take() {
        for line in BufReader::new(o).lines().map_while(|l| l.ok()) {
            if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.parse::<f64>().ok()) {
                progress((us / 1e6 / total.max(0.1)).clamp(0.0, 1.0));
            }
        }
    }
    let st = child.wait()?;
    if let Some(x) = cancel {
        x.unwatch(pid);
        x.check()?;
    }
    let err = err.and_then(|t| t.join().ok()).unwrap_or_default();
    if !st.success() {
        bail!("{}", err.lines().last().unwrap_or("FFmpeg stopped"));
    }
    progress(1.0);
    Ok(())
}

/// Turn any video into an MP4 the editor's player can show. `hdr`: its colors are
/// HDR and need converting. `copy`: keep the video data as it is.
pub fn convert(src: &Path, out: &Path, hdr: bool, copy: bool, duration: f64, progress: &dyn Fn(f64)) -> Result<()> {
    let mut c = util::ffmpeg();
    c.args(["-loglevel", "error", "-y", "-progress", "pipe:1", "-nostats", "-stats_period", "0.25", "-i"]).arg(src);
    c.args(["-map", "0:v:0", "-map", "0:a?", "-sn", "-dn"]);
    if copy && !hdr {
        c.args(["-c:v", "copy"]);
    } else {
        let enc = crate::encoder::for_export("auto");
        let map = if hdr { TONE_MAP.to_string() + "," } else { String::new() };
        let from = from_colors(&probe(src));
        c.args(["-vf", &format!("{map}scale=trunc(iw/2)*2:trunc(ih/2)*2{from}:out_color_matrix=bt709:out_range=tv,format={}", enc.export_pix_fmt())]);
        c.args(enc.export_args(None)).args(["-g", "30"]).args(SDR_TAGS);
    }
    c.args(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", "-f", "mp4"]);
    // Written next to its place and moved in when complete, so nobody opens half a file.
    let part = out.with_extension("part");
    c.arg(&part);
    let r = run(c, duration, None, progress).and_then(|_| Ok(std::fs::rename(&part, out)?));
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r.context("couldn't convert the video")
}

/// A GIF as a small video with transparency, which the editor can seek in.
pub fn gif_preview(gif: &Path, out: &Path) -> Result<()> {
    let mut c = util::ffmpeg();
    c.args(["-loglevel", "error", "-y", "-progress", "pipe:1", "-nostats", "-i"]).arg(gif);
    c.args(["-vf", "scale='min(960,iw)':-2:flags=neighbor,format=yuva420p", "-c:v", "libvpx-vp9", "-crf", "30", "-b:v", "0"]);
    c.args(["-deadline", "realtime", "-cpu-used", "8", "-auto-alt-ref", "0", "-g", "15", "-an"]).arg(out);
    run(c, 1.0, None, &|_| {}).context("couldn't read the GIF")
}
