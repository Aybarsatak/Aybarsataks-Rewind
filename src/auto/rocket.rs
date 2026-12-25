//! Rocket League tells other programs on the same PC what happens in a match through Psyonix's
//! official Stats API, once a settings file of its own says how often. Rewind only listens.

use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{ErrorKind, Read};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::{test_folder, valve, News, Watch};
use crate::{games, util};

const FILE: &str = "TAStatsAPI.ini";
const SECTION: &str = "[TAGame.MatchStatsExporter_TA]";
/// How often a second the game says how the match stands. Zero means it says nothing.
const RATE: &str = "PacketSendRate=5";
/// The first line of a file that wasn't there before.
const MINE: &str = "; Written by Rewind so that it can clip your goals. It's removed when you switch that off.";
/// Stands above a line Rewind changed, with what it said before.
const WAS: &str = "; Changed by Rewind, before: ";

fn folders() -> Vec<PathBuf> {
    let mut all = valve::steam_folders("rocketleague\\TAGame\\Config");
    if test_folder("REWIND_TEST_STEAM").is_none() {
        all.extend(games::epic_folders("Rocket League").into_iter().map(|d| d.join("TAGame\\Config")).filter(|d| d.is_dir()));
    }
    all
}

/// The folder of the game that's running: …\rocketleague\Binaries\Win64\RocketLeague.exe
fn folder_of(exe: &str) -> Option<PathBuf> {
    Path::new(exe).ancestors().nth(3).map(|d| d.join("TAGame\\Config")).filter(|d| d.is_dir())
}

/// What the file has to say so the game talks; None if it does already.
fn switched_on(old: Option<&str>) -> Option<String> {
    let Some(old) = old else {
        return Some(format!("{MINE}\r\n{SECTION}\r\nPort=49123\r\n{RATE}\r\n"));
    };
    if value(old, "PacketSendRate").and_then(|v| v.parse::<f64>().ok()).is_some_and(|r| r > 0.0) {
        return None;
    }
    let mut out = String::new();
    let (mut inside, mut done) = (false, false);
    for l in old.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            if inside && !done {
                (out, done) = (out + &format!("{WAS}\r\n{RATE}\r\n"), true);
            }
            inside = t.eq_ignore_ascii_case(SECTION);
        }
        if inside && !done && key(t).is_some_and(|k| k.eq_ignore_ascii_case("PacketSendRate")) {
            (out, done) = (out + &format!("{WAS}{l}\r\n{RATE}\r\n"), true);
            continue;
        }
        out += l;
        out += "\r\n";
    }
    if !done {
        if !inside {
            out += &format!("{WAS}\r\n{SECTION}\r\n");
        }
        out += &format!("{WAS}\r\n{RATE}\r\n");
    }
    Some(like(old, out))
}

/// With the line ends that the file had before.
fn like(old: &str, new: String) -> String {
    if old.contains('\n') && !old.contains("\r\n") {
        new.replace("\r\n", "\n")
    } else {
        new
    }
}

/// Undo that. None: there's nothing of Rewind in it. An empty text: the file wasn't there.
fn switched_off(old: &str) -> Option<String> {
    if old.starts_with(MINE) {
        return Some(String::new());
    }
    if !old.contains(WAS) {
        return None;
    }
    let mut out = String::new();
    let mut lines = old.lines();
    while let Some(l) = lines.next() {
        match l.strip_prefix(WAS.trim_end()) {
            Some(before) => {
                lines.next(); // Rewind's own line
                if !before.trim().is_empty() {
                    out += before.strip_prefix(' ').unwrap_or(before);
                    out += "\r\n";
                }
            }
            None => {
                out += l;
                out += "\r\n";
            }
        }
    }
    Some(like(old, out))
}

fn key(line: &str) -> Option<&str> {
    line.split_once('=').map(|(k, _)| k.trim()).filter(|k| !k.starts_with(';'))
}

/// What a file says for the Stats API.
fn value(text: &str, name: &str) -> Option<String> {
    let mut inside = false;
    text.lines().map(str::trim).find_map(|l| {
        if l.starts_with('[') {
            inside = l.eq_ignore_ascii_case(SECTION);
        }
        let (k, v) = l.split_once('=')?;
        (inside && k.trim().eq_ignore_ascii_case(name)).then(|| v.trim().to_string())
    })
}

