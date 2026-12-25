//! For games that don't tell anybody what happens: once a second Rewind reads the words in the
//! newest picture of its own recording. "ACE" in large letters means the same to everybody.

use anyhow::Result;
use std::collections::{HashMap, HashSet};

use super::eyes::{Eyes, Text};
use super::{moment, News, Watch};

/// Words have to be gone for so many seconds before they count again.
const GONE: f64 = 10.0;
/// The end of a match is on the screen longer, and on several pages.
const MATCH_GONE: f64 = 90.0;

pub fn listen(w: &Watch) -> Result<()> {
    let mut eyes: Option<Eyes> = None;
    let mut words = Words::new(w.table.phrases(&w.cfg()));
    let mut last = 0.0;
    while w.nap(400) {
        words.want(w.table.phrases(&w.cfg()));
        // Only while the player looks at the game: everything else on the screen isn't its business.
        let Some((_, f)) = w.app.games.playing(&w.app.lib).filter(|(_, f)| f.pid == w.pid) else { continue };
        if !w.app.rec.records(&f.device) {
            w.trouble("it's on a monitor that Rewind doesn't record");
            w.nap(5000);
            continue;
        }
        let Some((file, at)) = w.app.rec.newest(&f.device, last) else { continue };
        last = at;
        if eyes.is_none() {
            eyes = Some(Eyes::open()?);
        }
        let area = if words.anywhere() { f.area } else { middle(f.area) };
        let texts = match eyes.as_mut().unwrap().read(&file, area, || w.on()) {
            Ok(t) => t,
            Err(_) if !w.on() => return Ok(()),
            // The piece may just have been thrown away.
            Err(_) if !file.exists() => continue,
            Err(e) => return Err(e),
        };
        w.heard();
        let mut n = News::default();
        for (kind, text) in words.look(&texts, at) {
            // They came some time between the last look and this one.
            let mut m = moment(&kind, at - 0.5);
            if kind == "word" {
                m.text = text;
            }
            if matches!(kind.as_str(), "double" | "triple" | "quad") {
                n.more = 6.0; // the next kill of the streak
            }
            n.list.push((m, at - 0.5 - before(&kind)));
        }
        w.news(n);
    }
    Ok(())
}

/// The part of a window where games write what matters. The parts are cut off because that
/// makes reading much cheaper.
fn middle([l, t, r, b]: [f32; 4]) -> [f32; 4] {
    let at = |from: f32, to: f32, part: f32| from + (to - from) * part;
    [at(l, r, 0.14), at(t, b, 0.03), at(l, r, 0.86), at(t, b, 0.85)]
}

/// How long before the words what they are about began, in seconds.
fn before(kind: &str) -> f64 {
    match kind {
        "triple" => 5.0,
        "quad" => 9.0,
        "ace" | "clutch" | "wipe" => 14.0,
        _ => 2.0,
    }
}

/// The texts that can be found again, the largest first and each only once.
pub fn pickable(mut texts: Vec<Text>) -> Vec<String> {
    texts.sort_by(|a, b| b.h.total_cmp(&a.h));
    let mut had = HashSet::new();
    let good = texts.into_iter().filter(|t| t.h >= OWN).map(|t| t.text.trim_matches(|c: char| !c.is_alphanumeric()).to_string());
    // What is mostly digits and signs is a counter, or was read wrongly.
    let wordy = |t: &str| {
        let (all, letters) = (t.chars().filter(|c| !c.is_whitespace()).count(), t.chars().filter(|c| c.is_alphabetic()).count());
        letters > 1 && letters * 3 >= all * 2
    };
    good.filter(|t| (3..=40).contains(&t.chars().count()) && wordy(t) && had.insert(plain(t))).take(30).collect()
}

/// The least height of words that the user chose, compared to the picture's.
const OWN: f32 = 0.012;

