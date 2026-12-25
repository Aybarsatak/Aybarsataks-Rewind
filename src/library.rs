//! Clip library: clips are plain MP4 files in the clips folder. Everything else
//! (edits, categories, game, upload links, archive entries) lives in library.json and
//! never touches the original files.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::games::{self, Found};
use crate::util::{self, now_ms};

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
    /// The site's own id for it (Medal: needed to read its comments).
    #[serde(default)]
    pub id: String,
}

/// Where an archived clip went.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Archived {
    /// ZIP file, relative to the archive folder.
    pub file: String,
    pub at: u64,
    /// The clip's size before, and the ZIP's size.
    pub before: u64,
    pub after: u64,
    /// The clip file's own date.
    pub modified: u64,
    /// The video was re-encoded to save space.
    pub shrunk: bool,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Meta {
    pub duration: f64,
    pub sent: bool,
    /// The editor project (see render.rs) as JSON.
    pub edit: Option<Value>,
    pub tracks: Vec<TrackInfo>,
    pub game: Option<String>,
    /// The program the game was recognized by, if Rewind did that.
    pub exe: String,
    pub categories: Vec<String>,
    pub uploads: Vec<Upload>,
    pub favorite: bool,
    /// Clips saved by the same key press (two monitors) share this.
    pub session: String,
    /// Which monitor it shows (1, 2, ...) when two were recorded; 0 = the only one.
    pub monitor: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: String,
    /// An imported HDR video (from a phone, for example). Rewind itself never records HDR.
    pub hdr: bool,
    /// Last time it was opened, shared or changed in Rewind.
    pub used: u64,
    pub imported: bool,
    pub archived: Option<Archived>,
    /// Medal friends who are in it.
    pub tagged: Vec<Friend>,
    /// Moments worth jumping to.
    pub marks: Vec<Mark>,
    /// Windows blacked out a protected video in it.
    pub hidden: bool,
    /// Programs that aren't in its sound, because they had a sound device to themselves.
    pub unheard: Vec<String>,
    /// Rewind saved it by itself.
    pub auto: bool,
    /// Rewind saved it by itself, and nobody has looked at it yet.
    pub fresh: bool,
    /// The user wants to keep it: they said so, or gave it a name.
    pub kept: bool,
}

/// A moment in a clip: how many seconds in, and what happened.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Mark {
    pub at: f64,
    pub text: String,
    /// What it was ("triple headshot"), in the words of assets/games.json, if a game said so.
    pub kind: String,
}

/// A friend on Medal.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Friend {
    pub id: String,
    pub name: String,
    /// Address of their picture on Medal, or empty.
    pub picture: String,
}

impl Meta {
    /// Can the editor's player show the file itself, or does it need a preview copy?
    pub fn playable(&self) -> bool {
        !self.hdr && matches!(self.codec.as_str(), "h264" | "vp8" | "vp9" | "av1")
    }

    /// A clip nobody asked for and nobody did anything with, so it may go when space gets short.
    pub fn loose(&self) -> bool {
        self.auto && !self.kept && self.archived.is_none() && !self.favorite && !self.sent && self.edit.is_none() && self.uploads.is_empty() && self.categories.is_empty() && self.tagged.is_empty()
    }
}

/// A freshly recorded clip.
pub struct NewClip<'a> {
    pub name: &'a str,
    pub duration: f64,
    pub tracks: Vec<TrackInfo>,
    pub game: Option<Found>,
    pub marks: Vec<Mark>,
    /// Rewind saved it by itself.
    pub auto: bool,
    pub session: String,
    pub monitor: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Windows blacked out a protected video in it.
    pub hidden: bool,
    /// Programs that aren't in its sound, because they had a sound device to themselves.
    pub unheard: Vec<String>,
}

/// An editor project that isn't tied to one clip.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Project {
    pub name: String,
    pub edit: Value,
    pub created: u64,
    pub modified: u64,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Db {
    version: u32,
    categories: Vec<String>,
    /// Games added by hand. They stay in the list without a clip.
    games: Vec<String>,
    /// What the user said about programs: their game, or nothing when they're none.
    programs: BTreeMap<String, String>,
    clips: HashMap<String, Meta>,
    projects: BTreeMap<String, Project>,
}

pub struct Library {
    pub clips: PathBuf,
    pub ready: PathBuf,
    pub thumbs: PathBuf,
    pub cache: PathBuf,
    pub assets: PathBuf,
    pub exports: PathBuf,
    /// The games' icons.
    pub games: PathBuf,
    db_path: PathBuf,
    db: Mutex<Db>,
    /// Thumbnails are made one at a time, when they're first looked at.
    thumbing: Mutex<()>,
}

pub const VIDEO_EXTS: [&str; 12] = ["mp4", "mov", "mkv", "webm", "avi", "m4v", "ts", "mts", "wmv", "flv", "mpg", "mpeg"];
pub const IMAGE_EXTS: [&str; 5] = ["png", "jpg", "jpeg", "webp", "bmp"];
pub const AUDIO_EXTS: [&str; 7] = ["mp3", "wav", "ogg", "m4a", "aac", "flac", "opus"];

/// Bring an older edit up to the current project format (version 3).
fn migrate_edit(clip: &str, e: &Value, duration: f64) -> Value {
    if e["v"].as_u64() == Some(3) {
        return e.clone();
    }
    let (segments, volumes) = if e.get("segments").is_some() {
        (e["segments"].clone(), e["volumes"].clone())
    } else {
        // The very first version: {start, end, desk, mic}.
        let vol = |k: &str| e[k].as_f64().unwrap_or(1.0);
        (json!([[e["start"].as_f64().unwrap_or(0.0), e["end"].as_f64().unwrap_or(0.0)]]), json!({ "pc": vol("desk"), "mic": vol("mic") }))
    };
    let mut items: Vec<Value> = segments
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| Some((s[0].as_f64()?, s[1].as_f64()?)))
        .filter(|(a, b)| b - a > 0.05)
        .map(|(a, b)| json!({ "kind": "clip", "name": clip, "in": a, "out": b }))
        .collect();
    if items.is_empty() {
        items.push(json!({ "kind": "clip", "name": clip, "in": 0.0, "out": duration }));
    }
    let list = |k: &str| e.get(k).filter(|v| v.is_array()).cloned().unwrap_or(json!([]));
    json!({
        "v": 3, "aspect": "auto", "items": items, "volumes": if volumes.is_object() { volumes } else { json!({}) },
        "overlays": list("overlays"), "sounds": list("sounds"), "fadeIn": e["fadeIn"].as_f64().unwrap_or(0.0), "fadeOut": e["fadeOut"].as_f64().unwrap_or(0.0),
    })
}

