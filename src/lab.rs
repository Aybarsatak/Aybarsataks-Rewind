//! Extras for finished clips: their loud moments, copies small enough for
//! Discord, GIFs, and highlight reels made of the best few seconds of each clip.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::Mutex;

use crate::encoder::Encoder;
use crate::library::{probe, Library, Mark, Meta, Probe};
use crate::render::{self, Cancel, SDR_TAGS};
use crate::util;

// ---------- loud moments ----------

/// The loudness of a clip is looked at in steps this long (seconds).
const STEP: f64 = 0.25;
const RATE: usize = 8000;

#[derive(Clone, Default)]
pub struct Loud {
    /// How loud every step is, in decibels (0 = as loud as it gets).
    levels: Vec<f32>,
    /// When it gets much louder than usual, and by how much; in order.
    peaks: Vec<(f64, f32)>,
}

/// What was measured already, by clip and the time its file was changed.
#[derive(Default)]
pub struct Known(Mutex<HashMap<String, (u64, Loud)>>);

fn measure(path: &Path, meta: &Meta, info: &Probe) -> Result<Loud> {
    if info.audio_streams == 0 {
        return Ok(Loud::default());
    }
    // Everything the PC played, plus the microphone: people shout at the best moments.
    let mic = meta.tracks.iter().position(|t| t.id == "mic").filter(|i| *i > 0 && *i < info.audio_streams);
    let end = format!("aresample={RATE},aformat=sample_fmts=s16:channel_layouts=mono[a]");
    let mix = match mic {
        Some(m) => format!("[0:a:0][0:a:{m}]amix=inputs=2:normalize=0,{end}"),
        None => format!("[0:a:0]{end}"),
    };
    let mut c = util::ffmpeg();
    c.args(["-loglevel", "error", "-threads", "1", "-vn", "-i"]).arg(path).args(["-filter_complex", &mix, "-map", "[a]", "-f", "s16le", "-"]);
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().context("FFmpeg is missing")?;
    util::tie_to_app(&child);
    let mut out = child.stdout.take().context("FFmpeg gave no sound")?;
    let mut levels = Vec::new();
    let mut buf = vec![0u8; (RATE as f64 * STEP) as usize * 2];
    loop {
        let mut n = 0;
        while n < buf.len() {
            match out.read(&mut buf[n..]) {
                Ok(0) | Err(_) => break,
                Ok(k) => n += k,
            }
        }
        if n < buf.len() / 2 {
            break;
        }
        let sum: f64 = buf[..n].chunks_exact(2).map(|b| (i16::from_le_bytes([b[0], b[1]]) as f64 / 32768.0).powi(2)).sum();
        levels.push((10.0 * (sum / (n / 2) as f64).max(1e-9).log10()) as f32);
    }
    let _ = child.wait();
    Ok(Loud { peaks: peaks(&levels), levels })
}

/// The steps that stand out: clearly louder than most of the clip, and the loudest within
/// a few seconds. At most one per ~6 seconds, five in a short clip, twelve in a long one.
fn peaks(levels: &[f32]) -> Vec<(f64, f32)> {
    if levels.len() < 8 {
        return Vec::new();
    }
    let mut s = levels.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let usual = s[s.len() / 2].max(-60.0);
    let near = (4.0 / STEP) as usize;
    let mut found: Vec<(usize, f32)> = Vec::new();
    for (i, l) in levels.iter().enumerate() {
        if *l < usual + 6.0 || *l < -45.0 {
            continue;
        }
        let around = &levels[i.saturating_sub(near)..(i + near + 1).min(levels.len())];
        // The first of several equally loud steps counts.
        if around.iter().any(|x| x > l) || levels[i.saturating_sub(near)..i].iter().any(|x| x == l) {
            continue;
        }
        // It's best to see it begin: go back to where it got loud.
        let begin = levels[i.saturating_sub((1.5 / STEP) as usize)..i].iter().rev().take_while(|x| **x > l - 6.0 && **x >= usual + 6.0).count();
        found.push((i - begin, l - usual));
    }
    found.sort_by(|a, b| b.1.total_cmp(&a.1));
    let secs = levels.len() as f64 * STEP;
    found.truncate(((secs / 6.0) as usize).clamp(1, if secs > 300.0 { 12 } else { 5 }));
    found.sort_by_key(|p| p.0);
    found.into_iter().map(|(i, over)| (i as f64 * STEP, over)).collect()
}

