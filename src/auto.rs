//! One of the extras: clips that save themselves after a few kills in Counter-Strike 2. The game
//! tells other programs on the same PC what happens in a match, in Valve's official way
//! (Game State Integration). Rewind never looks into the game's memory for this.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tao::event_loop::EventLoopProxy;

use crate::{games, util, App, UserEvent};

/// A clip Rewind saves by itself: where it starts, and what happened.
#[derive(Clone, Debug)]
pub struct Own {
    pub from: f64,
    pub why: String,
}

/// The game all of this is about, spelled like in games.rs.
pub const GAME: &str = "Counter-Strike 2";
/// Where Counter-Strike sends its news.
const PORT: u16 = 38217;
const CS2_FILE: &str = "gamestate_integration_rewind.cfg";

#[derive(Default)]
struct State {
    plan: Option<Plan>,
    waiting: bool,
    /// When the player's last kills were, on the recording's clock.
    kills: VecDeque<f64>,
    /// Why Counter-Strike can't be listened to, if so.
    trouble: String,
    heard: Option<Instant>,
}

/// A clip to save soon.
struct Plan {
    /// When, unless something more happens until then.
    due: Instant,
    /// Where it starts, on the recording's clock.
    from: f64,
    why: String,
}

#[derive(Default)]
pub struct Auto {
    state: Mutex<State>,
    running: AtomicBool,
}

/// What a number of kills in one round is called.
fn called(kills: u32) -> String {
    match kills {
        2 => "Double kill".into(),
        3 => "Triple kill".into(),
        4 => "Quad kill".into(),
        5 => "Ace".into(),
        n => format!("{n} kills"),
    }
}

impl Auto {
    /// The player saved a clip themself, so this one isn't needed any more.
    pub fn forget(&self) {
        self.state.lock().unwrap().plan = None;
    }

    fn killed(&self, app: &App, at: f64) {
        app.rec.mark(at, "Kill");
        let mut s = self.state.lock().unwrap();
        if s.kills.len() >= 16 {
            s.kills.pop_front();
        }
        s.kills.push_back(at);
    }

    /// When the first of the last `n` kills was.
    fn since(&self, n: u32) -> f64 {
        let s = self.state.lock().unwrap();
        s.kills.iter().rev().take(n as usize).last().copied().unwrap_or_else(util::qpc_secs)
    }
}

/// Start or stop listening to the game, as the settings say.
pub fn apply(app: &Arc<App>, proxy: &EventLoopProxy<UserEvent>) {
    let cfg = app.cfg.lock().unwrap().clone();
    if cfg.lab("auto_cs2") {
        if !app.auto.running.swap(true, Ordering::SeqCst) {
            let (app, proxy) = (app.clone(), proxy.clone());
            std::thread::spawn(move || {
                let on = || app.cfg.lock().unwrap().lab("auto_cs2");
                while on() {
                    let Err(e) = cs2(&app, &proxy) else { continue };
                    let text = format!("{e:#}");
                    let new = std::mem::replace(&mut app.auto.state.lock().unwrap().trouble, text.clone()) != text;
                    if new {
                        util::log(&format!("Counter-Strike 2 clips: {text}"));
                    }
                    // Perhaps it's installed, or the port free, in a minute.
                    for _ in 0..60 {
                        if on() {
                            std::thread::sleep(Duration::from_secs(1));
                        }
                    }
                }
                app.auto.running.store(false, Ordering::SeqCst);
            });
        }
    } else if app.auto.running.load(Ordering::SeqCst) {
        // A knock on the door wakes it up, so it sees that it's over.
        std::thread::spawn(|| TcpStream::connect_timeout(&([127, 0, 0, 1], PORT).into(), Duration::from_millis(500)));
    }
}

/// For the settings page: is the game there, and when did it last say something?
pub fn info(app: &App) -> Value {
    let s = app.auto.state.lock().unwrap();
    let dirs = cs2_dirs();
    json!({ "found": !dirs.is_empty(), "ready": dirs.iter().any(|d| d.join(CS2_FILE).exists()), "heard": s.heard.map(|t| t.elapsed().as_secs()), "trouble": s.trouble })
}