struct Phrase {
    kind: String,
    /// As it's written in the table or by the user.
    text: String,
    /// The same the way words are compared.
    plain: String,
    /// The line only has to begin with it.
    start: bool,
    /// When it was on the screen the last time.
    seen: f64,
}

struct Words {
    list: Vec<Phrase>,
    first: bool,
}

/// How words are compared: without spaces and accents, and without the differences that are
/// easily mistaken for each other.
fn plain(s: &str) -> String {
    s.to_uppercase()
        .chars()
        .filter_map(|c| {
            Some(match c {
                '0' | 'Ö' | 'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Q' => 'O',
                '1' | 'İ' | 'Í' | 'Ì' | 'Î' | 'L' | '|' => 'I',
                '2' => 'Z',
                '5' | 'Ş' | '$' => 'S',
                '6' | 'Ğ' => 'G',
                '8' => 'B',
                'Y' => 'V',
                'Ü' | 'Ú' | 'Ù' | 'Û' => 'U',
                'Ä' | 'Á' | 'À' | 'Â' | 'Ã' => 'A',
                'É' | 'È' | 'Ê' | 'Ë' => 'E',
                'Ç' => 'C',
                'Ñ' => 'N',
                c if c.is_alphanumeric() => c,
                _ => return None,
            })
        })
        .collect()
}

/// At most one letter is wrong, missing or too much?
fn almost(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let (a, b) = if a.len() < b.len() { (a, b) } else { (b, a) };
    if b.len() - a.len() > 1 {
        return false;
    }
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    if a.len() == b.len() {
        same == a.len() || a[same + 1..] == b[same + 1..]
    } else {
        a[same..] == b[same + 1..]
    }
}

impl Phrase {
    fn is(&self, t: &Text, plain: &str) -> bool {
        // One word in small letters can be anything: a menu, a list, somebody's name.
        let single = !self.text.trim_end_matches('*').contains(' ');
        let least = match (self.kind.as_str(), single) {
            ("word", _) => OWN,
            _ if self.start => 0.013,
            (_, true) => 0.024,
            (_, false) => 0.016,
        };
        // A little tolerance: the height that's measured depends on the letters.
        if t.h < least * 0.92 || (single && !self.start && self.kind != "word" && !(0.27..=0.73).contains(&t.x)) {
            return false;
        }
        let n = self.plain.chars().count();
        if self.start {
            let head: String = plain.chars().take(n).collect();
            return head == self.plain && plain.chars().count() > n;
        }
        plain == self.plain || n >= 8 && almost(plain, &self.plain)
    }
}

impl Words {
    fn new(want: Vec<(String, String)>) -> Self {
        let mut w = Self { list: Vec::new(), first: true };
        w.want(want);
        w
    }

    /// The settings may have changed.
    fn want(&mut self, want: Vec<(String, String)>) {
        if self.list.len() == want.len() && self.list.iter().zip(&want).all(|(p, (k, t))| p.kind == *k && p.text == *t) {
            return;
        }
        let old = std::mem::take(&mut self.list);
        let seen = |t: &str| old.iter().find(|p| p.text == t).map(|p| p.seen).unwrap_or(f64::MIN);
        self.list = want.into_iter().map(|(kind, text)| Phrase { kind, plain: plain(text.trim_end_matches('*')), start: text.ends_with('*'), seen: seen(&text), text }).filter(|p| p.plain.chars().count() > 1).collect();
    }

    /// The user's own words can be anywhere.
    fn anywhere(&self) -> bool {
        self.list.iter().any(|p| p.kind == "word")
    }