fn loud(lib: &Library, known: &Known, name: &str) -> Result<Loud> {
    let path = lib.clip_path(name)?;
    let changed = std::fs::metadata(&path).map(|m| util::modified_ms(&m)).unwrap_or(0);
    if let Some((c, l)) = known.0.lock().unwrap().get(name) {
        if *c == changed {
            return Ok(l.clone());
        }
    }
    let l = measure(&path, &lib.meta(name), &probe(&path))?;
    let mut k = known.0.lock().unwrap();
    if k.len() > 200 {
        k.clear();
    }
    k.insert(name.to_string(), (changed, l.clone()));
    Ok(l)
}

/// For the clip page: a drawing of the loudness (0-100, at most 240 columns) and the peaks.
pub fn moments(lib: &Library, known: &Known, name: &str) -> Result<Value> {
    let l = loud(lib, known, name)?;
    let per = l.levels.len().div_ceil(240).max(1);
    let shape: Vec<u32> = l.levels.chunks(per).map(|c| (((c.iter().fold(-100f32, |a, b| a.max(*b)) + 60.0) / 60.0).clamp(0.0, 1.0) * 100.0) as u32).collect();
    let secs = lib.meta(name).duration;
    Ok(json!({ "shape": shape, "peaks": l.peaks.iter().filter(|p| p.0 < secs).map(|p| p.0).collect::<Vec<_>>() }))
}

// ---------- highlight reels ----------

/// The few seconds of a clip that are most worth seeing.
fn best(len: f64, marks: &[Mark], peaks: &[(f64, f32)]) -> (f64, f64) {
    if len <= 11.0 {
        return (0.0, len);
    }
    let cut = |a: f64, b: f64| {
        let a = a.clamp(0.0, len);
        (a, b.clamp(a, len))
    };
    // Marks say it best: the 20 seconds with the most of them, the later ones on a tie.
    let mut m: Vec<f64> = marks.iter().map(|m| m.at).filter(|a| (0.0..=len).contains(a)).collect();
    m.sort_by(|a, b| a.total_cmp(b));
    let group = (0..m.len()).map(|i| m[i..].iter().take_while(|x| **x - m[i] <= 20.0).copied().collect::<Vec<_>>()).max_by_key(|g| g.len());
    if let Some(g) = group {
        return cut(g[0] - 5.0, g[g.len() - 1] + 3.0);
    }
    match peaks.iter().max_by(|a, b| a.1.total_cmp(&b.1)) {
        Some(p) => cut(p.0 - 6.0, p.0 + 3.0),
        // People press the key right after it happened.
        None => cut(len - 9.0, len),
    }
}

/// A new project with the best seconds of each clip, oldest first.
pub fn reel(lib: &Library, known: &Known, names: &[String], progress: &dyn Fn(f64)) -> Result<String> {
    let mut parts = Vec::new();
    for (i, n) in names.iter().take(60).enumerate() {
        let m = lib.meta(n);
        let l = loud(lib, known, n).unwrap_or_default();
        let (a, b) = best(m.duration, &m.marks, &l.peaks);
        if b - a > 0.3 {
            parts.push(json!({ "kind": "clip", "name": n, "in": (a * 1000.0).round() / 1000.0, "out": (b * 1000.0).round() / 1000.0 }));
        }
        progress((i + 1) as f64 / names.len().min(60) as f64);
    }
    if parts.is_empty() {
        bail!("pick at least one clip");
    }
    Ok(lib.new_project("Highlights", json!({ "v": 3, "aspect": "auto", "items": parts, "overlays": [], "sounds": [], "volumes": {}, "fadeIn": 0.5, "fadeOut": 1.0 })))
}

// ---------- small copies ----------

