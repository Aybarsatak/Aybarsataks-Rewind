//! Screenshots: a PNG of one monitor or of each one, in their own folder.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::config::Config;
use crate::{display, grab, util};

pub fn dir(cfg: &Config) -> PathBuf {
    match cfg.shots_dir.trim() {
        "" => util::pictures_dir().join("Rewind Screenshots"),
        d => PathBuf::from(d),
    }
}

/// Take the screenshot(s) the settings ask for; returns the new files' names.
pub fn take(cfg: &Config) -> Result<Vec<String>> {
    let all = display::list();
    let picked: Vec<_> = if cfg.shot_monitor < 0 { all } else { display::get(cfg.shot_monitor as u32).into_iter().collect() };
    if picked.is_empty() {
        bail!("no monitor found");
    }
    let dir = dir(cfg);
    std::fs::create_dir_all(&dir).with_context(|| format!("can't use the folder {}", dir.display()))?;
    let stamp = util::local_stamp();
    let several = picked.len() > 1;
    let mut names = Vec::new();
    for d in &picked {
        let px = grab::picture(d)?;
        let base = if several { format!("Screenshot {stamp} - {}", d.label()) } else { format!("Screenshot {stamp}") };
        let mut name = format!("{base}.png");
        let mut k = 2;
        while dir.join(&name).exists() {
            name = format!("{base} ({k}).png");
            k += 1;
        }
        save_png(&px, d.w, d.h, &dir.join(&name), false)?;
        names.push(name);
    }
    Ok(names)
}

/// `alpha`: some of it is see-through.
pub fn save_png(px: &[u8], w: u32, h: u32, to: &Path, alpha: bool) -> Result<()> {
    let mut child = util::ffmpeg_stdin()
        .args(["-loglevel", "error", "-y", "-f", "rawvideo", "-pixel_format", "bgra", "-video_size", &format!("{w}x{h}"), "-i", "pipe:0"])
        .args(["-frames:v", "1", "-pix_fmt", if alpha { "rgba" } else { "rgb24" }, "-update", "1"])
        .arg(to)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("FFmpeg is missing")?;
    let wrote = child.stdin.take().map(|mut s| s.write_all(px));
    if !child.wait()?.success() || !matches!(wrote, Some(Ok(()))) {
        let _ = std::fs::remove_file(to);
        bail!("couldn't write the picture");
    }
    Ok(())
}

/// Every screenshot in the folder, newest first.
pub fn list(cfg: &Config) -> Value {
    let mut l: Vec<(u64, u64, String)> = std::fs::read_dir(dir(cfg))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("png")))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((util::modified_ms(&m), m.len(), e.file_name().to_string_lossy().into_owned()))
        })
        .collect();
    l.sort_by(|a, b| b.cmp(a));
    json!(l.into_iter().map(|(t, size, name)| json!({ "name": name, "modified": t, "size": size })).collect::<Vec<_>>())
}

pub fn delete(cfg: &Config, names: &[String]) -> Result<()> {
    let d = dir(cfg);
    let paths: Vec<PathBuf> = names.iter().filter(|n| util::safe_name(n)).map(|n| d.join(n)).filter(|p| p.exists()).collect();
    if !util::recycle(&paths) {
        bail!("couldn't move them to the Recycle Bin");
    }
    Ok(())
}
