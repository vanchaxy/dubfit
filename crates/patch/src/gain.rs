//! Fill gain estimation.
//!
//! A voice-over dub is the original mix, attenuated, with voices on top.
//! The fill gain is the level at which the original bed sits inside the
//! dub. Up to 20 s of matched audio on each side of the gap are compared
//! per channel in a 2048-point STFT, in 1/3-octave bands from 60 Hz to
//! 16 kHz. Cells with a voice on top (ratio > median + 6 dB) and cells with
//! a quiet reference (< −60 dBFS) are rejected; the gain is the
//! magnitude-weighted median of the remaining ratios. Left and right
//! estimates within 1 dB give a constant gain, otherwise a ramp.

use std::sync::Arc;

use edl::{Edl, EdlItem, Gains, Samples};
use realfft::{RealFftPlanner, RealToComplex};
use serde::{Deserialize, Serialize};

use crate::model::OutputModel;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GainParams {
    pub context_secs: f64,
    pub fft: usize,
    pub hop: usize,
    pub f_lo: f64,
    pub f_hi: f64,
    pub reject_above_median_db: f64,
    pub min_ref_dbfs: f64,
    pub min_cells: usize,
    pub ramp_threshold_db: f64,
}

impl Default for GainParams {
    fn default() -> Self {
        Self {
            context_secs: 20.0,
            fft: 2048,
            hop: 1024,
            f_lo: 60.0,
            f_hi: 16_000.0,
            reject_above_median_db: 6.0,
            min_ref_dbfs: -60.0,
            min_cells: 200,
            ramp_threshold_db: 1.0,
        }
    }
}

/// One side's estimate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SideEstimate {
    /// Output range of the context used.
    pub out_start: Samples,
    pub out_end: Samples,
    /// Per channel, dB.
    pub gain_db: Vec<f32>,
    /// Cells kept / total, per channel.
    pub cells_kept: Vec<usize>,
    pub cells_total: Vec<usize>,
    /// `stft` or `rms` (fallback).
    pub method: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GainEstimate {
    pub item: usize,
    pub left: Option<SideEstimate>,
    pub right: Option<SideEstimate>,
    /// A mute's own span: the dub's bed under its promo against
    /// the base, voice cells rejected — the level both edges continue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside: Option<SideEstimate>,
    /// Suggested fades (in, out) in ms: short when the bed matches the dub
    /// on that side, longer to hide a level step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fades_ms: Option<(f32, f32)>,
    pub gains: Gains,
    pub notes: Vec<String>,
}

fn band_edges(p: &GainParams, rate: u32) -> Vec<(usize, usize)> {
    // Third-octave centres 63 Hz … 16 kHz (base-2), edges at ±1/6 octave.
    let mut out = Vec::new();
    let bin = rate as f64 / p.fft as f64;
    let mut k = -16.0f64;
    loop {
        let fc = 1000.0 * 2f64.powf(k / 3.0);
        k += 1.0;
        if fc < p.f_lo {
            continue;
        }
        if fc > p.f_hi || fc * 2f64.powf(1.0 / 6.0) > rate as f64 / 2.0 {
            break;
        }
        let lo = (fc * 2f64.powf(-1.0 / 6.0) / bin).ceil() as usize;
        let hi = (fc * 2f64.powf(1.0 / 6.0) / bin).floor() as usize;
        if hi >= lo {
            out.push((lo.max(1), hi + 1));
        }
    }
    out
}

struct Stft {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    wnorm: f64,
}

impl Stft {
    fn new(n: usize) -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        let window: Vec<f32> = (0..n)
            .map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos()) as f32)
            .collect();
        let wnorm = window.iter().map(|w| (*w as f64).powi(2)).sum::<f64>() * n as f64;
        Self {
            fft: planner.plan_fft_forward(n),
            window,
            wnorm,
        }
    }

    /// Band powers (mean-square units) of one frame. `buf` is scratch,
    /// reused between frames.
    fn bands(&self, x: &[f32], bands: &[(usize, usize)], buf: &mut Vec<f32>) -> Vec<f64> {
        buf.clear();
        buf.extend(x.iter().zip(&self.window).map(|(a, w)| a * w));
        let mut spec = self.fft.make_output_vec();
        // A frame shorter than the window leaves the spectrum at zero.
        let _ = self.fft.process(buf, &mut spec);
        bands
            .iter()
            .map(|&(lo, hi)| {
                let e: f64 = spec[lo..hi.min(spec.len())]
                    .iter()
                    .map(|c| (c.re as f64).powi(2) + (c.im as f64).powi(2))
                    .sum();
                2.0 * e / self.wnorm
            })
            .collect()
    }
}

