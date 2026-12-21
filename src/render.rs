//! Turn a clip + its editor project into a finished MP4 (one mixed audio track,
//! which is what upload sites play), encoded on the GPU.

use anyhow::{bail, Result};
use serde::Deserialize;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Stdio;

use crate::library::{probe, Library};
use crate::util;

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Project {
    /// Kept parts of the clip, in clip time: [[start, end], ...]. Empty = everything.
    pub segments: Vec<[f64; 2]>,
    /// Volume per audio track id (1 = 100%).
    pub volumes: HashMap<String, f64>,
    pub overlays: Vec<Overlay>,
    pub sounds: Vec<Sound>,
    pub fade_in: f64,
    pub fade_out: f64,
}

/// A picture (or rendered text) on top of the video. Position and size are
/// fractions of the frame; times are on the edited timeline.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Overlay {
    pub asset: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub start: f64,
    pub end: f64,
    pub opacity: Option<f64>,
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
    pub fade_in: f64,
    pub fade_out: f64,
}

pub fn render(lib: &Library, name: &str, out: &Path, max_mb: Option<f64>, progress: &dyn Fn(f64)) -> Result<()> {
    let src = lib.clip_path(name)?;
    let meta = lib.meta(name);
    let info = probe(&src);
    let dur = if info.duration > 0.0 { info.duration } else { meta.duration };
    let p: Project = meta.edit.clone().and_then(|e| serde_json::from_value(e).ok()).unwrap_or_default();

    let mut segs: Vec<[f64; 2]> = p
        .segments
        .iter()
        .map(|s| [s[0].clamp(0.0, dur), s[1].clamp(0.0, dur)])
        .filter(|s| s[1] - s[0] > 0.05)
        .collect();
    if segs.is_empty() {
        segs.push([0.0, dur]);
    }
    let total: f64 = segs.iter().map(|s| s[1] - s[0]).sum();
    let whole = segs.len() == 1 && segs[0][0] < 0.05 && segs[0][1] > dur - 0.05;
    let simple = whole && p.overlays.is_empty() && p.fade_in <= 0.0 && p.fade_out <= 0.0 && max_mb.is_none();

    // Which clip tracks make up the mix: per-app tracks + mic when there are any,
    // otherwise the combined PC track + mic.
    let tracks = &meta.tracks;
    let has_apps = tracks.iter().any(|t| t.id.starts_with("app:"));
    let mix: Vec<(usize, f64)> = tracks
        .iter()
        .enumerate()
        .filter(|(_, t)| if has_apps { t.id != "pc" } else { true })
        .map(|(i, t)| (i, p.volumes.get(&t.id).copied().unwrap_or(1.0)))
        .filter(|(i, _)| *i < info.audio_streams)
        .collect();

    let mut c = util::ffmpeg();
    c.args(["-loglevel", "error", "-y", "-progress", "pipe:1", "-nostats"]);
    c.arg("-i").arg(&src);
    let mut next_input = 1;
    let mut f: Vec<String> = Vec::new();

    // Clip audio mix.
    let mut amix_in = String::new();
    for (k, (i, v)) in mix.iter().enumerate() {
        f.push(format!("[0:a:{i}]volume={v:.3},aresample=48000,aformat=channel_layouts=stereo[ca{k}]"));
        amix_in.push_str(&format!("[ca{k}]"));
    }
    match mix.len() {
        0 => f.push(format!("anullsrc=r=48000:cl=stereo,atrim=duration={dur:.3}[cmix]")),
        1 => f.push("[ca0]anull[cmix]".into()),
        n => f.push(format!("{amix_in}amix=inputs={n}:duration=longest:normalize=0[cmix]")),
    }

    // Cuts: keep each segment, then join them.
    let n = segs.len();
    if simple {
        f.push("[cmix]anull[acat]".into());
    } else if n == 1 {
        let [a, b] = segs[0];
        f.push(format!("[0:v]trim=start={a:.3}:end={b:.3},setpts=PTS-STARTPTS[vcat]"));
        f.push(format!("[cmix]atrim=start={a:.3}:end={b:.3},asetpts=PTS-STARTPTS[acat]"));
    } else {
        let vs: String = (0..n).map(|i| format!("[vs{i}]")).collect();
        let as_: String = (0..n).map(|i| format!("[as{i}]")).collect();
        f.push(format!("[0:v]split={n}{vs}"));
        f.push(format!("[cmix]asplit={n}{as_}"));
        let mut cat = String::new();
        for (i, [a, b]) in segs.iter().enumerate() {
            f.push(format!("[vs{i}]trim=start={a:.3}:end={b:.3},setpts=PTS-STARTPTS[vt{i}]"));
            f.push(format!("[as{i}]atrim=start={a:.3}:end={b:.3},asetpts=PTS-STARTPTS[at{i}]"));
            cat.push_str(&format!("[vt{i}][at{i}]"));
        }
        f.push(format!("{cat}concat=n={n}:v=1:a=1[vcat][acat]"));
    }

    // Picture / text overlays.
    let (w, h) = (info.width.max(2) as f64, info.height.max(2) as f64);
    let mut vlast = "vcat".to_string();
    for (i, o) in p.overlays.iter().enumerate().filter(|_| !simple) {
        if !util::safe_name(&o.asset) || !lib.assets.join(&o.asset).exists() {
            continue;
        }
        let gif = o.asset.ends_with(".gif");
        if gif {
            c.args(["-ignore_loop", "0"]);
        } else {
            c.args(["-loop", "1", "-framerate", "30"]);
        }
        c.arg("-i").arg(lib.assets.join(&o.asset));
        let ow = ((o.w * w).round() as i64).max(2) / 2 * 2;
        let oh = ((o.h * h).round() as i64).max(2) / 2 * 2;
        let op = o.opacity.unwrap_or(1.0).clamp(0.0, 1.0);
        f.push(format!("[{next_input}:v]scale={ow}:{oh},format=rgba,colorchannelmixer=aa={op:.3}[ov{i}]"));
        f.push(format!(
            "[{vlast}][ov{i}]overlay=x={:.0}:y={:.0}:enable='between(t,{:.3},{:.3})':shortest=1:eof_action=pass[vo{i}]",
            o.x * w,
            o.y * h,
            o.start,
            o.end
        ));
        vlast = format!("vo{i}");
        next_input += 1;
    }

    // Fades.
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
    vf.push("format=yuv420p".into());
    if !simple {
        f.push(format!("[{vlast}]{}[vout]", vf.join(",")));
    }

    // Added sounds, mixed over the clip audio.
    let mut alast = "acat".to_string();
    if !af.is_empty() {
        f.push(format!("[acat]{}[afaded]", af.join(",")));
        alast = "afaded".into();
    }
    let mut extra = String::new();
    let mut count = 0;
    for (i, s) in p.sounds.iter().enumerate() {
        if !util::safe_name(&s.asset) || !lib.assets.join(&s.asset).exists() || s.duration <= 0.0 {
            continue;
        }
        c.arg("-i").arg(lib.assets.join(&s.asset));
        let ms = (s.at.max(0.0) * 1000.0).round() as i64;
        let mut chain = format!(
            "[{next_input}:a]atrim=start={:.3}:duration={:.3},asetpts=PTS-STARTPTS,aresample=48000,aformat=channel_layouts=stereo,volume={:.3}",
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
        chain.push_str(&format!(",adelay=delays={ms}:all=1[sx{i}]"));
        f.push(chain);
        extra.push_str(&format!("[sx{i}]"));
        count += 1;
        next_input += 1;
    }
    if count > 0 {
        f.push(format!("[{alast}]{extra}amix=inputs={}:duration=first:normalize=0[amixed]", count + 1));
        alast = "amixed".into();
    }
    f.push(format!("[{alast}]alimiter=limit=0.97,aresample=48000[aout]"));

    c.args(["-filter_complex", &f.join(";")]);
    if simple {
        // Nothing changes the picture: keep the original video untouched (fast).
        c.args(["-map", "0:v:0", "-map", "[aout]", "-c:v", "copy"]);
    } else {
        c.args(["-map", "[vout]", "-map", "[aout]", "-c:v", "h264_nvenc", "-preset", "p5", "-profile:v", "high"]);
        match max_mb {
            Some(mb) => {
                // Fit an upload size limit: bitrate = size / length, minus audio.
                let kbps = ((mb * 8000.0 * 0.92) / total.max(1.0) - 192.0).clamp(800.0, 40000.0);
                c.args(["-rc", "vbr", "-b:v", &format!("{kbps:.0}k"), "-maxrate", &format!("{:.0}k", kbps * 1.5), "-bufsize", &format!("{:.0}k", kbps * 2.0)]);
            }
            None => {
                c.args(["-rc", "vbr", "-cq", "19", "-b:v", "0", "-maxrate", "40M", "-bufsize", "80M"]);
            }
        }
    }
    c.args(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", "-t", &format!("{total:.3}")]);
    c.arg(out);
    c.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = c.spawn()?;
    util::tie_to_app(&child);
    let err = child.stderr.take().map(|e| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = std::io::Read::read_to_string(&mut BufReader::new(e), &mut s);
            s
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
    let err = err.and_then(|t| t.join().ok()).unwrap_or_default();
    if !st.success() {
        let _ = std::fs::remove_file(out);
        bail!("export failed: {}", err.lines().last().unwrap_or("unknown error"));
    }
    progress(1.0);
    Ok(())
}