fn read(d: &Path) -> Result<Option<String>> {
    let f = d.join(FILE);
    match std::fs::read(&f) {
        Ok(b) => Ok(Some(String::from_utf8(b).ok().with_context(|| format!("couldn't read {}", f.display()))?)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("couldn't read {}", f.display())),
    }
}

/// Returns whether anything had to be changed: the game only reads it when it starts.
fn set_up_in(d: &Path, on: bool) -> Result<bool> {
    let f = d.join(FILE);
    let old = read(d)?;
    let new = if on { switched_on(old.as_deref()) } else { old.as_deref().and_then(switched_off) };
    let Some(new) = new else { return Ok(false) };
    if new.is_empty() {
        std::fs::remove_file(&f).with_context(|| format!("couldn't remove {}", f.display()))?;
    } else {
        std::fs::write(&f, new).with_context(|| format!("couldn't write to {}", f.display()))?;
    }
    Ok(true)
}

pub fn set_up(on: bool) -> Result<()> {
    folders().iter().try_for_each(|d| set_up_in(d, on).map(|_| ()))
}

/// For the page about the games.
pub fn installed() -> Value {
    let f = folders();
    let ready = |d: &PathBuf| read(d).ok().flatten().is_some_and(|t| switched_on(Some(&t)).is_none());
    json!({ "found": !f.is_empty(), "ready": f.iter().any(ready) })
}

/// The account that's signed in to Steam, as the game writes it.
fn steam_player() -> Option<String> {
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let (k, v) = (util::wide("Software\\Valve\\Steam\\ActiveProcess"), util::wide("ActiveUser"));
    let (mut id, mut len) = (0u32, 4u32);
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, windows::core::PCWSTR(k.as_ptr()), windows::core::PCWSTR(v.as_ptr()), RRF_RT_REG_DWORD, None, Some(&mut id as *mut _ as _), Some(&mut len)) };
    (r.is_ok() && id != 0).then(|| format!("Steam|{}|", 76561197960265728u64 + id as u64))
}

pub fn listen(w: &Watch) -> Result<()> {
    let d = folder_of(&w.game.path).or_else(|| folders().into_iter().next()).context("the game's settings folder wasn't found")?;
    if set_up_in(&d, true)? {
        w.trouble("it will tell Rewind what happens the next time you start it");
    }
    let port = read(&d)?.as_deref().and_then(|t| value(t, "Port")).and_then(|p| p.parse().ok()).unwrap_or(49123u16);
    let mut waiting = Some(Instant::now());
    let mut s = Rocket { steam: steam_player(), ..Default::default() };
    while w.on() {
        let Ok(mut c) = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(1)) else {
            if waiting.is_some_and(|t| t.elapsed() > Duration::from_secs(120)) {
                w.trouble("it hasn't told Rewind anything yet. Close the game and start it once more");
                waiting = None;
            }
            w.nap(5000);
            continue;
        };
        c.set_read_timeout(Some(Duration::from_millis(500)))?;
        let (mut buf, mut part) = (Vec::new(), vec![0u8; 64 * 1024]);
        while w.on() {
            match c.read(&mut part) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&part[..n]);
                    for v in take(&mut buf) {
                        waiting = None;
                        w.heard();
                        w.news(s.news(&v, util::qpc_secs()));
                    }
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }
        w.nap(2000);
    }
    Ok(())
}

/// The complete messages at the beginning of what has arrived. They come one after the
/// other with nothing in between.
fn take(buf: &mut Vec<u8>) -> Vec<Value> {
    let (mut out, mut done) = (Vec::new(), 0);
    loop {
        let mut it = serde_json::Deserializer::from_slice(&buf[done..]).into_iter::<Value>();
        match it.next() {
            Some(Ok(v)) => {
                done += it.byte_offset();
                out.push(v);
            }
            Some(Err(e)) if e.is_eof() => break,
            // Not what was expected: go on with the next one.
            Some(Err(_)) => match buf[done + 1..].iter().position(|b| *b == b'{') {
                Some(i) => done += 1 + i,
                None => done = buf.len(),
            },
            None => {
                done = buf.len();
                break;
            }
        }
    }
    buf.drain(..done);
    if buf.len() > 4 << 20 {
        buf.clear();
    }
    out
}