/// Save a clip in `wait` seconds, or later if something more happens until then. It
/// shows what happened since `since`, with a few seconds before it.
fn plan(app: &Arc<App>, proxy: &EventLoopProxy<UserEvent>, wait: f64, since: f64, why: String) {
    let mut s = app.auto.state.lock().unwrap();
    s.plan = Some(Plan { due: Instant::now() + Duration::from_secs_f64(wait), from: since - 8.0, why });
    if std::mem::replace(&mut s.waiting, true) {
        return;
    }
    let (app, proxy) = (app.clone(), proxy.clone());
    std::thread::spawn(move || loop {
        let mut s = app.auto.state.lock().unwrap();
        let left = s.plan.as_ref().map(|p| p.due.saturating_duration_since(Instant::now()));
        match left {
            Some(d) if !d.is_zero() => {
                drop(s);
                std::thread::sleep(d.min(Duration::from_millis(500))); // it can get shorter meanwhile
            }
            _ => {
                s.waiting = false;
                if let Some(p) = s.plan.take() {
                    let _ = proxy.send_event(UserEvent::SaveClip(util::qpc_secs(), Some(Own { from: p.from, why: p.why })));
                }
                return;
            }
        }
    });
}

/// It's over (the round, or the player): don't wait much longer.
fn hurry(app: &App) {
    if let Some(p) = &mut app.auto.state.lock().unwrap().plan {
        p.due = p.due.min(Instant::now() + Duration::from_millis(2500));
    }
}

/// The settings folder of every Counter-Strike 2 on this PC.
fn cs2_dirs() -> Vec<PathBuf> {
    let steam = match std::env::var("REWIND_PROFILE") {
        Ok(_) => std::env::var("REWIND_TEST_STEAM").ok(), // a test copy never touches the real game
        _ => games::reg_text(windows::Win32::System::Registry::HKEY_CURRENT_USER, "Software\\Valve\\Steam", "SteamPath"),
    };
    let Some(steam) = steam.map(PathBuf::from) else { return Vec::new() };
    let list = std::fs::read_to_string(steam.join("steamapps\\libraryfolders.vdf")).unwrap_or_default();
    let mut all: Vec<PathBuf> = library_paths(&list).into_iter().map(PathBuf::from).chain([steam]).map(|l| l.join("steamapps\\common\\Counter-Strike Global Offensive\\game\\csgo\\cfg")).filter(|d| d.is_dir()).collect();
    all.sort();
    all.dedup_by(|a, b| a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()));
    all
}

/// Steam's list of folders games are installed in.
fn library_paths(vdf: &str) -> Vec<String> {
    vdf.match_indices("\"path\"").filter_map(|(i, k)| vdf[i + k.len()..].split('"').nth(1)).map(|p| p.replace("\\\\", "\\")).collect()
}

fn cs2_config(token: &str) -> String {
    format!(
        "\"Rewind\"\n{{\n  \"uri\" \"http://127.0.0.1:{PORT}\"\n  \"timeout\" \"3.0\"\n  \"buffer\" \"0.1\"\n  \"throttle\" \"0.3\"\n  \"heartbeat\" \"30.0\"\n  \"auth\"\n  {{\n    \"token\" \"{token}\"\n  }}\n  \"data\"\n  {{\n    \"provider\" \"1\"\n    \"map\" \"1\"\n    \"round\" \"1\"\n    \"player_id\" \"1\"\n    \"player_state\" \"1\"\n  }}\n}}\n"
    )
}

/// Take back the file that makes the game talk to Rewind.
pub fn forget_cs2() {
    for d in cs2_dirs() {
        let _ = std::fs::remove_file(d.join(CS2_FILE));
    }
}

fn cs2(app: &Arc<App>, proxy: &EventLoopProxy<UserEvent>) -> Result<()> {
    let on = || app.cfg.lock().unwrap().lab("auto_cs2");
    let dirs = cs2_dirs();
    if dirs.is_empty() {
        bail!("the game wasn't found");
    }
    // The game reads this when it starts. The password in it tells its news from
    // anything else that might knock on this door. It stays the same between starts,
    // so that a game that's running already doesn't have to be restarted.
    let old = std::fs::read_to_string(dirs[0].join(CS2_FILE)).unwrap_or_default();
    let token = match old.find("\"token\"").and_then(|i| old[i + 7..].split('"').nth(1)).filter(|t| t.len() == 36) {
        Some(t) => t.to_string(),
        None => crate::config::random_uuid(),
    };
    for d in &dirs {
        std::fs::write(d.join(CS2_FILE), cs2_config(&token)).with_context(|| format!("couldn't write to {}", d.display()))?;
    }
    let door = TcpListener::bind(("127.0.0.1", PORT)).context("another program uses the port Rewind listens on")?;
    app.auto.state.lock().unwrap().trouble.clear();
    let mut kills = None;
    for c in door.incoming() {
        if !on() {
            break;
        }
        let Some(v) = c.ok().and_then(|c| read_post(c).ok()) else { continue };
        if v["auth"]["token"] != token.as_str() {
            continue;
        }
        app.auto.state.lock().unwrap().heard = Some(Instant::now());
        let want = app.cfg.lock().unwrap().auto_kills;
        let news = cs2_news(&v, &mut kills);
        for _ in 0..news.fresh {
            app.auto.killed(app, util::qpc_secs());
        }
        if news.fresh > 0 && news.kills >= want {
            plan(app, proxy, 8.0, app.auto.since(news.kills), called(news.kills));
        }
        if news.over {
            hurry(app);
        }
    }
    drop(door);
    forget_cs2();
    Ok(())
}

