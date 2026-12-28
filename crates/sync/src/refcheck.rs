//! Which base audio a dub matches best: compares a dub with every
//! candidate reference (the base's non-Ukrainian audio tracks) on chunks
//! aligned by the coarse fingerprint vote, by the median GCC-PHAT
//! peak-to-sidelobe ratio. It measures how closely the dub's audio follows
//! each track; it does not tell which voices are underneath (two language
//! mixes of one title can differ in their music and effects too).

use crate::fingerprint::{CoarseParams, coarse_windows, fingerprint};
use crate::gcc::{FftCache, PhatOptions, measure_in_window};

/// Tuning of the check.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RefCheckParams {
    /// Chunk length (s).
    pub chunk_secs: f64,
    /// At most this many chunks, spread over the dub.
    pub max_chunks: usize,
    /// The best match is "clear" when it beats the runner-up by this factor.
    pub clear_ratio: f64,
}

impl Default for RefCheckParams {
    fn default() -> Self {
        Self {
            chunk_secs: 8.0,
            max_chunks: 400,
            clear_ratio: 1.05,
        }
    }
}

/// The check's result: the median match per candidate (same order as
/// given), the best one and whether it is clearly better.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RefCheck {
    pub psr: Vec<f64>,
    pub best: usize,
    pub clear: bool,
    /// Aligned chunks measured.
    pub chunks: usize,
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    Some(v[v.len() / 2])
}

/// Compares `dub` with the `candidates` (mono, `rate` Hz, on one timeline);
/// chunks are aligned against `candidates[align]`. None when no chunk could
/// be aligned.
pub fn check_references(
    dub: &[f32],
    candidates: &[&[f32]],
    align: usize,
    rate: u32,
    p: &RefCheckParams,
) -> Option<RefCheck> {
    let anchor = *candidates.get(align)?;
    let sr = rate as f64;
    let fd = fingerprint(dub, rate);
    let fa = fingerprint(anchor, rate);
    let mut windows: Vec<_> = coarse_windows(&fa, &fd, &CoarseParams::default())
        .into_iter()
        .filter(|w| w.matched)
        .collect();
    if windows.is_empty() {
        return None;
    }
    let step = windows.len().div_ceil(p.max_chunks).max(1);
    windows = windows.into_iter().step_by(step).collect();
    let fft = FftCache::default();
    let o = PhatOptions::default();
    let len = (p.chunk_secs * sr) as usize;
    let pad = (sr / 2.0) as usize;
    let mut psr: Vec<Vec<f64>> = vec![vec![]; candidates.len()];
    let mut chunks = 0;
    for w in &windows {
        let t0 = ((w.dub_start + 2.0) * sr) as usize;
        if t0 + len > dub.len() {
            continue;
        }
        let chunk = &dub[t0..t0 + len];
        let expected = (t0 as f64 + w.offset * sr).round() as i64;
        let ms: Vec<_> = candidates
            .iter()
            .map(|c| measure_in_window(&fft, chunk, c, expected, pad, &o))
            .collect();
        // Only chunks every candidate could be measured on, so the medians
        // compare like with like.
        if ms.iter().any(Option::is_none) {
            continue;
        }
        chunks += 1;
        for (i, m) in ms.into_iter().enumerate() {
            psr[i].push(m.expect("checked").psr);
        }
    }
    if chunks == 0 {
        return None;
    }
    let psr: Vec<f64> = psr.into_iter().map(|v| median(v).unwrap_or(0.0)).collect();
    let (best, clear) = decide(&psr, p);
    Some(RefCheck {
        psr,
        best,
        clear,
        chunks,
    })
}

/// The best candidate and whether it beats the runner-up clearly.
pub fn decide(psr: &[f64], p: &RefCheckParams) -> (usize, bool) {
    let mut order: Vec<usize> = (0..psr.len()).collect();
    order.sort_by(|a, b| psr[*b].total_cmp(&psr[*a]));
    let best = order.first().copied().unwrap_or(0);
    let clear = match order.get(1) {
        Some(&r) => psr[best] >= psr[r] * p.clear_ratio,
        None => true,
    };
    (best, clear)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, seed: u64) -> Vec<f32> {
        let mut s = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (0..n)
            .map(|_| {
                s = s
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((s >> 33) as f64 / (1u64 << 31) as f64 - 0.5) as f32
            })
            .collect()
    }

    /// Two base tracks sharing a non-repeating score but with their own
    /// mix on top; a dub built on the second matches it best.
    #[test]
    fn a_dub_matches_the_track_it_was_built_on_best() {
        let rate = 8000usize;
        let n = rate * 180;
        let score: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / rate as f32;
                // A new note every 0.4 s from a pseudo-random sequence.
                let k = (t / 0.4).floor() as u64;
                let h = k.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 54;
                let f = 150.0 + h as f32 * 2.5;
                0.3 * (2.0 * std::f32::consts::PI * f * t).sin()
            })
            .collect();
        let (ma, mb, own) = (noise(n, 2), noise(n, 3), noise(n, 4));
        let a: Vec<f32> = (0..n).map(|i| score[i] + 0.4 * ma[i]).collect();
        let b: Vec<f32> = (0..n).map(|i| score[i] + 0.4 * mb[i]).collect();
        let dub: Vec<f32> = (0..n).map(|i| b[i] + 0.5 * own[i]).collect();
        let c: [&[f32]; 2] = [&a, &b];
        let r = check_references(&dub, &c, 0, rate as u32, &RefCheckParams::default()).unwrap();
        assert_eq!((r.best, r.clear), (1, true), "{r:?}");
        assert!(r.psr[1] > r.psr[0] * 1.5, "{r:?}");
    }

    #[test]
    fn a_small_lead_is_not_clear() {
        let p = RefCheckParams::default();
        assert_eq!(decide(&[64.0, 72.0], &p), (1, true));
        assert_eq!(decide(&[65.3, 66.5], &p), (1, false));
        assert_eq!(decide(&[70.0], &p), (0, true));
    }
}
