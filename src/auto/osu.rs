//! osu! saves a replay file at the end of every map. Rewind sees a new one, and reads from it
//! how it went. That works for today's osu! (lazer) and for the older one (stable).

use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::collections::VecDeque;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use super::{lzma, moment, test_folder, News, Watch};
use crate::util;

pub fn listen(w: &Watch) -> Result<()> {
    let dir = match test_folder("REWIND_TEST_OSU") {
        Some(t) => t,
        None => folder(Path::new(&w.game.path)),
    };
    let dir = dir.filter(|d| d.is_dir()).context("the folder with its results wasn't found")?;
    let news = Folder::watch(&dir).with_context(|| format!("couldn't watch {}", dir.display()))?;
    let mut last: VecDeque<PathBuf> = VecDeque::new();
    while w.on() {
        for f in news.wait(500)? {
            // Everything osu! downloads arrives here too, and one file can be told twice.
            if last.contains(&f) {
                continue;
            }
            let Some(p) = settled(&f) else { continue };
            last.push_back(f);
            if last.len() > 20 {
                last.pop_front();
            }
            let age = (now() - p.at) as f64 / 1e7;
            // Somebody else's replay that was downloaded, or an old one.
            if !(-5.0..60.0).contains(&age) {
                continue;
            }
            w.heard();
            let at = util::qpc_secs() - age.max(0.0);
            let m = p.kind().map(|k| {
                let mut m = moment(k, at);
                if k == "pass rank" {
                    m.text = format!("{} rank", p.rank.trim_end_matches('H'));
                }
                (m, at)
            });
            w.news(News { list: m.into_iter().collect(), ..Default::default() });
        }
    }
    Ok(())
}

/// Where osu! puts its replays: next to the program in the old one, and in the player's own
/// folder in the new one, unless they moved it.
fn folder(exe: &Path) -> Option<PathBuf> {
    let old = exe.parent().map(|d| d.join("Data\\r")).filter(|d| d.is_dir());
    old.or_else(|| {
        let base = PathBuf::from(std::env::var_os("APPDATA")?).join("osu");
        let ini = std::fs::read_to_string(base.join("storage.ini")).unwrap_or_default();
        let moved = ini.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == "FullPath")).map(|(_, v)| PathBuf::from(v.trim()));
        Some(moved.filter(|d| d.is_dir()).unwrap_or(base).join("files"))
    })
}

/// The time in ticks of 100 nanoseconds since the year 1, like in the files.
fn now() -> i64 {
    let t = unsafe { windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime() };
    (((t.dwHighDateTime as i64) << 32) | t.dwLowDateTime as i64) + 504_911_232_000_000_000
}

/// Tells which files are new in a folder and everything below it.
struct Folder {
    dir: PathBuf,
    h: HANDLE,
    event: HANDLE,
    // Windows writes to these while nobody looks, so they mustn't move.
    buf: Box<std::cell::UnsafeCell<[u32; 4096]>>,
    over: Box<std::cell::UnsafeCell<OVERLAPPED>>,
}

