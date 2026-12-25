//! The games Rewind can clip by itself: what can be recognized in each of them, how, and
//! what can't. All of it is data (assets/games.json), so a new version of Rewind brings new
//! games, or better words for one, without touching the rest.

use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use crate::config::Auto;
use crate::recorder::Moment;

#[derive(Deserialize)]
pub struct Table {
    kinds: BTreeMap<String, Kind>,
    /// Phrases that mean the same in many games, for each kind.
    words: BTreeMap<String, Vec<String>>,
    pub games: Vec<Game>,
}

#[derive(Deserialize)]
struct Kind {
    name: String,
    weight: u32,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Full,
    Partial,
    Experimental,
    Manual,
}

#[derive(Deserialize)]
pub struct Game {
    pub id: String,
    /// As in games.rs. Empty: every game that isn't in here.
    pub name: String,
    #[serde(default)]
    title: String,
    /// Which part of this folder listens to it.
    pub source: String,
    level: Level,
    #[serde(default)]
    proven: bool,
    on: bool,
    events: Vec<String>,
    #[serde(default)]
    words: BTreeMap<String, Vec<String>>,
    how: String,
    #[serde(default)]
    setup: String,
    limits: Vec<String>,
    #[serde(default)]
    legal: String,
}

/// How long a clip is, what's worth one, and what isn't.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Rules {
    pub before: f64,
    pub after: f64,
    pub combine: f64,
    pub cooldown: f64,
    pub wanted: BTreeSet<String>,
}

impl Rules {
    /// Is this worth a clip? Then since when: what came before a kill only belongs to it if the
    /// whole streak is wanted.
    pub fn wants(&self, m: &Moment, since: f64) -> Option<f64> {
        let l: Vec<&str> = m.kind.split(' ').filter(|k| self.wanted.contains(*k)).collect();
        let single = l.iter().all(|k| matches!(*k, "kill" | "headshot" | "knock" | "first"));
        (!l.is_empty()).then_some(if single { m.at } else { since })
    }

    pub fn streaks(&self) -> bool {
        ["double", "triple", "quad", "ace"].iter().any(|k| self.wanted.contains(*k))
    }
}

pub fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| serde_json::from_str(include_str!("../../assets/games.json")).expect("games.json"))
}

/// What's known about a game; for one that isn't in the table: about games in general.
pub fn game(name: &str) -> &'static Game {
    let all = &table().games;
    all.iter().find(|g| g.name == name && !g.id.is_empty() && !g.name.is_empty()).unwrap_or_else(|| all.iter().find(|g| g.id == "any").expect("every other game"))
}

/// How much a moment counts: the most important thing it was.
pub fn weight(kind: &str) -> u32 {
    kind.split(' ').filter_map(|k| table().kinds.get(k)).map(|k| k.weight).max().unwrap_or(1)
}

impl Game {
    /// What can be recognized: the kind, what this game calls it, and whether it's worth a
    /// clip unless the user says otherwise.
    pub fn events(&self) -> impl Iterator<Item = (&str, &str, bool)> {
        self.events.iter().map(|e| {
            let on = e.starts_with('+');
            let (kind, name) = e.trim_start_matches('+').split_once(':').unwrap_or((e.trim_start_matches('+'), ""));
            (kind, if name.is_empty() { table().kinds.get(kind).map(|k| k.name.as_str()).unwrap_or(kind) } else { name }, on)
        })
    }

    /// What this game calls a moment, by the most important thing it was.
    pub fn title_of(&self, kind: &str) -> String {
        let k = kind.split(' ').max_by_key(|k| table().kinds.get(*k).map(|k| k.weight)).unwrap_or(kind);
        self.events().find(|e| e.0 == k).map(|e| e.1).or(table().kinds.get(k).map(|k| k.name.as_str())).unwrap_or(k).to_string()
    }

    /// Does the user want clips of this game?
    pub fn on(&self, cfg: &Auto) -> bool {
        cfg.on && self.level != Level::Manual && cfg.games.get(&self.id).and_then(|g| g.on).unwrap_or(self.on)
    }

    pub fn rules(&self, cfg: &Auto) -> Rules {
        let own = cfg.games.get(&self.id).cloned().unwrap_or_default();
        let mut wanted: BTreeSet<String> = self.events().filter(|(k, _, on)| own.events.get(*k).copied().unwrap_or(*on)).map(|e| e.0.to_string()).collect();
        // Things the user asked for by themself.
        wanted.extend(["word", "loud"].map(String::from));
        Rules {
            before: own.before.unwrap_or(cfg.before) as f64,
            after: own.after.unwrap_or(cfg.after) as f64,
            combine: cfg.combine as f64,
            cooldown: own.cooldown.unwrap_or(cfg.cooldown) as f64,
            wanted,
        }
    }

    /// The phrases to look for on the screen, and what they mean. Only for what's wanted.
    pub fn phrases(&self, cfg: &Auto) -> Vec<(String, String)> {
        let mut out = Vec::new();
        if self.source == "screen" {
            for k in self.rules(cfg).wanted {
                for w in [&self.words, &table().words].iter().flat_map(|m| m.get(&k).into_iter().flatten()) {
                    out.push((k.clone(), w.clone()));
                }
            }
        }
        out.extend(cfg.games.get(&self.id).iter().flat_map(|g| &g.words).map(|w| ("word".to_string(), w.clone())));
        out
    }

