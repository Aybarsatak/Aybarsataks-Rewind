//! Counter-Strike 2 and Dota 2 tell other programs on the same PC what happens in a match, in
//! Valve's official way (Game State Integration): a small file in the game's settings folder
//! says where to send the news. Rewind only listens.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::plan::WAIT;
use super::{moment, streak, test_folder, News, Watch};
use crate::{games, util};

const FILE: &str = "gamestate_integration_rewind.cfg";

struct Game {
    /// Its settings folder below Steam's `common`.
    cfg: &'static str,
    /// Where in there the file goes.
    sub: &'static str,
    /// Where the game sends its news.
    port: u16,
    data: &'static [&'static str],
}

fn game(id: &str) -> Game {
    match id {
        "dota" => Game { cfg: "dota 2 beta\\game\\dota\\cfg", sub: "gamestate_integration", port: 38218, data: &["provider", "map", "player", "events"] },
        _ => Game { cfg: "Counter-Strike Global Offensive\\game\\csgo\\cfg", sub: "", port: 38217, data: &["provider", "map", "round", "player_id", "player_state", "player_match_stats"] },
    }
}

/// Steam's own list of the folders games are installed in.
fn library_paths(vdf: &str) -> Vec<String> {
    vdf.match_indices("\"path\"").filter_map(|(i, k)| vdf[i + k.len()..].split('"').nth(1)).map(|p| p.replace("\\\\", "\\")).collect()
}

/// This folder of a game, in every place Steam has installed it.
pub fn steam_folders(below_common: &str) -> Vec<PathBuf> {
    let steam = match test_folder("REWIND_TEST_STEAM") {
        Some(test) => test,
        None => games::reg_text(windows::Win32::System::Registry::HKEY_CURRENT_USER, "Software\\Valve\\Steam", "SteamPath").map(PathBuf::from),
    };
    let Some(steam) = steam else { return Vec::new() };
    let list = std::fs::read_to_string(steam.join("steamapps\\libraryfolders.vdf")).unwrap_or_default();
    let mut all: Vec<PathBuf> = library_paths(&list).into_iter().map(PathBuf::from).chain([steam]).map(|l| l.join("steamapps\\common").join(below_common)).filter(|d| d.is_dir()).collect();
    // The same folder can be written in two ways.
    let same = |p: &PathBuf| p.to_string_lossy().replace('/', "\\").to_lowercase();
    all.sort_by_key(same);
    all.dedup_by_key(|p| same(p));
    all
}

fn files(g: &Game) -> Vec<PathBuf> {
    steam_folders(g.cfg).into_iter().map(|d| d.join(g.sub).join(FILE)).collect()
}

/// The password in the file tells the game's news from anything else that might knock.
fn token(files: &[PathBuf]) -> Option<String> {
    files.iter().find_map(|f| {
        let old = std::fs::read_to_string(f).ok()?;
        let i = old.find("\"token\"")?;
        old[i + 7..].split('"').nth(1).filter(|t| t.len() == 36).map(String::from)
    })
}

fn config(g: &Game, token: &str) -> String {
    let data: String = g.data.iter().map(|d| format!("    \"{d}\" \"1\"\n")).collect();
    format!(
        "\"Rewind\"\n{{\n  \"uri\" \"http://127.0.0.1:{}\"\n  \"timeout\" \"3.0\"\n  \"buffer\" \"0.1\"\n  \"throttle\" \"0.3\"\n  \"heartbeat\" \"30.0\"\n  \"auth\"\n  {{\n    \"token\" \"{token}\"\n  }}\n  \"data\"\n  {{\n{data}  }}\n}}\n",
        g.port
    )
}

/// Put the file that makes the game talk to Rewind where it belongs, or take it back.
/// Returns whether anything had to be written: the game only reads it when it starts.
pub fn set_up(id: &str, on: bool) -> Result<bool> {
    let g = game(id);
    let files = files(&g);
    let mut new = false;
    if !on {
        for f in files.iter().filter(|f| f.exists()) {
            std::fs::remove_file(f).with_context(|| format!("couldn't remove {}", f.display()))?;
            if !g.sub.is_empty() {
                let _ = f.parent().map(std::fs::remove_dir); // only works if it's empty
            }
        }
        return Ok(false);
    }
    // The password stays the same, so a game that's running already doesn't need a restart.
    let text = config(&g, &token(&files).unwrap_or_else(crate::config::random_uuid));
    for f in files.iter().filter(|f| std::fs::read_to_string(f).ok().as_deref() != Some(&text)) {
        f.parent().map(std::fs::create_dir_all);
        std::fs::write(f, &text).with_context(|| format!("couldn't write to {}", f.display()))?;
        new = true;
    }
    Ok(new)
}

