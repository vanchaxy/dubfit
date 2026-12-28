//! Stage A: coarse anchors from chromaprint sub-fingerprints and Hough
//! voting.
//!
//! Each fingerprint item (≈ 8 per second) is a 32-bit word. Dub items are
//! looked up in a hash of reference items keyed by their top 12 bits (the
//! chromaprint matcher's key); every hit votes for an offset
//! `ref_item − dub_item`. Votes are counted per sliding 20 s window of the
//! dub, so each window gets its own offset, however far ads have moved it.
//! The best-voted candidates (plus the global winners) are then scored by
//! the mean bit error between the aligned items and the best one kept.

use std::collections::HashMap;

use rayon::prelude::*;
use rusty_chromaprint::{Configuration, Fingerprinter};
use serde::{Deserialize, Serialize};

/// A chromaprint fingerprint.
#[derive(Debug, Clone, PartialEq)]
pub struct Fingerprint {
    pub items: Vec<u32>,
    /// Seconds per item.
    pub item_secs: f64,
}

/// Computes the fingerprint of a mono signal.
pub fn fingerprint(x: &[f32], rate: u32) -> Fingerprint {
    let config = Configuration::preset_test2();
    let mut fp = Fingerprinter::new(&config);
    // The only failure is an unsupported resampling ratio; 8 kHz is fine.
    fp.start(rate, 1)
        .expect("chromaprint accepts the analysis rate");
    let mut buf = Vec::with_capacity(1 << 16);
    for chunk in x.chunks(1 << 16) {
        buf.clear();
        buf.extend(
            chunk
                .iter()
                .map(|&v| (v * 32767.0).round().clamp(-32768.0, 32767.0) as i16),
        );
        fp.consume(&buf);
    }
    fp.finish();
    Fingerprint {
        items: fp.fingerprint().to_vec(),
        item_secs: config.item_duration_in_seconds() as f64,
    }
}

/// Stage A parameters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CoarseParams {
    pub window_secs: f64,
    pub hop_secs: f64,
    /// Mean differing bits (of 32) at or below which a window is a match.
    /// Unrelated audio scores about 16.
    pub max_bit_error: f64,
    /// Candidates per window taken from the vote histogram.
    pub candidates: usize,
}

impl Default for CoarseParams {
    fn default() -> Self {
        Self {
            window_secs: 20.0,
            hop_secs: 10.0,
            max_bit_error: 11.0,
            candidates: 8,
        }
    }
}

/// One coarse window of the dub.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoarseWindow {
    /// Window start / end in dub analysis time (seconds, scaled domain).
    pub dub_start: f64,
    pub dub_end: f64,
    /// Best offset `ref_t − dub_t` in seconds.
    pub offset: f64,
    /// Hough votes at that offset (±1 item).
    pub votes: u32,
    /// Mean differing bits at that offset (0–32).
    pub bit_error: f64,
    /// Second-best distinct offset and its bit error.
    pub runner_up: Option<(f64, f64)>,
    /// `bit_error ≤ max_bit_error`.
    pub matched: bool,
}

const KEY_SHIFT: u32 = 20;

/// Runs the windowed Hough vote of `dub` against `reference`.
pub fn coarse_windows(
    reference: &Fingerprint,
    dub: &Fingerprint,
    p: &CoarseParams,
) -> Vec<CoarseWindow> {
    coarse_windows_tempo(reference, dub, p, 1.0)
}

