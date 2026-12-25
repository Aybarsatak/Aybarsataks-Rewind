//! When to save a clip, and what it shows. Moments that are close to each other go into one
//! clip, and no two clips show the same.

use std::collections::VecDeque;

use super::table::{weight, Rules};
use crate::games::Found;
use crate::recorder::Moment;

/// No automatic clip is longer than this, however much happens.
pub const LONGEST: f64 = 120.0;
/// So long after its beginning a clip is saved at the latest, even if more may come.
pub const WAIT: f64 = LONGEST + 90.0;

/// A clip to be.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub game: Found,
    /// What it shows, on the recording's clock.
    pub from: f64,
    pub to: f64,
    /// When to save it, unless something more happens until then.
    due: f64,
    /// When the first thing in it began, and the last thing happened.
    first: f64,
    last: f64,
    why: Vec<Moment>,
}

impl Plan {
    /// What to call it: the most important thing, and the latest of those.
    pub fn best(&self) -> &str {
        self.why.iter().max_by_key(|m| weight(&m.kind)).map(|m| m.text.as_str()).unwrap_or("Highlight")
    }

    fn weight(&self) -> u32 {
        self.why.iter().map(|m| weight(&m.kind)).max().unwrap_or(0)
    }

    /// Does one begin while the other still goes on, or soon after?
    fn near(&self, other: &Plan, soon: f64) -> bool {
        let (a, b) = if self.first <= other.first { (self, other) } else { (other, self) };
        b.first <= a.to.max(a.last + soon)
    }

    /// Can one clip show everything that's in both?
    fn fits(&self, other: &Plan) -> bool {
        self.to.max(other.to) - LONGEST <= self.first.min(other.first)
    }

    fn join(&mut self, other: Plan) {
        self.to = self.to.max(other.to);
        self.from = self.from.min(other.from).max(self.to - LONGEST);
        self.due = self.due.max(other.due);
        (self.first, self.last) = (self.first.min(other.first), self.last.max(other.last));
        self.why.extend(other.why);
        self.why.sort_by(|a, b| a.at.total_cmp(&b.at));
    }
}

/// What a clip that's there already shows.
struct Shown {
    from: f64,
    to: f64,
    /// The player saved it themself.
    own: bool,
}

#[derive(Default)]
pub struct Planner {
    plans: Vec<Plan>,
    /// The last clips.
    shown: VecDeque<Shown>,
    /// The last automatic clip: when what it's about began, its end, and how much it counted.
    before: Option<(f64, f64, u32)>,
}

impl Planner {
    /// Something worth a clip happened, or a while ago (then `now` is later than its time). It
    /// began at `since`. For `more` seconds something may follow that belongs to it, like the
    /// next kill of a streak.
    pub fn add(&mut self, game: &Found, m: Moment, since: f64, more: f64, r: &Rules, now: f64) {
        let since = since.min(m.at);
        if self.shown.iter().any(|s| s.from <= since && m.at <= s.to) {
            return; // there's a clip of it already
        }
        let to = m.at + r.after;
        let from = (since - r.before).max(to - LONGEST);
        let mut new = Plan { game: game.clone(), from, to, due: m.at + r.combine.max(more), first: since.max(from), last: m.at, why: vec![m] };
        // One clip shows it all, as long as that isn't too much.
        let mut i = 0;
        while let Some(p) = self.plans.get(i) {
            if p.game.game == game.game && p.near(&new, r.combine) && p.fits(&new) {
                new.join(self.plans.remove(i));
                i = 0; // now it may be close to another one, too
            } else {
                i += 1;
            }
        }
        // Too soon after another one, unless this is better.
        let soon = |(first, end, w): (f64, f64, u32)| new.first >= first && new.first - end < r.cooldown && new.weight() <= w;
        if r.cooldown > 0.0 && new.why.len() == 1 && self.plans.iter().map(|p| (p.first, p.to, p.weight())).chain(self.before).any(soon) {
            return;
        }
        // The others show what's before or after it. A long fight is cut between two moments.
        for p in self.plans.iter_mut().filter(|p| p.game.game == game.game) {
            let (a, b) = if p.first <= new.first { (p, &mut new) } else { (&mut new, p) };
            if b.first <= a.to {
                a.to = a.to.min((a.last + if b.first > a.last { b.first } else { b.last }) / 2.0);
                a.due = a.to;
            }
            (b.from, b.first) = (b.from.max(a.to), b.first.max(a.to));
        }
        new.due = new.due.min(new.from + WAIT).max(new.to).max(now + 0.5);
        self.plans.push(new);
    }

