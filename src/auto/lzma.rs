//! Unpacks LZMA, the way osu! packs the details of a result. Only small things: the whole
//! text is kept while it's unpacked.

use anyhow::{bail, ensure, Result};

/// Chances are kept in 11 bits: this is one half.
const HALF: u16 = 1 << 10;

struct Range<'a> {
    data: &'a [u8],
    range: u32,
    code: u32,
}

impl Range<'_> {
    fn next(&mut self) -> Result<()> {
        let Some((b, rest)) = self.data.split_first() else { bail!("it ends too early") };
        (self.data, self.range, self.code) = (rest, self.range << 8, self.code << 8 | *b as u32);
        Ok(())
    }

    /// One bit that's more or less likely; the chance is adjusted by what it was.
    fn bit(&mut self, p: &mut u16) -> Result<usize> {
        let part = (self.range >> 11) * *p as u32;
        let bit = self.code >= part;
        if bit {
            (self.range, self.code) = (self.range - part, self.code - part);
            *p -= *p >> 5;
        } else {
            self.range = part;
            *p += (2048 - *p) >> 5;
        }
        if self.range < 1 << 24 {
            self.next()?;
        }
        Ok(bit as usize)
    }

    /// A number whose bits come from the highest to the lowest.
    fn tree(&mut self, p: &mut [u16], bits: u32) -> Result<usize> {
        let mut m = 1;
        for _ in 0..bits {
            m = m << 1 | self.bit(&mut p[m])?;
        }
        Ok(m - (1 << bits))
    }

    /// The same from the lowest to the highest.
    fn reverse(&mut self, p: &mut [u16], bits: u32) -> Result<usize> {
        let (mut m, mut n) = (1, 0);
        for i in 0..bits {
            let b = self.bit(&mut p[m])?;
            m = m << 1 | b;
            n |= b << i;
        }
        Ok(n)
    }

    /// Bits that are as likely as not.
    fn plain(&mut self, bits: u32) -> Result<usize> {
        let mut n = 0;
        for _ in 0..bits {
            self.range >>= 1;
            let b = self.code >= self.range;
            if b {
                self.code -= self.range;
            }
            n = n << 1 | b as usize;
            if self.range < 1 << 24 {
                self.next()?;
            }
        }
        Ok(n)
    }
}

/// How long a repetition is.
struct Length {
    choice: [u16; 2],
    low: Vec<[u16; 8]>,
    mid: Vec<[u16; 8]>,
    high: [u16; 256],
}

impl Length {
    fn new() -> Self {
        Self { choice: [HALF; 2], low: vec![[HALF; 8]; 16], mid: vec![[HALF; 8]; 16], high: [HALF; 256] }
    }

    fn read(&mut self, r: &mut Range, pos: usize) -> Result<usize> {
        Ok(if r.bit(&mut self.choice[0])? == 0 {
            r.tree(&mut self.low[pos], 3)?
        } else if r.bit(&mut self.choice[1])? == 0 {
            8 + r.tree(&mut self.mid[pos], 3)?
        } else {
            16 + r.tree(&mut self.high, 8)?
        })
    }
}

