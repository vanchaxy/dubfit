//! Stage B: fine anchors by GCC-PHAT around the coarse offsets.

use rayon::prelude::*;

use crate::fingerprint::CoarseWindow;
use crate::gcc::{FftCache, PhatOptions, measure_in_window};
use crate::params::SyncParams;

/// An anchor in analysis time (decoded-PCM seconds; the dub side in the
/// speed-scaled domain).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RawAnchor {
    /// Chunk start in the (scaled) dub.
    pub u: f64,
    /// Matched start in the reference.
    pub r: f64,
    pub psr: f64,
    pub beta: f64,
    /// The coarse window that proposed the winning offset matched.
    pub coarse_strong: bool,
}

impl RawAnchor {
    pub fn offset(&self) -> f64 {
        self.r - self.u
    }
}

/// Offsets to try for a chunk centred at `c` (dub seconds): the windows
/// covering it, then the nearest matched windows on each side. Each comes
/// with whether its window matched.
fn candidates(coarse: &[CoarseWindow], c: f64, radius: f64) -> Vec<(f64, bool)> {
    let mut out: Vec<(f64, bool)> = Vec::new();
    let push = |o: f64, strong: bool, out: &mut Vec<(f64, bool)>| {
        if let Some(e) = out.iter_mut().find(|e| (e.0 - o).abs() < radius * 0.5) {
            e.1 |= strong;
        } else {
            out.push((o, strong));
        }
    };
    let mut covering: Vec<&CoarseWindow> = coarse
        .iter()
        .filter(|w| c >= w.dub_start && c < w.dub_end)
        .collect();
    covering.sort_by(|a, b| a.bit_error.total_cmp(&b.bit_error));
    for w in &covering {
        push(w.offset, w.matched, &mut out);
    }
    let left = coarse.iter().rev().find(|w| w.matched && w.dub_end <= c);
    let right = coarse.iter().find(|w| w.matched && w.dub_start > c);
    for w in [left, right].into_iter().flatten() {
        push(w.offset, true, &mut out);
    }
    out.truncate(4);
    out
}

/// Runs Stage B over the whole dub. `rate` is the analysis rate of both
/// signals; `dub` is already speed-scaled.
pub fn fine_anchors(
    reference: &[f32],
    dub: &[f32],
    rate: u32,
    coarse: &[CoarseWindow],
    p: &SyncParams,
) -> Vec<RawAnchor> {
    let sr = rate as f64;
    let n_chunk = (p.chunk_secs * sr).round() as usize;
    let hop = (p.hop_secs * sr).round() as usize;
    let pad = (p.search_secs * sr).round() as usize;
    if dub.len() < n_chunk || hop == 0 {
        return vec![];
    }
    let mut starts: Vec<usize> = (0..=dub.len() - n_chunk).step_by(hop).collect();
    if let Some(&l) = starts.last()
        && l + n_chunk < dub.len()
    {
        starts.push(dub.len() - n_chunk);
    }
    let fft = FftCache::default();
    let band = p.band_hz.map(|(lo, hi)| (lo, hi, sr));
    let opts = |beta| PhatOptions {
        beta,
        band,
        ..Default::default()
    };
    starts
        .par_iter()
        .filter_map(|&s0| {
            let u = s0 as f64 / sr;
            let chunk = &dub[s0..s0 + n_chunk];
            // Silent chunks carry no timing information.
            if crate::signal::rms(chunk) < 1e-4 {
                return None;
            }
            let mut best: Option<RawAnchor> = None;
            for (o, strong) in candidates(coarse, u + 0.5 * p.chunk_secs, p.search_secs) {
                let expected = ((u + o) * sr).round() as i64;
                let mut betas = vec![p.beta];
                let mut tried = 0;
                while tried < betas.len() {
                    let beta = betas[tried];
                    tried += 1;
                    let Some(m) =
                        measure_in_window(&fft, chunk, reference, expected, pad, &opts(beta))
                    else {
                        continue;
                    };
                    let a = RawAnchor {
                        u,
                        r: (expected as f64 + m.pos) / sr,
                        psr: m.psr,
                        beta,
                        coarse_strong: strong,
                    };
                    if best.is_none_or(|b| a.psr > b.psr) {
                        best = Some(a);
                    }
                    if m.psr < p.strong_psr && strong && betas.len() == 1 && p.retry_beta != p.beta
                    {
                        betas.push(p.retry_beta);
                    }
                }
            }
            best
        })
        .collect()
}