fn weighted_median(mut v: Vec<(f64, f64)>) -> Option<f64> {
    v.retain(|(x, w)| x.is_finite() && *w > 0.0);
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total: f64 = v.iter().map(|x| x.1).sum();
    let mut acc = 0.0;
    for (x, w) in &v {
        acc += w;
        if acc >= total / 2.0 {
            return Some(*x);
        }
    }
    v.last().map(|x| x.0)
}

/// Estimates one side: dub `d` vs channel-matched reference `r`
/// (interleaved, same length and channel count).
pub fn estimate_side(
    d: &[f32],
    r: &[f32],
    channels: usize,
    rate: u32,
    p: &GainParams,
) -> (Vec<f32>, Vec<usize>, Vec<usize>, String) {
    let frames = d.len() / channels;
    let stft = Stft::new(p.fft);
    let bands = band_edges(p, rate);
    let min_pow = 10f64.powf(p.min_ref_dbfs / 10.0);
    let mut gains = Vec::with_capacity(channels);
    let mut kept = Vec::with_capacity(channels);
    let mut total = Vec::with_capacity(channels);
    let mut method = "stft".to_string();
    let mut buf = Vec::with_capacity(p.fft);
    for c in 0..channels {
        let dc: Vec<f32> = (0..frames).map(|f| d[f * channels + c]).collect();
        let rc: Vec<f32> = (0..frames).map(|f| r[f * channels + c]).collect();
        let mut cells: Vec<(f64, f64)> = Vec::new();
        let mut n_total = 0;
        let mut t = 0;
        while t + p.fft <= frames {
            let bd = stft.bands(&dc[t..t + p.fft], &bands, &mut buf);
            let br = stft.bands(&rc[t..t + p.fft], &bands, &mut buf);
            for (ed, er) in bd.iter().zip(&br) {
                n_total += 1;
                if *er < min_pow || *ed <= 0.0 {
                    continue;
                }
                cells.push((10.0 * (ed / er).log10(), er.sqrt()));
            }
            t += p.hop;
        }
        let med = {
            let mut v: Vec<f64> = cells.iter().map(|c| c.0).collect();
            let mid = v.len() / 2;
            (mid < v.len()).then(|| *v.select_nth_unstable_by(mid, f64::total_cmp).1)
        };
        let survivors: Vec<(f64, f64)> = match med {
            Some(m) => cells
                .into_iter()
                .filter(|c| c.0 <= m + p.reject_above_median_db)
                .collect(),
            None => vec![],
        };
        kept.push(survivors.len());
        total.push(n_total);
        let g = if survivors.len() >= p.min_cells {
            weighted_median(survivors)
        } else {
            None
        };
        let g = g.unwrap_or_else(|| {
            // Fallback: plain RMS ratio. TODO(gain): BS.1770 short-term
            // loudness of non-speech regions (whisper VAD).
            method = "rms".into();
            let ed: f64 = dc.iter().map(|x| (*x as f64).powi(2)).sum();
            let er: f64 = rc.iter().map(|x| (*x as f64).powi(2)).sum();
            if er > 0.0 && ed > 0.0 {
                10.0 * (ed / er).log10()
            } else {
                0.0
            }
        });
        gains.push(g as f32);
    }
    (gains, kept, total, method)
}

/// Context range on each side of item `i`: the neighbouring Dub item,
/// up to `secs` long, adjacent to the item.
fn contexts(edl: &Edl, i: usize, secs: f64) -> [Option<(usize, Samples, Samples)>; 2] {
    let n = (secs * edl.rate as f64) as Samples;
    let it = &edl.items[i];
    let left = i.checked_sub(1).and_then(|j| match &edl.items[j] {
        d @ EdlItem::Dub { .. } => {
            Some((j, (it.out_start() - n).max(d.out_start()), it.out_start()))
        }
        _ => None,
    });
    let right = edl.items.get(i + 1).and_then(|d| match d {
        EdlItem::Dub { .. } => Some((i + 1, it.out_end(), (it.out_end() + n).min(d.out_end()))),
        _ => None,
    });
    [left, right]
}