/// Unpack a whole ".lzma" file (13 bytes of header, then the data) of at most `most` bytes.
pub fn unpack(file: &[u8], most: usize) -> Result<Vec<u8>> {
    ensure!(file.len() > 18, "too short");
    let (props, size) = (file[0] as usize, u64::from_le_bytes(file[5..13].try_into()?));
    ensure!(props < 9 * 5 * 5, "it isn't LZMA");
    // The size may be left open; then a mark says where it ends.
    let size = (size != u64::MAX).then_some(size as usize);
    ensure!(size.is_none_or(|s| s <= most), "too large");
    let (lc, lp, pb) = (props % 9, props / 9 % 5, props / 45);
    let mut r = Range { data: &file[14..], range: u32::MAX, code: 0 };
    for _ in 0..4 {
        r.next()?;
    }
    r.range = u32::MAX;
    let mut literal = vec![HALF; 0x300 << (lc + lp)];
    let (mut is_match, mut is_rep0_long) = (vec![[HALF; 16]; 12], vec![[HALF; 16]; 12]);
    let (mut is_rep, mut is_rep0, mut is_rep1, mut is_rep2) = ([HALF; 12], [HALF; 12], [HALF; 12], [HALF; 12]);
    let (mut slot, mut far, mut align) = ([[HALF; 64]; 4], [HALF; 128], [HALF; 16]);
    let (mut len, mut rep_len) = (Length::new(), Length::new());
    let (mut state, mut rep) = (0usize, [0usize; 4]);
    let mut out: Vec<u8> = Vec::new();
    while size.is_none_or(|s| out.len() < s) {
        ensure!(out.len() <= most, "too large");
        let pos = out.len() & ((1 << pb) - 1);
        if r.bit(&mut is_match[state][pos])? == 0 {
            // One new letter; what's likely depends on the one before.
            let before = out.last().copied().unwrap_or(0) as usize;
            let which = ((out.len() & ((1 << lp) - 1)) << lc) + (before >> (8 - lc));
            let p = &mut literal[0x300 * which..0x300 * (which + 1)];
            let mut m = 1;
            if state >= 7 {
                ensure!(rep[0] < out.len(), "it's damaged");
                let mut other = out[out.len() - rep[0] - 1] as usize;
                while m < 0x100 {
                    let there = other >> 7 & 1;
                    other <<= 1;
                    let b = r.bit(&mut p[((1 + there) << 8) + m])?;
                    m = m << 1 | b;
                    if there != b {
                        break;
                    }
                }
            }
            while m < 0x100 {
                m = m << 1 | r.bit(&mut p[m])?;
            }
            out.push(m as u8);
            state = match state {
                0..=3 => 0,
                4..=9 => state - 3,
                _ => state - 6,
            };
            continue;
        }
        let n;
        if r.bit(&mut is_rep[state])? == 0 {
            rep = [rep[0], rep[0], rep[1], rep[2]];
            n = len.read(&mut r, pos)?;
            state = if state < 7 { 7 } else { 10 };
            let s = r.tree(&mut slot[n.min(3)], 6)?;
            rep[0] = if s < 4 {
                s
            } else {
                let bits = (s >> 1) as u32 - 1;
                let base = (2 | s & 1) << bits;
                if s < 14 {
                    base + r.reverse(&mut far[base - s..], bits)?
                } else {
                    base + (r.plain(bits - 4)? << 4) + r.reverse(&mut align, 4)?
                }
            };
            if rep[0] == 0xffff_ffff {
                break; // the mark for the end
            }
        } else {
            if r.bit(&mut is_rep0[state])? == 0 {
                if r.bit(&mut is_rep0_long[state][pos])? == 0 {
                    ensure!(rep[0] < out.len(), "it's damaged");
                    out.push(out[out.len() - rep[0] - 1]);
                    state = if state < 7 { 9 } else { 11 };
                    continue;
                }
            } else if r.bit(&mut is_rep1[state])? == 0 {
                rep = [rep[1], rep[0], rep[2], rep[3]];
            } else if r.bit(&mut is_rep2[state])? == 0 {
                rep = [rep[2], rep[0], rep[1], rep[3]];
            } else {
                rep = [rep[3], rep[0], rep[1], rep[2]];
            }
            n = rep_len.read(&mut r, pos)?;
            state = if state < 7 { 8 } else { 11 };
        }
        ensure!(rep[0] < out.len(), "it's damaged");
        for _ in 0..n + 2 {
            if size.is_none_or(|s| out.len() < s) {
                out.push(out[out.len() - rep[0] - 1]);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    fn b(s: &str) -> Vec<u8> {
        base64::engine::general_purpose::STANDARD.decode(s).unwrap()
    }

    // Packed with Python's lzma module (FORMAT_ALONE).
    #[test]
    fn unpacks() {
        const SMALL: &str = "XQAAgAD//////////wA9iIhnA+Jach+eSs3Nlvk4hcSaHzLvdiCrBnuDdCxAI+R9sMo8ZFKhzB2Fx5OMM2TkS5rZbyfVzh00dGvEo5BUV4eSHI23iS53bcuF5Z1sEo6yoGcholJpymMkYTjUZaLX8pI+14ZFHg0Ipnu2+6ljQuJvF7TUeG+Uwd/wu5aNdDNlTt/ZJ9FylU5fxAdL2QgJdWGbxCs2Lufp9Cu7K5wI2/dkmtzWAtBbuxeu6OM0PHOsmjFwl1CoIzIHy7DNanVp6GVOVOOIB7bBpQX/03s5jg==";
        let v: serde_json::Value = serde_json::from_slice(&unpack(&b(SMALL), 1 << 20).unwrap()).unwrap();
        assert_eq!((v["rank"].as_str(), v["statistics"]["slider_tail_hit"].as_u64(), v["total_score_without_mods"].as_u64()), (Some("C"), Some(81), Some(236648)));
        // Letters by a formula, with some repeated from 4000 before, and other settings.
        let (mut x, mut want) = (12345u64, Vec::new());
        for i in 0..6000usize {
            x = (x * 1103515245 + 12345) & 0x7fff_ffff;
            want.push(if i % 5000 < 4000 { ((x >> 16) % 7) as u8 + 97 } else { want[i - 4000] });
        }
        assert!(unpack(&b(include_str!("lzma.test.txt").trim()), 1 << 20).unwrap() == want);
        assert!(unpack(&b(SMALL), 10).is_err(), "larger than allowed");
        let mut bad = b(SMALL);
        bad.truncate(40);
        assert!(unpack(&bad, 1 << 20).is_err());
        assert!(unpack(&[0xff; 64], 1 << 20).is_err() && unpack(&[], 9).is_err());
        // Nonsense may give nonsense, but never a crash.
        for i in 0..200usize {
            let mut bad = b(SMALL);
            let at = 13 + i * 7 % (bad.len() - 13);
            bad[at] ^= 1 << (i % 8);
            let _ = unpack(&bad, 1 << 16);
        }
    }
}