    /// For the page. `heard`: the game has said something real on this PC.
    pub fn view(&self, heard: bool) -> Value {
        json!({
            "id": self.id, "name": self.name, "title": if self.title.is_empty() { &self.name } else { &self.title }, "source": self.source, "on": self.on,
            "level": match self.level { Level::Full if self.proven || heard => "full", Level::Partial if self.proven || heard => "partial", Level::Manual => "manual", _ => "experimental" },
            // What it will be once it has shown on this PC that it works.
            "promised": match self.level { Level::Full => "full", Level::Partial => "partial", _ => "" },
            "events": self.events().map(|(k, n, on)| json!({ "id": k, "name": n, "on": on })).collect::<Vec<_>>(),
            "words": self.words, "how": self.how, "setup": self.setup, "limits": self.limits, "legal": self.legal,
        })
    }
}

/// Every kind of moment by its usual name, for the page.
pub fn kinds() -> Value {
    json!(table().kinds.iter().map(|(k, v)| (k, json!({ "name": v.name, "weight": v.weight }))).collect::<BTreeMap<_, _>>())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AutoGame;

    #[test]
    fn the_table_fits_together() {
        let t = table();
        let ids: BTreeSet<_> = t.games.iter().map(|g| &g.id).collect();
        assert_eq!(ids.len(), t.games.len(), "an id is there twice");
        for g in &t.games {
            assert!(g.events().all(|(k, ..)| t.kinds.contains_key(k)), "{}: unknown event", g.id);
            assert!(g.words.keys().all(|k| g.events().any(|e| e.0 == k)), "{}: words for nothing", g.id);
            assert!(g.source.is_empty() == (g.level == Level::Manual) && g.source.is_empty() == g.events.is_empty(), "{}", g.id);
            assert!(crate::auto::source(&g.source).is_some() || g.source.is_empty(), "{}: nobody listens to {}", g.id, g.source);
            // Games are told apart by the names in games.rs.
            assert!(g.name.is_empty() || g.level == Level::Manual || crate::games::tidy(&g.name) == g.name, "{}", g.id);
            // What's read from the screen needs words.
            if g.source == "screen" {
                assert!(g.events().all(|(k, ..)| g.words.contains_key(k) || t.words.contains_key(k)), "{}: no words", g.id);
            }
        }
        for n in ["Valorant", "League of Legends", "Counter-Strike 2", "Fortnite", "Apex Legends", "Overwatch 2", "Call of Duty", "Rocket League", "Tom Clancy's Rainbow Six Siege", "Marvel Rivals", "PUBG: BATTLEGROUNDS", "Minecraft", "Grand Theft Auto V", "Dota 2", "Deadlock", "Teamfight Tactics"] {
            assert_eq!(game(n).name, n);
        }
        assert_eq!(game("Some Indie Game").id, "any");
        assert!(weight("ace headshot") > weight("triple") && weight("triple") > weight("kill"));
    }

    #[test]
    fn what_the_user_wants() {
        let mut c = Auto { on: true, ..Default::default() };
        let cs = game("Counter-Strike 2");
        assert!(cs.on(&c) && !game("Valorant").on(&c) && !game("Teamfight Tactics").on(&c));
        let r = cs.rules(&c);
        assert!(r.wanted.contains("ace") && r.wanted.contains("triple") && !r.wanted.contains("double") && !r.wanted.contains("kill"));
        assert!(cs.phrases(&c).is_empty(), "the game says it itself");
        // The kills before it belong to a triple kill, but not to a kill that's wanted for itself.
        let m = |kind: &str| Moment { at: 90.0, kind: kind.into(), text: String::new() };
        assert_eq!([r.wants(&m("kill triple headshot"), 50.0), r.wants(&m("kill double"), 50.0)], [Some(50.0), None]);
        let kills = Rules { wanted: ["kill".to_string(), "loud".into()].into(), ..r.clone() };
        assert_eq!([kills.wants(&m("kill triple headshot"), 50.0), kills.wants(&m("loud"), 87.0)], [Some(90.0), Some(87.0)]);
        assert!(r.streaks() && !kills.streaks());
        let own = AutoGame { on: Some(false), events: [("double".to_string(), true), ("ace".into(), false)].into(), before: Some(30), words: vec!["NINJA".into()], ..Default::default() };
        c.games.insert("cs2".into(), own);
        let r = cs.rules(&c);
        assert!(!cs.on(&c) && r.wanted.contains("double") && !r.wanted.contains("ace"));
        assert_eq!((r.before, r.after, cs.phrases(&c)), (30.0, c.after as f64, vec![("word".to_string(), "NINJA".to_string())]));
        c.games.insert("tft".into(), AutoGame { on: Some(true), ..Default::default() });
        assert!(!game("Teamfight Tactics").on(&c), "there's nothing to listen to");
        c.on = false;
        assert!(!cs.on(&c));
        let v = game("Valorant").phrases(&Auto { on: true, ..Default::default() });
        assert!(v.contains(&("ace".into(), "ACE".into())) && !v.iter().any(|(k, _)| k == "round" || k == "wipe"));
        assert_eq!((game("Fortnite").title_of("match"), game("League of Legends").title_of("kill ace"), cs.title_of("kill headshot")), ("Victory Royale".into(), "Pentakill".into(), "Headshot".into()));
        assert_eq!((cs.view(false)["level"].clone(), cs.view(true)["level"].clone(), game("Fortnite").view(false)["level"].clone()), (json!("experimental"), json!("partial"), json!("partial")));
    }
}
