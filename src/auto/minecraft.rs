//! Minecraft (Java edition) writes what its chat shows into its own log file: who made an
//! advancement, and who was killed by whom.

use anyhow::{Context, Result};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use super::{moment, test_folder, News, Watch};
use crate::recorder::Moment;
use crate::util;

/// How the game says that somebody died.
const DEATHS: &[&str] = &[
    "was slain", "was shot", "was killed", "was blown up", "was fireballed", "was pummeled", "was impaled", "was pricked", "walked into", "drowned", "suffocated", "was squished", "was squashed", "burned to death", "went up in flames",
    "tried to swim in lava", "hit the ground too hard", "experienced kinetic energy", "fell from", "fell off", "fell out of", "fell while climbing", "was doomed to fall", "was struck by lightning", "starved to death", "froze to death",
    "was frozen", "was poked to death", "was stung to death", "withered away", "blew up", "discovered the floor was lava", "was obliterated", "was skewered", "was roasted", "was burned to a crisp", "went off with a bang", "didn't want to live",
    "left the confines of this world", "died",
];

pub fn listen(w: &Watch) -> Result<()> {
    let logs = logs();
    let (mut file, mut at) = (None::<PathBuf>, 0u64);
    let mut me = String::new();
    let mut rest = Vec::new();
    while w.on() {
        // The one that's being written to belongs to the game that runs.
        if file.is_none() {
            let written = |p: &PathBuf| p.metadata().and_then(|m| m.modified()).ok();
            let new = logs.iter().filter_map(|p| Some((written(p)?, p))).max().filter(|(t, _)| SystemTime::now().duration_since(*t).unwrap_or_default() < Duration::from_secs(600));
            let Some((_, p)) = new else {
                w.trouble("the log file of this Minecraft wasn't found");
                w.nap(10_000);
                continue;
            };
            let text = std::fs::read(p).with_context(|| format!("couldn't read {}", p.display()))?;
            at = text.len() as u64;
            me = user(&String::from_utf8_lossy(&text)).unwrap_or_default();
            (file, rest) = (Some(p.clone()), Vec::new());
            w.heard();
        }
        w.nap(400);
        let Some(p) = &file else { continue };
        let size = p.metadata().map(|m| m.len()).unwrap_or(0);
        if size < at {
            file = None; // the game was started again
            continue;
        }
        if size == at {
            continue;
        }
        let mut f = std::fs::File::open(p)?;
        f.seek(SeekFrom::Start(at))?;
        at += f.take(4 << 20).read_to_end(&mut rest)? as u64;
        // Only whole lines.
        let Some(end) = rest.iter().rposition(|b| *b == b'\n') else { continue };
        let lines: Vec<u8> = rest.drain(..=end).collect();
        let mut n = News::default();
        for l in String::from_utf8_lossy(&lines).lines() {
            if let Some(u) = user(l) {
                me = u;
            }
            n.list.extend(news(l, &me, util::qpc_secs()).map(|m| (m, util::qpc_secs())));
        }
        w.news(n);
    }
    Ok(())
}

/// Every place a launcher may have put the game's newest log.
fn logs() -> Vec<PathBuf> {
    if let Some(t) = test_folder("REWIND_TEST_MINECRAFT") {
        return t.map(|t| t.join("logs\\latest.log")).into_iter().collect();
    }
    let dir = |v: &str, p: &str| std::env::var_os(v).map(|d| PathBuf::from(d).join(p));
    let mut all: Vec<PathBuf> = [("APPDATA", ".minecraft"), ("APPDATA", ".tlauncher\\legacy\\Minecraft\\game"), ("USERPROFILE", ".lunarclient\\offline\\multiver")].into_iter().filter_map(|(v, p)| dir(v, p)).collect();
    // These launchers have a folder for each of the player's versions, with the game in one of these.
    let many = [
        ("APPDATA", "ATLauncher\\instances"),
        ("APPDATA", "PrismLauncher\\instances"),
        ("APPDATA", "ModrinthApp\\profiles"),
        ("APPDATA", "com.modrinth.theseus\\profiles"),
        ("APPDATA", "gdlauncher_next\\instances"),
        ("APPDATA", "gdlauncher_carbon\\data\\instances"),
        ("USERPROFILE", "curseforge\\minecraft\\Instances"),
    ];
    for d in many.into_iter().filter_map(|(v, p)| dir(v, p)) {
        for one in std::fs::read_dir(d).into_iter().flatten().flatten().map(|d| d.path()) {
            all.extend(["", ".minecraft", "minecraft", "instance"].map(|s| if s.is_empty() { one.clone() } else { one.join(s) }));
        }
    }
    all.into_iter().map(|d| d.join("logs\\latest.log")).filter(|f| f.is_file()).collect()
}