/// [`coarse_windows`] for a dub whose **tempo** (not pitch) differs by
/// `speed`: dub item `j` is compared with reference item
/// `round(j·speed) + off`, so a time-stretched (pitch-preserved) dub is
/// matched without resampling it, which would move its pitch. Windows are
/// in raw dub time; `offset` is `ref_t − speed·dub_t`.
pub fn coarse_windows_tempo(
    reference: &Fingerprint,
    dub: &Fingerprint,
    p: &CoarseParams,
    speed: f64,
) -> Vec<CoarseWindow> {
    let item = dub.item_secs;
    let sj = |j: usize| -> i64 {
        if speed == 1.0 {
            j as i64
        } else {
            (j as f64 * speed).round() as i64
        }
    };
    let (r, d) = (&reference.items, &dub.items);
    if r.is_empty() || d.is_empty() {
        return vec![];
    }
    let mut index: Vec<Vec<u32>> = vec![Vec::new(); 1 << (32 - KEY_SHIFT)];
    for (i, &v) in r.iter().enumerate() {
        index[(v >> KEY_SHIFT) as usize].push(i as u32);
    }
    // Global histogram: offsets that win over the whole file are always
    // tried in every window.
    let global = {
        let mut h: HashMap<i64, u32> = HashMap::new();
        for (j, &v) in d.iter().enumerate() {
            for &i in &index[(v >> KEY_SHIFT) as usize] {
                *h.entry(i as i64 - sj(j)).or_default() += 1;
            }
        }
        top_offsets(&h, 16)
    };

    let win = ((p.window_secs / item).round() as usize).max(8);
    let hop = ((p.hop_secs / item).round() as usize).max(1);
    let starts: Vec<usize> = if d.len() <= win {
        vec![0]
    } else {
        let mut s: Vec<usize> = (0..=(d.len() - win)).step_by(hop).collect();
        if *s.last().unwrap() + win < d.len() {
            s.push(d.len() - win);
        }
        s
    };
    starts
        .par_iter()
        .map(|&j0| {
            let j1 = (j0 + win).min(d.len());
            let mut h: HashMap<i64, u32> = HashMap::new();
            for (j, &v) in (j0..).zip(&d[j0..j1]) {
                for &i in &index[(v >> KEY_SHIFT) as usize] {
                    *h.entry(i as i64 - sj(j)).or_default() += 1;
                }
            }
            let mut cands = top_offsets(&h, p.candidates);
            cands.extend(global.iter().copied());
            let mut scored: Vec<(i64, f64)> = Vec::new();
            for &c in &cands {
                for dd in -2..=2 {
                    let off = c + dd;
                    if scored.iter().any(|s| s.0 == off) {
                        continue;
                    }
                    if let Some(e) = bit_error(r, d, j0, j1, off, &sj) {
                        scored.push((off, e));
                    }
                }
            }
            scored.sort_by(|a, b| a.1.total_cmp(&b.1));
            let votes_at = |off: i64| -> u32 {
                (-1..=1)
                    .map(|k| h.get(&(off + k)).copied().unwrap_or(0))
                    .sum()
            };
            let (best, err) = scored.first().copied().unwrap_or((0, 32.0));
            let runner_up = scored
                .iter()
                .find(|s| (s.0 - best).abs() > 3)
                .map(|&(o, e)| (o as f64 * item, e));
            CoarseWindow {
                dub_start: j0 as f64 * item,
                dub_end: j1 as f64 * item,
                offset: best as f64 * item,
                votes: votes_at(best),
                bit_error: err,
                runner_up,
                matched: err <= p.max_bit_error,
            }
        })
        .collect()
}

fn top_offsets(h: &HashMap<i64, u32>, k: usize) -> Vec<i64> {
    let mut v: Vec<(i64, u32)> = h.iter().map(|(&o, &c)| (o, c)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v.truncate(k);
    v.into_iter().map(|x| x.0).collect()
}

/// Mean differing bits between dub items `[j0, j1)` and reference items
/// `sj(j) + off`. None when fewer than half the items overlap.
fn bit_error(
    r: &[u32],
    d: &[u32],
    j0: usize,
    j1: usize,
    off: i64,
    sj: &dyn Fn(usize) -> i64,
) -> Option<f64> {
    let (mut sum, mut n) = (0u64, 0usize);
    for (j, &dv) in (j0..).zip(&d[j0..j1]) {
        let i = sj(j) + off;
        if i < 0 || i as usize >= r.len() {
            continue;
        }
        sum += (r[i as usize] ^ dv).count_ones() as u64;
        n += 1;
    }
    (n * 2 >= j1 - j0 && n > 0).then(|| sum as f64 / n as f64)
}