/// The picture that still looks fine with this many kilobits a second: lines and frames.
fn fitting(kbps: f64) -> Option<(u32, u32)> {
    Some(match kbps {
        k if k >= 4500.0 => (1080, 60),
        k if k >= 2300.0 => (720, 60),
        k if k >= 1400.0 => (720, 30),
        k if k >= 900.0 => (540, 30),
        k if k >= 450.0 => (480, 30),
        k if k >= 230.0 => (360, 30),
        _ => return None,
    })
}

/// How a file of `limit` bytes is shared between picture and sound: both in kbit/s.
fn budget(limit: f64, secs: f64) -> (f64, f64) {
    let all = limit * 8.0 / 1000.0 / secs.max(0.5) * 0.965;
    let sound = if all > 1000.0 { 128.0 } else if all > 500.0 { 96.0 } else { 64.0 };
    (all - sound, sound)
}

/// The longest video that can be squeezed into `limit` bytes.
fn longest(limit: f64) -> f64 {
    limit * 8.0 / 1000.0 * 0.965 / (230.0 + 64.0)
}

/// Make `src` fit into `limit` bytes, with the biggest picture that still looks good.
/// Says what became of it.
pub fn squeeze(src: &Path, out: &Path, limit: f64, enc: Encoder, cancel: &Cancel, progress: &dyn Fn(f64)) -> Result<String> {
    let info = probe(src);
    let big = |p: &Path| std::fs::metadata(p).map(|m| m.len() as f64).unwrap_or(f64::MAX);
    let mb = |b: f64| format!("{:.1} MB", b / 1e6);
    if big(src) <= limit {
        std::fs::copy(src, out)?;
        return Ok(mb(big(out)));
    }
    let (mut kbps, sound) = budget(limit, info.duration);
    let Some((mut lines, mut fps)) = fitting(kbps) else {
        let most = longest(limit);
        bail!("too long for {:.0} MB: trim it to {}:{:02} or less first", limit / 1e6, most as u32 / 60, most as u32 % 60);
    };
    lines = lines.min(info.width.min(info.height)).max(2);
    if info.fps < 45.0 {
        fps = 30;
    }
    // Graphics cards don't hit the size exactly; a second try corrects it.
    for round in 0..4 {
        cancel.check()?;
        let mut c = util::ffmpeg();
        c.args(["-loglevel", "error", "-y", "-progress", "pipe:1", "-nostats", "-stats_period", "0.25", "-i"]).arg(src);
        let scale = format!("fps={fps},scale='if(gt(iw,ih),-2,{lines})':'if(gt(iw,ih),{lines},-2)':flags=bicubic,format={}", enc.export_pix_fmt());
        c.args(["-map", "0:v:0", "-map", "0:a:0?", "-map_metadata", "0", "-vf", &scale]).args(enc.export_args(Some(kbps))).args(SDR_TAGS);
        c.args(["-c:a", "aac", "-b:a", &format!("{sound:.0}k"), "-movflags", "+faststart"]).arg(out);
        render::run(c, info.duration, Some(cancel), &|p| progress((round as f64 + p) / (round as f64 + 1.0))).context("couldn't make it smaller")?;
        let is = big(out);
        if is <= limit {
            return Ok(format!("{}, {lines}p", mb(is)));
        }
        kbps *= (limit / is) * 0.94;
    }
    bail!("it doesn't fit into {:.0} MB: trim it a little first", limit / 1e6)
}

/// A piece of a clip for a GIF: where it starts, how long it is, and its height.
#[derive(Clone, Debug)]
pub struct Piece {
    pub from: f64,
    pub secs: f64,
    pub lines: u32,
}