/// Estimates the gain of Fill/Mute item `i` of the model's EDL.
pub fn estimate_gain(model: &OutputModel<'_>, i: usize, p: &GainParams) -> Option<GainEstimate> {
    let edl = model.edl;
    let it = edl.items.get(i)?;
    if !it.is_ref() {
        return None;
    }
    let ch = model.channels();
    let mut sides: [Option<SideEstimate>; 2] = [None, None];
    for (k, ctx) in contexts(edl, i, p.context_secs).into_iter().enumerate() {
        let Some((j, a, b)) = ctx else { continue };
        if b - a < p.fft as Samples * 4 {
            continue;
        }
        let n = (b - a) as usize;
        let d = model.content(j, a, n);
        // The reference at the same output positions (out = ref timeline).
        let r = model.map.apply(&model.reference.read(a, n));
        let (g, kept, total, method) = estimate_side(&d, &r, ch, edl.rate, p);
        sides[k] = Some(SideEstimate {
            out_start: a,
            out_end: b,
            gain_db: g,
            cells_kept: kept,
            cells_total: total,
            method,
        });
    }
    let mut notes = Vec::new();
    // A mute replaces a promo spoken over matched content: the dub's own
    // bed is still under the promo, so its level over the span itself
    // (voice rejected) is what both edges continue.
    let mut inside = None;
    if matches!(it, EdlItem::Mute { .. })
        && let Some(j) = neighbour_dub(edl, i)
        && it.len() >= p.fft as Samples * 4
    {
        let (a, n) = (it.out_start(), it.len() as usize);
        let d = model.content(j, a, n);
        let r = model.map.apply(&model.reference.read(a, n));
        let (g, kept, total, method) = estimate_side(&d, &r, ch, edl.rate, p);
        if method == "stft" {
            inside = Some(SideEstimate {
                out_start: a,
                out_end: a + n as Samples,
                gain_db: g,
                cells_kept: kept,
                cells_total: total,
                method,
            });
        }
    }
    let gains = match (&inside, &sides[0], &sides[1]) {
        (Some(x), _, _) => {
            notes.push("the dub's bed under the promo itself".into());
            Gains::constant(x.gain_db.clone())
        }
        (None, l, r) => side_gains(l, r, ch, p, &mut notes),
    };
    // Fades: 30 ms where the bed meets the dub within 1.5 dB of its
    // context on that side, 150 ms to hide a larger step.
    let step = |s: &Option<SideEstimate>, g: &[f32]| -> f32 {
        s.as_ref().map_or(0.0, |s| {
            s.gain_db
                .iter()
                .zip(g)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max)
        })
    };
    let fade = |d: f32| if d <= 1.5 { 30.0 } else { 150.0 };
    let fades_ms = Some((
        fade(step(&sides[0], &gains.start_db)),
        fade(step(&sides[1], &gains.end_db)),
    ));
    for s in sides.iter().flatten() {
        if s.method != "stft" {
            notes.push(format!(
                "too few clean cells ({:?}); fell back to an RMS ratio",
                s.cells_kept
            ));
        }
    }
    let [left, right] = sides;
    Some(GainEstimate {
        item: i,
        left,
        right,
        inside,
        fades_ms,
        gains,
        notes,
    })
}

/// The Dub item next to item `i` whose mapping runs through it (the left
/// one, else the right one).
fn neighbour_dub(edl: &Edl, i: usize) -> Option<usize> {
    let dub = |j: usize| matches!(edl.items.get(j), Some(EdlItem::Dub { speed: None, .. }));
    match i.checked_sub(1) {
        Some(j) if dub(j) => Some(j),
        _ if dub(i + 1) => Some(i + 1),
        _ => None,
    }
}