    /// The clips a plan becomes: what no other one shows yet. That's nearly always one.
    fn complete(&mut self, p: Plan) -> Vec<Plan> {
        let mut parts = vec![(p.from, p.to)];
        for s in self.shown.iter().filter(|s| !s.own) {
            parts = parts.into_iter().flat_map(|(a, b)| if s.to <= a || b <= s.from { vec![(a, b)] } else { vec![(a, s.from), (s.to, b)] }).collect();
        }
        let mut out = Vec::new();
        for (from, to) in parts {
            let why: Vec<Moment> = p.why.iter().filter(|m| from <= m.at && m.at <= to).cloned().collect();
            let Some(last) = why.last().map(|m| m.at) else { continue };
            let mut c = Plan { from, to, first: p.first.max(from), last, why, ..p.clone() };
            // The player's own clips may show what's around it, but this one shows all of it.
            for s in self.shown.iter().filter(|s| s.own) {
                if s.to > c.from && s.to <= c.first {
                    c.from = s.to;
                }
                if s.from < c.to && s.from >= c.last {
                    c.to = s.from;
                }
            }
            if c.to - c.from >= 1.0 {
                out.push(c);
            }
        }
        for c in &out {
            self.remember(c.from, c.to, false);
            self.before = Some((c.first, c.to, c.weight()));
        }
        out
    }

    fn remember(&mut self, from: f64, to: f64, own: bool) {
        if self.shown.len() >= 100 {
            self.shown.pop_front();
        }
        self.shown.push_back(Shown { from, to, own });
    }

    /// The player saved a clip of this time. A plan whose moments are all in it isn't needed.
    pub fn shown(&mut self, from: f64, to: f64) {
        self.plans.retain(|p| !(from <= p.first && p.last <= to));
        self.remember(from, to, true);
    }

    /// Nothing more will happen in this game for now, so don't wait for it longer than this.
    pub fn over(&mut self, game: &str, until: f64) {
        for p in self.plans.iter_mut().filter(|p| p.game.game == game) {
            p.due = p.due.min(p.to.max(until));
        }
    }

    /// The clips that shall be saved now. All of them are recorded to their end.
    pub fn due(&mut self, now: f64) -> Vec<Plan> {
        let (mut ready, rest): (Vec<_>, Vec<_>) = self.plans.drain(..).partition(|p| p.due <= now);
        self.plans = rest;
        ready.sort_by(|a, b| a.from.total_cmp(&b.from));
        ready.into_iter().flat_map(|p| self.complete(p)).collect()
    }