/// For the page about the games.
pub fn installed(id: &str) -> Value {
    let f = files(&game(id));
    json!({ "found": !f.is_empty(), "ready": f.iter().any(|f| f.exists()) })
}

pub fn cs2(w: &Watch) -> Result<()> {
    let mut s = Cs2::default();
    listen(w, "cs2", "it hasn't told Rewind anything yet. Close the game and start it once more", |v, now| s.news(v, now))
}

pub fn dota(w: &Watch) -> Result<()> {
    let mut s = Dota::default();
    listen(w, "dota", "it hasn't told Rewind anything yet. Add -gamestateintegration to its launch options in Steam and start it once more", |v, now| s.news(v, now))
}

fn listen(w: &Watch, id: &str, silent: &str, mut news: impl FnMut(&Value, f64) -> News) -> Result<()> {
    set_up(id, true)?; // the game may have been installed a moment ago
    let g = game(id);
    let token = token(&files(&g)).context("the game's settings folder wasn't found")?;
    let door = TcpListener::bind(("127.0.0.1", g.port)).context("another program uses the port Rewind listens on")?;
    door.set_nonblocking(true)?;
    let mut waiting = Some(Instant::now());
    while w.on() {
        match door.accept() {
            Ok((c, _)) => {
                let Ok(v) = read_post(c) else { continue };
                if v["auth"]["token"] != token.as_str() {
                    continue;
                }
                waiting = None;
                w.heard();
                w.news(news(&v, util::qpc_secs()));
            }
            Err(e) => {
                // It says something at least every 30 seconds, also in its menu.
                if waiting.is_some_and(|t| t.elapsed() > Duration::from_secs(100)) {
                    w.trouble(silent);
                    waiting = None;
                }
                w.nap(if e.kind() == ErrorKind::WouldBlock { 60 } else { 500 });
            }
        }
    }
    Ok(())
}

/// One message from the game, with an answer so it sends the next one.
fn read_post(c: TcpStream) -> Result<Value> {
    c.set_nonblocking(false)?;
    c.set_read_timeout(Some(Duration::from_secs(2)))?;
    c.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut r = BufReader::new(c.take(512 * 1024));
    let mut len = 0usize;
    loop {
        let mut l = String::new();
        if r.read_line(&mut l)? == 0 {
            bail!("nothing there");
        }
        let l = l.trim();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                len = v.trim().parse()?;
            }
        }
    }
    let mut body = vec![0u8; len.min(400 * 1024)];
    r.read_exact(&mut body)?;
    r.into_inner().into_inner().write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
    Ok(serde_json::from_slice(&body)?)
}

fn count(v: &Value) -> Option<u32> {
    v.as_u64().map(|n| n as u32)
}

/// What Counter-Strike 2 has said about this round and match so far.
#[derive(Default)]
struct Cs2 {
    /// The player's own kills in this round; None before the first look.
    kills: Option<u32>,
    heads: u32,
    times: Vec<f64>,
    mvps: Option<u32>,
    team: String,
    /// When the last round ended.
    ended: f64,
    /// What was told about this round and this match already.
    round_told: bool,
    bomb_told: bool,
    match_told: bool,
}