/// Gains from the two sides' estimates: their mean when they agree, a
/// ramp when they differ.
fn side_gains(
    l: &Option<SideEstimate>,
    r: &Option<SideEstimate>,
    ch: usize,
    p: &GainParams,
    notes: &mut Vec<String>,
) -> Gains {
    match (l, r) {
        (Some(l), Some(r)) => {
            let diff = l
                .gain_db
                .iter()
                .zip(&r.gain_db)
                .map(|(a, b)| (a - b).abs() as f64)
                .fold(0.0, f64::max);
            if diff < p.ramp_threshold_db {
                Gains::constant(
                    l.gain_db
                        .iter()
                        .zip(&r.gain_db)
                        .map(|(a, b)| (a + b) / 2.0)
                        .collect(),
                )
            } else {
                notes.push(format!("left/right differ by {diff:.1} dB: ramp"));
                Gains {
                    start_db: l.gain_db.clone(),
                    end_db: r.gain_db.clone(),
                }
            }
        }
        (Some(s), None) | (None, Some(s)) => Gains::constant(s.gain_db.clone()),
        (None, None) => {
            notes.push("no matched context on either side: unity gain".into());
            Gains::unity(ch)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_cover_60_to_16k() {
        let b = band_edges(&GainParams::default(), 48_000);
        assert!(b.len() >= 20 && b.len() <= 26, "{}", b.len());
        assert!(b.windows(2).all(|w| w[0].1 <= w[1].0 + 1));
    }

    #[test]
    fn recovers_bed_gain_under_voice() {
        // Bed: broadband noise; dub = 0.4·bed + "voice" bursts in mid bands.
        let rate = 48_000;
        let n = rate as usize * 10;
        let mut seed = 12345u64;
        let mut rnd = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 33) as f64 / (1u64 << 31) as f64 - 0.5) as f32
        };
        let bed: Vec<f32> = (0..n * 2).map(|_| rnd() * 0.3).collect();
        let mut dub: Vec<f32> = bed.iter().map(|x| x * 0.4).collect();
        for f in 0..n {
            let t = f as f64 / rate as f64;
            if (t % 2.0) < 1.0 {
                let v = 0.5 * (2.0 * std::f64::consts::PI * 700.0 * t).sin() as f32;
                dub[f * 2] += v;
                dub[f * 2 + 1] += v;
            }
        }
        let (g, kept, total, method) = estimate_side(&dub, &bed, 2, rate, &GainParams::default());
        let want = 20.0 * 0.4f32.log10();
        assert_eq!(method, "stft");
        for x in &g {
            assert!((x - want).abs() < 0.5, "{x} vs {want}");
        }
        assert!(kept[0] < total[0]);
    }

    /// A mute takes the dub's own bed level under its promo (the
    /// span itself), not its context's: the dub's mix is 6 dB quieter
    /// there than before it (an ending song mixed lower) and both edges
    /// stay continuous.
    #[test]
    fn a_mute_matches_the_dub_bed_under_the_promo() {
        use crate::source::VecPcm;
        use edl::Edl;
        let rate = 48_000u32;
        let n = rate as usize * 30;
        let mut seed = 777u64;
        let mut rnd = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 33) as f64 / (1u64 << 31) as f64 - 0.5) as f32
        };
        let bed: Vec<f32> = (0..n).map(|_| rnd() * 0.3).collect();
        // Dub: 0.5·bed for 0–10 s, 0.25·bed from 10 s (−12 dB), a promo
        // voice 12–20 s.
        let dub: Vec<f32> = (0..n)
            .map(|f| {
                let t = f as f64 / rate as f64;
                let g = if t < 10.0 { 0.5 } else { 0.25 };
                let v = if (12.0..20.0).contains(&t) {
                    0.4 * (2.0 * std::f64::consts::PI * 700.0 * t).sin() as f32
                } else {
                    0.0
                };
                bed[f] * g + v
            })
            .collect();
        let mut e = Edl::new(rate, 1024, 1);
        let s = |t: f64| (t * rate as f64) as Samples;
        e.items.push_back(EdlItem::Dub {
            out_start: 0,
            dub_start: 0,
            len: s(12.0),
            speed: None,
        });
        e.items.push_back(EdlItem::Mute {
            out_start: s(12.0),
            ref_start: s(12.0),
            len: s(8.0),
            gain: Gains::unity(1),
            xfade_in_ms: 20.0,
            xfade_out_ms: 20.0,
            reason: String::new(),
        });
        e.items.push_back(EdlItem::Dub {
            out_start: s(20.0),
            dub_start: s(20.0),
            len: s(10.0),
            speed: None,
        });
        let d = VecPcm {
            channels: 1,
            rate,
            lead: 0,
            data: dub,
        };
        let r = VecPcm {
            channels: 1,
            rate,
            lead: 0,
            data: bed,
        };
        let m = OutputModel::new(&e, &d, &r).unwrap();
        let g = estimate_gain(&m, 1, &GainParams::default()).unwrap();
        let want = 20.0 * 0.25f32.log10();
        assert!(g.inside.is_some(), "{:?}", g.notes);
        for x in g.gains.start_db.iter().chain(&g.gains.end_db) {
            assert!((x - want).abs() < 0.7, "{x} vs {want}: {:?}", g.notes);
        }
        // The left context (half 0.5·bed, half 0.25·bed) is off by more
        // than 1.5 dB: a longer fade in; the right matches: a short one.
        let (fi, fo) = g.fades_ms.unwrap();
        assert_eq!((fi, fo), (150.0, 30.0), "{:?} {:?}", g.left, g.right);
    }
}