/// Does this edit leave the clip exactly as it was recorded?
fn unedited(clip: &str, e: &Value, duration: f64) -> bool {
    let empty = |k: &str| e[k].as_array().is_none_or(|a| a.is_empty());
    let zero = |k: &str| e[k].as_f64().unwrap_or(0.0) == 0.0;
    let one = |v: &Value| v.as_f64().unwrap_or(1.0) == 1.0;
    let [it] = e["items"].as_array().map(|a| a.as_slice()).unwrap_or_default() else { return false };
    it["kind"] == "clip" && it["name"] == clip && it["in"].as_f64().unwrap_or(0.0) < 0.04 && it["out"].as_f64().unwrap_or(0.0) > duration - 0.04
        && one(&it["speed"]) && one(&it["volume"]) && it["muted"] != true
        && empty("overlays") && empty("sounds") && empty("media") && zero("fadeIn") && zero("fadeOut")
        && e["aspect"].as_str().unwrap_or("auto") == "auto" && e["volumes"].as_object().is_none_or(|v| v.values().all(one))
}

/// Is this the id of a track without a name ("a2")?
fn numbered(id: &str) -> bool {
    id.strip_prefix('a').is_some_and(|n| n.parse::<u32>().is_ok())
}

/// Point every use of a clip in a project at its new name.
fn rename_in_edit(e: &mut Value, old: &str, new: &str) -> bool {
    let mut hit = false;
    for list in ["items", "media"] {
        for it in e[list].as_array_mut().into_iter().flatten() {
            if it["kind"] == "clip" && it["name"] == old {
                it["name"] = json!(new);
                hit = true;
            }
        }
    }
    hit
}

fn clean_title(t: &str) -> String {
    let c: String = t.trim().chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c }).take(120).collect();
    c.trim_end_matches(['.', ' ']).to_string()
}

/// The title a clip gets when it's shared: its name without ".mp4" or a " (2)" counter.
pub fn share_title(name: &str) -> String {
    let t = name.strip_suffix(".mp4").unwrap_or(name);
    if let Some((base, n)) = t.rsplit_once(" (") {
        if n.strip_suffix(')').is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit())) && !base.trim().is_empty() {
            return base.trim().into();
        }
    }
    t.into()
}

impl Library {
    pub fn new(clips: PathBuf, data: &Path) -> Self {
        let dir = |n: &str| data.join(n);
        let (thumbs, cache, assets, exports, games) = (dir("thumbs"), dir("cache"), dir("assets"), dir("exports"), dir("games"));
        let ready = clips.join("Exports");
        // Leftovers of the last run: previews, half-finished exports and saves.
        let _ = std::fs::remove_dir_all(&cache);
        let _ = std::fs::remove_dir_all(&exports);
        for d in [&clips, &ready, &thumbs, &cache, &assets, &exports] {
            let _ = std::fs::create_dir_all(d);
        }
        for e in std::fs::read_dir(&clips).into_iter().flatten().flatten() {
            if e.path().extension().is_some_and(|x| x == "saving") {
                let _ = std::fs::remove_file(e.path());
            }
        }
        let db_path = data.join("library.json");
        let text = std::fs::read_to_string(&db_path).unwrap_or_default();
        let mut db: Db = match serde_json::from_str::<Db>(&text) {
            Ok(d) if d.version >= 2 => d,
            _ => Db { clips: serde_json::from_str(&text).unwrap_or_default(), ..Default::default() },
        };
        if db.version < 4 {
            // Tracks that were only numbered get the name of their app from the file.
            for m in db.clips.values_mut().filter(|m| !m.imported && m.tracks.iter().any(|t| numbered(&t.id))) {
                m.tracks.clear();
                m.codec.clear();
            }
        }
        if db.version < 3 {
            if !text.is_empty() {
                let _ = std::fs::write(data.join("library.v2-backup.json"), &text);
            }
            for (name, m) in db.clips.iter_mut() {
                if let Some(e) = &m.edit {
                    m.edit = Some(migrate_edit(name, e, m.duration));
                }
            }
        }
        if db.version < 5 {
            // One spelling for each game, and no more browsers among them.
            let mut changed = false;
            for m in db.clips.values_mut() {
                let g = m.game.as_deref().map(games::tidy).filter(|g| !g.is_empty() && !games::wrong(g));
                changed |= g != m.game;
                m.game = g;
            }
            if changed {
                let _ = std::fs::write(data.join("library.v4-backup.json"), &text);
            }
        }
        db.version = 5;
        let lib = Self { clips, ready, thumbs, cache, assets, exports, games, db_path, db: Mutex::new(db), thumbing: Mutex::new(()) };
        lib.drop_unused_assets();
        lib
    }

    fn save(&self, db: &Db) {
        util::write_atomic(&self.db_path, serde_json::to_string(db).unwrap().as_bytes());
    }

    /// Change one clip's details and save.
    pub fn update<T>(&self, name: &str, f: impl FnOnce(&mut Meta) -> T) -> T {
        let mut db = self.db.lock().unwrap();
        let r = f(db.clips.entry(name.to_string()).or_default());
        self.save(&db);
        r
    }