impl Folder {
    fn watch(dir: &Path) -> Result<Self> {
        let path = util::wide(&dir.to_string_lossy());
        unsafe {
            let h = CreateFileW(
                windows::core::PCWSTR(path.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                None,
            )?;
            let event = CreateEventW(None, true, false, None)?;
            let f = Self { dir: dir.into(), h, event, buf: Box::new(std::cell::UnsafeCell::new([0; 4096])), over: Default::default() };
            f.ask()?;
            Ok(f)
        }
    }

    fn ask(&self) -> Result<()> {
        unsafe {
            *self.over.get() = OVERLAPPED { hEvent: self.event, ..Default::default() };
            ReadDirectoryChangesW(self.h, self.buf.get() as _, 4096 * 4, true, FILE_NOTIFY_CHANGE_FILE_NAME, None, Some(self.over.get()), None)?;
        }
        Ok(())
    }

    /// The files that came until now, or within so many milliseconds.
    fn wait(&self, ms: u32) -> Result<Vec<PathBuf>> {
        let mut out = Vec::new();
        unsafe {
            if WaitForSingleObject(self.event, ms) != WAIT_OBJECT_0 {
                return Ok(out);
            }
            let mut n = 0;
            GetOverlappedResult(self.h, self.over.get(), &mut n, false)?;
            let b = std::slice::from_raw_parts(self.buf.get() as *const u8, n as usize);
            // One entry after the other: where the next one is, what happened, and to which file.
            let mut at = 0;
            while at + 12 <= b.len() {
                let num = |i: usize| u32::from_le_bytes(b[at + i..at + i + 4].try_into().unwrap()) as usize;
                let (next, what, len) = (num(0), num(4) as u32, num(8));
                if matches!(FILE_ACTION(what), FILE_ACTION_ADDED | FILE_ACTION_RENAMED_NEW_NAME) && at + 12 + len <= b.len() {
                    let name: Vec<u16> = b[at + 12..at + 12 + len].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                    out.push(self.dir.join(String::from_utf16_lossy(&name)));
                }
                if next == 0 {
                    break;
                }
                at += next;
            }
        }
        self.ask()?;
        Ok(out)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        unsafe {
            let _ = CancelIoEx(self.h, Some(self.over.get()));
            // Windows has to let go of the memory first.
            let mut n = 0;
            let _ = GetOverlappedResult(self.h, self.over.get(), &mut n, true);
            let _ = CloseHandle(self.h);
            let _ = CloseHandle(self.event);
        }
    }
}

/// How a map went.
#[derive(Debug, PartialEq)]
struct Play {
    /// When it ended.
    at: i64,
    rank: String,
    /// The combo never broke.
    full: bool,
}

impl Play {
    fn kind(&self) -> Option<&'static str> {
        Some(match self.rank.as_str() {
            "F" => return None, // failed, or given up
            "X" | "XH" => "pass rank fullcombo perfect",
            _ if self.full => "pass rank fullcombo",
            "S" | "SH" | "A" => "pass rank",
            _ => "pass",
        })
    }
}

/// Read a new file, once it's written completely. None: it's no replay.
fn settled(f: &Path) -> Option<Play> {
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(200));
        let Ok(mut h) = std::fs::OpenOptions::new().read(true).share_mode(7).open(f) else { continue };
        // Songs and pictures come here as well: look at the beginning first.
        let mut head = [0u8; 6];
        if h.metadata().ok()?.len() == 0 {
            continue;
        }
        std::io::Read::read_exact(&mut h, &mut head).ok()?;
        if head[0] > 3 || head[5] != 0x0b || !(20_070_000..40_000_000).contains(&i32::from_le_bytes(head[1..5].try_into().ok()?)) {
            return None;
        }
        if let Some(p) = std::fs::read(f).ok().and_then(|b| parse(&b).ok()) {
            return Some(p);
        }
    }
    None
}

struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        ensure!(self.0.len() >= n, "it ends too early");
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }

    fn u16(&mut self) -> Result<u32> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?) as u32)
    }

    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into()?))
    }

    /// Text: nothing, or how many bytes (seven bits at a time) and then the letters.
    fn text(&mut self) -> Result<String> {
        if self.take(1)?[0] == 0 {
            return Ok(String::new());
        }
        let (mut n, mut shift) = (0usize, 0);
        loop {
            let b = self.take(1)?[0];
            n |= ((b & 127) as usize) << shift;
            shift += 7;
            if b < 128 || shift > 28 {
                break;
            }
        }
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
}

fn parse(file: &[u8]) -> Result<Play> {
    let mut b = Bytes(file);
    let mode = b.take(1)?[0];
    let version = b.i32()?;
    ensure!(mode < 4 && (20_070_000..40_000_000).contains(&version), "it's no replay");
    ensure!(b.text()?.len() == 32, "it's no replay");
    b.text()?; // the player's name
    b.text()?;
    let mut hits = [0u32; 6]; // great, good, bad, better than great, better than good, missed
    for h in &mut hits {
        *h = b.u16()?;
    }
    b.i32()?;
    b.u16()?;
    let perfect = b.take(1)?[0] != 0;
    let mods = b.i32()?;
    b.text()?;
    let at = i64::from_le_bytes(b.take(8)?.try_into()?);
    let n = b.i32()?.max(0) as usize;
    b.take(n)?; // how the mouse moved
    if version >= 30_000_001 {
        // The new osu! says more, at the very end.
        b.take(8)?;
        let n = b.i32()?.max(0) as usize;
        let v: Value = serde_json::from_slice(&lzma::unpack(b.take(n)?, 1 << 20)?)?;
        let missed = |k: &str| v["statistics"][k].as_u64().unwrap_or(0);
        return Ok(Play { at, rank: v["rank"].as_str().context("it doesn't say how it went")?.into(), full: missed("miss") + missed("large_tick_miss") + missed("combo_break") == 0 });
    }
    Ok(Play { at, rank: rank(mode, hits, mods).into(), full: hits[5] == 0 && perfect })
}

