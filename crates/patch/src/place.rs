//! Quiet-point placement of fill boundaries:
//! each boundary between a ref item and a Dub item may move within
//! ±150 ms, on the frame grid, to the dub's local energy minimum.

use edl::{EdlItem, EdlOp, Samples};
use serde::{Deserialize, Serialize};

use crate::model::OutputModel;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaceParams {
    pub max_move_ms: f64,
    /// Energy window half-width beyond the crossfade, ms.
    pub guard_ms: f64,
    /// A candidate must be this much quieter than the current position
    /// to move (dB).
    pub min_gain_db: f64,
}

impl Default for PlaceParams {
    fn default() -> Self {
        Self {
            max_move_ms: 150.0,
            guard_ms: 5.0,
            min_gain_db: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub boundary: usize,
    pub from: Samples,
    pub to: Samples,
    pub energy_from_db: f64,
    pub energy_to_db: f64,
}

/// Proposes `MoveBoundary` ops (apply in order). Only ref↔Dub boundaries
/// move; Dub items never move before dub sample 0.
pub fn place_fill_boundaries(model: &OutputModel<'_>, p: &PlaceParams) -> Vec<(EdlOp, Placement)> {
    let edl = model.edl;
    let n = edl.frame_samples.max(1) as Samples;
    let r = edl.rate as f64;
    let max_move = ((p.max_move_ms / 1000.0 * r) as Samples / n) * n;
    let mut out = Vec::new();
    for b in 1..edl.items.len() {
        let (l, rt) = (&edl.items[b - 1], &edl.items[b]);
        let dub_side = match (l, rt) {
            (EdlItem::Dub { .. }, x) if x.is_ref() => b - 1,
            (x, EdlItem::Dub { .. }) if x.is_ref() => b,
            _ => continue,
        };
        let dub = &edl.items[dub_side];
        let pos = rt.out_start();
        let x = model.fade_at_start(b);
        let half = x / 2 + (p.guard_ms / 1000.0 * r) as Samples;
        // Only where the dub has decoded PCM (zero padding is not "quiet").
        // Dub positions are on the EDL grid; the PCM may be at its native
        // rate (speed items).
        let first = model.dub.lead() as f64;
        let last = (model.dub.lead() + model.dub.frames()) as f64;
        let rn = model.dub.rate() as f64;
        let native = |c: Samples| dub.dub_pos(c).unwrap_or(0.0) * rn / r;
        let has_pcm = |c: Samples| native(c - half) >= first && native(c + half) <= last;
        // The dub side's content over the whole search window, read once
        // (any speed mapping).
        let w0 = pos - max_move - half;
        let wn = (2 * (max_move + half)).max(1) as usize + 1;
        let window = model.content(dub_side, w0, wn);
        let ch = model.channels();
        let energy = |c: Samples| -> f64 {
            let a = (c - half - w0).max(0) as usize * ch;
            let len = (2 * half).max(1) as usize * ch;
            let w = &window[a.min(window.len())..(a + len).min(window.len())];
            let e = w.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / w.len().max(1) as f64;
            10.0 * (e + 1e-12).log10()
        };
        let e0 = energy(pos);
        let mut best = (pos, e0);
        let mut c = pos - max_move;
        while c <= pos + max_move {
            // Both neighbours keep at least one frame; the dub stays ≥ 0.
            let ok = has_pcm(c)
                && c - l.out_start() >= n
                && rt.out_end() - c >= n
                && (dub_side != b || dub.dub_pos(c).is_some_and(|d| d >= 0.0))
                && (dub_side != b - 1 || l.dub_pos(l.out_start()).is_some_and(|d| d >= 0.0));
            if ok {
                let e = energy(c);
                if e < best.1 - 1e-9
                    || (e - best.1).abs() < 1e-9 && (c - pos).abs() < (best.0 - pos).abs()
                {
                    best = (c, e);
                }
            }
            c += n;
        }
        if best.0 != pos && best.1 <= e0 - p.min_gain_db {
            out.push((
                EdlOp::MoveBoundary {
                    boundary: b,
                    delta: best.0 - pos,
                },
                Placement {
                    boundary: b,
                    from: pos,
                    to: best.0,
                    energy_from_db: e0,
                    energy_to_db: best.1,
                },
            ));
        }
    }
    out
}

/// Quiet-point placement of **speed joins**: a boundary between two
/// Dub items on different mappings (a resampled segment next to another
/// speed, or a cut) moves within ±`max_move_ms` (default 50 ms, so a
/// seamless switch plays the "wrong" line for at most |Δspeed|·50 ms) to
/// where both sides are quietest. Both neighbours keep their mapping, so
/// the short equal-power crossfade lands on a quiet point.
pub fn place_speed_joins(
    model: &OutputModel<'_>,
    max_move_ms: f64,
    p: &PlaceParams,
) -> Vec<(EdlOp, Placement)> {
    let edl = model.edl;
    let n = edl.frame_samples.max(1) as Samples;
    let r = edl.rate as f64;
    // Coarser steps at sample precision keep the search cheap; 0.25 ms.
    let step = n.max((r / 4000.0) as Samples);
    let max_move = ((max_move_ms / 1000.0 * r) as Samples / step) * step;
    let ch = model.channels();
    let mut out = Vec::new();
    for b in 1..edl.items.len() {
        let (l, rt) = (&edl.items[b - 1], &edl.items[b]);
        if !matches!((l, rt), (EdlItem::Dub { .. }, EdlItem::Dub { .. }))
            || (l.speed().is_none() && rt.speed().is_none())
        {
            continue;
        }
        let pos = rt.out_start();
        let x = model.fade_at_start(b);
        let half = x / 2 + (p.guard_ms / 1000.0 * r) as Samples;
        let w0 = pos - max_move - half;
        let wn = (2 * (max_move + half)).max(1) as usize + 1;
        let wl = model.content(b - 1, w0, wn);
        let wr = model.content(b, w0, wn);
        let energy = |c: Samples| -> f64 {
            let a = (c - half - w0).max(0) as usize * ch;
            let len = (2 * half).max(1) as usize * ch;
            let e: f64 = [&wl, &wr]
                .iter()
                .map(|w| {
                    let s = &w[a.min(w.len())..(a + len).min(w.len())];
                    s.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / s.len().max(1) as f64
                })
                .sum();
            10.0 * (e + 1e-12).log10()
        };
        let e0 = energy(pos);
        let mut best = (pos, e0);
        let mut c = pos - max_move;
        while c <= pos + max_move {
            let ok = c - l.out_start() >= n.max(x)
                && rt.out_end() - c >= n.max(x)
                && rt.dub_pos(c).is_some_and(|d| d >= 0.0);
            if ok {
                let e = energy(c);
                if e < best.1 - 1e-9
                    || (e - best.1).abs() < 1e-9 && (c - pos).abs() < (best.0 - pos).abs()
                {
                    best = (c, e);
                }
            }
            c += step;
        }
        if best.0 != pos && best.1 <= e0 - p.min_gain_db {
            out.push((
                EdlOp::MoveBoundary {
                    boundary: b,
                    delta: best.0 - pos,
                },
                Placement {
                    boundary: b,
                    from: pos,
                    to: best.0,
                    energy_from_db: e0,
                    energy_to_db: best.1,
                },
            ));
        }
    }
    out
}