/// One message from the game, with an answer so it sends the next one.
fn read_post(c: TcpStream) -> Result<Value> {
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

#[derive(Debug, Default, PartialEq)]
struct Cs2News {
    /// Kills in this round, and how many of them are new.
    kills: u32,
    fresh: u32,
    /// The round is over, or the player is out.
    over: bool,
}

/// What's new for the player themself; `before` is their kills in this round so far.
fn cs2_news(v: &Value, before: &mut Option<u32>) -> Cs2News {
    let p = &v["player"];
    let me = p["steamid"].is_string() && p["steamid"] == v["provider"]["steamid"] && p["activity"] != "menu";
    let counts = v["map"]["phase"] == "live" && !matches!(v["map"]["mode"].as_str(), Some("deathmatch" | "gungameprogressive" | "training"));
    if !counts {
        *before = None;
        return Cs2News::default();
    }
    let over = v["round"]["phase"] == "over" || !me || p["state"]["health"] == 0;
    if !me {
        return Cs2News { over, ..Default::default() }; // watching somebody else
    }
    let kills = p["state"]["round_kills"].as_u64().unwrap_or(0) as u32;
    let fresh = before.map(|b| kills.saturating_sub(b)).unwrap_or(0);
    *before = Some(kills);
    Cs2News { kills, fresh, over }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cs(kills: u32, who: &str, phase: &str, round: &str, health: u32) -> Value {
        json!({ "provider": { "steamid": "7" }, "map": { "mode": "competitive", "phase": phase }, "round": { "phase": round },
            "player": { "steamid": who, "activity": "playing", "state": { "round_kills": kills, "health": health } } })
    }

    #[test]
    fn counter_strike_kills() {
        let mut b = None;
        let mut n = |k, who, phase, round, hp| {
            let n = cs2_news(&cs(k, who, phase, round, hp), &mut b);
            (n.kills, n.fresh, n.over)
        };
        assert_eq!(n(2, "7", "live", "live", 100), (2, 0, false)); // joined in the middle: those are old
        assert_eq!(n(3, "7", "live", "live", 80), (3, 1, false));
        assert_eq!(n(3, "7", "live", "live", 80), (3, 0, false));
        assert_eq!(n(5, "7", "live", "over", 80), (5, 2, true));
        assert_eq!(n(0, "7", "live", "freezetime", 100), (0, 0, false));
        assert_eq!(n(1, "7", "live", "live", 0), (1, 1, true)); // traded
        assert_eq!(n(4, "8", "live", "live", 100), (0, 0, true)); // a team mate the player watches
        assert_eq!(n(1, "7", "warmup", "live", 100), (0, 0, false));
        assert_eq!((called(3), called(5), called(7)), ("Triple kill".into(), "Ace".into(), "7 kills".into()));
        let mut dm = cs(9, "7", "live", "live", 100);
        dm["map"]["mode"] = "deathmatch".into();
        assert_eq!(cs2_news(&dm, &mut Some(1)), Cs2News::default());
    }

    #[test]
    fn steam_folders() {
        assert_eq!(library_paths("\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t\t\"label\"\t\t\"\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\Games\"\n\t}\n}"), ["C:\\Program Files (x86)\\Steam", "D:\\Games"]);
        let c = cs2_config("abc");
        assert!(c.contains("\"uri\" \"http://127.0.0.1:38217\"") && c.contains("\"token\" \"abc\"") && c.matches('{').count() == c.matches('}').count());
    }
}
