//! Every setting, saved as config.json in Rewind's data folder.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    // ----- recording -----
    /// Length of every clip in seconds. 0 = "full session": everything since Rewind started.
    pub clip_seconds: u32,
    /// In full-session mode, keep at most this many hours (oldest is dropped).
    pub session_hours: u32,
    /// 30 or 60.
    pub fps: u32,
    /// Video quality: 480, 720, 1080 or 1440 lines. A smaller monitor is recorded as it is.
    pub resolution: u32,
    /// Which monitor to record (0 = first).
    pub monitor: u32,
    /// Record `monitor2` as well, at the same time.
    pub dual: bool,
    pub monitor2: u32,
    /// What to do when the monitor is in HDR mode: "sdr" (convert, plays everywhere)
    /// or "hdr" (keep it, as 10-bit HEVC).
    pub hdr: String,
    /// Constant-quality value (lower = better picture, bigger files).
    pub quality: u32,
    /// Video encoder: "auto", "nvidia", "amd", "intel" or "cpu".
    pub encoder: String,
    pub hotkey: String,
    /// Apps never given their own track (audio routers that re-play everything).
    pub ignore_apps: Vec<String>,

    // ----- clip sound -----
    pub beep: bool,
    /// 0-100
    pub sound_volume: u32,
    /// Custom clip sound (converted copy in Rewind's data folder). False = built-in.
    pub custom_sound: bool,

    // ----- screenshots -----
    /// Empty = no shortcut (the default: only the button takes screenshots).
    pub shot_hotkey: String,
    /// Which monitor a screenshot shows; -1 = every monitor, one picture each.
    pub shot_monitor: i32,
    /// Folder for screenshots. Empty = <Pictures>\Rewind Screenshots.
    pub shots_dir: String,

    // ----- files -----
    /// Folder clips are saved into. Empty = <Videos>\Clips.
    pub clips_dir: String,
    /// Pack clips nobody opened for `archive_months` into ZIP files.
    pub archive: bool,
    /// 3, 6 or 9.
    pub archive_months: u32,
    /// Also re-encode archived videos so they take much less space.
    pub archive_shrink: bool,

    // ----- sharing -----
    /// "medal", "streamable", "youtube" or "none"
    pub upload_target: String,
    /// Upload every new clip as soon as it's saved.
    pub auto_upload: bool,
    /// Put the link on the clipboard after an upload.
    pub copy_link: bool,
    /// Medal: public (everyone) instead of unlisted (only people with the link).
    pub medal_public: bool,
    /// YouTube: "unlisted", "private" or "public".
    pub youtube_privacy: String,
    /// Random id Rewind sends as its device id to Medal.
    pub client_id: String,

    // ----- app -----
    pub start_with_windows: bool,
    /// Windows notifications for saved clips, screenshots, uploads and updates.
    pub notifications: bool,
    /// Look for a new version on GitHub once a day.
    pub auto_update: bool,
    /// Where feedback goes. Empty = the address built into this version.
    pub feedback_email: String,
    /// Theme, colors and layout. Owned by the page; Rust only stores it.
    pub ui: Value,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            clip_seconds: 120,
            session_hours: 2,
            fps: 60,
            resolution: 1080,
            monitor: 0,
            dual: false,
            monitor2: 1,
            hdr: "sdr".into(),
            quality: 21,
            encoder: "auto".into(),
            hotkey: "F8".into(),
            ignore_apps: [
                "steelseriessonar.exe",
                "steelseriesgg.exe",
                "voicemeeter.exe",
                "voicemeeterpro.exe",
                "voicemeeter8.exe",
                "voicemeeter8x64.exe",
                "voicemeeterpro_x64.exe",
                "voicemeeter_x64.exe",
                "audiorelay.exe",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            beep: true,
            sound_volume: 80,
            custom_sound: false,
            shot_hotkey: String::new(),
            shot_monitor: 0,
            shots_dir: String::new(),
            clips_dir: String::new(),
            archive: false,
            archive_months: 6,
            archive_shrink: false,
            upload_target: "medal".into(),
            auto_upload: false,
            copy_link: true,
            medal_public: false,
            youtube_privacy: "unlisted".into(),
            client_id: String::new(),
            start_with_windows: true,
            notifications: true,
            auto_update: true,
            feedback_email: String::new(),
            ui: Value::Null,
        }
    }
}

pub const RESOLUTIONS: [u32; 4] = [480, 720, 1080, 1440];

fn one_of(value: &mut String, allowed: &[&str]) {
    if !allowed.contains(&value.as_str()) {
        *value = allowed[0].into();
    }
}

impl Config {
    /// Settings that require restarting the recorder when changed.
    pub fn recording_key(&self) -> Value {
        serde_json::json!([
            self.clip_seconds, self.session_hours, self.fps, self.resolution, self.cameras(), self.hdr, self.quality, self.encoder, self.ignore_apps
        ])
    }

    /// The monitors to record: one, or two different ones.
    pub fn cameras(&self) -> Vec<u32> {
        if self.dual && self.monitor2 != self.monitor {
            vec![self.monitor, self.monitor2]
        } else {
            vec![self.monitor]
        }
    }

    pub fn sanitize(&mut self) {
        if self.fps != 30 {
            self.fps = 60;
        }
        if !RESOLUTIONS.contains(&self.resolution) {
            self.resolution = 1080;
        }
        self.session_hours = self.session_hours.clamp(1, 12);
        if self.clip_seconds != 0 {
            self.clip_seconds = self.clip_seconds.clamp(10, 600);
        }
        self.quality = self.quality.clamp(15, 35);
        one_of(&mut self.encoder, &crate::encoder::CHOICES);
        one_of(&mut self.hdr, &["sdr", "hdr"]);
        one_of(&mut self.upload_target, &["medal", "streamable", "youtube", "none"]);
        one_of(&mut self.youtube_privacy, &["unlisted", "private", "public"]);
        self.sound_volume = self.sound_volume.min(100);
        if ![3, 6, 9].contains(&self.archive_months) {
            self.archive_months = 6;
        }
        if self.client_id.len() != 36 {
            self.client_id = random_uuid();
        }
    }
}

fn random_uuid() -> String {
    let mut b = [0u8; 16];
    b.copy_from_slice(&crate::crypto::random(16));
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

pub fn load(data_dir: &Path) -> Config {
    let path = data_dir.join("config.json");
    let mut cfg: Config = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|_| {
            // Damaged file: keep it for a look, start from the defaults.
            let _ = std::fs::copy(&path, data_dir.join("config.damaged.json"));
            Config::default()
        }),
        Err(_) => Config::default(),
    };
    cfg.sanitize();
    save(data_dir, &cfg);
    cfg
}

pub fn save(data_dir: &Path, cfg: &Config) {
    crate::util::write_atomic(&data_dir.join("config.json"), serde_json::to_string_pretty(cfg).unwrap().as_bytes());
}