/// Turn a piece of a clip into a GIF of at most `limit` bytes; the picture shrinks if it has to.
pub fn gif(src: &Path, out: &Path, p: &Piece, limit: f64, cancel: &Cancel, progress: &dyn Fn(f64)) -> Result<String> {
    let info = probe(src);
    let from = p.from.clamp(0.0, (info.duration - 0.5).max(0.0));
    let secs = p.secs.clamp(0.5, 15.0).min((info.duration - from).max(0.5));
    let map = if info.hdr { render::TONE_MAP.to_string() + "," } else { String::new() };
    let mut lines = p.lines.clamp(120, 720).min(info.width.min(info.height).max(120)) & !1;
    for round in 0..5 {
        cancel.check()?;
        let mut c = util::ffmpeg();
        c.args(["-loglevel", "error", "-y", "-progress", "pipe:1", "-nostats", "-stats_period", "0.25", "-ss", &format!("{from:.3}"), "-t", &format!("{secs:.3}"), "-i"]).arg(src);
        let f = format!(
            "[0:v:0]{map}fps=15,scale='if(gt(iw,ih),-2,{lines})':'if(gt(iw,ih),{lines},-2)':flags=lanczos,split[a][b];[a]palettegen=max_colors=200:stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle[g]"
        );
        c.args(["-filter_complex", &f, "-map", "[g]", "-loop", "0", "-f", "gif"]).arg(out);
        render::run(c, secs, Some(cancel), &|x| progress((round as f64 + x) / (round as f64 + 1.0))).context("couldn't make the GIF")?;
        let is = std::fs::metadata(out)?.len() as f64;
        if is <= limit || lines <= 130 {
            return Ok(format!("{:.1} MB, {lines}p", is / 1e6));
        }
        // The size follows the number of pixels, more or less.
        lines = ((lines as f64 * (limit / is).sqrt() * 0.94) as u32).max(120) & !1;
    }
    bail!("the GIF gets too big: make it shorter")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loud_moments() {
        // A quiet minute with three outbursts, two of them close together.
        let mut l = vec![-38.0f32; 240];
        (l[40], l[41], l[46], l[160]) = (-14.0, -14.0, -20.0, -9.0);
        assert_eq!(peaks(&l), [(10.0, 24.0), (40.0, 29.0)]);
        assert!(peaks(&vec![-20.0; 240]).is_empty()); // loud all the time: nothing stands out
        assert!(peaks(&vec![-90.0; 240]).is_empty());
        let mut many = vec![-40.0f32; 480];
        for i in 0..12 {
            many[i * 40 + 5] = -20.0 + i as f32;
        }
        assert_eq!(peaks(&many).len(), 5);
        assert!(peaks(&[]).is_empty());
    }

    #[test]
    fn best_part_of_a_clip() {
        let m = |l: &[f64]| l.iter().map(|a| Mark { at: *a, text: "Kill".into(), kind: "kill".into() }).collect::<Vec<_>>();
        assert_eq!(best(8.0, &m(&[2.0]), &[]), (0.0, 8.0));
        assert_eq!(best(120.0, &m(&[10.0, 60.0, 66.0, 71.0]), &[(100.0, 30.0)]), (55.0, 74.0));
        assert_eq!(best(120.0, &m(&[119.0]), &[]), (114.0, 120.0));
        assert_eq!(best(120.0, &[], &[(3.0, 12.0), (50.0, 20.0)]), (44.0, 53.0));
        assert_eq!(best(120.0, &[], &[]), (111.0, 120.0));
    }

    #[test]
    fn what_fits_into_a_small_file() {
        let at = |secs: f64| fitting(budget(10e6, secs).0);
        assert_eq!(at(15.0), Some((1080, 60)));
        assert_eq!(at(30.0), Some((720, 60)));
        assert_eq!(at(45.0), Some((720, 30)));
        assert_eq!(at(60.0), Some((540, 30)));
        assert_eq!(at(120.0), Some((480, 30)));
        assert_eq!(at(240.0), Some((360, 30)));
        assert_eq!(at(300.0), None);
        assert!((255.0..270.0).contains(&longest(10e6)));
        assert_eq!(at(longest(10e6) - 0.5), Some((360, 30)));
        // Discord's limit without Nitro.
        let at = |secs: f64| fitting(budget(20e6, secs).0);
        assert_eq!(at(30.0), Some((1080, 60)));
        assert_eq!(at(60.0), Some((720, 60)));
        assert_eq!(at(120.0), Some((540, 30)));
        assert_eq!(at(300.0), Some((360, 30)));
    }
}