/// The old osu! doesn't write the rank, but this is how it finds it.
fn rank(mode: u8, h: [u32; 6], mods: i32) -> &'static str {
    let [great, good, bad, geki, katu, miss] = h.map(|n| n as f64);
    // Hidden and flashlight make it silver.
    let silver = mods & (8 | 1024) != 0;
    let best = |s: &'static str, h: &'static str| if silver { h } else { s };
    let by = |part: f64, limits: [f64; 4]| match part {
        p if p >= 1.0 => best("X", "XH"),
        p if p > limits[0] => best("S", "SH"),
        p if p > limits[1] => "A",
        p if p > limits[2] => "B",
        p if p > limits[3] => "C",
        _ => "D",
    };
    match mode {
        2 => by((great + good + bad) / (great + good + bad + katu + miss).max(1.0), [0.98, 0.94, 0.9, 0.85]),
        3 => by((300.0 * (great + geki) + 200.0 * katu + 100.0 * good + 50.0 * bad) / (300.0 * (great + geki + katu + good + bad + miss)).max(1.0), [0.95, 0.9, 0.8, 0.7]),
        _ => {
            let all = (great + good + bad + miss).max(1.0);
            let (part, none) = (great / all, miss == 0.0);
            match () {
                _ if great == all => best("X", "XH"),
                _ if part > 0.9 && bad / all <= 0.01 && none => best("S", "SH"),
                _ if part > 0.8 && none || part > 0.9 => "A",
                _ if part > 0.7 && none || part > 0.8 => "B",
                _ if part > 0.6 => "C",
                _ => "D",
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_of_the_old_osu() {
        assert_eq!(rank(0, [100, 0, 0, 0, 0, 0], 0), "X");
        assert_eq!(rank(0, [100, 0, 0, 0, 0, 0], 8), "XH");
        assert_eq!(rank(0, [95, 5, 0, 0, 0, 0], 0), "S");
        assert_eq!(rank(0, [95, 4, 0, 0, 0, 1], 0), "A");
        assert_eq!(rank(0, [85, 14, 0, 0, 0, 1], 0), "B");
        assert_eq!(rank(0, [50, 50, 0, 0, 0, 0], 0), "D");
        assert_eq!(rank(2, [90, 5, 5, 0, 0, 0], 0), "X");
        assert_eq!(rank(3, [10, 0, 0, 90, 0, 0], 0), "X");
    }

    /// A file like osu!'s, with an empty replay in it.
    fn file(version: i32, hits: [u16; 6], perfect: bool, at: i64, details: Option<&str>) -> Vec<u8> {
        let mut f = vec![0u8];
        f.extend(version.to_le_bytes());
        let text = |f: &mut Vec<u8>, t: &str| {
            f.extend([0x0b, t.len() as u8]);
            f.extend(t.as_bytes());
        };
        ["a".repeat(32).as_str(), "Somebody", &"b".repeat(32)].into_iter().for_each(|t| text(&mut f, t));
        hits.iter().for_each(|h| f.extend(h.to_le_bytes()));
        f.extend(5i32.to_le_bytes());
        f.extend(7u16.to_le_bytes());
        f.push(perfect as u8);
        f.extend(0i32.to_le_bytes());
        f.push(0);
        f.extend(at.to_le_bytes());
        f.extend(3i32.to_le_bytes());
        f.extend([1, 2, 3]);
        f.extend(0i64.to_le_bytes());
        if let Some(d) = details {
            use base64::Engine;
            let d = base64::engine::general_purpose::STANDARD.decode(d).unwrap();
            f.extend((d.len() as i32).to_le_bytes());
            f.extend(d);
        }
        f
    }

    // Packed with Python: rank F; rank A with one missed; rank B without any; rank X.
    const F: &str = "XQAAgAD//////////wA9iIhnA+Jach+eSs3Nlvk4hcSaHzLvdiCrBnuDdCxAI+R9sMo8ZFKhzB2Fx5OMM2UVlZu5oxGR2ERMLFEZ1p75wKP2JWlG783NI0mFIUt64b0KXx//yergAA==";
    const A: &str = "XQAAgAD//////////wA9iIhnA+Jach+eSs3Nlvk4hcSaHzLvdiCrBnuDdCxAI+R9sMo8ZFKhzB2Fx5OMM2TDb5u5oxGR2ERMLFEZ1p75wKP2JWWTORRno27K92zmAVaMCvWO/51uQAA=";
    const B: &str = "XQAAgAD//////////wA9iIhnA+Jach+eSs3Nlvk4hcSaHzLvdiCrBnuDdCxAI+R9sMo8ZFKhzB2Fx5OMM2TT3Zu5oxGR2ERMLFEZ1p75NQw2Gkx8OvAlEOAjxRS6ZKY2Y8T/iZEgAA==";
    const X: &str = "XQAAgAD//////////wA9iIhnA+Jach+eSs3Nlvk4hcSaHzLvdiCrBnuDdCxAI+R9sMo8ZFKhzB2Fx5OMM2Y9VgPyHmPZehVzLrhC/Xn8fnvsSfDU6/5MSIV/6D/8rISA";

    #[test]
    fn how_it_went() {
        let kind = |b: Vec<u8>| parse(&b).unwrap().kind();
        let new = |d| kind(file(30_000_019, [1, 1, 1, 0, 0, 1], false, 9, Some(d)));
        assert_eq!([F, A, B, X].map(new), [None, Some("pass rank"), Some("pass rank fullcombo"), Some("pass rank fullcombo perfect")]);
        assert_eq!(kind(file(20_260_924, [50, 40, 10, 0, 0, 3], false, 9, None)), Some("pass"));
        assert_eq!(kind(file(20_260_924, [95, 5, 0, 0, 0, 0], true, 9, None)), Some("pass rank fullcombo"));
        assert_eq!(parse(&file(20_260_924, [9; 6], true, 1234, None)).unwrap().at, 1234);
        assert!(parse(b"PK something else entirely that is a bit longer than the beginning").is_err());
        let whole = file(30_000_019, [1; 6], false, 9, Some(A));
        assert!((0..whole.len()).all(|n| parse(&whole[..n]).is_err()), "half a file is none");
    }

    #[test]
    fn sees_new_files() {
        let d = std::env::temp_dir().join(format!("rewind-osu-{}", util::qpc_hns()));
        std::fs::create_dir_all(d.join("a\\ab")).unwrap();
        let f = Folder::watch(&d).unwrap();
        assert!(f.wait(10).unwrap().is_empty());
        let at = now();
        std::fs::write(d.join("a\\ab\\abc"), file(30_000_019, [1; 6], false, at, Some(A))).unwrap();
        std::fs::write(d.join("a\\ab\\song"), b"ID3 this is no replay").unwrap();
        let mut l = Vec::new();
        for _ in 0..20 {
            l.extend(f.wait(100).unwrap());
        }
        assert_eq!(l, [d.join("a\\ab\\abc"), d.join("a\\ab\\song")]);
        assert_eq!(settled(&l[0]).unwrap().at, at);
        assert_eq!(settled(&l[1]), None);
        drop(f);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// `REWIND_REAL_OSU=<folder with replays>`: how many of each kind there are.
    #[test]
    #[ignore]
    fn real_files() {
        fn walk(d: &Path, kinds: &mut std::collections::BTreeMap<String, u32>) {
            for f in std::fs::read_dir(d).into_iter().flatten().flatten() {
                if f.path().is_dir() {
                    walk(&f.path(), kinds);
                } else if let Some(p) = std::fs::read(f.path()).ok().and_then(|b| parse(&b).ok()) {
                    *kinds.entry(format!("{} {:?}", p.rank, p.kind())).or_default() += 1;
                }
            }
        }
        let mut kinds = Default::default();
        walk(Path::new(&std::env::var("REWIND_REAL_OSU").unwrap()), &mut kinds);
        println!("{kinds:?}");
    }
}
