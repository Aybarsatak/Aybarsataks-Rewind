use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    /// Length of every clip in seconds. 0 = "full session": everything since Rewind started.
    pub clip_seconds: u32,
    /// In full-session mode, keep at most this many hours (oldest is dropped).
    pub session_hours: u32,
    /// 30 or 60.
    pub fps: u32,
    /// Which monitor to record (0 = first).
    pub monitor: u32,
    /// Constant-quality value (lower = better quality, bigger files).
    pub quality: u32,
    /// Video encoder: "auto", "nvidia", "amd", "intel" or "cpu".
    pub encoder: String,
    pub hotkey: String,
    /// Folder clips are saved into. Empty = <Videos>\Clips.
    pub clips_dir: String,
    /// Play a sound when a clip is saved.
    pub beep: bool,
    /// 0-100
    pub sound_volume: u32,
    /// Custom clip sound (converted copy in Rewind's data folder). Empty = built-in.
    pub custom_sound: bool,
    pub start_with_windows: bool,
    /// "medal", "streamable" or "none"
    pub upload_target: String,
    /// Upload every new clip as soon as it's saved.
    pub auto_upload: bool,
    /// Put the link on the clipboard after an upload.
    pub copy_link: bool,
    /// Medal: public (everyone) instead of unlisted (only people with the link).
    pub medal_public: bool,
    /// Random id Rewind sends as its device id to Medal.
    pub client_id: String,
    /// Apps never given their own track (audio routers that re-play everything).
    pub ignore_apps: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            clip_seconds: 120,
            session_hours: 2,
            fps: 60,
            monitor: 0,
            quality: 21,
            encoder: "auto".into(),
            hotkey: "F8".into(),
            clips_dir: String::new(),
            beep: true,
            sound_volume: 80,
            custom_sound: false,
            start_with_windows: false,
            upload_target: "medal".into(),
            auto_upload: false,
            copy_link: true,
            medal_public: false,
            client_id: String::new(),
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
        }
    }
}

impl Config {
    /// Settings that require restarting the recorder when changed.
    pub fn recording_key(&self) -> (u32, u32, u32, u32, u32, String, Vec<String>) {
        (self.clip_seconds, self.session_hours, self.fps, self.monitor, self.quality, self.encoder.clone(), self.ignore_apps.clone())
    }

    pub fn sanitize(&mut self) {
        if self.fps != 30 {
            self.fps = 60;
        }
        self.session_hours = self.session_hours.clamp(1, 12);
        if self.clip_seconds != 0 {
            self.clip_seconds = self.clip_seconds.clamp(10, 600);
        }
        self.quality = self.quality.clamp(15, 35);
        if !crate::encoder::CHOICES.contains(&self.encoder.as_str()) {
            self.encoder = "auto".into();
        }
        self.sound_volume = self.sound_volume.min(100);
        if !["medal", "streamable", "none"].contains(&self.upload_target.as_str()) {
            self.upload_target = "medal".into();
        }
        if self.client_id.len() != 36 {
            self.client_id = random_uuid();
        }
    }
}

fn random_uuid() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut bytes = [0u8; 16];
    for (i, chunk) in bytes.chunks_mut(8).enumerate() {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        h.write_usize(i);
        chunk.copy_from_slice(&h.finish().to_le_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

pub fn load(data_dir: &Path) -> Config {
    let path = data_dir.join("config.json");
    let mut cfg: Config = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    cfg.sanitize();
    save(data_dir, &cfg);
    cfg
}

pub fn save(data_dir: &Path, cfg: &Config) {
    let _ = std::fs::write(data_dir.join("config.json"), serde_json::to_string_pretty(cfg).unwrap());
}
