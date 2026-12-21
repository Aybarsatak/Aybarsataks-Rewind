//! The "clip saved" sound: the built-in one, or one the user picked.
//! Rewind's own sounds are never recorded (it only records other apps).

use anyhow::{bail, Result};
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::util;

const BUILT_IN: &[u8] = include_bytes!("../assets/clip-sound.wav");

fn dir() -> PathBuf {
    util::data_dir().join("sounds")
}

fn active() -> PathBuf {
    dir().join("active.wav")
}

pub fn custom_path() -> PathBuf {
    dir().join("custom.wav")
}

/// Build the file that actually plays (chosen sound at the chosen volume).
pub fn prepare(cfg: &Config) {
    let d = dir();
    let _ = std::fs::create_dir_all(&d);
    let default = d.join("default.wav");
    if std::fs::metadata(&default).map(|m| m.len() != BUILT_IN.len() as u64).unwrap_or(true) {
        let _ = std::fs::write(&default, BUILT_IN);
    }
    let src = if cfg.custom_sound && custom_path().exists() { custom_path() } else { default };
    let vol = cfg.sound_volume as f64 / 100.0;
    let ok = util::ffmpeg()
        .args(["-loglevel", "error", "-y", "-i"])
        .arg(&src)
        .args(["-af", &format!("volume={vol:.2}"), "-ar", "48000", "-ac", "2", "-c:a", "pcm_s16le"])
        .arg(active())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        let _ = std::fs::copy(&src, active());
    }
}

/// Use a sound file the user picked (any common format, first 5 seconds).
pub fn set_custom(src: &Path) -> Result<()> {
    let _ = std::fs::create_dir_all(dir());
    let tmp = dir().join("custom.tmp.wav");
    let ok = util::ffmpeg()
        .args(["-loglevel", "error", "-y", "-i"])
        .arg(src)
        .args(["-vn", "-t", "5", "-ar", "48000", "-ac", "2", "-c:a", "pcm_s16le"])
        .arg(&tmp)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        let _ = std::fs::remove_file(&tmp);
        bail!("couldn't read that sound file");
    }
    std::fs::rename(&tmp, custom_path())?;
    Ok(())
}

pub fn play() {
    let p = active();
    if p.exists() {
        util::play_wav(&p);
    } else {
        util::beep();
    }
}