    /// Remember that a clip was used just now (keeps it from being archived).
    pub fn touch(&self, name: &str) {
        self.update(name, |m| m.used = now_ms());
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

    /// A clip's details, filling in what isn't known yet from the file.
    pub fn meta(&self, name: &str) -> Meta {
        let m = self.db.lock().unwrap().clips.get(name).cloned().unwrap_or_default();
        if m.archived.is_none() && (m.duration <= 0.0 || m.codec.is_empty()) {
            let file = self.clips.join(name);
            let p = probe(&file);
            // New here: the file may say which game it is.
            let game = if m.duration <= 0.0 && m.game.is_none() { games::guess(&file, &p.note, &self.game_names()) } else { None };
            return self.update(name, |m| {
                m.game = m.game.take().or(game);
                m.duration = if p.duration > 0.0 { p.duration } else { m.duration };
                if m.tracks.is_empty() {
                    let imported = m.imported;
                    m.tracks = (0..p.audio_streams)
                        .map(|i| match i {
                            0 if imported => TrackInfo { id: "video".into(), label: "Video sound".into() },
                            // Clips from the first version: desktop + mic.
                            0 => TrackInfo { id: "pc".into(), label: "PC audio".into() },
                            1 if !imported => TrackInfo { id: "mic".into(), label: "Microphone".into() },
                            // Then one per app. Its name is in the file, if Rewind 2.1 or newer made it.
                            n if !imported => match p.audio_names.get(n).filter(|s| !s.is_empty()) {
                                Some(app) => TrackInfo { id: format!("app:{}", app.to_lowercase()), label: app.clone() },
                                None => TrackInfo { id: format!("app:{n}"), label: format!("App {}", n - 1) },
                            },
                            n => TrackInfo { id: format!("a{n}"), label: format!("Track {}", n + 1) },
                        })
                        .collect();
                    // An edit keeps the volumes it had under the old numbers.
                    if let Some(v) = m.edit.as_mut().and_then(|e| e["volumes"].as_object_mut()) {
                        for (n, t) in m.tracks.iter().enumerate() {
                            if let Some(x) = v.remove(&format!("a{n}")) {
                                v.insert(t.id.clone(), x);
                            }
                        }
                    }
                }
                (m.width, m.height, m.hdr) = (p.width, p.height, p.hdr);
                m.fps = p.fps.round() as u32;
                m.codec = if p.codec.is_empty() { "unknown".into() } else { p.codec.clone() };
                m.clone()
            });
        }
        m
    }

    fn free(&self, db: &Db, file: &str) -> bool {
        !self.clips.join(file).exists() && db.clips.get(file).is_none_or(|m| m.archived.is_none())
    }

    /// `base`.mp4, or `base` (2).mp4 and so on if that's taken.
    pub fn free_name(&self, base: &str) -> String {
        let db = self.db.lock().unwrap();
        let mut name = format!("{base}.mp4");
        let mut k = 2;
        while !self.free(&db, &name) {
            name = format!("{base} ({k}).mp4");
            k += 1;
        }
        name
    }

    /// Names for a new recording: "untitled", or "Clip 3 - Monitor 1" and
    /// "Clip 3 - Monitor 2" when two monitors were recorded together. `base` is what to
    /// call it instead, if there's something better.
    pub fn new_clip_names(&self, monitors: &[u32], base: Option<&str>) -> Vec<String> {
        if let Some(b) = base.map(clean_title).filter(|b| !b.is_empty()) {
            if monitors.is_empty() {
                return vec![self.free_name(&b)];
            }
            // The clips of one recording keep the same number.
            let set = |k: u32| monitors.iter().map(|m| format!("{b}{} - Monitor {m}.mp4", if k > 1 { format!(" {k}") } else { String::new() })).collect::<Vec<_>>();
            let db = self.db.lock().unwrap();
            return (1..).map(set).find(|l| l.iter().all(|n| self.free(&db, n))).unwrap_or_default();
        }
        if monitors.is_empty() {
            return vec![self.free_name("untitled")];
        }
        let number = |s: &str| s.strip_prefix("Clip ")?.split_once(" - Monitor ")?.0.parse::<u32>().ok();
        let files = std::fs::read_dir(&self.clips).into_iter().flatten().flatten().filter_map(|e| number(&e.file_name().to_string_lossy()));
        let known = self.db.lock().unwrap().clips.iter().filter(|(_, m)| m.archived.is_some()).filter_map(|(n, _)| number(n)).max();
        let n = files.max().max(known).unwrap_or(0) + 1;
        monitors.iter().map(|m| format!("Clip {n} - Monitor {m}.mp4")).collect()
    }

    pub fn register(&self, c: NewClip) {
        {
            let mut db = self.db.lock().unwrap();
            // Starts clean: the name may have belonged to a deleted clip.
            let m = Meta {
                duration: c.duration,
                tracks: c.tracks,
                exe: c.game.as_ref().map(|g| g.exe()).unwrap_or_default(),
                game: c.game.map(|g| g.game),
                marks: c.marks,
                auto: c.auto,
                fresh: c.auto,
                session: c.session,
                monitor: c.monitor,
                width: c.width,
                height: c.height,
                fps: c.fps,
                hidden: c.hidden,
                unheard: c.unheard,
                codec: "h264".into(),
                used: now_ms(),
                ..Default::default()
            };
            db.clips.insert(c.name.to_string(), m);
            self.save(&db);
        }
        let _ = std::fs::remove_file(self.thumb_path(c.name));
        self.make_thumb(c.name);
    }

    // ----- thumbnails -----

    pub fn thumb_path(&self, name: &str) -> PathBuf {
        self.thumbs.join(format!("{name}.jpg"))
    }

    /// The clip's thumbnail file, made now if it doesn't exist yet.
    pub fn thumb(&self, name: &str) -> PathBuf {
        let p = self.thumb_path(name);
        if !p.exists() && self.clips.join(name).exists() {
            let _one = self.thumbing.lock().unwrap_or_else(|e| e.into_inner());
            if !p.exists() {
                self.make_thumb(name);
            }
        }
        p
    }

    fn make_thumb(&self, name: &str) {
        let hdr = self.db.lock().unwrap().clips.get(name).is_some_and(|m| m.hdr);
        let map = if hdr { crate::render::TONE_MAP.to_string() + "," } else { String::new() };
        make_picture(&self.clips.join(name), &["-sseof", "-3"], &format!("scale=480:-2,{map}format=yuvj420p"), &self.thumb_path(name));
    }

    // ----- listing -----

    pub fn list(&self) -> Value {
        let mut files: Vec<(String, u64, u64)> = std::fs::read_dir(&self.clips)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("mp4")))
            .filter_map(|e| {
                let md = e.metadata().ok()?;
                Some((e.file_name().to_string_lossy().into_owned(), util::modified_ms(&md), md.len()))
            })
            .collect();
        files.sort_by(|a, b| b.1.cmp(&a.1));
        let row = |name: &str, ms: u64, size: u64, m: &Meta| {
            json!({
                "name": name, "modified": ms, "size": size, "duration": m.duration, "sent": m.sent, "edited": m.edit.is_some(), "tracks": m.tracks.len(),
                "audio": m.tracks, "volumes": m.edit.as_ref().map(|e| &e["volumes"]), "tagged": m.tagged, "marks": m.marks, "hidden": m.hidden, "unheard": m.unheard, "auto": m.auto, "fresh": m.fresh, "kept": m.kept,
                "game": m.game, "exe": m.exe, "categories": m.categories, "uploads": m.uploads, "favorite": m.favorite, "session": m.session, "monitor": m.monitor,
                "width": m.width, "height": m.height, "fps": m.fps, "convert": !m.playable(), "archived": m.archived,
            })
        };
        let clips: Vec<Value> = files.into_iter().map(|(name, ms, size)| row(&name, ms, size, &self.meta(&name))).collect();
        let db = self.db.lock().unwrap();
        let mut archived: Vec<(&String, &Meta, &Archived)> = db.clips.iter().filter_map(|(n, m)| Some((n, m, m.archived.as_ref()?))).collect();
        archived.sort_by_key(|(_, _, a)| std::cmp::Reverse(a.modified));
        let archived: Vec<Value> = archived.into_iter().map(|(n, m, a)| row(n, a.modified, a.before, m)).collect();
        let mut projects: Vec<Value> = db
            .projects
            .iter()
            .map(|(id, p)| {
                let len: f64 = p.edit["items"].as_array().into_iter().flatten().map(|i| (i["out"].as_f64().unwrap_or(0.0) - i["in"].as_f64().unwrap_or(0.0)) / i["speed"].as_f64().unwrap_or(1.0)).sum();
                json!({ "id": id, "name": p.name, "created": p.created, "modified": p.modified, "duration": len, "items": p.edit["items"].as_array().map(|a| a.len()).unwrap_or(0) })
            })
            .collect();
        projects.sort_by_key(|p| std::cmp::Reverse(p["modified"].as_u64()));
        let categories = db.categories.clone();
        let names: std::collections::BTreeSet<&String> = db.games.iter().chain(db.clips.values().filter_map(|m| m.game.as_ref())).collect();
        let games: Vec<Value> = names
            .into_iter()
            .map(|g| {
                let icon = std::fs::metadata(games::icon_path(&self.games, g)).ok().map(|m| format!("game/{}.png?v={}", util::pct_encode(&games::plain(g)), util::modified_ms(&m)));
                json!({ "name": g, "icon": icon, "own": db.games.contains(g) })
            })
            .collect();
        let programs = db.programs.clone();
        drop(db);
        json!({ "clips": clips, "archived": archived, "projects": projects, "categories": categories, "games": games, "programs": programs, "usedInEdits": self.referenced() })
    }

    /// Every clip with its details (for the archiver).
    pub fn all(&self) -> Vec<(String, Meta)> {
        self.db.lock().unwrap().clips.iter().map(|(n, m)| (n.clone(), m.clone())).collect()
    }

    /// Clips used by any project or by another clip's edit.
    pub fn referenced(&self) -> std::collections::HashSet<String> {
        let db = self.db.lock().unwrap();
        let mut out = std::collections::HashSet::new();
        let own = db.clips.iter().filter_map(|(n, m)| Some((n.as_str(), m.edit.as_ref()?)));
        for (owner, e) in own.chain(db.projects.values().map(|p| ("", &p.edit))) {
            for it in ["items", "media"].iter().flat_map(|k| e[*k].as_array().into_iter().flatten()) {
                if let (true, Some(n)) = (it["kind"] == "clip", it["name"].as_str()) {
                    if n != owner {
                        out.insert(n.to_string());
                    }
                }
            }
        }
        out
    }

    // ----- opening clips in the editor -----

    /// Split the clip's audio tracks into small side files so the editor can mix them
    /// live, and make a preview copy if the player can't show the video itself.
    pub fn prepare(&self, name: &str, progress: &dyn Fn(f64)) -> Result<Value> {
        let src = self.clip_path(name)?;
        let meta = self.meta(name);
        self.touch(name);
        let mut files = Vec::new();
        let mut c = util::ffmpeg();
        c.args(["-loglevel", "error", "-y", "-i"]).arg(&src);
        let mut need = false;
        for (i, _) in meta.tracks.iter().enumerate() {
            let f = format!("{name}.a{i}.m4a");
            if !self.cache.join(&f).exists() {
                c.args(["-map", &format!("0:a:{i}?"), "-vn"]).args(if meta.imported { ["-c:a", "aac"] } else { ["-c:a", "copy"] }).arg(self.cache.join(&f));
                need = true;
            }
            files.push(f);
        }
        if need && !c.stdin(std::process::Stdio::null()).status()?.success() {
            for f in &files {
                let _ = std::fs::remove_file(self.cache.join(f));
            }
            bail!("could not read the audio tracks");
        }
        let mut video = format!("clip/{name}");
        if !meta.playable() {
            let f = format!("{name}.preview.mp4");
            if !self.cache.join(&f).exists() {
                crate::render::convert(&src, &self.cache.join(&f), meta.hdr, false, meta.duration, progress)?;
            }
            video = format!("cache/{f}");
        }
        Ok(json!({
            "name": name, "files": files, "tracks": meta.tracks, "video": video, "duration": meta.duration,
            "width": meta.width, "height": meta.height, "fps": meta.fps, "edit": meta.edit, "game": meta.game, "uploads": meta.uploads,
        }))
    }

    pub fn save_edit(&self, name: &str, edit: Option<Value>) -> Result<()> {
        self.clip_path(name)?;
        self.update(name, |m| {
            m.edit = edit;
            m.used = now_ms();
        });
        Ok(())
    }

    /// Set how loud each track of a clip is, without opening the editor. Everything else
    /// in its edit stays; a clip that's back to how it was recorded has no edit.
    pub fn set_volumes(&self, name: &str, volumes: Value) -> Result<()> {
        self.clip_path(name)?;
        let volumes: serde_json::Map<String, Value> = volumes.as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), json!(v.as_f64()?.clamp(0.0, 2.0))))).collect();
        let duration = self.meta(name).duration;
        self.update(name, |m| {
            let mut e = m.edit.take().unwrap_or_else(|| migrate_edit(name, &json!({}), duration));
            e["volumes"] = json!(volumes);
            m.edit = Some(e).filter(|e| !unedited(name, e, duration));
            m.used = now_ms();
        });
        Ok(())
    }

    /// Clips Rewind saved by itself were looked at; `keep`: and are worth keeping.
    pub fn seen(&self, names: &[String], keep: bool) {
        let mut db = self.db.lock().unwrap();
        let mut changed = false;
        for n in names {
            if let Some(m) = db.clips.get_mut(n).filter(|m| m.auto && (m.fresh || keep && !m.kept)) {
                (m.fresh, m.kept, m.used, changed) = (false, m.kept || keep, now_ms(), true);
            }
        }
        if changed {
            self.save(&db);
        }
    }

    /// Note that a friend is in some clips, or isn't.
    pub fn set_tagged(&self, name: &str, friend: &Friend, on: bool) -> Result<()> {
        self.clip_path(name)?;
        self.update(name, |m| {
            m.tagged.retain(|f| f.id != friend.id);
            if on {
                m.tagged.push(friend.clone());
            }
        });
        Ok(())
    }

    // ----- projects -----

    pub fn new_project(&self, name: &str, edit: Value) -> String {
        let mut db = self.db.lock().unwrap();
        let id = format!("p{:x}", util::qpc_hns());
        let base = Some(clean_title(name)).filter(|n| !n.is_empty()).unwrap_or("untitled project".into());
        let mut title = base.clone();
        let mut k = 2;
        while db.projects.values().any(|p| p.name.eq_ignore_ascii_case(&title)) {
            title = format!("{base} ({k})");
            k += 1;
        }
        db.projects.insert(id.clone(), Project { name: title, edit, created: now_ms(), modified: now_ms() });
        self.save(&db);
        id
    }

    pub fn project(&self, id: &str) -> Result<Project> {
        self.db.lock().unwrap().projects.get(id).cloned().context("that project doesn't exist any more")
    }

    pub fn save_project(&self, id: &str, name: Option<&str>, edit: Option<Value>) -> Result<()> {
        let mut db = self.db.lock().unwrap();
        let p = db.projects.get_mut(id).context("that project doesn't exist any more")?;
        if let Some(n) = name.map(clean_title).filter(|n| !n.is_empty()) {
            p.name = n;
        }
        if let Some(e) = edit {
            p.edit = e;
        }
        p.modified = now_ms();
        self.save(&db);
        Ok(())
    }

    pub fn delete_project(&self, id: &str) {
        let mut db = self.db.lock().unwrap();
        db.projects.remove(id);
        self.save(&db);
    }

    // ----- changing clips -----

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

    pub fn forget(&self, name: &str) {
        let mut db = self.db.lock().unwrap();
        db.clips.remove(name);
        let _ = std::fs::remove_file(self.thumb_path(name));
        self.save(&db);
    }

    pub fn rename(&self, old: &str, new_title: &str) -> Result<String> {
        let src = self.clip_path(old)?;
        let clean = clean_title(new_title);
        if clean.is_empty() {
            bail!("name can't be empty");
        }
        let new = format!("{clean}.mp4");
        if new == old {
            return Ok(new);
        }
        let mut db = self.db.lock().unwrap();
        // Only the letters' case changed: same file, allowed.
        if !new.eq_ignore_ascii_case(old) && !self.free(&db, &new) {
            bail!("a clip with that name already exists");
        }
        std::fs::rename(&src, self.clips.join(&new)).context("rename failed (is the clip open somewhere?)")?;
        let _ = std::fs::rename(self.thumb_path(old), self.thumb_path(&new));
        self.moved(&mut db, old, &new);
        if let Some(m) = db.clips.get_mut(&new) {
            (m.kept, m.fresh) = (m.auto, false);
        }
        self.save(&db);
        Ok(new)
    }

    /// Carry a clip's details and every use of it over to a new name.
    fn moved(&self, db: &mut Db, old: &str, new: &str) {
        if let Some(mut m) = db.clips.remove(old) {
            m.used = now_ms();
            db.clips.insert(new.to_string(), m);
        }
        for e in db.clips.values_mut().filter_map(|m| m.edit.as_mut()).chain(db.projects.values_mut().map(|p| &mut p.edit)) {
            rename_in_edit(e, old, new);
        }
    }

    /// Bring an archived clip's entry back under `new` (its file is already in place).
    pub fn unarchive(&self, old: &str, new: &str) {
        let mut db = self.db.lock().unwrap();
        if old != new {
            self.moved(&mut db, old, new);
        }
        let m = db.clips.entry(new.to_string()).or_default();
        if m.archived.take().is_some_and(|a| a.shrunk) {
            m.codec.clear(); // look at the file again
        }
        m.used = now_ms();
        self.save(&db);
    }

    /// Copy a video the user picked into the library (as MP4, without re-encoding when
    /// the video allows it).
    pub fn import_video(&self, src: &Path, progress: &dyn Fn(f64)) -> Result<String> {
        let p = probe(src);
        if p.width == 0 {
            bail!("{} isn't a video Rewind can read", src.display());
        }
        let stem = src.file_stem().map(|s| clean_title(&s.to_string_lossy())).filter(|s| !s.is_empty()).unwrap_or("untitled".into());
        let game = games::guess(src, &p.note, &self.game_names());
        let name = self.free_name(&stem);
        let part = self.clips.join(&name).with_extension("saving");
        let ext = src.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let r = if ext == "mp4" {
            std::fs::copy(src, &part).map(|_| ()).context("could not copy the file")
        } else {
            crate::render::convert(src, &part, false, matches!(p.codec.as_str(), "h264" | "hevc" | "av1" | "vp9"), p.duration, progress)
        };
        if let Err(e) = r.and_then(|_| Ok(std::fs::rename(&part, self.clips.join(&name))?)) {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        {
            let mut db = self.db.lock().unwrap();
            db.clips.insert(name.clone(), Meta { imported: true, game, used: now_ms(), ..Default::default() });
            self.save(&db);
        }
        let _ = std::fs::remove_file(self.thumb_path(&name));
        self.meta(&name);
        Ok(name)
    }

    /// Put a finished export into the library as a clip of its own.
    pub fn adopt_export(&self, file: &Path, title: &str, game: Option<String>) -> Result<String> {
        let name = self.free_name(&Some(clean_title(title)).filter(|t| !t.is_empty()).unwrap_or("untitled".into()));
        let to = self.clips.join(&name);
        if std::fs::rename(file, &to).is_err() {
            std::fs::copy(file, &to).context("could not save the video into the clips folder")?;
            let _ = std::fs::remove_file(file);
        }
        {
            let mut db = self.db.lock().unwrap();
            db.clips.insert(name.clone(), Meta { imported: true, game, used: now_ms(), ..Default::default() });
            self.save(&db);
        }
        let _ = std::fs::remove_file(self.thumb_path(&name));
        self.meta(&name);
        Ok(name)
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

    // ----- games -----

    /// Every game there is a clip of, and the ones added by hand.
    pub fn game_names(&self) -> Vec<String> {
        let db = self.db.lock().unwrap();
        db.games.iter().chain(db.clips.values().filter_map(|m| m.game.as_ref())).cloned().collect::<std::collections::BTreeSet<_>>().into_iter().collect()
    }

    /// How a game is written here, if there is one by that name already.
    fn spelled(&self, name: &str) -> Result<String> {
        let name = games::tidy(name);
        let p = games::plain(&name);
        if p.is_empty() {
            bail!("a game needs a name");
        }
        Ok(self.game_names().into_iter().find(|g| games::plain(g) == p).unwrap_or(name))
    }

    /// What the user said a program is: a game, or "" for none.
    pub fn program(&self, exe: &str) -> Option<String> {
        self.db.lock().unwrap().programs.get(exe).cloned()
    }

    /// Forget what the user said about a program.
    pub fn forget_program(&self, exe: &str) {
        let mut db = self.db.lock().unwrap();
        db.programs.remove(exe);
        self.save(&db);
    }

    /// File clips under a game, or under none ("" as its name). `always`: from now on do
    /// the same with everything recorded from the programs they came from.
    pub fn set_game(&self, names: &[String], game: &str, always: bool) -> Result<()> {
        let game = if game.trim().is_empty() { String::new() } else { self.spelled(game)? };
        let mut db = self.db.lock().unwrap();
        for n in names {
            let m = db.clips.entry(n.clone()).or_default();
            m.game = Some(game.clone()).filter(|g| !g.is_empty());
            let exe = m.exe.clone();
            if always && !exe.is_empty() {
                db.programs.insert(exe, game.clone());
            }
        }
        self.save(&db);
        Ok(())
    }

    pub fn add_game(&self, name: &str) -> Result<String> {
        let game = self.spelled(name)?;
        let mut db = self.db.lock().unwrap();
        if !db.games.contains(&game) {
            db.games.push(game.clone());
        }
        self.save(&db);
        Ok(game)
    }

    pub fn rename_game(&self, old: &str, new: &str) -> Result<()> {
        let to = games::tidy(new);
        if games::plain(&to).is_empty() {
            bail!("a game needs a name");
        }
        // The same letters in another case: that's what was asked for.
        let to = if games::plain(&to) == games::plain(old) { new.trim().to_string() } else { self.spelled(&to)? };
        let mut db = self.db.lock().unwrap();
        for m in db.clips.values_mut().filter(|m| m.game.as_deref() == Some(old)) {
            m.game = Some(to.clone());
        }
        for g in db.programs.values_mut().filter(|g| *g == old) {
            *g = to.clone();
        }
        // Programs Rewind recognizes by itself would bring the old name back.
        let exes: Vec<String> = db.clips.values().filter(|m| m.game.as_ref() == Some(&to) && !m.exe.is_empty()).map(|m| m.exe.clone()).collect();
        for e in exes {
            db.programs.entry(e).or_insert_with(|| to.clone());
        }
        db.games.retain(|g| g != old);
        if !db.games.contains(&to) {
            db.games.push(to.clone());
        }
        self.save(&db);
        let (a, b) = (games::icon_path(&self.games, old), games::icon_path(&self.games, &to));
        if a != b && !b.exists() {
            let _ = std::fs::rename(a, b);
        }
        Ok(())
    }

    /// Take a game off the list; its clips stay. `never`: don't recognize it again.
    pub fn remove_game(&self, name: &str, never: bool) {
        let mut db = self.db.lock().unwrap();
        let mut exes = Vec::new();
        for m in db.clips.values_mut().filter(|m| m.game.as_deref() == Some(name)) {
            m.game = None;
            exes.push(m.exe.clone());
        }
        if never {
            for g in db.programs.values_mut().filter(|g| *g == name) {
                g.clear();
            }
            db.programs.extend(exes.into_iter().filter(|e| !e.is_empty()).map(|e| (e, String::new())));
        } else {
            db.programs.retain(|_, g| g != name);
        }
        db.games.retain(|g| g != name);
        self.save(&db);
    }

    /// Give a game a picture of the user's own.
    pub fn set_game_icon(&self, name: &str, picture: &Path) -> Result<()> {
        let to = games::icon_path(&self.games, name);
        let _ = std::fs::remove_file(&to);
        make_picture(picture, &[], "scale=128:128:force_original_aspect_ratio=increase,crop=128:128,format=rgba", &to);
        if !to.exists() {
            bail!("that picture can't be read");
        }
        Ok(())
    }

    pub fn set_favorite(&self, names: &[String], on: bool) {
        let mut db = self.db.lock().unwrap();
        for n in names {
            db.clips.entry(n.clone()).or_default().favorite = on;
        }
        self.save(&db);
    }

    // ----- sharing -----

    pub fn add_upload(&self, name: &str, target: &str, url: &str, id: &str) {
        self.update(name, |m| {
            m.uploads.push(Upload { target: target.into(), url: url.into(), at: now_ms(), id: id.into() });
            m.sent = true;
            m.used = now_ms();
        });
    }

    // ----- editor media -----

    /// Bring a picture, GIF, video or sound into Rewind's asset folder for the editor.
    /// Videos the player can't show are converted; GIFs get a video copy for previews.
    pub fn import_asset(&self, src: &Path, progress: &dyn Fn(f64)) -> Result<Value> {
        let ext = src.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let e = ext.as_str();
        let kind = match e {
            "gif" => "gif",
            _ if IMAGE_EXTS.contains(&e) => "image",
            _ if AUDIO_EXTS.contains(&e) => "audio",
            _ if VIDEO_EXTS.contains(&e) => "video",
            _ => bail!("Rewind can't use .{ext} files"),
        };
        let key = format!("{:x}", util::qpc_hns());
        let p = probe(src);
        let title = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if kind == "video" && p.width == 0 || kind == "audio" && p.audio_streams == 0 {
            bail!("{title} can't be read");
        }
        let mut id = format!("{key}.{ext}");
        let fits = matches!(e, "mp4" | "m4v" | "mov" | "webm") && !p.hdr && p.eight_bit && matches!(p.codec.as_str(), "h264" | "vp8" | "vp9" | "av1");
        if kind == "video" && !fits {
            id = format!("{key}.mp4");
            crate::render::convert(src, &self.assets.join(&id), p.hdr, p.codec == "h264" && p.eight_bit, p.duration, progress)?;
        } else {
            let to = self.assets.join(&id);
            // A link to the same data when possible, so big videos don't take double the space.
            if kind != "video" || std::fs::hard_link(src, &to).is_err() {
                std::fs::copy(src, &to).context("could not copy the file")?;
            }
        }
        let file = self.assets.join(&id);
        if kind == "gif" {
            crate::render::gif_preview(&file, &self.assets.join(format!("{id}.webm")))?;
        }
        if matches!(kind, "gif" | "video") {
            make_picture(&file, &[], "scale=240:-2,format=yuvj420p", &self.assets.join(format!("{id}.jpg")));
        }
        let p = probe(&file);
        let duration = if kind == "gif" { probe(&self.assets.join(format!("{id}.webm"))).duration } else { p.duration };
        Ok(json!({ "asset": id, "kind": kind, "name": title, "duration": duration, "width": p.width, "height": p.height, "audio": p.audio_streams > 0 }))
    }

    /// Store a picture the editor made (text overlays are drawn in the page).
    pub fn save_png_asset(&self, data_url: &str) -> Result<String> {
        use base64::Engine;
        let b64 = data_url.split_once("base64,").map(|x| x.1).unwrap_or(data_url);
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64).context("bad image data")?;
        if !bytes.starts_with(b"\x89PNG") {
            bail!("bad image data");
        }
        let id = format!("{:x}.png", util::qpc_hns());
        std::fs::write(self.assets.join(&id), bytes)?;
        Ok(id)
    }

    /// Delete editor media no project uses any more (at startup, if older than a day).
    fn drop_unused_assets(&self) {
        let db = self.db.lock().unwrap();
        let used: String = db.clips.values().filter_map(|m| m.edit.as_ref()).chain(db.projects.values().map(|p| &p.edit)).map(|e| e.to_string()).collect();
        for e in std::fs::read_dir(&self.assets).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            // "abc.gif.webm" and "abc.gif.jpg" belong to "abc.gif".
            let id: String = name.splitn(3, '.').take(2).collect::<Vec<_>>().join(".");
            let old = e.metadata().ok().and_then(|m| m.created().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|a| a.as_secs() > 86400);
            if old && !used.contains(&id) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

fn make_picture(src: &Path, before: &[&str], filter: &str, out: &Path) {
    let run = |before: &[&str]| {
        util::ffmpeg()
            .args(["-loglevel", "error", "-y"])
            .args(before)
            .arg("-i")
            .arg(src)
            .args(["-frames:v", "1", "-update", "1", "-vf", filter, "-q:v", "4"])
            .arg(out)
            .stdin(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
            && out.exists()
    };
    if !run(before) && !before.is_empty() {
        run(&[]);
    }
}

#[derive(Default, Debug)]
pub struct Probe {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub codec: String,
    pub eight_bit: bool,
    pub hdr: bool,
    /// An HD video that doesn't say which color formula it uses. Players then assume BT.709.
    pub unlabelled_hd: bool,
    pub audio_streams: usize,
    /// The name each sound track has in the file, if any.
    pub audio_names: Vec<String>,
    /// Which of them have a single channel, like the microphone.
    pub mono: Vec<bool>,
    /// The file's own comment. Rewind keeps the game's name there.
    pub note: String,
}

/// FFmpeg arguments that write the game into a video, so it isn't lost with the library.
pub fn game_note(game: Option<&str>) -> Vec<String> {
    game.map(|g| vec!["-metadata".into(), format!("comment=Game: {g}")]).unwrap_or_default()
}

/// Read basic facts from FFmpeg's banner.
pub fn probe(path: &Path) -> Probe {
    let Ok(o) = util::ffmpeg().arg("-i").arg(path).stdin(std::process::Stdio::null()).output() else { return Probe::default() };
    parse_probe(&String::from_utf8_lossy(&o.stderr))
}

fn parse_probe(s: &str) -> Probe {
    let mut p = Probe::default();
    if let Some(i) = s.find("Duration: ") {
        let t = s[i + 10..].split(',').next().unwrap_or("");
        let v: Vec<f64> = t.split(':').filter_map(|x| x.trim().parse().ok()).collect();
        if v.len() == 3 {
            p.duration = v[0] * 3600.0 + v[1] * 60.0 + v[2];
        }
    }
    let mut in_audio = false;
    for line in s.lines() {
        if !line.contains("Stream #") {
            if let (true, Some((k, v))) = (p.width == 0 && p.audio_streams == 0, line.split_once(':')) {
                if k.trim() == "comment" {
                    p.note = v.trim().to_string();
                }
            }
            if let (true, Some((k, v))) = (in_audio, line.split_once(':')) {
                if k.trim() == "handler_name" && !v.contains("Handle") {
                    p.audio_names[p.audio_streams - 1] = v.trim().to_string();
                }
            }
            continue;
        }
        in_audio = line.contains("Audio:");
        if in_audio {
            p.audio_streams += 1;
            p.audio_names.push(String::new());
            p.mono.push(line.contains(" mono"));
        }
        let Some((_, v)) = line.split_once("Video: ") else { continue };
        if p.width > 0 {
            continue; // cover pictures and the like
        }
        p.codec = v.split([' ', ',']).next().unwrap_or("").to_string();
        p.eight_bit = !v.contains("p10") && !v.contains("p12") && !v.contains("10le") && !v.contains("12le");
        p.hdr = v.contains("smpte2084") || v.contains("arib-std-b67");
        for tok in v.split([' ', ',']) {
            if let Some((w, h)) = tok.split_once('x') {
                if let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.trim_end_matches(']').parse::<u32>()) {
                    if w > 1 && h > 1 && p.width == 0 {
                        (p.width, p.height) = (w, h);
                    }
                }
            }
        }
        // "yuv420p(tv, bt709, progressive), 1920x1080": what's between the brackets.
        let note = v.find("yuv").map(|i| &v[i..]).and_then(|t| t[t.find([' ', ',', '('])?..].strip_prefix('(')?.split(')').next()).unwrap_or("");
        p.unlabelled_hd = v.contains("yuv") && !["bt", "smpte", "gbr"].iter().any(|k| note.contains(k)) && p.width.min(p.height) >= 720;
        p.fps = v.split(',').find_map(|t| t.trim().strip_suffix(" fps")?.trim().parse().ok()).unwrap_or(0.0);
    }
    // Phones store upright videos sideways with a rotation note.
    if s.lines().any(|l| l.contains("rotation of") && (l.contains("90.00") || l.contains("270.00"))) {
        std::mem::swap(&mut p.width, &mut p.height);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> (Library, PathBuf) {
        let d = std::env::temp_dir().join(format!("rewind-test-{tag}-{}", util::qpc_hns()));
        (Library::new(d.join("clips"), &d.join("data")), d)
    }

    #[test]
    fn names() {
        let (lib, d) = temp("names");
        assert_eq!(lib.new_clip_names(&[], None), ["untitled.mp4"]);
        std::fs::write(lib.clips.join("untitled.mp4"), "x").unwrap();
        assert_eq!(lib.new_clip_names(&[], None), ["untitled (2).mp4"]);
        assert_eq!(lib.new_clip_names(&[1, 2], None), ["Clip 1 - Monitor 1.mp4", "Clip 1 - Monitor 2.mp4"]);
        std::fs::write(lib.clips.join("Clip 7 - Monitor 2.mp4"), "x").unwrap();
        assert_eq!(lib.new_clip_names(&[1, 2], None)[0], "Clip 8 - Monitor 1.mp4");
        assert_eq!(lib.new_clip_names(&[], Some("Ratchet & Clank: Rift Apart")), ["Ratchet & Clank_ Rift Apart.mp4"]);
        assert_eq!(lib.new_clip_names(&[1, 2], Some("Ace")), ["Ace - Monitor 1.mp4", "Ace - Monitor 2.mp4"]);
        std::fs::write(lib.clips.join("Ace - Monitor 2.mp4"), "").unwrap();
        assert_eq!(lib.new_clip_names(&[1, 2], Some("Ace")), ["Ace 2 - Monitor 1.mp4", "Ace 2 - Monitor 2.mp4"]);
        // An archived clip keeps its name reserved.
        lib.update("untitled (2).mp4", |m| m.archived = Some(Archived::default()));
        assert_eq!(lib.new_clip_names(&[], None), ["untitled (3).mp4"]);
        assert_eq!(share_title("untitled (3).mp4"), "untitled");
        assert_eq!(share_title("Ace (clutch).mp4"), "Ace (clutch)");
        assert_eq!(share_title("(2).mp4"), "(2)");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn old_edits_are_upgraded() {
        let v2 = json!({ "segments": [[1.0, 3.0], [5.0, 9.0]], "volumes": { "pc": 0.5 }, "overlays": [{ "asset": "a.png" }], "fadeIn": 1.0 });
        let e = migrate_edit("a.mp4", &v2, 10.0);
        assert_eq!(e["items"][1], json!({ "kind": "clip", "name": "a.mp4", "in": 5.0, "out": 9.0 }));
        assert_eq!((&e["v"], &e["volumes"]["pc"], &e["fadeIn"]), (&json!(3), &json!(0.5), &json!(1.0)));
        assert_eq!(e["overlays"][0]["asset"], "a.png");
        let v1 = migrate_edit("a.mp4", &json!({ "start": 2.0, "end": 4.0, "desk": 0.3, "mic": 1.0 }), 10.0);
        assert_eq!((&v1["items"][0]["in"], &v1["volumes"]["pc"]), (&json!(2.0), &json!(0.3)));
    }

    #[test]
    fn renaming_follows_into_projects() {
        let (lib, d) = temp("rename");
        std::fs::write(lib.clips.join("a.mp4"), "x").unwrap();
        std::fs::write(lib.clips.join("b.mp4"), "x").unwrap();
        let id = lib.new_project("p", json!({ "v": 3, "items": [{ "kind": "clip", "name": "a.mp4" }] }));
        assert!(lib.referenced().contains("a.mp4"));
        assert!(lib.rename("a.mp4", "b").is_err(), "never overwrites another clip");
        lib.rename("a.mp4", "best: one?").unwrap();
        assert_eq!(lib.project(&id).unwrap().edit["items"][0]["name"], "best_ one_.mp4");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn probe_text() {
        let p = parse_probe("  Duration: 00:01:02.50, start: 0.0\n  Stream #0:0[0x1](und): Video: hevc (Main 10) (hvc1 / 0x31637668), yuv420p10le(tv, bt2020nc/bt2020/smpte2084), 2560x1440 [SAR 1:1 DAR 16:9], 21000 kb/s, 59.94 fps, 60 tbr\n  Stream #0:1: Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 192 kb/s\n  Stream #0:2: Audio: aac (LC), 48000 Hz, mono, fltp");
        assert_eq!(p.mono, [false, true]);
        assert_eq!((p.duration, p.width, p.height, p.hdr, p.eight_bit, p.audio_streams), (62.5, 2560, 1440, true, false, 2));
        assert_eq!((p.codec.as_str(), p.fps), ("hevc", 59.94));
        let hd = |x: &str| parse_probe(&format!("  Stream #0:0: Video: h264 (High) (avc1 / 0x31637661), yuv420p{x}, 1920x1080, 60 fps")).unlabelled_hd;
        assert_eq!((hd(""), hd("(progressive)"), hd("(tv, bt709, progressive)"), hd("(tv, bt470bg/bt709/iec61966-2-1)")), (true, true, false, false));
    }

    #[test]
    fn volumes_without_the_editor() {
        let (lib, d) = temp("volumes");
        std::fs::write(lib.clips.join("a.mp4"), "x").unwrap();
        lib.update("a.mp4", |m| (m.duration, m.codec) = (10.0, "h264".into()));
        lib.set_volumes("a.mp4", json!({ "mic": 0.5, "pc": 9.0 })).unwrap();
        let e = lib.meta("a.mp4").edit.unwrap();
        assert_eq!((&e["volumes"], &e["items"][0]["out"]), (&json!({ "mic": 0.5, "pc": 2.0 }), &json!(10.0)));
        // Back to normal: no edit left. A real edit stays, with only its volumes changed.
        lib.set_volumes("a.mp4", json!({ "mic": 1, "pc": 1 })).unwrap();
        assert!(lib.meta("a.mp4").edit.is_none());
        let mut cut = e.clone();
        cut["items"][0]["out"] = json!(4.0);
        lib.save_edit("a.mp4", Some(cut)).unwrap();
        lib.set_volumes("a.mp4", json!({ "mic": 1 })).unwrap();
        assert_eq!(lib.meta("a.mp4").edit.unwrap()["items"][0]["out"], json!(4.0));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn games_can_be_corrected() {
        let (lib, d) = temp("games");
        let new = |name: &str, game: &str, exe: &str| {
            lib.update(name, |m| {
                m.game = Some(game.into());
                m.exe = exe.into();
            })
        };
        new("a.mp4", "My Tool", "mytool.exe");
        new("b.mp4", "My Tool", "mytool.exe");
        new("c.mp4", "Valorant", "valorant-win64-shipping.exe");
        lib.set_game(&["a.mp4".into()], " VALORANT ", false).unwrap();
        assert_eq!((lib.meta("a.mp4").game.as_deref(), lib.program("mytool.exe")), (Some("Valorant"), None));
        lib.set_game(&["b.mp4".into()], "Tool: the game", true).unwrap();
        assert_eq!(lib.program("mytool.exe").as_deref(), Some("Tool: the game"));
        lib.set_game(&["b.mp4".into()], "", true).unwrap();
        assert_eq!((lib.meta("b.mp4").game, lib.program("mytool.exe").as_deref()), (None, Some("")));
        lib.forget_program("mytool.exe");
        assert_eq!(lib.program("mytool.exe"), None);
        // A renamed game keeps its name for the clips to come.
        lib.rename_game("Valorant", "Valo with friends").unwrap();
        assert_eq!((lib.meta("c.mp4").game.as_deref(), lib.program("valorant-win64-shipping.exe").as_deref()), (Some("Valo with friends"), Some("Valo with friends")));
        assert!(lib.rename_game("Valo with friends", " ! ").is_err() && lib.add_game("").is_err());
        assert_eq!(lib.add_game("valo WITH friends").unwrap(), "Valo with friends");
        lib.add_game("Chess").unwrap();
        assert_eq!(lib.game_names(), ["Chess", "Valo with friends"]);
        lib.remove_game("Valo with friends", true);
        assert_eq!((lib.meta("c.mp4").game, lib.program("valorant-win64-shipping.exe").as_deref()), (None, Some("")));
        assert_eq!(lib.game_names(), ["Chess"]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn older_libraries_get_one_spelling_for_each_game() {
        let d = std::env::temp_dir().join(format!("rewind-test-v4-{}", util::qpc_hns()));
        std::fs::create_dir_all(d.join("data")).unwrap();
        let old = json!({ "version": 4, "clips": { "a.mp4": { "game": "VALORANT  " }, "b.mp4": { "game": "Brave Browser" }, "c.mp4": { "game": "Elden Ring" }, "d.mp4": {} } });
        std::fs::write(d.join("data").join("library.json"), old.to_string()).unwrap();
        let lib = Library::new(d.join("clips"), &d.join("data"));
        let game = |n: &str| lib.meta(n).game;
        assert_eq!((game("a.mp4").as_deref(), game("b.mp4"), game("c.mp4").as_deref(), game("d.mp4")), (Some("Valorant"), None, Some("Elden Ring"), None));
        assert!(d.join("data").join("library.v4-backup.json").exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_game_is_read_from_the_file() {
        let p = parse_probe("Input #0, mov, from 'x.mp4':\n  Metadata:\n    major_brand     : isom\n    comment         : Game: Half-Life: Alyx\n  Duration: 00:00:05.00, start: 0.0\n  Stream #0:0[0x1](und): Video: h264 (High), yuv420p(tv, bt709), 1280x720, 60 fps\n    Metadata:\n      comment         : not this one\n");
        assert_eq!(p.note, "Game: Half-Life: Alyx");
    }

    #[test]
    fn track_names_from_the_file() {
        let p = parse_probe("  Stream #0:0[0x1](und): Video: h264 (High), yuv420p(tv, bt709), 1280x720, 60 fps\n    Metadata:\n      handler_name    : VideoHandler\n  Stream #0:1: Audio: aac\n    Metadata:\n      handler_name    : PC audio\n  Stream #0:2: Audio: aac\n    Metadata:\n      handler_name    : SoundHandler\n  Stream #0:3: Audio: aac\n    Metadata:\n      handler_name    : Roblox Game Client\n");
        assert_eq!(p.audio_names, ["PC audio", "", "Roblox Game Client"]);
    }
}
