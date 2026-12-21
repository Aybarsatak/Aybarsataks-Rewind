//! Clip library: clips are plain MP4 files in the clips folder. Everything else
//! (edits, categories, game, upload links) lives in library.json and never
//! touches the original files.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use crate::util;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct TrackInfo {
    pub id: String,
    pub label: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Upload {
    pub target: String,
    pub url: String,
    pub at: u64,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Meta {
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub sent: bool,
    /// The editor project (cuts, volumes, overlays, sounds, fades) as JSON.
    #[serde(default)]
    pub edit: Option<Value>,
    #[serde(default)]
    pub tracks: Vec<TrackInfo>,
    #[serde(default)]
    pub game: Option<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub uploads: Vec<Upload>,
}

#[derive(Serialize, Deserialize, Default)]
struct Db {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    clips: HashMap<String, Meta>,
}

pub struct Library {
    pub clips: PathBuf,
    pub ready: PathBuf,
    pub thumbs: PathBuf,
    pub cache: PathBuf,
    pub assets: PathBuf,
    pub exports: PathBuf,
    db_path: PathBuf,
    db: Mutex<Db>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Turn the first version's edit ({start,end,desk,mic}) into a project.
fn migrate_edit(e: &Value) -> Value {
    if e.get("segments").is_some() {
        return e.clone();
    }
    let s = e["start"].as_f64().unwrap_or(0.0);
    let en = e["end"].as_f64().unwrap_or(0.0);
    json!({
        "segments": [[s, en]],
        "volumes": { "pc": e["desk"].as_f64().unwrap_or(1.0), "mic": e["mic"].as_f64().unwrap_or(1.0) },
    })
}

impl Library {
    pub fn new(clips: PathBuf, data: &Path) -> Self {
        let ready = clips.join("Exports");
        let thumbs = data.join("thumbs");
        let cache = data.join("cache");
        let assets = data.join("assets");
        let exports = data.join("exports");
        let _ = std::fs::remove_dir_all(&cache);
        let _ = std::fs::remove_dir_all(&exports);
        for d in [&clips, &ready, &thumbs, &cache, &assets, &exports] {
            let _ = std::fs::create_dir_all(d);
        }
        let db_path = data.join("library.json");
        let text = std::fs::read_to_string(&db_path).unwrap_or_default();
        let mut db: Db = match serde_json::from_str::<Db>(&text) {
            Ok(d) if d.version >= 2 => d,
            _ => Db { version: 2, categories: Vec::new(), clips: serde_json::from_str(&text).unwrap_or_default() },
        };
        db.version = 2;
        for m in db.clips.values_mut() {
            if let Some(e) = &m.edit {
                m.edit = Some(migrate_edit(e));
            }
        }
        Self { clips, ready, thumbs, cache, assets, exports, db_path, db: Mutex::new(db) }
    }

    fn save(&self, db: &Db) {
        let _ = std::fs::write(&self.db_path, serde_json::to_string(db).unwrap());
    }

    pub fn clip_path(&self, name: &str) -> Result<PathBuf> {
        if !util::safe_name(name) {
            bail!("bad clip name");
        }
        let p = self.clips.join(name);
        if !p.exists() {
            bail!("clip not found: {name}");
        }
        Ok(p)
    }

    pub fn meta(&self, name: &str) -> Meta {
        self.db.lock().unwrap().clips.get(name).cloned().unwrap_or_default()
    }

    pub fn thumb_path(&self, name: &str) -> PathBuf {
        self.thumbs.join(format!("{name}.jpg"))
    }

    /// "Counter-Strike 2 2026-12-21 14-03-22.mp4" (or "Clip ..." when no game is known).
    pub fn new_clip_name(&self, game: Option<&str>) -> String {
        let prefix: String = game
            .unwrap_or("Clip")
            .chars()
            .map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { ' ' } else { c })
            .collect::<String>()
            .trim()
            .chars()
            .take(40)
            .collect();
        let prefix = if prefix.is_empty() { "Clip".to_string() } else { prefix };
        let stamp = util::local_stamp();
        let mut name = format!("{prefix} {stamp}.mp4");
        let mut k = 2;
        while self.clips.join(&name).exists() {
            name = format!("{prefix} {stamp} ({k}).mp4");
            k += 1;
        }
        name
    }

    pub fn register(&self, name: &str, duration: f64, tracks: Vec<TrackInfo>, game: Option<(String, String)>) {
        let mut db = self.db.lock().unwrap();
        let m = db.clips.entry(name.to_string()).or_default();
        m.duration = duration;
        m.tracks = tracks;
        m.game = game.map(|g| g.1);
        self.save(&db);
    }

    pub fn make_thumb(&self, name: &str) {
        let src = self.clips.join(name);
        let _ = util::ffmpeg()
            .args(["-loglevel", "error", "-y", "-sseof", "-3", "-i"])
            .arg(&src)
            .args(["-frames:v", "1", "-vf", "scale=480:-2", "-q:v", "5"])
            .arg(self.thumb_path(name))
            .status();
    }

    pub fn list(&self) -> Value {
        let mut files: Vec<(String, u64, u64)> = std::fs::read_dir(&self.clips)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.path().extension().map(|x| x.eq_ignore_ascii_case("mp4")).unwrap_or(false))
                    .filter_map(|e| {
                        let md = e.metadata().ok()?;
                        let ms = md.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64;
                        Some((e.file_name().to_string_lossy().into_owned(), ms, md.len()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        files.sort_by(|a, b| b.1.cmp(&a.1));

        let mut out = Vec::new();
        let mut changed = false;
        let mut db = self.db.lock().unwrap();
        for (name, ms, size) in files {
            let m = db.clips.entry(name.clone()).or_default();
            if m.duration <= 0.0 || m.tracks.is_empty() {
                let p = probe(&self.clips.join(&name));
                m.duration = p.duration;
                if m.tracks.is_empty() {
                    // Clips from the first version: desktop + mic.
                    m.tracks = (0..p.audio_streams)
                        .map(|i| match i {
                            0 => TrackInfo { id: "pc".into(), label: "PC audio".into() },
                            1 => TrackInfo { id: "mic".into(), label: "Microphone".into() },
                            n => TrackInfo { id: format!("a{n}"), label: format!("Track {}", n + 1) },
                        })
                        .collect();
                }
                changed = true;
            }
            let m = m.clone();
            if !self.thumb_path(&name).exists() {
                self.make_thumb(&name);
            }
            out.push(json!({
                "name": name, "modified": ms, "size": size, "duration": m.duration, "sent": m.sent,
                "edit": m.edit, "tracks": m.tracks, "game": m.game, "categories": m.categories, "uploads": m.uploads,
            }));
        }
        if changed {
            self.save(&db);
        }
        json!({ "clips": out, "categories": db.categories })
    }

    /// Split the clip's audio tracks into small side files so the editor can mix them live.
    pub fn prepare(&self, name: &str) -> Result<Value> {
        let src = self.clip_path(name)?;
        let meta = self.meta(name);
        let mut files = Vec::new();
        let mut c = util::ffmpeg();
        c.args(["-loglevel", "error", "-y", "-i"]).arg(&src);
        let mut need = false;
        for (i, _) in meta.tracks.iter().enumerate() {
            let f = format!("{name}.a{i}.m4a");
            if !self.cache.join(&f).exists() {
                c.args(["-map", &format!("0:a:{i}?"), "-c", "copy", "-vn"]).arg(self.cache.join(&f));
                need = true;
            }
            files.push(f);
        }
        if need && !c.status()?.success() {
            bail!("could not read the audio tracks");
        }
        Ok(json!({ "files": files, "tracks": meta.tracks }))
    }

    pub fn save_edit(&self, name: &str, edit: Option<Value>) -> Result<()> {
        self.clip_path(name)?;
        let mut db = self.db.lock().unwrap();
        db.clips.entry(name.to_string()).or_default().edit = edit;
        self.save(&db);
        Ok(())
    }

    pub fn delete(&self, names: &[String]) -> Result<()> {
        let mut paths = Vec::new();
        for n in names {
            paths.push(self.clip_path(n)?);
        }
        if !util::recycle(&paths) {
            bail!("could not move clips to the Recycle Bin");
        }
        let mut db = self.db.lock().unwrap();
        for n in names {
            db.clips.remove(n);
            let _ = std::fs::remove_file(self.thumb_path(n));
        }
        self.save(&db);
        Ok(())
    }

    pub fn rename(&self, old: &str, new_title: &str) -> Result<String> {
        let src = self.clip_path(old)?;
        let clean: String = new_title
            .trim()
            .chars()
            .map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c })
            .collect();
        let clean = clean.trim_end_matches(['.', ' ']).to_string();
        if clean.is_empty() {
            bail!("name can't be empty");
        }
        let new = format!("{clean}.mp4");
        if new == old {
            return Ok(new);
        }
        let dst = self.clips.join(&new);
        if dst.exists() {
            bail!("a clip with that name already exists");
        }
        std::fs::rename(&src, &dst).context("rename failed (is the clip open somewhere?)")?;
        let _ = std::fs::rename(self.thumb_path(old), self.thumb_path(&new));
        let mut db = self.db.lock().unwrap();
        if let Some(v) = db.clips.remove(old) {
            db.clips.insert(new.clone(), v);
        }
        self.save(&db);
        Ok(new)
    }

    // ----- categories -----

    pub fn add_category(&self, cat: &str) -> Result<()> {
        let cat = cat.trim();
        if cat.is_empty() || cat.len() > 40 {
            bail!("category names must be 1-40 characters");
        }
        let mut db = self.db.lock().unwrap();
        if !db.categories.iter().any(|c| c.eq_ignore_ascii_case(cat)) {
            db.categories.push(cat.to_string());
        }
        self.save(&db);
        Ok(())
    }

    pub fn rename_category(&self, old: &str, new: &str) -> Result<()> {
        let new = new.trim();
        if new.is_empty() || new.len() > 40 {
            bail!("category names must be 1-40 characters");
        }
        let mut db = self.db.lock().unwrap();
        for c in db.categories.iter_mut() {
            if c == old {
                *c = new.to_string();
            }
        }
        for m in db.clips.values_mut() {
            for c in m.categories.iter_mut() {
                if c == old {
                    *c = new.to_string();
                }
            }
        }
        self.save(&db);
        Ok(())
    }

    pub fn delete_category(&self, cat: &str) {
        let mut db = self.db.lock().unwrap();
        db.categories.retain(|c| c != cat);
        for m in db.clips.values_mut() {
            m.categories.retain(|c| c != cat);
        }
        self.save(&db);
    }

    pub fn set_category(&self, names: &[String], cat: &str, on: bool) {
        let mut db = self.db.lock().unwrap();
        for n in names {
            let m = db.clips.entry(n.clone()).or_default();
            m.categories.retain(|c| c != cat);
            if on {
                m.categories.push(cat.to_string());
            }
        }
        self.save(&db);
    }

    // ----- sharing -----

    pub fn add_upload(&self, name: &str, target: &str, url: &str) {
        let mut db = self.db.lock().unwrap();
        db.clips.entry(name.to_string()).or_default().uploads.push(Upload { target: target.into(), url: url.into(), at: now_ms() });
        self.save(&db);
    }

    pub fn mark_sent(&self, name: &str) {
        let mut db = self.db.lock().unwrap();
        db.clips.entry(name.to_string()).or_default().sent = true;
        self.save(&db);
    }

    /// Copy an image or sound into Rewind's asset folder for the editor.
    pub fn import_asset(&self, src: &Path) -> Result<Value> {
        let ext = src.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let kind = match ext.as_str() {
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" => "image",
            "mp3" | "wav" | "ogg" | "m4a" | "aac" | "flac" | "opus" => "audio",
            _ => bail!("unsupported file type .{ext}"),
        };
        let id = format!("{:x}.{ext}", util::qpc_hns());
        std::fs::copy(src, self.assets.join(&id)).context("could not copy the file")?;
        let p = probe(&self.assets.join(&id));
        Ok(json!({
            "asset": id, "kind": kind,
            "name": src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            "duration": p.duration, "width": p.width, "height": p.height,
        }))
    }

    /// Store a picture the editor made (text overlays are drawn in the page).
    pub fn save_png_asset(&self, data_url: &str) -> Result<String> {
        use base64::Engine;
        let b64 = data_url.split_once("base64,").map(|x| x.1).unwrap_or(data_url);
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64).context("bad image data")?;
        let id = format!("{:x}.png", util::qpc_hns());
        std::fs::write(self.assets.join(&id), bytes)?;
        Ok(id)
    }
}

pub struct Probe {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub audio_streams: usize,
}

/// Read basic facts from FFmpeg's banner.
pub fn probe(path: &Path) -> Probe {
    let mut p = Probe { duration: 0.0, width: 0, height: 0, audio_streams: 0 };
    let Ok(o) = util::ffmpeg().arg("-i").arg(path).output() else { return p };
    let s = String::from_utf8_lossy(&o.stderr);
    if let Some(i) = s.find("Duration: ") {
        let t = s[i + 10..].split(',').next().unwrap_or("");
        let v: Vec<f64> = t.split(':').filter_map(|x| x.trim().parse().ok()).collect();
        if v.len() == 3 {
            p.duration = v[0] * 3600.0 + v[1] * 60.0 + v[2];
        }
    }
    for line in s.lines().filter(|l| l.contains("Stream #")) {
        if line.contains("Audio:") {
            p.audio_streams += 1;
        }
        if line.contains("Video:") && p.width == 0 {
            for tok in line.split([' ', ',']) {
                if let Some((w, h)) = tok.split_once('x') {
                    if let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.trim_end_matches(']').parse::<u32>()) {
                        if w > 1 && h > 1 {
                            p.width = w;
                            p.height = h;
                            break;
                        }
                    }
                }
            }
        }
    }
    p
}