impl Cs2 {
    fn news(&mut self, v: &Value, now: f64) -> News {
        let (p, m, r) = (&v["player"], &v["map"], &v["round"]);
        let mode = m["mode"].as_str().unwrap_or("");
        let phase = m["phase"].as_str().unwrap_or("");
        if !matches!(phase, "live" | "intermission" | "gameover") || matches!(mode, "" | "deathmatch" | "gungameprogressive" | "training") {
            *self = Cs2::default(); // warm-up, the menu, or something that isn't played in rounds
            return News { over: true, ..Default::default() };
        }
        let mut out = News::default();
        // Once the player is out, the game talks about the one they watch.
        let own = p["steamid"].is_string() && p["steamid"] == v["provider"]["steamid"];
        let me = own && p["activity"] != "menu";
        let over = r["phase"] == "over";
        if me {
            if let Some(t) = p["team"].as_str() {
                self.team = t.into();
            }
            self.killed(p, mode, now, &mut out);
            let mvps = count(&p["match_stats"]["mvps"]);
            if let (Some(b), Some(n)) = (self.mvps, mvps) {
                if n > b {
                    // It may only say so when the next round begins.
                    let at = if now - self.ended < 25.0 { self.ended } else { now };
                    out.add("mvp", at, at);
                }
            }
            self.mvps = mvps.or(self.mvps);
        }
        let us = !self.team.is_empty();
        let defused = r["bomb"] == "defused";
        if defused && !self.bomb_told && us && self.team == "CT" && self.kills.is_some() {
            out.add("defuse", now, now);
        }
        self.bomb_told = defused;
        let winner = r["win_team"].as_str().filter(|_| over);
        if let (Some(t), false) = (winner, self.round_told) {
            self.ended = now;
            if us && t == self.team {
                out.add("round", now, now);
            }
        }
        self.round_told = winner.is_some();
        if phase == "gameover" && !self.match_told && us {
            let score = |t: &str| count(&m[t]["score"]).unwrap_or(0);
            let (ct, t) = (score("team_ct"), score("team_t"));
            if (self.team == "CT" && ct > t) || (self.team == "T" && t > ct) {
                out.add("match", now, now);
            }
        }
        self.match_told = phase == "gameover";
        // All kills of a round are one streak.
        out.over = over || !own || p["state"]["health"] == 0;
        out.more = if out.over { 0.0 } else { WAIT };
        out
    }

    fn killed(&mut self, p: &Value, mode: &str, now: f64, out: &mut News) {
        let Some(kills) = count(&p["state"]["round_kills"]) else { return };
        let heads = count(&p["state"]["round_killhs"]).unwrap_or(0);
        let before = match self.kills {
            Some(b) if kills >= b => b,
            Some(_) => {
                (self.heads, self.times) = (0, Vec::new()); // the next round
                0
            }
            // Rewind joined in the middle: these are old.
            None => {
                (self.heads, self.times) = (heads, vec![now; kills as usize]);
                kills
            }
        };
        let team = match mode {
            "scrimcomp2v2" => 2,
            "casual" => 0,
            _ => 5,
        };
        let new = kills - before;
        for i in 1..=new {
            let n = before + i;
            self.times.push(now);
            let mut kind = String::from("kill");
            match streak(n) {
                _ if n == team => kind += " ace",
                "ace" => kind += " quad",
                s if !s.is_empty() => kind = format!("kill {s}"),
                _ => {}
            }
            // The last ones of them, if not all were hit in the head.
            if heads.saturating_sub(self.heads) > new - i {
                kind += " headshot";
            }
            let mut k = moment(&kind, now);
            if n > 4 && n != team {
                k.text = format!("{n} kills");
            }
            out.list.push((k, self.times[0]));
        }
        (self.kills, self.heads) = (Some(kills), heads);
    }
}

/// What Dota 2 has said about this match so far.
#[derive(Default)]
struct Dota {
    id: String,
    kills: Option<u32>,
    times: Vec<f64>,
    /// The match's own time of the newest event that was looked at.
    events: f64,
    told: bool,
}

impl Dota {
    /// Kills that are at most this far apart are one streak, like in the game.
    const TOGETHER: f64 = 18.5;

