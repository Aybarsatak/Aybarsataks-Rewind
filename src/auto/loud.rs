//! Works in every game: when the player gets loud, something happened. Rewind listens to the
//! microphone's part of its own recording. It only measures how loud it is.

use anyhow::Result;
use std::collections::VecDeque;

use super::{moment, News, Watch};
use crate::util;

/// The microphone is measured in pieces of this many seconds.
const PIECE: f64 = 0.05;
/// How many dB louder than usual somebody has to be, and how loud at least.
const LOUDER: f32 = 11.0;
const LEAST: f32 = -24.0;
/// Nothing counts before so many pieces with a voice in them were heard: twenty seconds.
const KNOWN: u32 = 400;

pub fn listen(w: &Watch) -> Result<()> {
    let mut l = Loud::new();
    let mut from = util::qpc_secs();
    while w.nap(1000) {
        // What was heard a moment ago is still on its way.
        let secs;
        (from, secs) = next(from, util::qpc_secs() - 0.3);
        if secs < PIECE {
            continue;
        }
        let sound = w.app.rec.mic(from, secs);
        let mut n = News::default();
        for (i, p) in sound.chunks_exact((48_000.0 * PIECE) as usize).enumerate() {
            if let Some((since, at)) = l.hear(level(p), from + i as f64 * PIECE) {
                n.list.push((moment("loud", at), since));
            }
        }
        from += secs;
        if sound.iter().any(|s| *s != 0) {
            w.heard();
        }
        w.news(n);
    }
    Ok(())
}

/// What to listen to next, in whole pieces: from when, and how many seconds. Never much at
/// once: the PC may have slept for hours since the last time.
fn next(from: f64, to: f64) -> (f64, f64) {
    let from = from.max(to - 10.0);
    (from, ((to - from) / PIECE).floor() * PIECE)
}

/// How loud a piece is, in dB below the loudest there can be.
fn level(p: &[i16]) -> f32 {
    let sum: f64 = p.iter().map(|s| (*s as f64).powi(2)).sum();
    (10.0 * (sum / p.len().max(1) as f64 / 32768f64.powi(2)).max(1e-10).log10()) as f32
}

struct Loud {
    /// How often it was how loud lately, in steps of one dB from -80 up.
    levels: [f32; 80],
    voice: u32,
    /// The last second: when, and whether that was loud.
    last: VecDeque<(f64, bool)>,
    /// When it counted the last time.
    told: f64,
}

impl Loud {
    fn new() -> Self {
        Self { levels: [0.0; 80], voice: 0, last: VecDeque::new(), told: f64::MIN }
    }

    /// The level that so much of the voice stays below.
    fn usual(&self, part: f32) -> f32 {
        let all: f32 = self.levels.iter().sum();
        let mut sum = 0.0;
        for (i, n) in self.levels.iter().enumerate() {
            sum += n;
            if sum >= all * part {
                return i as f32 - 79.5;
            }
        }
        0.0
    }

    /// Returns from when to when somebody got loud, once that's clear.
    fn hear(&mut self, db: f32, at: f64) -> Option<(f64, f64)> {
        // Silence and the hum of the room are no voice.
        if db < -52.0 {
            self.last.clear();
            return None;
        }
        let loud = self.voice >= KNOWN && db > (self.usual(0.7) + LOUDER).max(LEAST);
        self.voice = self.voice.saturating_add(1);
        // What was heard long ago counts less and less: half after about five minutes of talking.
        self.levels.iter_mut().for_each(|n| *n *= 0.99988);
        self.levels[(db + 80.0).clamp(0.0, 79.0) as usize] += 1.0;
        self.last.push_back((at, loud));
        while self.last.front().is_some_and(|(t, _)| at - t > 1.0) {
            self.last.pop_front();
        }
        // Half a second within one: a cough or a bump against the desk is shorter.
        let first = self.last.iter().find(|(_, l)| *l)?.0;
        if self.last.iter().filter(|(_, l)| *l).count() < 10 || at - self.told < 8.0 {
            return None;
        }
        self.told = at;
        // The reason was a moment before.
        Some((first - 3.0, at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How often it counts when this is heard: (level, seconds) one after the other. Every
    /// voice goes up and down.
    fn told(l: &[(f32, f64)]) -> Vec<f64> {
        let (mut s, mut at, mut out) = (Loud::new(), 0.0, Vec::new());
        for (db, secs) in l {
            for i in 0..(secs / PIECE) as usize {
                let wave = [0.0, -3.0, -6.0, -2.0, -9.0, -1.0][i % 6];
                out.extend(s.hear(db + wave, at).map(|(_, t)| t));
                at += PIECE;
            }
        }
        out
    }

    #[test]
    fn only_when_somebody_gets_loud() {
        assert!(told(&[(-30.0, 300.0)]).is_empty(), "talking");
        assert!(told(&[(-12.0, 300.0)]).is_empty(), "somebody who's always loud");
        assert!(told(&[(-70.0, 60.0), (-8.0, 5.0)]).is_empty(), "nobody knows yet what's usual");
        let l = told(&[(-30.0, 60.0), (-70.0, 60.0), (-12.0, 2.0), (-30.0, 60.0)]);
        assert!(l.len() == 1 && (120.0..122.0).contains(&l[0]), "{l:?}");
        assert!(told(&[(-30.0, 60.0), (-10.0, 0.2), (-30.0, 60.0)]).is_empty(), "a cough");
        assert!(told(&[(-30.0, 60.0), (-24.0, 5.0)]).is_empty(), "a little louder");
        assert!(told(&[(-55.0, 60.0), (-40.0, 5.0)]).is_empty(), "loud only compared to a whisper");
        assert_eq!(told(&[(-30.0, 60.0), (-12.0, 3.0), (-30.0, 30.0), (-12.0, 3.0)]).len(), 2);
    }

    #[test]
    fn listens_in_small_parts() {
        let (from, secs) = next(100.0, 101.02);
        assert!(from == 100.0 && (secs - 1.0).abs() < 1e-6);
        assert!(next(100.0, 100.01).1 < PIECE && next(100.0, 99.0).1 < PIECE, "nothing new yet");
        let (from, secs) = next(100.0, 100.0 + 8.0 * 3600.0);
        assert!(from == 100.0 + 8.0 * 3600.0 - 10.0 && secs <= 10.0, "after a night of sleep");
    }

    #[test]
    fn levels() {
        assert!((level(&[16384; 100]) + 6.0).abs() < 0.1 && level(&[0; 100]) < -99.0 && level(&[]) < -99.0);
    }

    /// `REWIND_MIC=<48 kHz, 16 bit, one channel>`: when it would count in a real recording.
    #[test]
    #[ignore]
    fn real_voice() {
        let b = std::fs::read(std::env::var("REWIND_MIC").unwrap()).unwrap();
        let s: Vec<i16> = b.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
        let mut l = Loud::new();
        let mut out = Vec::new();
        for (i, p) in s.chunks_exact(2400).enumerate() {
            out.extend(l.hear(level(p), i as f64 * PIECE).map(|(_, t)| (t * 10.0).round() / 10.0));
        }
        println!("{} s, voice {} s, usual {:.0} dB, loud at {out:?}", s.len() / 48_000, l.voice / 20, l.usual(0.7));
    }
}