/// What the game has said about this match so far.
#[derive(Default)]
struct Rocket {
    /// How the game writes the player's Steam account, if there's one.
    steam: Option<String>,
    /// The player's own id, once it's clear.
    me: Option<String>,
    votes: HashMap<String, u32>,
    id: String,
    name: String,
    team: Option<i64>,
    /// Goals, assists and saves.
    before: Option<[i64; 3]>,
    epic: f64,
    told: bool,
}

impl Rocket {
    fn news(&mut self, v: &Value, now: f64) -> News {
        let mut out = News::default();
        // What's in a message is text once more.
        let d = match &v["Data"] {
            Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
            o => o.clone(),
        };
        match v["Event"].as_str().unwrap_or("") {
            "UpdateState" => self.state(&d, now, &mut out),
            "StatfeedEvent" => {
                let what: String = d["EventName"].as_str().unwrap_or("").chars().filter(|c| c.is_alphabetic()).collect();
                let mine = !self.name.is_empty() && d["MainTarget"]["Name"] == self.name.as_str() && d["MainTarget"]["TeamNum"].as_i64() == self.team;
                if mine && self.before.is_some() && what.eq_ignore_ascii_case("EpicSave") {
                    out.add("save epicsave", now, now);
                    self.epic = now;
                }
            }
            "MatchEnded" => {
                let winner = d["WinnerTeamNum"].as_i64();
                self.ended(winner.is_some() && winner == self.team, now, &mut out);
            }
            "MatchDestroyed" => (self.id, self.before, self.team) = (String::new(), None, None),
            _ => {}
        }
        out
    }

    fn state(&mut self, d: &Value, now: f64, out: &mut News) {
        let game = &d["Game"];
        let id = d["MatchGuid"].as_str().unwrap_or("");
        if id != self.id {
            (self.id, self.before, self.told, self.team) = (id.into(), None, false, None);
        }
        let all = d["Players"].as_array().map(|p| p.as_slice()).unwrap_or(&[]);
        let Some(p) = self.find(all, game) else {
            self.before = None;
            return;
        };
        (self.name, self.team) = (p["Name"].as_str().unwrap_or("").into(), p["TeamNum"].as_i64());
        let count = ["Goals", "Assists", "Saves"].map(|k| p[k].as_i64().unwrap_or(0));
        if let Some(b) = self.before {
            for n in b[0]..count[0] {
                let mut kind = String::from("goal");
                if game["bOvertime"] == true {
                    kind += " overtime";
                }
                if n == 2 {
                    kind += " hattrick";
                }
                out.add(&kind, now, now);
            }
            if count[1] > b[1] {
                out.add("assist", now, now);
            }
            // The epic one was told already.
            if count[2] > b[2] && now - self.epic > 2.0 {
                out.add("save", now, now);
            }
        }
        self.before = Some(count);
        if game["bHasWinner"] == true {
            let team = game["Teams"].as_array().into_iter().flatten().find(|t| t["TeamNum"].as_i64() == self.team);
            self.ended(team.is_some_and(|t| t["Name"].is_string() && t["Name"] == game["Winner"]), now, out);
        }
    }

    fn ended(&mut self, won: bool, now: f64, out: &mut News) {
        if won && !self.told && self.before.is_some() {
            out.add("match", now, now);
        }
        self.told |= won;
        out.over = true;
    }

