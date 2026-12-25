//! League of Legends tells other programs on the same PC what happens in a match through
//! Riot's official Live Client Data. Rewind asks for it while a match runs.

use anyhow::Result;
use serde_json::Value;
use std::time::Duration;

use super::{streak, test_folder, News, Watch};
use crate::util;

pub fn listen(w: &Watch) -> Result<()> {
    let base = match test_folder("REWIND_TEST_LOL").map(|t| t.map(|t| t.to_string_lossy().into_owned())) {
        Some(t) => t.filter(|t| t.starts_with("https://127.0.0.1:")).unwrap_or_else(|| "https://127.0.0.1:1".into()),
        None => "https://127.0.0.1:2999".into(),
    };
    // The game signs its own certificate; this never talks to anything but this PC.
    let tls = ureq::tls::TlsConfig::builder().disable_verification(true).build();
    let web: ureq::Agent = ureq::Agent::config_builder().tls_config(tls).proxy(None).timeout_global(Some(Duration::from_secs(3))).build().into();
    let ask = |path: &str| -> Option<Value> { web.get(format!("{base}/liveclientdata/{path}")).call().ok()?.body_mut().read_json().ok() };
    let mut s = League::default();
    while w.nap(1500) {
        if s.me.is_empty() {
            // Nobody, while it's loading or when a match is only watched.
            s.me = ask("activeplayername").and_then(|v| v.as_str().map(name)).unwrap_or_default();
            if s.me.is_empty() {
                w.nap(3000);
                continue;
            }
        }
        // Teamfight Tactics runs in the same program, but only says that it does.
        let Some(stats) = ask("gamestats") else { continue };
        if stats["gameMode"] == "TFT" {
            w.nap(10_000);
            continue;
        }
        let Some(v) = ask("eventdata") else { continue };
        w.heard();
        let events = v["Events"].as_array().map(|a| a.as_slice()).unwrap_or(&[]);
        w.news(s.news(events, stats["gameTime"].as_f64(), util::qpc_secs()));
    }
    Ok(())
}

/// Names are written with and without the part after the `#`.
fn name(s: &str) -> String {
    s.split('#').next().unwrap_or("").trim().to_lowercase()
}

/// What League has said about this match so far.
#[derive(Default)]
struct League {
    me: String,
    /// The number of the newest event that was looked at.
    seen: Option<i64>,
    /// When the player's kills were, on the recording's clock.
    kills: Vec<f64>,
    /// Whether somebody killed somebody already.
    blood: bool,
}