    /// When the next clip is due.
    pub fn next(&self) -> Option<f64> {
        self.plans.iter().map(|p| p.due).reduce(f64::min)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(n: &str) -> Found {
        Found { game: n.into(), path: String::new() }
    }

    fn rules() -> Rules {
        Rules { before: 10.0, after: 5.0, combine: 15.0, cooldown: 0.0, wanted: Default::default() }
    }

    fn at(at: f64, kind: &str) -> Moment {
        Moment { at, text: kind.into(), kind: kind.into() }
    }

    fn spans(l: &[Plan]) -> Vec<(f64, f64)> {
        l.iter().map(|p| (p.from, p.to)).collect()
    }

    /// Nothing more will come.
    fn finish(p: &mut Planner, game: &str, now: f64) -> Vec<Plan> {
        p.over(game, now);
        p.due(now)
    }

    #[test]
    fn close_moments_become_one_clip() {
        let (mut p, g, r) = (Planner::default(), game("A"), rules());
        p.add(&g, at(100.0, "kill"), 100.0, 0.0, &r, 100.0);
        assert!(p.due(114.9).is_empty(), "something may still come");
        p.add(&g, at(112.0, "triple"), 101.0, 0.0, &r, 112.0);
        p.add(&g, at(120.0, "kill"), 120.0, 0.0, &r, 120.0);
        assert!(p.due(134.0).is_empty());
        let l = p.due(135.0);
        assert_eq!(spans(&l), [(90.0, 125.0)]);
        assert_eq!((l[0].best(), l[0].why.len()), ("triple", 3));
        assert_eq!(p.next(), None);
        // Far apart: two clips, and the second doesn't show the first one's end again.
        p.add(&g, at(200.0, "kill"), 200.0, 0.0, &r, 200.0);
        assert_eq!(spans(&p.due(215.0)), [(190.0, 205.0)]);
        p.add(&g, at(216.0, "kill"), 212.0, 0.0, &r, 216.0);
        assert_eq!(spans(&p.due(231.0)), [(205.0, 221.0)]);
    }

    #[test]
    fn what_a_clip_shows_anyway_belongs_to_it() {
        let g = game("A");
        // Much is shown after a moment, so there would be the same in two clips.
        for combine in [0.0, 5.0] {
            let (mut p, r) = (Planner::default(), Rules { before: 12.0, after: 30.0, combine, ..rules() });
            let mut l = Vec::new();
            for t in [100.0, 108.0, 129.0, 160.0] {
                l.extend(p.due(t));
                p.add(&g, at(t, "kill"), t, 0.0, &r, t);
            }
            l.extend(p.due(190.0));
            assert_eq!(spans(&l), [(88.0, 159.0), (159.0, 190.0)]);
        }
        // Both show as much as there can be.
        let (mut p, r) = (Planner::default(), Rules { before: 60.0, after: 60.0, ..rules() });
        p.add(&g, at(100.0, "kill"), 100.0, 0.0, &r, 100.0);
        p.add(&g, at(110.0, "triple"), 95.0, 0.0, &r, 110.0);
        assert_eq!(spans(&p.due(170.0)), [(50.0, 170.0)]);
    }

    #[test]
    fn a_slow_streak_is_one_clip() {
        let (mut p, g, r) = (Planner::default(), game("A"), rules());
        let kills = |p: &mut Planner, l: &[(f64, &str)]| {
            let mut out = Vec::new();
            for (t, kind) in l {
                out.extend(p.due(*t));
                p.add(&g, at(*t, kind), 1000.0, WAIT, &r, *t);
            }
            out
        };
        // The round goes on, so more may come.
        assert!(kills(&mut p, &[(1045.0, "triple"), (1080.0, "quad"), (1110.0, "ace")]).is_empty());
        let l = finish(&mut p, "A", 1115.0);
        assert_eq!((spans(&l), l[0].best()), (vec![(995.0, 1115.0)], "ace"));
        // Nothing more comes, but the round doesn't end. The recording isn't kept forever.
        let mut p = Planner::default();
        kills(&mut p, &[(1045.0, "triple")]);
        assert!(p.due(1199.0).is_empty());
        assert_eq!(spans(&p.due(990.0 + WAIT)), [(990.0, 1050.0)]);
        // Too long for one clip: nothing is missing, and nothing is there twice.
        let mut p = Planner::default();
        let mut l = kills(&mut p, &[(1045.0, "triple"), (1080.0, "quad"), (1130.0, "ace")]);
        l.extend(finish(&mut p, "A", 1140.0));
        assert_eq!(spans(&l), [(990.0, 1085.0), (1085.0, 1135.0)]);
        // The clip was saved already when more came after all.
        let mut p = Planner::default();
        kills(&mut p, &[(1045.0, "triple")]);
        assert_eq!(spans(&finish(&mut p, "A", 1050.0)), [(990.0, 1050.0)]);
        kills(&mut p, &[(1080.0, "quad")]);
        assert_eq!(spans(&finish(&mut p, "A", 1085.0)), [(1050.0, 1085.0)]);
    }

    #[test]
    fn nobody_waits_when_the_round_is_over() {
        let (mut p, g, r) = (Planner::default(), game("A"), rules());
        p.add(&g, at(100.0, "ace"), 60.0, WAIT, &r, 100.0);
        p.over("B", 101.0);
        assert!(p.due(106.0).is_empty());
        p.over("A", 101.0);
        assert!(p.due(104.0).is_empty(), "the end still has to be recorded");
        assert_eq!(spans(&p.due(105.0)), [(50.0, 105.0)]);
        // The game told everything 2 seconds after the win.
        for t in [200.0, 300.0] {
            p.add(&g, at(t, "match"), t, 0.0, &r, 302.0);
        }
        assert_eq!(spans(&finish(&mut p, "A", 302.0)), [(190.0, 205.0)]);
        assert!(p.due(304.9).is_empty());
        assert_eq!(spans(&p.due(305.0)), [(290.0, 305.0)]);
    }

    #[test]
    fn no_clip_is_endless() {
        let (mut p, g, r) = (Planner::default(), game("A"), rules());
        let mut done = Vec::new();
        for i in 0..40 {
            let t = 100.0 + i as f64 * 10.0;
            p.add(&g, at(t, "kill"), t, 0.0, &r, t);
            done.extend(p.due(t));
        }
        done.extend(finish(&mut p, "A", 500.0));
        assert_eq!(spans(&done), [(95.0, 215.0), (215.0, 335.0), (335.0, 455.0), (455.0, 495.0)]);
        assert_eq!(done.iter().map(|p| p.why.len()).sum::<usize>(), 40);
        // One long streak: its end counts.
        p.add(&g, at(2000.0, "ace"), 1700.0, 0.0, &r, 2000.0);
        assert_eq!(spans(&finish(&mut p, "A", 2005.0)), [(2005.0 - LONGEST, 2005.0)]);
    }

    #[test]
    fn what_the_player_saved_is_enough() {
        let (mut p, g, r) = (Planner::default(), game("A"), rules());
        p.add(&g, at(100.0, "triple"), 95.0, 0.0, &r, 100.0);
        p.shown(-20.0, 100.5);
        assert_eq!(p.next(), None);
        p.add(&g, at(99.0, "loud"), 99.0, 0.0, &r, 103.0);
        assert_eq!(p.next(), None, "heard of it late");
        // The player's clip ended in the middle of it: this one shows all.
        p.add(&g, at(104.0, "ace"), 95.0, 0.0, &r, 104.0);
        assert_eq!(spans(&finish(&mut p, "A", 109.0)), [(85.0, 109.0)]);
        // Their clip came too early to have anything of it.
        p.shown(180.0, 200.0);
        p.add(&g, at(208.0, "kill"), 208.0, 0.0, &r, 208.0);
        assert_eq!(spans(&finish(&mut p, "A", 213.0)), [(200.0, 213.0)]);
    }

    #[test]
    fn a_pause_between_clips() {
        let (mut p, g) = (Planner::default(), game("A"));
        let r = Rules { cooldown: 60.0, ..rules() };
        p.add(&g, at(100.0, "triple"), 100.0, 0.0, &r, 100.0);
        p.add(&g, at(116.0, "kill"), 116.0, 0.0, &r, 116.0);
        assert_eq!(spans(&p.due(116.0)), [(90.0, 105.0)]);
        p.add(&g, at(130.0, "triple"), 130.0, 0.0, &r, 130.0);
        p.add(&g, at(131.0, "kill"), 131.0, 0.0, &r, 131.0);
        assert_eq!(p.next(), None, "too soon");
        p.add(&g, at(140.0, "ace"), 135.0, 0.0, &r, 140.0);
        assert_eq!(spans(&finish(&mut p, "A", 145.0)), [(125.0, 145.0)], "but this is better");
        p.add(&g, at(206.0, "kill"), 206.0, 0.0, &r, 206.0);
        assert_eq!(finish(&mut p, "A", 211.0).len(), 1);
    }

    #[test]
    fn a_whole_match_afterwards() {
        let (mut p, g, r) = (Planner::default(), game("A"), rules());
        // A clip of something else in the middle of the match exists already, and one is planned.
        p.add(&g, at(500.0, "loud"), 500.0, 0.0, &r, 500.0);
        assert_eq!(spans(&p.due(515.0)), [(490.0, 505.0)]);
        p.add(&g, at(990.0, "loud"), 990.0, 0.0, &r, 990.0);
        for t in [100.0, 104.0, 300.0, 499.0, 512.0, 900.0, 985.0] {
            p.add(&g, at(t, "kill"), t, 0.0, &r, 1000.0);
        }
        assert_eq!(spans(&finish(&mut p, "A", 1000.0)), [(90.0, 109.0), (290.0, 305.0), (505.0, 517.0), (890.0, 905.0), (975.0, 995.0)]);
        // Two games at once don't disturb each other.
        p.add(&g, at(2000.0, "kill"), 2000.0, 0.0, &r, 2000.0);
        p.add(&game("B"), at(2001.0, "ace"), 2001.0, 0.0, &r, 2001.0);
        assert_eq!(finish(&mut p, "B", 2006.0).len(), 1);
        assert!(p.next().is_some());
    }

    /// Hours of play with all kinds of settings.
    #[test]
    fn nothing_is_there_twice_and_nothing_is_missing() {
        let mut seed = 7u64;
        let mut dice = |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % n
        };
        for _ in 0..500 {
            let (mut p, g) = (Planner::default(), game("A"));
            let r = Rules { before: [3.0, 12.0, 30.0, 60.0][dice(4)], after: [2.0, 6.0, 30.0, 60.0][dice(4)], combine: [0.0, 5.0, 15.0, 60.0][dice(4)], ..rules() };
            let (mut now, mut round) = (1000.0, 1000.0);
            let (mut clips, mut own, mut all) = (Vec::new(), Vec::new(), Vec::new());
            for i in 0..80 {
                let until = if i == 79 { now + 400.0 } else { now + [1.0, 5.0, 25.0, 100.0][dice(4)] * (1 + dice(10)) as f64 / 10.0 };
                while now < until {
                    now += 0.4;
                    for c in p.due(now) {
                        assert!(c.to <= now && now - c.from < WAIT + 1.0, "it isn't recorded yet, or not any more: {c:?} {r:?}");
                        clips.push(c);
                    }
                }
                match dice(8) {
                    _ if i == 79 => {}
                    0 => {
                        p.over("A", now + 0.5);
                        round = now;
                    }
                    1 => {
                        p.shown(now - 30.0, now);
                        own.push((now - 30.0, now));
                    }
                    k => {
                        let (kind, since, more) = if k < 5 { ("triple", round, WAIT) } else { ("kill", now, 0.0) };
                        p.add(&g, at(now, kind), since, more, &r, now);
                        all.push(now);
                    }
                }
            }
            assert_eq!(p.next(), None);
            let mut l = spans(&clips);
            assert!(l.iter().all(|(a, b)| (1.0..=LONGEST + 0.001).contains(&(b - a))), "{l:?} {r:?}");
            l.sort_by(|a, b| a.0.total_cmp(&b.0));
            assert!(l.windows(2).all(|w| w[0].1 <= w[1].0 + 0.001), "twice: {l:?} {r:?}");
            let gone = all.iter().find(|t| !l.iter().chain(&own).any(|(a, b)| a - 1.0 <= **t && **t <= b + 1.0));
            assert_eq!(gone, None, "{l:?} {own:?} {r:?}");
        }
    }
}
