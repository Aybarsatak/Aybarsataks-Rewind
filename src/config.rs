//! Every setting, saved as config.json in Rewind's data folder.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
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
    /// Rewind's own small pop-up for a saved clip or screenshot.
    pub popup: bool,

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
    /// Who sees clips on Medal: "unlisted" (people with the link), "public" or "private".
    pub medal_privacy: String,
    /// What this was before version 4.
    #[serde(skip_serializing)]
    pub medal_public: bool,
    /// YouTube: "unlisted", "private" or "public".
    pub youtube_privacy: String,
    /// Random id Rewind sends as its device id to Medal.
    pub client_id: String,

    // ----- friends and messages (all of it on Medal) -----
    /// Show friends, messages and notifications at all.
    pub social: bool,
    /// Also hear about messages and news while the window is closed.
    pub social_background: bool,
    /// Pop-ups for these kinds of news.
    pub alert_requests: bool,
    pub alert_messages: bool,
    pub alert_comments: bool,
    pub alert_replies: bool,
    pub alert_likes: bool,
    pub alert_tags: bool,
    /// Look for new clips of friends now and then, and tell about them.
    pub alert_friend_clips: bool,
    /// No pop-ups about people while a game is in front; a short summary afterwards.
    pub quiet_in_game: bool,

    // ----- games -----
    /// Find out which game a new clip belongs to.
    pub detect_games: bool,

    // ----- extra clip settings -----
    /// The extras that are switched on, by name.
    pub lab: BTreeMap<String, bool>,
    /// A shortcut that marks the moment without saving a clip.
    pub mark_hotkey: String,
    /// How many kills in a row are worth a clip.
    pub auto_kills: u32,
    /// How big a file for Discord may be, in MB.
    pub discord_mb: u32,

    // ----- app -----
    pub start_with_windows: bool,
    /// Windows notifications for uploads.
    pub notifications: bool,
    /// Look for a new version on GitHub now and then, and say so when there is one.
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
            popup: true,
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
            medal_privacy: String::new(),
            medal_public: false,
            youtube_privacy: "unlisted".into(),
            client_id: String::new(),
            social: true,
            social_background: true,
            alert_requests: true,
            alert_messages: true,
            alert_comments: true,
            alert_replies: true,
            alert_likes: true,
            alert_tags: true,
            alert_friend_clips: false,
            quiet_in_game: true,
            detect_games: true,
            lab: BTreeMap::new(),
            mark_hotkey: String::new(),
            auto_kills: 3,
            discord_mb: 20,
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
            self.clip_seconds, self.session_hours, self.fps, self.resolution, self.cameras(), self.quality, self.encoder, self.ignore_apps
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

    /// Is this extra switched on?
    pub fn lab(&self, name: &str) -> bool {
        self.lab.get(name).copied().unwrap_or(false)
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
        one_of(&mut self.upload_target, &["medal", "streamable", "youtube", "none"]);
        one_of(&mut self.youtube_privacy, &["unlisted", "private", "public"]);
        if self.medal_privacy.is_empty() && self.medal_public {
            self.medal_privacy = "public".into();
        }
        self.medal_public = false;
        one_of(&mut self.medal_privacy, &["unlisted", "public", "private"]);
        self.sound_volume = self.sound_volume.min(100);
        self.auto_kills = self.auto_kills.clamp(2, 5);
        if self.discord_mb != 50 {
            self.discord_mb = 20;
        }
        if ![3, 6, 9].contains(&self.archive_months) {
            self.archive_months = 6;
        }
        if self.client_id.len() != 36 {
            self.client_id = random_uuid();
        }
    }
}

pub fn random_uuid() -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn read(s: &str) -> Config {
        let mut c: Config = serde_json::from_str(s).unwrap();
        c.sanitize();
        c
    }

    #[test]
    fn settings_of_older_versions() {
        // Until version 4 there was only "public or not".
        assert_eq!(read(r#"{"medal_public": true}"#).medal_privacy, "public");
        assert_eq!(read(r#"{"medal_public": false}"#).medal_privacy, "unlisted");
        assert_eq!(read(r#"{"medal_public": true, "medal_privacy": "private"}"#).medal_privacy, "private");
        // None of the extras switches itself on.
        let c = read(r#"{"hotkey": "F9", "clip_seconds": 300, "something_old": [1]}"#);
        assert!(c.lab.is_empty() && !c.lab("auto_cs2") && c.mark_hotkey.is_empty());
        assert_eq!((c.hotkey.as_str(), c.clip_seconds), ("F9", 300));
        assert!(!serde_json::to_string(&c).unwrap().contains("medal_public"));
    }

    #[test]
    fn nonsense_becomes_something_usable() {
        let c = read(r#"{"fps": 144, "resolution": 9000, "discord_mb": 7, "auto_kills": 40, "medal_privacy": "everyone", "upload_target": "x", "archive_months": 1}"#);
        assert_eq!((c.fps, c.resolution, c.discord_mb, c.auto_kills, c.archive_months), (60, 1080, 20, 5, 6));
        assert_eq!((c.medal_privacy.as_str(), c.upload_target.as_str(), c.client_id.len()), ("unlisted", "medal", 36));
    }
}