    fn news(&mut self, v: &Value, now: f64) -> News {
        let (p, m) = (&v["player"], &v["map"]);
        let id = m["matchid"].as_str().unwrap_or("");
        // Somebody who only watches gets all ten players instead of one.
        let Some(kills) = count(&p["kills"]).filter(|_| p["activity"] == "playing" && !id.is_empty()) else {
            *self = Dota::default();
            return News { over: true, ..Default::default() };
        };
        if id != self.id {
            *self = Dota { id: id.into(), ..Default::default() };
        }
        let mut out = News::default();
        let first = self.kills.is_none();
        for _ in self.kills.unwrap_or(kills)..kills {
            if self.times.last().is_some_and(|t| now - t > Self::TOGETHER) {
                self.times.clear();
            }
            self.times.push(now);
            let kind = format!("kill {}", streak(self.times.len() as u32));
            out.add(kind.trim(), now, self.times[0]);
        }
        self.kills = Some(kills);
        let events = v["events"].as_array().map(|e| e.as_slice()).unwrap_or(&[]);
        let time = |e: &Value| e["game_time"].as_f64().unwrap_or(0.0);
        for e in events.iter().filter(|e| !first && time(e) > self.events) {
            if e["event_type"] == "aegis_picked_up" && e["snatched"] == true && e["player_id"].is_u64() && e["player_id"] == p["player_slot"] {
                out.add("aegis", now, now);
            }
        }
        self.events = events.iter().map(time).fold(self.events, f64::max);
        let winner = m["win_team"].as_str().filter(|t| matches!(*t, "radiant" | "dire"));
        if winner.is_some() && !self.told && !first && winner == p["team_name"].as_str() {
            out.add("match", now, now);
        }
        self.told = winner.is_some();
        out.over = winner.is_some();
        out.more = Self::TOGETHER + 1.0;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(n: &News) -> Vec<(String, f64)> {
        n.list.iter().map(|(m, since)| (m.kind.clone(), *since)).collect()
    }

    fn cs(kills: u32, heads: u32, who: &str, round: &str, health: u32) -> Value {
        json!({ "provider": { "steamid": "7" }, "map": { "mode": "competitive", "phase": "live", "team_ct": { "score": 3 }, "team_t": { "score": 2 } }, "round": { "phase": round },
            "player": { "steamid": who, "team": "CT", "activity": "playing", "state": { "round_kills": kills, "round_killhs": heads, "health": health }, "match_stats": { "mvps": 1 } } })
    }

    #[test]
    fn counter_strike_kills() {
        let mut s = Cs2::default();
        let n = s.news(&cs(2, 1, "7", "live", 100), 10.0);
        assert!(n.list.is_empty() && !n.over, "joined in the middle: those are old");
        let n = s.news(&cs(3, 2, "7", "live", 80), 12.0);
        assert_eq!((told(&n), n.more), (vec![("kill triple headshot".to_string(), 10.0)], WAIT), "the round goes on");
        let mut v = cs(3, 2, "7", "live", 80);
        v["player"]["activity"] = "menu".into();
        assert!(!s.news(&v, 12.5).over, "only looked at the menu");
        assert!(s.news(&cs(3, 2, "7", "live", 80), 13.0).list.is_empty());
        let n = s.news(&cs(5, 3, "7", "over", 80), 14.0);
        assert_eq!(told(&n), [("kill quad".to_string(), 10.0), ("kill ace headshot".to_string(), 10.0)]);
        assert!(n.over);
        assert!(s.news(&cs(0, 0, "7", "freezetime", 100), 30.0).list.is_empty());
        let n = s.news(&cs(1, 1, "7", "live", 0), 40.0);
        assert_eq!((told(&n), n.over), (vec![("kill headshot".to_string(), 40.0)], true), "traded");
        let n = s.news(&cs(4, 4, "8", "live", 100), 41.0);
        assert!(n.list.is_empty() && n.over, "a team mate the player watches");
        assert_eq!(told(&s.news(&cs(2, 1, "7", "live", 5), 44.0)), [("kill double".to_string(), 40.0)]);
        // Kills in warm-up or deathmatch don't count.
        for (k, x) in [("phase", "warmup"), ("mode", "deathmatch")] {
            let mut v = cs(9, 9, "7", "live", 100);
            v["map"][k] = x.into();
            let n = s.news(&v, 50.0);
            assert!(n.list.is_empty() && n.over && s.kills.is_none());
        }
        // Two against two: two are all of them. Ten against ten: five aren't.
        let (mut wing, mut casual) = (cs(0, 0, "7", "live", 100), cs(4, 0, "7", "live", 100));
        wing["map"]["mode"] = "scrimcomp2v2".into();
        casual["map"]["mode"] = "casual".into();
        s.news(&wing, 60.0);
        wing["player"]["state"]["round_kills"] = 2.into();
        assert_eq!(told(&s.news(&wing, 61.0)).pop().unwrap().0, "kill ace");
        let mut s = Cs2::default();
        s.news(&casual, 70.0);
        casual["player"]["state"]["round_kills"] = 5.into();
        let n = s.news(&casual, 71.0);
        assert_eq!((n.list[0].0.kind.as_str(), n.list[0].0.text.as_str()), ("kill quad", "5 kills"));
    }

    #[test]
    fn counter_strike_rounds() {
        let mut s = Cs2::default();
        let mut v = cs(0, 0, "7", "live", 100);
        s.news(&v, 1.0);
        v["round"]["bomb"] = "planted".into();
        assert!(s.news(&v, 2.0).list.is_empty());
        v["round"] = json!({ "phase": "over", "bomb": "defused", "win_team": "CT" });
        assert_eq!(told(&s.news(&v, 3.0)), [("defuse".to_string(), 3.0), ("round".into(), 3.0)]);
        assert!(s.news(&v, 4.0).list.is_empty(), "only once");
        v["round"] = json!({ "phase": "freezetime" });
        v["player"]["match_stats"]["mvps"] = 2.into();
        assert_eq!(told(&s.news(&v, 10.0)), [("mvp".to_string(), 3.0)]);
        // The other team wins, and the player watches somebody of it.
        let mut w = cs(0, 0, "8", "over", 100);
        w["player"]["team"] = "T".into();
        w["round"]["win_team"] = "T".into();
        assert!(s.news(&w, 20.0).list.is_empty());
        // After the break the player is on the other side.
        let mut v = cs(0, 0, "7", "live", 100);
        v["player"]["team"] = "T".into();
        s.news(&v, 30.0);
        v["round"] = json!({ "phase": "over", "bomb": "defused", "win_team": "CT" });
        assert!(s.news(&v, 31.0).list.is_empty());
        v["map"]["phase"] = "gameover".into();
        v["map"]["team_t"]["score"] = 13.into();
        let n = s.news(&v, 32.0);
        assert_eq!((told(&n), n.over), (vec![("match".to_string(), 32.0)], true));
        assert!(s.news(&v, 33.0).list.is_empty());
        // Somebody who only watches a match has no team in it.
        let mut s = Cs2::default();
        w["map"]["phase"] = "gameover".into();
        assert!(s.news(&w, 40.0).list.is_empty());
    }

    #[test]
    fn dota_streaks() {
        let d = |kills: u32, events: Value, win: &str| {
            json!({ "map": { "matchid": "55", "game_state": "DOTA_GAMERULES_STATE_GAME_IN_PROGRESS", "win_team": win }, "events": events,
                "player": { "activity": "playing", "kills": kills, "team_name": "dire", "player_slot": 7 } })
        };
        let mut s = Dota::default();
        assert!(s.news(&d(4, json!([{ "game_time": 100, "event_type": "aegis_picked_up", "player_id": 7, "snatched": true }]), "none"), 1.0).list.is_empty());
        let n = s.news(&d(5, json!([]), "none"), 10.0);
        assert_eq!((told(&n), n.more > Dota::TOGETHER), (vec![("kill".to_string(), 10.0)], true));
        assert_eq!(told(&s.news(&d(7, json!([]), "none"), 20.0)), [("kill double".to_string(), 10.0), ("kill triple".into(), 10.0)]);
        assert_eq!(told(&s.news(&d(8, json!([]), "none"), 60.0)), [("kill".to_string(), 60.0)]);
        let picked = |who: u32, snatched: bool, at: u32| json!([{ "game_time": at, "event_type": "aegis_picked_up", "player_id": who, "snatched": snatched }]);
        assert!(s.news(&d(8, picked(7, false, 200), "none"), 70.0).list.is_empty());
        assert!(s.news(&d(8, picked(3, true, 300), "none"), 80.0).list.is_empty());
        assert_eq!(told(&s.news(&d(8, picked(7, true, 400), "none"), 90.0)), [("aegis".to_string(), 90.0)]);
        assert!(s.news(&d(8, picked(7, true, 400), "none"), 91.0).list.is_empty());
        let n = s.news(&d(8, json!([]), "dire"), 95.0);
        assert_eq!((told(&n), n.over), (vec![("match".to_string(), 95.0)], true));
        assert!(s.news(&d(8, json!([]), "dire"), 96.0).list.is_empty());
        // Watching: all players at once.
        assert!(s.news(&json!({ "map": { "matchid": "55" }, "player": { "team2": {} } }), 97.0).list.is_empty() && s.kills.is_none());
    }

    #[test]
    fn files_for_the_games() {
        assert_eq!(library_paths("\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t\t\"label\"\t\t\"\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\Games\"\n\t}\n}"), ["C:\\Program Files (x86)\\Steam", "D:\\Games"]);
        for id in ["cs2", "dota"] {
            let c = config(&game(id), "abc");
            assert!(c.contains("\"token\" \"abc\"") && c.contains("\"provider\" \"1\"") && c.matches('{').count() == c.matches('}').count());
        }
        assert!(config(&game("cs2"), "x").contains("\"uri\" \"http://127.0.0.1:38217\""));
    }
}