    /// What's new on the screen: the kind and the words.
    fn look(&mut self, texts: &[Text], at: f64) -> Vec<(String, String)> {
        // What was there before Rewind looked is old.
        let first = std::mem::take(&mut self.first);
        let texts: Vec<(&Text, String)> = texts.iter().map(|t| (t, plain(&t.text))).collect();
        // Other words for the same don't make it happen twice.
        let what = |p: &Phrase| if p.kind == "word" { format!("word {}", p.text) } else { p.kind.clone() };
        let mut last: HashMap<String, f64> = HashMap::new();
        for p in &self.list {
            let l = last.entry(what(p)).or_insert(f64::MIN);
            *l = l.max(p.seen);
        }
        let mut out = Vec::new();
        for p in &mut self.list {
            let n = texts.iter().filter(|(t, s)| p.is(t, s)).count();
            if n == 0 {
                continue;
            }
            p.seen = at;
            let gone = if p.kind == "match" { MATCH_GONE } else { GONE };
            let l = last.get_mut(&what(p)).unwrap();
            let new = *l < at - gone;
            // Several times at once: that's a list of earlier matches or the like.
            if new && !first && n == 1 {
                *l = at;
                out.push((p.kind.clone(), p.text.clone()));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(text: &str, h: f32, x: f32) -> Text {
        Text { h, x, y: 0.2, text: text.into() }
    }

    fn words(l: &[(&str, &str)]) -> Words {
        let mut w = Words::new(l.iter().map(|(k, t)| (k.to_string(), t.to_string())).collect());
        w.look(&[], 0.0);
        w
    }

    #[test]
    fn the_same_words() {
        for (a, b) in [("VICTORV", "VICTORY"), ("V I C T O R Y", "victory"), ("D0UBLE KlLL!", "DOUBLE KILL"), ("KAZANDINIZ", "Kazandınız"), ("ROUND  W0N", "ROUND WON")] {
            assert_eq!(plain(a), plain(b), "{a}");
        }
        assert_ne!(plain("DEFEAT"), plain("VICTORY"));
        for (a, b) in [("DOUBLEKIIL", "DOUBLEKILL"), ("OUBLEKILL", "DOUBLEKILL"), ("DOUBLEKILLS", "DOUBLEKILL"), ("ABC", "ABC")] {
            assert!(almost(a, b) && almost(b, a), "{a}");
        }
        assert!(!almost("TRIPLEKILL", "DOUBLEKILL") && !almost("ABCD", "AB"));
    }

    #[test]
    fn large_words_count_once() {
        let mut w = words(&[("ace", "ACE"), ("double", "DOUBLE KILL"), ("match", "VICTORY"), ("match", "VICTORY ROYALE"), ("kill", "ELIMINATED*")]);
        let mut kinds = |l: &[Text], at: f64| w.look(l, at).into_iter().map(|x| x.0).collect::<Vec<_>>().join(",");
        assert_eq!(kinds(&[t("ACE", 0.05, 0.5), t("SOMEBODY", 0.05, 0.5)], 1.0), "ace");
        assert_eq!(kinds(&[t("ACE", 0.05, 0.5)], 2.0), "", "still there");
        assert_eq!(kinds(&[t("ACE", 0.05, 0.5)], 11.0), "");
        assert_eq!(kinds(&[t("ACE", 0.05, 0.5)], 30.0), "ace");
        assert_eq!(kinds(&[t("ACE", 0.015, 0.5), t("ACE", 0.05, 0.05), t("ACE HARDWARE", 0.05, 0.5)], 60.0), "", "small, at the side, or part of something");
        assert_eq!(kinds(&[t("DOUBLE KIIL", 0.018, 0.3)], 61.0), "double");
        assert_eq!(kinds(&[t("VICTORY", 0.1, 0.5)], 70.0), "match");
        assert_eq!(kinds(&[t("VICTORY ROYALE", 0.1, 0.5)], 90.0), "", "the same one");
        assert_eq!(kinds(&[t("VICTORY", 0.03, 0.5), t("VICTORY", 0.03, 0.5)], 300.0), "", "a list of matches");
        assert_eq!(kinds(&[t("ELIMINATED Somebody", 0.02, 0.5)], 301.0), "kill");
        assert_eq!(kinds(&[t("ELIMINATED", 0.02, 0.5)], 320.0), "");
    }

    #[test]
    fn words_to_pick() {
        let l = pickable(vec![t("Round Over!", 0.02, 0.5), t("VICTORY", 0.1, 0.5), t("ROUND OVER", 0.03, 0.5), t("tiny", 0.01, 0.5), t("12:45", 0.05, 0.5), t("ab", 0.05, 0.5)]);
        assert_eq!(l, ["VICTORY", "ROUND OVER"]);
    }

    #[test]
    fn own_words() {
        let mut w = words(&[("word", "Round Over"), ("word", "GG")]);
        assert!(w.anywhere());
        assert_eq!(w.look(&[t("ROUND OVER!", 0.013, 0.05), t("GG", 0.02, 0.9)], 5.0).len(), 2);
        assert!(w.look(&[t("GG", 0.02, 0.9)], 6.0).is_empty());
        // Changing the list doesn't make what's on the screen new again.
        w.want(vec![("word".into(), "GG".into()), ("word".into(), "WOW".into())]);
        assert_eq!(w.look(&[t("GG", 0.02, 0.9), t("WOW", 0.02, 0.9)], 7.0), [("word".to_string(), "WOW".to_string())]);
        // What's there from the beginning is old.
        let mut w = Words::new(vec![("word".into(), "GG".into())]);
        assert!(w.look(&[t("GG", 0.02, 0.9)], 1.0).is_empty());
        assert_eq!(middle([0.0, 0.0, 1.0, 1.0]), [0.14, 0.03, 0.86, 0.85]);
        assert!(middle([0.5, 0.0, 1.0, 1.0])[0] > 0.56);
    }

    /// `REWIND_READ=<folder with .tsv files of read clips>` and `REWIND_WORDS=<game>`: how often
    /// the words of a game are found in real recordings.
    #[test]
    #[ignore]
    fn real_words() {
        let (dir, game) = (std::env::var("REWIND_READ").unwrap(), std::env::var("REWIND_WORDS").unwrap());
        let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|f| f.path()).filter(|p| p.to_string_lossy().contains(&std::env::var("REWIND_CLIPS").unwrap_or_default())).collect();
        files.sort();
        let table = crate::auto::table::game(&game);
        // Everything it knows, also what's off by default.
        let mut cfg = crate::config::Auto { on: true, ..Default::default() };
        cfg.games.insert(table.id.clone(), crate::config::AutoGame { on: Some(true), events: table.events().map(|e| (e.0.to_string(), true)).collect(), ..Default::default() });
        let (mut looks, mut found) = (0, std::collections::BTreeMap::<String, u32>::new());
        for f in &files {
            let text = std::fs::read_to_string(f).unwrap();
            let mut at: std::collections::BTreeMap<i64, Vec<Text>> = Default::default();
            for l in text.lines() {
                let p: Vec<&str> = l.split('\t').collect();
                if let [time, h, x, y, t] = p[..] {
                    let n = |s: &str| s.parse::<f32>().unwrap_or(0.0) / 100.0;
                    let (x, y) = (n(x), n(y));
                    if (0.14..0.86).contains(&x) && (0.03..0.85).contains(&y) {
                        at.entry(time.parse::<f64>().unwrap() as i64).or_default().push(Text { h: n(h), x, y, text: t.into() });
                    }
                }
            }
            let mut w = Words::new(table.phrases(&cfg));
            for s in 0..300 {
                looks += 1;
                for (kind, text) in w.look(at.get(&s).map(|v| v.as_slice()).unwrap_or(&[]), s as f64) {
                    println!("{} {s} {kind} {text}", f.file_stem().unwrap().to_string_lossy().chars().filter(|c| c.is_ascii_digit()).skip(4).take(10).collect::<String>());
                    *found.entry(kind).or_default() += 1;
                }
            }
        }
        println!("# {} clips, {looks} looks, {found:?}", files.len());
    }
}