    /// Which of the players sits at this PC? The game doesn't say it directly.
    fn find<'a>(&mut self, all: &'a [Value], game: &Value) -> Option<&'a Value> {
        let id = |p: &Value| p["PrimaryId"].as_str().unwrap_or("").to_string();
        // Details like the boost are only there for the own team, or for somebody who watches.
        let ours: Vec<&Value> = all.iter().filter(|p| p.get("Boost").is_some()).collect();
        if ours.iter().any(|p| p["TeamNum"] != ours[0]["TeamNum"]) {
            return None;
        }
        if let Some(p) = all.iter().find(|p| self.steam.as_ref().is_some_and(|s| id(p).starts_with(s.as_str()))) {
            return Some(p);
        }
        if let Some(p) = self.me.as_ref().and_then(|m| all.iter().find(|p| id(p) == *m)) {
            return Some(p);
        }
        if ours.len() == 1 {
            self.me = Some(id(ours[0]));
            return Some(ours[0]);
        }
        // The camera follows the own car, except in replays.
        if game["bHasTarget"] == true && game["bReplay"] != true {
            let t = &game["Target"];
            if let Some(p) = ours.iter().find(|p| p["Name"] == t["Name"] && p["Shortcut"] == t["Shortcut"]) {
                *self.votes.entry(id(p)).or_default() += 1;
            }
            let sum: u32 = self.votes.values().sum();
            if let Some((m, _)) = self.votes.iter().find(|(_, n)| **n >= 20 && **n * 10 >= sum * 9) {
                self.me = Some(m.clone());
            }
        }
        self.me.as_ref().and_then(|m| all.iter().find(|p| id(p) == *m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(n: &News) -> Vec<&str> {
        n.list.iter().map(|(m, _)| m.kind.as_str()).collect()
    }

    fn player(name: &str, team: i64, stats: [i64; 3], boost: bool) -> Value {
        let mut p = json!({ "Name": name, "PrimaryId": format!("Epic|{name}|0"), "Shortcut": 1, "TeamNum": team, "Goals": stats[0], "Assists": stats[1], "Saves": stats[2] });
        if boost {
            p["Boost"] = 33.into();
        }
        p
    }

    fn state(players: Vec<Value>, game: Value) -> Value {
        let mut g = json!({ "Teams": [{ "Name": "Blue", "TeamNum": 0 }, { "Name": "Orange", "TeamNum": 1 }], "bOvertime": false, "bReplay": false, "bHasWinner": false, "Winner": "", "bHasTarget": false });
        g.as_object_mut().unwrap().extend(game.as_object().unwrap().clone());
        // The way it's really sent: text in text.
        json!({ "Event": "UpdateState", "Data": json!({ "MatchGuid": "A", "Players": players, "Game": g }).to_string() })
    }

    #[test]
    fn goals_and_saves() {
        let mut s = Rocket::default();
        let mut n = |me: [i64; 3], other: [i64; 3], g: Value, now: f64| {
            let n = s.news(&state(vec![player("Me", 1, me, true), player("Them", 0, other, false)], g), now);
            (told(&n).join(","), n.over)
        };
        assert_eq!(n([1, 0, 0], [0; 3], json!({}), 1.0), (String::new(), false), "joined in the middle");
        assert_eq!(n([2, 0, 0], [0; 3], json!({}), 2.0).0, "goal");
        assert_eq!(n([2, 0, 0], [5, 5, 5], json!({}), 3.0).0, "", "somebody else's");
        assert_eq!(n([3, 1, 1], [5, 5, 5], json!({ "bOvertime": true }), 4.0).0, "goal overtime hattrick,assist,save");
        assert_eq!(n([3, 1, 1], [5, 5, 5], json!({ "bHasWinner": true, "Winner": "Orange" }), 5.0), ("match".into(), true));
        assert_eq!(n([3, 1, 1], [5, 5, 5], json!({ "bHasWinner": true, "Winner": "Orange" }), 6.0).0, "", "only once");
        // An epic save counts once, not as two.
        let feed = json!({ "Event": "StatfeedEvent", "Data": json!({ "EventName": "Epic Save", "MainTarget": { "Name": "Me", "Shortcut": 1, "TeamNum": 1 } }).to_string() });
        assert_eq!(told(&s.news(&feed, 7.0)), ["save epicsave"]);
        assert!(s.news(&state(vec![player("Me", 1, [3, 1, 2], true)], json!({})), 7.2).list.is_empty());
        let feed = json!({ "Event": "StatfeedEvent", "Data": { "EventName": "EpicSave", "MainTarget": { "Name": "Them", "Shortcut": 1, "TeamNum": 0 } } });
        assert!(s.news(&feed, 8.0).list.is_empty());
        // Given up by the others: only the end is said.
        let mut s = Rocket::default();
        s.news(&state(vec![player("Me", 1, [0; 3], true)], json!({})), 1.0);
        assert_eq!(told(&s.news(&json!({ "Event": "MatchEnded", "Data": "{\"WinnerTeamNum\":1}" }), 2.0)), ["match"]);
        let mut s = Rocket::default();
        s.news(&state(vec![player("Me", 1, [0; 3], true)], json!({})), 1.0);
        assert!(s.news(&json!({ "Event": "MatchEnded", "Data": "{\"WinnerTeamNum\":-1}" }), 2.0).list.is_empty());
    }

    #[test]
    fn who_is_who() {
        let team = |boost: bool| vec![player("Mate", 0, [0; 3], boost), player("Me", 0, [0; 3], boost), player("Them", 1, [0; 3], false)];
        let data = |v: Value| serde_json::from_str::<Value>(v["Data"].as_str().unwrap()).unwrap();
        // Two in a team: the camera tells, but not in a replay and not at once.
        let mut s = Rocket::default();
        for _ in 0..30 {
            s.news(&state(team(true), json!({ "bHasTarget": true, "bReplay": true, "Target": { "Name": "Mate", "Shortcut": 1 } })), 1.0);
        }
        assert_eq!(s.me, None);
        for _ in 0..25 {
            s.news(&state(team(true), json!({ "bHasTarget": true, "Target": { "Name": "Me", "Shortcut": 1 } })), 1.0);
        }
        assert_eq!(s.me.as_deref(), Some("Epic|Me|0"));
        // Steam's account is certain.
        let mut s = Rocket { steam: Some("Epic|Mate|".into()), ..Default::default() };
        let v = data(state(team(true), json!({})));
        assert_eq!(s.find(v["Players"].as_array().unwrap(), &v["Game"]).unwrap()["Name"], "Mate");
        // Somebody who watches sees the details of both teams.
        let v = data(state(vec![player("Mate", 0, [0; 3], true), player("Them", 1, [0; 3], true)], json!({})));
        assert!(s.find(v["Players"].as_array().unwrap(), &v["Game"]).is_none());
    }

    #[test]
    fn messages_in_pieces() {
        let mut b = br#"{"Event":"A","Data":"{\"x\":1}"}{"Event":"B"#.to_vec();
        assert_eq!(take(&mut b).len(), 1);
        b.extend(br#"","Data":"{}"} {"Event":"C"}"#);
        assert_eq!(take(&mut b).iter().map(|v| v["Event"].as_str().unwrap().to_string()).collect::<Vec<_>>(), ["B", "C"]);
        assert!(b.is_empty());
        let mut b = br#"nonsense {"Event":"D"} "#.to_vec();
        assert_eq!(take(&mut b).len(), 1);
    }

    #[test]
    fn the_file_is_put_back() {
        let new = switched_on(None).unwrap();
        assert_eq!((value(&new, "Port").as_deref(), value(&new, "packetsendrate").as_deref()), (Some("49123"), Some("5")));
        assert!(switched_on(Some(&new)).is_none());
        assert_eq!(switched_off(&new).as_deref(), Some(""));
        // Somebody uses it already.
        let theirs = "[TAGame.MatchStatsExporter_TA]\r\nPort=5000\r\nPacketSendRate=30\r\n";
        assert!(switched_on(Some(theirs)).is_none() && switched_off(theirs).is_none());
        // It's there, but switched off, or not mentioned at all.
        for old in ["[TAGame.MatchStatsExporter_TA]\r\nPort=5000\r\nPacketSendRate=0\r\n; more\r\n", "[TAGame.MatchStatsExporter_TA]\r\nPort=5000\r\n[Other]\r\nPacketSendRate=9\r\n", "[TAGame.MatchStatsExporter_TA]\r\nPort=5000\r\n", "[Other]\r\nx=1\r\n", ""] {
            let new = switched_on(Some(old)).unwrap();
            assert_eq!(value(&new, "PacketSendRate").as_deref(), Some("5"), "{new}");
            assert!(switched_on(Some(&new)).is_none());
            assert_eq!(switched_off(&new).as_deref(), Some(old), "{new}");
            let old = old.replace("\r\n", "\n");
            let new = switched_on(Some(&old)).unwrap();
            assert!(old.is_empty() || !new.contains('\r'), "{new:?}");
            assert_eq!(switched_off(&new), Some(old), "{new}");
        }
    }
}
