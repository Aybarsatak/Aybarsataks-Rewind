//! Fortnite saves a replay of every match for the player. It says to the millisecond when they
//! eliminated somebody, but the game only finishes it when the match is over: until then nobody
//! can read what happened. So Rewind keeps the recording of the match, and cuts afterwards.

use anyhow::{bail, ensure, Context, Result};
use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Read, Seek};
use std::path::{Path, PathBuf};

use super::{moment, streak, test_folder, News, Watch};
use crate::recorder::Moment;
use crate::{crypto, util};

/// How much of the recording has to stay for a whole match, in seconds.
pub const MATCH: u32 = 1800;
/// Eliminations that are at most this many seconds apart are one streak.
const TOGETHER: f64 = 15.0;

#[derive(Debug, PartialEq, Clone, Copy)]
enum What {
    /// Knocked down, but not out yet.
    Knock,
    Out,
    /// The place the team ended on.
    Place(u32),
}

/// Something the player did, in seconds since the match began.
#[derive(Debug, PartialEq, Clone)]
struct Event {
    at: f64,
    what: What,
    /// Whom, if the file says it: it doesn't for bots.
    whom: Vec<u8>,
}

#[derive(Debug)]
struct Replay {
    /// When the match began, by this PC's clock (see `clock`).
    start: i64,
    seconds: f64,
    events: Vec<Event>,
}

pub fn listen(w: &Watch) -> Result<()> {
    let base = match test_folder("REWIND_TEST_FORTNITE") {
        Some(t) => t,
        None => std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("FortniteGame\\Saved")),
    };
    let base = base.context("Fortnite's folder wasn't found")?;
    let demos = base.join("Demos");
    let began = clock();
    let (mut done, mut tries) = (HashSet::new(), HashMap::<PathBuf, u32>::new());
    loop {
        // When the game is closed, its last file may just have been finished.
        let on = w.nap(4000);
        let me = players(&base.join("Cloud"));
        for f in newest(&demos) {
            if done.contains(&f) {
                continue;
            }
            match read(&f, &me) {
                Ok(None) => w.heard(), // the match is still running
                Ok(Some(r)) => {
                    if r.start + (r.seconds * 1e7) as i64 > began - 30 * 10_000_000 {
                        w.heard();
                        // From the match's clock to the recording's.
                        let zero = util::qpc_secs() - (clock() - r.start) as f64 / 1e7;
                        let list = moments(&r.events).into_iter().map(|(mut m, since)| {
                            m.at += zero;
                            (m, since + zero)
                        });
                        w.news(News { list: list.collect(), past: true, ..Default::default() });
                    }
                    done.insert(f);
                }
                Err(e) => {
                    // The game may be writing it right now.
                    let n = tries.entry(f.clone()).or_default();
                    *n += 1;
                    if *n > 5 {
                        w.trouble(&format!("its file about the last match couldn't be read ({e:#})"));
                        done.insert(f);
                    }
                }
            }
        }
        if !on {
            return Ok(());
        }
    }
}

/// This PC's local time in ticks of 100 nanoseconds since the year 1, like in the files.
fn clock() -> i64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
    let mut local = FILETIME::default();
    unsafe {
        let utc = GetSystemTimePreciseAsFileTime();
        let _ = windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime(&utc, &mut local);
    }
    (((local.dwHighDateTime as i64) << 32) | local.dwLowDateTime as i64) + 504_911_232_000_000_000
}

