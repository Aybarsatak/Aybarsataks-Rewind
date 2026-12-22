//! Packs clips nobody used for a long time into ZIP files (one per clip) in
//! Clips\Archive\<year-month>, and brings them back.
//!
//! The original is only removed after the ZIP was read back and matched byte for byte
//! (by checksum), so a crash, a full disk or a bad write can't lose a clip.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tao::event_loop::EventLoopProxy;
use zip::write::SimpleFileOptions;

use crate::library::{Archived, Library, Meta};
use crate::{util, App, UserEvent};

const DAY_MS: u64 = 86_400_000;

/// One archive run or restore at a time.
static BUSY: Mutex<()> = Mutex::new(());
pub static STOP: AtomicBool = AtomicBool::new(false);

pub fn root(lib: &Library) -> PathBuf {
    lib.clips.join("Archive")
}

/// When a clip was last used, by anyone: opened or changed in Rewind, or the file
/// itself read or changed by another program.
fn last_used(path: &Path, m: &Meta) -> Option<u64> {
    let md = path.metadata().ok()?;
    let ms = |t: std::io::Result<SystemTime>| t.ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
    let uploads = m.uploads.iter().map(|u| u.at).max().unwrap_or(0);
    Some(ms(md.modified()).max(ms(md.accessed())).max(ms(md.created())).max(m.used).max(uploads))
}

/// Clips that may be archived now: (name, size).
pub fn candidates(app: &App, months: u32) -> Vec<(String, u64)> {
    let limit = util::now_ms().saturating_sub(months as u64 * 30 * DAY_MS + months as u64 * DAY_MS / 2);
    let used_elsewhere = app.lib.referenced();
    let open = app.open_clip.lock().unwrap().clone();
    let mut out: Vec<(String, u64)> = app
        .lib
        .all()
        .into_iter()
        .filter(|(n, m)| m.archived.is_none() && !m.favorite && !used_elsewhere.contains(n) && open.as_deref() != Some(n) && !app.jobs.uses(n))
        .filter_map(|(n, m)| {
            let p = app.lib.clip_path(&n).ok()?;
            let last = last_used(&p, &m)?;
            (last < limit).then(|| p.metadata().map(|d| (n, d.len())).ok())?
        })
        .collect();
    out.sort();
    out
}

fn crc(r: &mut dyn Read) -> std::io::Result<(u32, u64)> {
    let mut h = 0u32;
    let mut n = 0u64;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let k = r.read(&mut buf)?;
        if k == 0 {
            return Ok((h, n));
        }
        h = crc32c::crc32c_append(h, &buf[..k]);
        n += k as u64;
    }
}