impl League {
    /// `clock`: how long the match has been running.
    fn news(&mut self, events: &[Value], clock: Option<f64>, now: f64) -> News {
        let id = |e: &Value| e["EventID"].as_i64().unwrap_or(-1);
        let newest = events.iter().map(id).max().unwrap_or(-1);
        let first = self.seen.is_none();
        if self.seen.is_some_and(|s| newest < s) {
            // Another match began.
            (self.seen, self.blood) = (Some(-1), false);
            self.kills.clear();
        }
        let last = self.seen.unwrap_or(-1);
        self.seen = Some(newest);
        let mut out = News::default();
        for e in events {
            let what = e["EventName"].as_str().unwrap_or("");
            let killer = name(e["KillerName"].as_str().unwrap_or(""));
            let mine = killer == self.me;
            // Champions can also die to towers and minions.
            let hero = !killer.is_empty() && !["minion_", "turret_", "sru_", "barracks_"].iter().any(|p| killer.starts_with(p));
            let blood = what == "ChampionKill" && hero && !std::mem::replace(&mut self.blood, true);
            if first || id(e) <= last {
                continue; // from before Rewind looked, or told already
            }
            let at = now - clock.zip(e["EventTime"].as_f64()).map(|(c, t)| (c - t).clamp(0.0, 20.0)).unwrap_or(1.0);
            let stolen = e["Stolen"] == "True" || e["Stolen"] == true;
            match what {
                "ChampionKill" if mine => {
                    if self.kills.len() > 20 {
                        self.kills.remove(0);
                    }
                    self.kills.push(at);
                    out.add(if blood { "kill first" } else { "kill" }, at, at);
                    out.more = out.more.max(12.0);
                }
                // Comes right after the last kill of the streak: it's the same moment.
                "Multikill" if mine => {
                    let n = e["KillStreak"].as_u64().unwrap_or(0) as usize;
                    let since = self.kills.iter().rev().take(n).last().copied().unwrap_or(at);
                    // The game waits 10 seconds for the next kill, and 30 for the fifth.
                    out.more = out.more.max(if n > 3 { 32.0 } else { 12.0 });
                    match out.list.iter_mut().rev().find(|(m, _)| m.kind.starts_with("kill") && (m.at - at).abs() < 1.0) {
                        Some((m, s)) => {
                            m.kind = format!("{} {}", m.kind, streak(n as u32)).trim_end().into();
                            *s = since;
                        }
                        None if n > 1 => out.add(&format!("kill {}", streak(n as u32)), at, since),
                        None => {}
                    }
                }
                "DragonKill" if mine && stolen => out.add("dragon", at, at),
                "BaronKill" if mine && stolen => out.add("baron", at, at),
                "GameEnd" => {
                    if e["Result"] == "Win" {
                        out.add("match", at, at);
                    }
                    out.over = true;
                }
                _ => {}
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn e(id: i64, name: &str, killer: &str, extra: Value) -> Value {
        let mut v = json!({ "EventID": id, "EventName": name, "EventTime": id as f64 * 10.0, "KillerName": killer });
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        v
    }

    fn told(n: &News) -> Vec<(String, f64, f64)> {
        n.list.iter().map(|(m, since)| (m.kind.clone(), m.at, *since)).collect()
    }

    #[test]
    fn a_match() {
        let mut s = League { me: name("Riot Tuxedo#TXC1"), ..Default::default() };
        let mut l = vec![e(0, "GameStart", "", json!({})), e(1, "ChampionKill", "Minion_T100L1", json!({}))];
        assert!(s.news(&l, Some(12.0), 1012.0).list.is_empty());
        // The match's clock and the recording's are 1000 seconds apart here.
        l.extend([e(2, "ChampionKill", "riot tuxedo", json!({})), e(3, "ChampionKill", "Somebody", json!({}))]);
        assert_eq!(told(&s.news(&l, Some(31.0), 1031.0)), [("kill first".to_string(), 1020.0, 1020.0)]);
        l.extend([e(4, "ChampionKill", "Riot Tuxedo", json!({})), e(5, "Multikill", "Riot Tuxedo", json!({ "KillStreak": 2, "EventTime": 40.0 }))]);
        assert_eq!(told(&s.news(&l, Some(41.0), 1041.0)), [("kill double".to_string(), 1040.0, 1020.0)]);
        // The streak is only told at the next look.
        l.push(e(6, "ChampionKill", "Riot Tuxedo", json!({})));
        assert_eq!(told(&s.news(&l, Some(60.0), 1060.0)), [("kill".to_string(), 1060.0, 1060.0)]);
        l.push(e(7, "Multikill", "Riot Tuxedo", json!({ "KillStreak": 3, "EventTime": 60.0 })));
        assert_eq!(told(&s.news(&l, Some(61.5), 1061.5)), [("kill triple".to_string(), 1060.0, 1020.0)]);
        l.extend([
            e(8, "BaronKill", "Riot Tuxedo", json!({ "Stolen": "True" })),
            e(9, "DragonKill", "Riot Tuxedo", json!({ "Stolen": "False" })),
            e(10, "DragonKill", "Somebody", json!({ "Stolen": "True" })),
            e(11, "DragonKill", "Riot Tuxedo", json!({ "Stolen": "True" })),
        ]);
        assert_eq!(told(&s.news(&l, Some(110.0), 1110.0)), [("baron".to_string(), 1090.0, 1090.0), ("dragon".into(), 1110.0, 1110.0)]);
        assert!(s.news(&l, Some(112.0), 1112.0).list.is_empty());
        l.push(e(12, "GameEnd", "", json!({ "Result": "Win" })));
        let n = s.news(&l, Some(121.0), 1121.0);
        assert_eq!((told(&n), n.over), (vec![("match".to_string(), 1120.0, 1120.0)], true));
        // The next match starts counting from zero again.
        assert_eq!(told(&s.news(&[e(0, "ChampionKill", "Riot Tuxedo", json!({}))], Some(1.0), 2000.0)), [("kill first".to_string(), 1999.0, 1999.0)]);
        assert_eq!(told(&s.news(&[e(1, "GameEnd", "", json!({ "Result": "Lose" }))], None, 2001.0)), []);
    }
}