/// The accounts that have played on this PC: each has a folder with its id.
fn players(cloud: &Path) -> Vec<Vec<u8>> {
    std::fs::read_dir(cloud).into_iter().flatten().flatten().filter_map(|d| unhex(&d.file_name().to_string_lossy())).filter(|id| id.len() == 16).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.is_ascii() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// The replays of the last two matches. Their names are the times they began.
fn newest(demos: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(demos).into_iter().flatten().flatten().map(|f| f.path()).filter(|p| {
        let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        n.starts_with("unsavedreplay-") && n.ends_with(".replay")
    }).collect();
    all.sort();
    all.split_off(all.len().saturating_sub(2))
}

struct Bytes<R>(R);

impl<R: Read> Bytes<R> {
    fn take(&mut self, n: usize) -> Result<Vec<u8>> {
        ensure!(n <= 8 << 20, "a part of it is too large");
        let mut b = vec![0; n];
        self.0.read_exact(&mut b)?;
        Ok(b)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    /// Text begins with its length; it's negative if every letter has two bytes.
    fn text(&mut self) -> Result<String> {
        let n = self.u32()? as i32;
        let t = if n < 0 {
            let b = self.take(n.unsigned_abs() as usize * 2)?;
            String::from_utf16_lossy(&b.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
        } else {
            self.take(n as usize)?.iter().map(|b| *b as char).collect()
        };
        Ok(t.trim_end_matches('\0').to_string())
    }
}

/// What the file says about these players. None: the match is still running.
fn read(file: &Path, me: &[Vec<u8>]) -> Result<Option<Replay>> {
    // The game has it open while it plays.
    use std::os::windows::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new().read(true).share_mode(7).open(file)?;
    parse(BufReader::with_capacity(16 * 1024, f), me)
}

fn parse<R: Read + Seek>(r: R, me: &[Vec<u8>]) -> Result<Option<Replay>> {
    let mut b = Bytes(r);
    ensure!(b.u32()? == 0x1CA2_E27F, "it's no replay");
    let version = b.u32()?;
    ensure!((6..100).contains(&version), "it's from an old version");
    if version >= 7 {
        let n = b.u32()? as usize;
        b.take(n.min(10_000) * 20)?;
    }
    let ms = b.u32()?;
    b.take(8)?; // the game's version
    b.text()?;
    let live = b.u32()? != 0;
    let start = i64::from_le_bytes(b.take(8)?.try_into().unwrap());
    b.u32()?; // packed?
    let locked = b.u32()? != 0;
    let n = b.u32()? as usize;
    let key = b.take(n.min(1024))?;
    if live || (locked && key.iter().all(|k| *k == 0)) {
        return Ok(None);
    }
    let mut events = Vec::new();
    // One part after the other: what kind, how long, and what's in it.
    while let Ok(kind) = b.u32() {
        let size = b.u32()?;
        if kind != 3 {
            b.0.seek_relative(size as i64)?;
            continue;
        }
        let mut p = Bytes(std::io::Cursor::new(b.take(size as usize)?));
        let (_, group, what) = (p.text()?, p.text()?, p.text()?);
        let at = p.u32()? as f64 / 1000.0;
        p.u32()?;
        let elim = group == "playerElim";
        if !elim && what != "AthenaMatchTeamStats" {
            continue;
        }
        let n = p.u32()? as usize;
        let mut data = p.take(n)?;
        if locked {
            data = crypto::decrypt_aes(&key, &data)?;
        }
        if !elim {
            if let Some(place) = data.get(4..8) {
                events.push(Event { at, what: What::Place(u32::from_le_bytes(place.try_into().unwrap())), whom: Vec::new() });
            }
        } else if let Ok(Some(e)) = elimination(&data, at, me) {
            events.push(e);
        }
    }
    Ok(Some(Replay { start, seconds: ms as f64 / 1000.0, events }))
}

/// Who did what to whom, if it was one of these players and they didn't do it to themself.
fn elimination(data: &[u8], at: f64, me: &[Vec<u8>]) -> Result<Option<Event>> {
    let mut b = Bytes(data.get(165..).context("too short")?);
    let who = |b: &mut Bytes<&[u8]>| -> Result<Vec<u8>> {
        Ok(match b.u8()? {
            0x03 => Vec::new(),
            0x10 => b.text()?.into_bytes(),
            0x11 => {
                let n = b.u8()? as usize;
                b.take(n)?
            }
            _ => bail!("somebody unknown"),
        })
    };
    let (whom, by) = (who(&mut b)?, who(&mut b)?);
    b.u8()?; // with what
    let knock = b.u32()? != 0;
    if !me.contains(&by) || whom == by {
        return Ok(None);
    }
    Ok(Some(Event { at, what: if knock { What::Knock } else { What::Out }, whom }))
}

/// What of it is worth telling, with streaks counted. Somebody who's knocked down first and
/// out later is only one.
fn moments(events: &[Event]) -> Vec<(Moment, f64)> {
    let mut events = events.to_vec();
    events.sort_by(|a, b| a.at.total_cmp(&b.at));
    let mut out = Vec::new();
    let mut row: Vec<f64> = Vec::new();
    let mut down: Vec<Vec<u8>> = Vec::new();
    for e in events {
        let base = match e.what {
            What::Place(1) => {
                out.push((moment("match", e.at), e.at));
                continue;
            }
            What::Place(_) => continue,
            What::Knock => "knock",
            What::Out => "kill",
        };
        // Bots have no name, but one that was down is the first to be out.
        if e.what == What::Out {
            if let Some(i) = down.iter().position(|d| *d == e.whom) {
                down.remove(i);
                out.push((moment(base, e.at), e.at));
                continue;
            }
        } else {
            down.push(e.whom);
        }
        if row.last().is_some_and(|t| e.at - t > TOGETHER) {
            row.clear();
        }
        row.push(e.at);
        let n = row.len();
        let mut m = moment(format!("{base} {}", streak(n.min(4) as u32)).trim_end(), e.at);
        if n > 3 {
            m.text = format!("{n} eliminations");
        }
        out.push((m, row[0]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(l: &[Event]) -> Vec<(String, f64, f64)> {
        moments(l).into_iter().map(|(m, s)| (m.kind, m.at, s)).collect()
    }

    fn e(at: f64, what: What, whom: &str) -> Event {
        Event { at, what, whom: whom.as_bytes().to_vec() }
    }

    #[test]
    fn streaks() {
        use What::*;
        assert_eq!(told(&[e(10.0, Out, "a"), e(30.0, Out, "b"), e(40.0, Out, "c"), e(54.0, Out, "d")]), [("kill".into(), 10.0, 10.0), ("kill".into(), 30.0, 30.0), ("kill double".into(), 40.0, 30.0), ("kill triple".into(), 54.0, 30.0)]);
        // Knocked down and then out: that's one, not two.
        assert_eq!(told(&[e(10.0, Knock, "a"), e(12.0, Knock, ""), e(15.0, Out, "a"), e(16.0, Out, ""), e(17.0, Out, "")]), [("knock".into(), 10.0, 10.0), ("knock double".into(), 12.0, 10.0), ("kill".into(), 15.0, 15.0), ("kill".into(), 16.0, 16.0), ("kill triple".into(), 17.0, 10.0)]);
        assert_eq!(told(&[e(5.0, Place(4), ""), e(900.0, Place(1), "")]), [("match".into(), 900.0, 900.0)]);
        let many: Vec<_> = (0..6).map(|i| e(i as f64, Out, &i.to_string())).collect();
        let last = moments(&many).pop().unwrap();
        assert_eq!((last.0.kind.as_str(), last.0.text.as_str(), last.1), ("kill quad", "6 eliminations", 0.0));
    }

    /// A file like the game's, with these events (group, name, milliseconds, content).
    fn file(live: bool, events: &[(&str, &str, u32, Vec<u8>)]) -> Vec<u8> {
        let mut f = Vec::new();
        let num = |f: &mut Vec<u8>, n: u32| f.extend(n.to_le_bytes());
        let text = |f: &mut Vec<u8>, t: &str| {
            f.extend((t.len() as u32 + 1).to_le_bytes());
            f.extend(t.as_bytes());
            f.push(0);
        };
        [0x1CA2_E27F, 7, 1].into_iter().for_each(|n| num(&mut f, n));
        f.extend([0; 20]);
        [60_000, 1, 2].into_iter().for_each(|n| num(&mut f, n));
        // A name with two bytes a letter.
        num(&mut f, -3i32 as u32);
        f.extend([b'A', 0, b'B', 0, 0, 0]);
        num(&mut f, live as u32);
        f.extend(777i64.to_le_bytes());
        [1, 0, 0].into_iter().for_each(|n| num(&mut f, n));
        [1, 3].into_iter().for_each(|n| num(&mut f, n));
        f.extend([9, 9, 9]);
        for (group, name, at, data) in events {
            let mut p = Vec::new();
            ["id", group, name].into_iter().for_each(|t| text(&mut p, t));
            [*at, *at, data.len() as u32].into_iter().for_each(|n| num(&mut p, n));
            p.extend(data);
            num(&mut f, 3);
            num(&mut f, p.len() as u32);
            f.extend(p);
        }
        f
    }

    #[test]
    fn reads_the_file() {
        let me = vec![7u8; 16];
        let elim = |whom: &[u8], by: &[u8], knock: u32| {
            let mut d = vec![0u8; 165];
            for p in [whom, by] {
                match p.len() {
                    0 => d.push(3),
                    n => d.extend([&[0x11, n as u8], p].concat()),
                }
            }
            d.push(5);
            d.extend(knock.to_le_bytes());
            d
        };
        let place = |n: u32| [0u32, n, 99].iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<u8>>();
        let events = [
            ("playerElim", "versionedEvent", 1500, elim(&[1; 16], &me, 1)),
            ("playerElim", "versionedEvent", 2000, elim(&[1; 16], &[2; 16], 0)),
            ("playerElim", "versionedEvent", 2500, elim(&me, &me, 0)),
            ("playerElim", "versionedEvent", 3000, elim(&[], &me, 0)),
            ("playerElim", "versionedEvent", 3500, vec![1; 40]),
            ("AthenaReplayBrowserEvents", "AthenaMatchTeamStats", 4000, place(1)),
            ("Other", "Thing", 5000, vec![1]),
        ];
        let r = parse(std::io::Cursor::new(file(false, &events)), &[me.clone()]).unwrap().unwrap();
        assert_eq!((r.start, r.seconds), (777, 60.0));
        assert_eq!(r.events, [Event { at: 1.5, what: What::Knock, whom: vec![1; 16] }, Event { at: 3.0, what: What::Out, whom: vec![] }, Event { at: 4.0, what: What::Place(1), whom: vec![] }]);
        assert!(parse(std::io::Cursor::new(file(true, &events)), &[me]).unwrap().is_none(), "still running");
        assert!(parse(std::io::Cursor::new(b"something else".to_vec()), &[]).is_err());
    }

    /// `REWIND_REAL_FORTNITE=<FortniteGame\Saved>`: count what's in real files.
    #[test]
    #[ignore]
    fn real_files() {
        let base = PathBuf::from(std::env::var("REWIND_REAL_FORTNITE").unwrap());
        let me = players(&base.join("Cloud"));
        let (mut n, mut kinds) = (0, std::collections::BTreeMap::<String, u32>::new());
        for f in std::fs::read_dir(base.join("Demos")).unwrap().flatten() {
            match read(&f.path(), &me) {
                Ok(Some(r)) => {
                    n += 1;
                    let at = (r.start - 504_911_232_000_000_000) / 10_000_000;
                    for (m, since) in moments(&r.events) {
                        println!("{} {:.1} {:.1} {}", at, m.at, since, m.kind);
                        *kinds.entry(m.kind).or_default() += 1;
                    }
                }
                Ok(None) => println!("# not finished"),
                Err(e) => println!("# {e:#}"),
            }
        }
        println!("# {n} matches, {kinds:?}");
    }
}