/// Pack one clip. The file is opened so that nobody can change it meanwhile; if
/// another program is using it, it's left alone.
fn pack(app: &App, name: &str, shrink: bool) -> Result<Archived> {
    use std::os::windows::fs::OpenOptionsExt;
    let lib = &app.lib;
    let src = lib.clip_path(name)?;
    let mut lock = std::fs::OpenOptions::new().read(true).share_mode(1).open(&src).context("the clip is in use")?;
    let md = lock.metadata()?;
    let modified = util::modified_ms(&md);
    let meta = lib.meta(name);

    let month = util::year_month(modified);
    let dir = root(lib).join(&month);
    std::fs::create_dir_all(&dir)?;
    let stem = name.trim_end_matches(".mp4");
    let mut zip_name = format!("{stem}.zip");
    let mut k = 2;
    while dir.join(&zip_name).exists() {
        zip_name = format!("{stem} ({k}).zip");
        k += 1;
    }
    let part = dir.join(format!("{zip_name}.part"));
    struct Drop2(Vec<PathBuf>);
    impl Drop for Drop2 {
        fn drop(&mut self) {
            for p in &self.0 {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    let mut cleanup = Drop2(vec![part.clone()]);

    // Video data is already compressed, so a plain ZIP barely gets smaller. Re-encoding
    // (HEVC at a modest quality) does, and is only kept if it really helps.
    let mut video = src.clone();
    let mut shrunk = false;
    if shrink {
        let small = lib.exports.join(format!("shrink-{:x}.mp4", util::qpc_hns()));
        cleanup.0.push(small.clone());
        if shrink_video(&src, &small, &meta).is_ok() && small.metadata()?.len() * 10 < md.len() * 8 {
            video = small;
            shrunk = true;
        }
    }

    let (want, len) = {
        let mut z = zip::ZipWriter::new(std::fs::File::create(&part)?);
        let o = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).compression_level(Some(6)).large_file(true);
        z.start_file(name, o)?;
        let mut other;
        let from: &mut dyn Read = if shrunk {
            other = std::fs::File::open(&video)?;
            &mut other
        } else {
            &mut lock
        };
        let (mut h, mut n) = (0u32, 0u64);
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let k = from.read(&mut buf)?;
            if k == 0 {
                break;
            }
            if STOP.load(Ordering::Relaxed) {
                bail!("stopped");
            }
            h = crc32c::crc32c_append(h, &buf[..k]);
            n += k as u64;
            z.write_all(&buf[..k])?;
        }
        // Everything Rewind knows about it, readable without Rewind too.
        z.start_file(format!("{stem}.details.json"), o)?;
        z.write_all(serde_json::to_string_pretty(&json!({ "name": name, "modified": modified, "details": meta }))?.as_bytes())?;
        if let Ok(t) = std::fs::read(lib.thumb(name)) {
            z.start_file(format!("{stem}.jpg"), o)?;
            z.write_all(&t)?;
        }
        z.finish()?.sync_all()?;
        (h, n)
    };
    // Read it back before trusting it.
    let mut z = zip::ZipArchive::new(std::fs::File::open(&part)?)?;
    let got = crc(&mut z.by_name(name)?)?;
    if got != (want, len) || n_entries_bad(&mut z) {
        bail!("the ZIP didn't match the clip, so the clip was kept");
    }
    drop(z);
    let done = dir.join(&zip_name);
    std::fs::rename(&part, &done)?;
    let a = Archived {
        file: format!("{month}/{zip_name}"),
        at: util::now_ms(),
        before: md.len(),
        after: done.metadata()?.len(),
        modified,
        shrunk,
    };
    // Note where it is first, then remove the original.
    lib.update(name, |m| m.archived = Some(a.clone()));
    drop(lock);
    if let Err(e) = std::fs::remove_file(&src) {
        lib.update(name, |m| m.archived = None);
        let _ = std::fs::remove_file(&done);
        return Err(e).context("the clip is in use");
    }
    Ok(a)
}

fn n_entries_bad(z: &mut zip::ZipArchive<std::fs::File>) -> bool {
    // Reading an entry to its end checks its CRC.
    (0..z.len()).any(|i| z.by_index(i).map(|mut f| std::io::copy(&mut f, &mut std::io::sink()).is_err()).unwrap_or(true))
}

fn shrink_video(src: &Path, out: &Path, m: &Meta) -> Result<()> {
    let enc = crate::encoder::for_export("auto");
    let mut c = util::ffmpeg();
    c.args(["-loglevel", "error", "-y", "-i"]).arg(src).args(["-map", "0", "-c", "copy"]).args(enc.shrink_args(m.hdr)).args(["-tag:v", "hvc1", "-movflags", "+faststart"]).arg(out);
    let mut child = c.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()?;
    util::tie_to_app(&child);
    util::lower_priority(&child);
    let ok = loop {
        if let Some(s) = child.try_wait()? {
            break s.success();
        }
        if STOP.load(Ordering::Relaxed) {
            let _ = child.kill();
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let new = crate::library::probe(out);
    if !ok || (new.duration - m.duration).abs() > 0.5 || new.audio_streams != m.tracks.len() {
        bail!("couldn't shrink the video");
    }
    Ok(())
}

/// Archive everything that's due. Returns what happened, for the page.
pub fn run(app: &App, months: u32, shrink: bool, tell: &dyn Fn(usize, usize)) -> Result<Value> {
    let Ok(_one) = BUSY.try_lock() else { bail!("the archive is already working") };
    STOP.store(false, Ordering::SeqCst);
    let list = candidates(app, months);
    let (mut done, mut saved, mut skipped) = (0, 0i64, 0);
    for (i, (name, _)) in list.iter().enumerate() {
        if STOP.load(Ordering::Relaxed) {
            break;
        }
        tell(i, list.len());
        // Look again: it may have been opened or queued since the list was made.
        if app.open_clip.lock().unwrap().as_deref() == Some(name) || app.jobs.uses(name) {
            skipped += 1;
            continue;
        }
        let path = app.lib.clip_path(name)?;
        let read_at = path.metadata().and_then(|m| m.accessed());
        match pack(app, name, shrink) {
            Ok(a) => {
                done += 1;
                saved += a.before as i64 - a.after as i64;
            }
            Err(e) => {
                skipped += 1;
                util::log(&format!("archive: {e:#}"));
                // Our own reading must not make the clip look used, or it would be
                // left alone for months after a stopped attempt.
                if let (Ok(t), Ok(f)) = (read_at, std::fs::OpenOptions::new().write(true).open(&path)) {
                    let _ = f.set_times(std::fs::FileTimes::new().set_accessed(t));
                }
            }
        }
    }
    tell(list.len(), list.len());
    Ok(json!({ "archived": done, "skipped": skipped, "saved": saved }))
}

/// Unpack an archived clip back into the library. Returns its (possibly new) name.
pub fn restore(app: &App, name: &str) -> Result<String> {
    let _one = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    let lib = &app.lib;
    let a = lib.meta(name).archived.context("this clip isn't archived")?;
    let file = zip_path(lib, &a)?;
    let mut z = zip::ZipArchive::new(std::fs::File::open(&file).with_context(|| format!("the archive file {} is missing", a.file))?).context("the ZIP file is damaged")?;
    // Its old name if it's free, else the next free one.
    let new = if lib.clips.join(name).exists() { lib.free_name(name.trim_end_matches(".mp4")) } else { name.to_string() };
    let part = lib.clips.join(&new).with_extension("saving");
    let r = (|| -> Result<()> {
        let mut e = z.by_name(name).context("the ZIP file doesn't contain the clip")?;
        let mut f = std::fs::File::create(&part)?;
        let n = std::io::copy(&mut e, &mut f).context("the ZIP file is damaged")?;
        if n != e.size() {
            bail!("the ZIP file is damaged");
        }
        f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_millis(a.modified))?;
        f.sync_all()?;
        Ok(())
    })()
    .and_then(|_| Ok(std::fs::rename(&part, lib.clips.join(&new))?));
    if let Err(e) = r {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    drop(z);
    lib.unarchive(name, &new);
    let _ = std::fs::remove_file(&file);
    let _ = std::fs::remove_dir(file.parent().unwrap()); // only if it's empty now
    Ok(new)
}

fn zip_path(lib: &Library, a: &Archived) -> Result<PathBuf> {
    match a.file.split_once('/') {
        Some((m, f)) if util::safe_name(m) && util::safe_name(f) => Ok(root(lib).join(m).join(f)),
        _ => bail!("bad archive entry"),
    }
}

/// Show an archived clip's ZIP in Explorer.
pub fn locate(app: &App, name: &str) -> Result<()> {
    let a = app.lib.meta(name).archived.context("this clip isn't archived")?;
    let p = zip_path(&app.lib, &a)?;
    if !p.exists() {
        bail!("the archive file {} is missing", a.file);
    }
    util::reveal(p.parent().unwrap(), &[p.clone()]);
    Ok(())
}

/// Delete an archived clip for good (its ZIP goes to the Recycle Bin).
pub fn delete(app: &App, name: &str) -> Result<()> {
    let a = app.lib.meta(name).archived.context("this clip isn't archived")?;
    let p = zip_path(&app.lib, &a)?;
    if p.exists() && !util::recycle(&[p]) {
        bail!("couldn't move the ZIP to the Recycle Bin");
    }
    app.lib.forget(name);
    Ok(())
}

/// Numbers for the Settings page.
pub fn summary(app: &App, months: u32) -> Value {
    let all = app.lib.all();
    let a: Vec<&Archived> = all.iter().filter_map(|(_, m)| m.archived.as_ref()).collect();
    let due = candidates(app, months);
    json!({
        "count": a.len(), "before": a.iter().map(|x| x.before).sum::<u64>(), "after": a.iter().map(|x| x.after).sum::<u64>(),
        "due": due.len(), "dueBytes": due.iter().map(|d| d.1).sum::<u64>(),
    })
}

/// Look for clips to archive a few minutes after starting, then twice a day, but
/// never while a fullscreen game is in front.
pub fn schedule(app: Arc<App>, proxy: EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || {
        let mut wait = Duration::from_secs(300);
        loop {
            std::thread::sleep(wait);
            wait = Duration::from_secs(12 * 3600);
            let cfg = app.cfg.lock().unwrap().clone();
            if !cfg.archive {
                wait = Duration::from_secs(1800);
                continue;
            }
            if util::game_in_front() || app.jobs.busy() {
                wait = Duration::from_secs(600);
                continue;
            }
            let (a, p) = (app.clone(), proxy.clone());
            // On a thread of its own at background priority, which ends with it.
            let r = std::thread::spawn(move || {
                util::low_priority_thread();
                run(&a, cfg.archive_months, cfg.archive_shrink, &|_, _| {})
            })
            .join();
            if let Ok(Ok(v)) = r {
                let n = v["archived"].as_u64().unwrap_or(0);
                if n > 0 {
                    let mb = v["saved"].as_i64().unwrap_or(0) as f64 / 1e6;
                    let _ = p.send_event(UserEvent::Notify { title: format!("{n} old clip{} archived", if n == 1 { "" } else { "s" }), text: format!("{mb:.0} MB freed. You'll find them under Archive in Rewind.") });
                    let _ = p.send_event(UserEvent::Js("window.__event('library',null)".into()));
                }
            }
        }
    });
}