/// Who plays: the game says it once when it starts.
fn user(text: &str) -> Option<String> {
    let i = text.rfind("Setting user: ")?;
    text[i + 14..].split_whitespace().next().map(String::from)
}

/// What a line of the log says about the player.
fn news(line: &str, me: &str, at: f64) -> Option<Moment> {
    let said = line.split_once("[CHAT] ")?.1;
    // Colors are written into the text.
    let mut said: String = said.split('§').enumerate().map(|(i, p)| if i == 0 { p } else { p.get(1..).unwrap_or("") }).collect();
    said.truncate(said.trim_end().len());
    if me.is_empty() {
        return None;
    }
    let title = |what: &str| said.split_once('[').map(|(_, t)| format!("{what}: {}", t.trim_end_matches(['.', '!']).trim_end_matches(']')));
    if let Some(did) = said.strip_prefix(me).and_then(|s| s.strip_prefix(' ')) {
        let mut m = if did.starts_with("has completed the challenge [") {
            Moment { text: title("Challenge")?, ..moment("challenge", at) }
        } else if ["has made the advancement [", "has reached the goal [", "has just earned the achievement ["].iter().any(|s| did.starts_with(s)) {
            Moment { text: title("Advancement")?, ..moment("advance", at) }
        } else if DEATHS.iter().any(|d| did.starts_with(d)) {
            moment("death", at)
        } else {
            return None;
        };
        m.text = m.text.chars().take(60).collect();
        return Some(m);
    }
    // "Somebody was slain by <the player> using [Sword]": names have no spaces.
    let (who, how) = said.split_once(' ')?;
    if !(1..=16).contains(&who.len()) || !who.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || !DEATHS.iter().any(|d| how.starts_with(d)) {
        return None;
    }
    let how = how.split(" using ").next().unwrap_or("").trim_end_matches(['.', '!']);
    let by = ["by", "escape", "fighting", "to"].iter().any(|w| how.ends_with(&format!(" {w} {me}")));
    by.then(|| moment("kill", at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_the_log() {
        assert_eq!(user("[1:2:3] [main/INFO]: Loading\n[17:16:50] [Render thread/INFO]: Setting user: Steve_1\n[..]").as_deref(), Some("Steve_1"));
        let kind = |l: &str| news(&format!("[17:17:41] [Render thread/INFO]: [System] [CHAT] {l}"), "Steve", 1.0).map(|m| (m.kind, m.text));
        let is = |l: &str, k: &str, t: &str| assert_eq!(kind(l), Some((k.into(), t.into())), "{l}");
        is("Steve has made the advancement [Suit Up]", "advance", "Advancement: Suit Up");
        is("Steve has reached the goal [Sky's the Limit]", "advance", "Advancement: Sky's the Limit");
        is("Steve has completed the challenge [How Did We Get Here?]", "challenge", "Challenge: How Did We Get Here?");
        is("Steve fell out of the world", "death", "");
        is("Steve was slain by Alex using [Sword]", "death", "");
        is("Alex was killed by Steve.", "kill", "");
        is("§cAlex§r was slain by §aSteve§r using [Diamond Sword]", "kill", "");
        is("Alex walked into fire while fighting Steve", "kill", "");
        is("Alex hit the ground too hard while trying to escape Steve", "kill", "");
        for l in ["Alex has made the advancement [Stone Age]", "<Alex> Steve has made the advancement [X]", "Steve joined the game", "Alex was slain by Steven", "Alex fell out of the world", "Alex was slain by Zombie", "[VIP] Alex: Steve died", "Alex says was slain by Steve", "Steve"] {
            assert_eq!(kind(l), None, "{l}");
        }
        assert_eq!(news("[1:2:3] [Render thread/INFO]: Steve has made the advancement [X]", "Steve", 1.0), None, "only what the chat shows");
    }

    /// `REWIND_REAL_MINECRAFT=<latest.log>`: how many of each kind there are.
    #[test]
    #[ignore]
    fn real_files() {
        let text = std::fs::read(std::env::var("REWIND_REAL_MINECRAFT").unwrap()).unwrap();
        let text = String::from_utf8_lossy(&text);
        let me = user(&text).unwrap();
        let mut kinds = std::collections::BTreeMap::<String, u32>::new();
        text.lines().filter_map(|l| news(l, &me, 0.0)).for_each(|m| *kinds.entry(m.kind).or_default() += 1);
        println!("{kinds:?}");
    }
}
