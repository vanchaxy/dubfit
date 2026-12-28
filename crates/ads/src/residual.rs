//! Detector 4: Ukrainian voice where the original has no speech.
//!
//! Inside a matched region a voice-over dub is `dub ≈ g·ref + voice`: the
//! original mix (ducked, maybe EQ'd) plus the Ukrainian voices. The
//! residual `r = dub − g·ref` isolates the voices. It is computed in the
//! STFT domain, which tolerates the sub-frame residual misalignment of a
//! frame-snapped EDL:
//!
//! 1. **Bed gain per band.** For each 1/3-octave band and each 0.5 s block,
//!    g² is a low quantile (20 %) of the power ratio |D|²/|R|² over ±2 s
//!    (cells where the reference has signal). Voices only add energy, so
//!    the low quantile follows the bed level, including ducking at block
//!    resolution.
//! 2. **Power subtraction** with a little over-subtraction:
//!    `E = max(|D|² − α·g²·|R|², 0)`.
//! 3. **Voice activity** per frame: the share of the dub's speech-band
//!    energy (300–3400 Hz) that the bed does not explain, plus an absolute
//!    level floor; median-smoothed, gaps < 0.5 s bridged, spans ≥ 1 s.
//! 4. **Residual audio** for whisper: the dub spectrum masked by
//!    √(E/|D|²) per band (dub phase), overlap-added (√Hann windows).
//!
//! Spans are then split against the reference's speech timeline (whisper
//! VAD of the original language): voice where the reference is silent is a
//! promo/credit candidate; voice over reference speech is normal
//! translated dialogue.

use std::sync::Arc;

use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use serde::{Deserialize, Serialize};

use crate::{Span, merge_spans, overlap_secs};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResidualParams {
    /// STFT frame length in seconds (power of two samples at the rate).
    pub frame_secs: f64,
    /// Bed-gain block and half-window, seconds.
    pub block_secs: f64,
    pub window_secs: f64,
    /// Quantile of |D|²/|R|² taken as the bed gain².
    pub quantile: f64,
    /// Over-subtraction factor α (power).
    pub over_subtract: f64,
    /// Minimum share of unexplained speech-band energy for a voice frame.
    pub min_share: f64,
    /// Minimum residual speech-band level (dBFS) for a voice frame.
    pub min_level_db: f64,
    /// Median smoothing (frames), gap bridging and minimum span, seconds.
    pub median_frames: usize,
    pub bridge_secs: f64,
    pub min_span_secs: f64,
    /// Margin added around reference speech (voice-over lags and leads
    /// the original line).
    pub ref_margin_secs: f64,
    /// Minimum voice outside (margined) reference speech for a candidate.
    pub min_outside_secs: f64,
}

impl Default for ResidualParams {
    fn default() -> Self {
        Self {
            frame_secs: 0.064,
            block_secs: 0.5,
            window_secs: 2.0,
            quantile: 0.2,
            over_subtract: 1.5,
            min_share: 0.45,
            min_level_db: -54.0,
            median_frames: 7,
            bridge_secs: 0.5,
            min_span_secs: 1.0,
            ref_margin_secs: 0.8,
            min_outside_secs: 1.5,
        }
    }
}

/// One stretch of residual voice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceSpan {
    /// Output-timeline seconds.
    pub start: f64,
    pub end: f64,
    /// Mean unexplained share of speech-band energy.
    pub share: f64,
    /// Mean residual speech-band level, dBFS.
    pub level_db: f64,
    /// Seconds overlapping (margined) reference speech.
    pub ref_speech_secs: f64,
    /// The candidate part: voice outside reference speech, merged.
    pub outside: Vec<Span>,
}

impl VoiceSpan {
    pub fn outside_secs(&self) -> f64 {
        self.outside.iter().map(|s| s.1 - s.0).sum()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResidualReport {
    pub rate: u32,
    /// Output time of sample 0 of the analysed slice.
    pub t0: f64,
    /// Every residual voice span.
    pub spans: Vec<VoiceSpan>,
    /// Frames analysed and frames with voice.
    pub frames: usize,
    pub voice_frames: usize,
    /// Median bed gain over the slice (dB, speech bands).
    pub median_bed_gain_db: f64,
    /// The residual audio (same length as the input), for whisper.
    #[serde(skip)]
    pub residual: Vec<f32>,
}

impl ResidualReport {
    /// Spans with at least `min_outside` seconds of voice outside the
    /// reference's speech.
    pub fn candidates(&self, min_outside: f64) -> impl Iterator<Item = &VoiceSpan> {
        self.spans
            .iter()
            .filter(move |s| s.outside_secs() >= min_outside)
    }
}

struct Bands {
    /// (lo bin, hi bin exclusive) per band.
    edges: Vec<(usize, usize)>,
    /// Bands inside 300–3400 Hz.
    speech: Vec<bool>,
}

fn bands(n: usize, rate: u32) -> Bands {
    let bin = rate as f64 / n as f64;
    let top = (rate as f64 / 2.0 * 0.95).min(7600.0);
    let mut edges = Vec::new();
    let mut speech = Vec::new();
    let mut k = -10.0f64; // 1000·2^(k/3): from 100 Hz
    loop {
        let fc = 1000.0 * 2f64.powf(k / 3.0);
        k += 1.0;
        if fc * 2f64.powf(1.0 / 6.0) > top {
            break;
        }
        let lo = (fc * 2f64.powf(-1.0 / 6.0) / bin).ceil() as usize;
        let hi = (fc * 2f64.powf(1.0 / 6.0) / bin).floor() as usize + 1;
        if hi > lo {
            edges.push((lo.max(1), hi));
            speech.push((300.0..=3400.0).contains(&fc));
        }
    }
    Bands { edges, speech }
}

fn quantile(v: &mut [f64], q: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    let k = ((v.len() - 1) as f64 * q).round() as usize;
    let (_, x, _) = v.select_nth_unstable_by(k, |a, b| a.total_cmp(b));
    *x
}

/// Analyses one matched slice. `dub` and `refr` are mono at `rate`,
/// aligned (sample k of both = output time `t0 + k/rate`). `ref_speech` is
/// the reference's speech timeline in output seconds.
pub fn residual_voice(
    dub: &[f32],
    refr: &[f32],
    rate: u32,
    t0: f64,
    ref_speech: &[Span],
    p: &ResidualParams,
) -> ResidualReport {
    let len = dub.len().min(refr.len());
    let n = ((p.frame_secs * rate as f64).round() as usize)
        .next_power_of_two()
        .max(64);
    let hop = n / 4;
    let mut report = ResidualReport {
        rate,
        t0,
        spans: vec![],
        frames: 0,
        voice_frames: 0,
        median_bed_gain_db: f64::NAN,
        residual: vec![0.0; dub.len()],
    };
    if len < n * 4 {
        return report;
    }
    let b = bands(n, rate);
    let nb = b.edges.len();
    let mut planner = RealFftPlanner::<f32>::new();
    let fwd: Arc<dyn RealToComplex<f32>> = planner.plan_fft_forward(n);
    let inv: Arc<dyn ComplexToReal<f32>> = planner.plan_fft_inverse(n);
    // √Hann: analysis × synthesis = Hann, which sums to 2 at 75 % overlap.
    let win: Vec<f32> = (0..n)
        .map(|i| {
            (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos()).sqrt() as f32
        })
        .collect();
    let frames = (len - n) / hop + 1;
    report.frames = frames;
    let mut dpow = vec![0f64; frames * nb];
    let mut rpow = vec![0f64; frames * nb];
    let mut dspec = Vec::with_capacity(frames);
    let mut buf = fwd.make_input_vec();
    let mut spec = fwd.make_output_vec();
    let norm = 1.0 / (n as f64 * n as f64);
    for f in 0..frames {
        let s = f * hop;
        for ((b, &x), w) in buf.iter_mut().zip(&refr[s..s + n]).zip(&win) {
            *b = x * w;
        }
        let _ = fwd.process(&mut buf, &mut spec);
        for (k, &(lo, hi)) in b.edges.iter().enumerate() {
            rpow[f * nb + k] = spec[lo..hi.min(spec.len())]
                .iter()
                .map(|c| c.norm_sqr() as f64)
                .sum::<f64>()
                * norm;
        }
        for ((b, &x), w) in buf.iter_mut().zip(&dub[s..s + n]).zip(&win) {
            *b = x * w;
        }
        let _ = fwd.process(&mut buf, &mut spec);
        for (k, &(lo, hi)) in b.edges.iter().enumerate() {
            dpow[f * nb + k] = spec[lo..hi.min(spec.len())]
                .iter()
                .map(|c| c.norm_sqr() as f64)
                .sum::<f64>()
                * norm;
        }
        dspec.push(spec.clone());
    }
    // 1. Bed gain² per band and block.
    let bf = ((p.block_secs * rate as f64) / hop as f64).round().max(1.0) as usize;
    let wf = ((p.window_secs * rate as f64) / hop as f64)
        .round()
        .max(1.0) as usize;
    let nblocks = frames.div_ceil(bf);
    let floor = 1e-9; // ≈ −90 dBFS band power
    let mut g2 = vec![f64::NAN; nblocks * nb];
    let mut tmp = Vec::new();
    for blk in 0..nblocks {
        let c = blk * bf + bf / 2;
        let (a, z) = (c.saturating_sub(wf), (c + wf + 1).min(frames));
        for k in 0..nb {
            tmp.clear();
            for f in a..z {
                let (d, r) = (dpow[f * nb + k], rpow[f * nb + k]);
                if r > floor && d > 0.0 {
                    tmp.push(d / r);
                }
            }
            if tmp.len() >= (z - a) / 4 {
                g2[blk * nb + k] = quantile(&mut tmp, p.quantile);
            }
        }
    }
    // Blocks without a reference fall back to the band's median gain.
    let mut gains_db = Vec::new();
    for k in 0..nb {
        let mut v: Vec<f64> = (0..nblocks)
            .map(|blk| g2[blk * nb + k])
            .filter(|x| x.is_finite())
            .collect();
        let med = if v.is_empty() {
            0.0
        } else {
            quantile(&mut v, 0.5)
        };
        if b.speech[k] && med > 0.0 {
            gains_db.push(10.0 * med.log10());
        }
        for blk in 0..nblocks {
            if !g2[blk * nb + k].is_finite() {
                g2[blk * nb + k] = med;
            }
        }
    }
    if !gains_db.is_empty() {
        report.median_bed_gain_db = quantile(&mut gains_db, 0.5);
    }
    // 2. Power subtraction; 3. voice activity per frame.
    let mut share = vec![0f64; frames];
    let mut level = vec![-200f64; frames];
    let mut mask = vec![0f32; frames * nb];
    for f in 0..frames {
        let blk = f / bf;
        let (mut es, mut ds) = (0.0, 0.0);
        for k in 0..nb {
            let d = dpow[f * nb + k];
            let e = (d - p.over_subtract * g2[blk * nb + k] * rpow[f * nb + k]).max(0.0);
            if d > 0.0 {
                mask[f * nb + k] = (e / d).sqrt() as f32;
            }
            if b.speech[k] {
                es += e;
                ds += d;
            }
        }
        share[f] = if ds > 0.0 { es / ds } else { 0.0 };
        level[f] = 10.0 * (es + 1e-20).log10();
    }
    let raw: Vec<bool> = (0..frames)
        .map(|f| share[f] >= p.min_share && level[f] >= p.min_level_db)
        .collect();
    // Median smoothing.
    let h = p.median_frames / 2;
    let smooth: Vec<bool> = (0..frames)
        .map(|f| {
            let (a, z) = (f.saturating_sub(h), (f + h + 1).min(frames));
            let on = raw[a..z].iter().filter(|x| **x).count();
            on * 2 > z - a
        })
        .collect();
    report.voice_frames = smooth.iter().filter(|x| **x).count();
    let ft = |f: usize| t0 + (f * hop + n / 2) as f64 / rate as f64;
    let mut runs = Vec::new();
    let mut start = None;
    for (f, &v) in smooth.iter().enumerate() {
        match (v, start) {
            (true, None) => start = Some(f),
            (false, Some(s)) => {
                runs.push((ft(s) - hop as f64 / rate as f64 / 2.0, ft(f)));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        runs.push((ft(s), ft(frames)));
    }
    let runs = merge_spans(runs, p.bridge_secs);
    let speech: Vec<Span> = merge_spans(
        ref_speech
            .iter()
            .map(|&(a, b)| (a - p.ref_margin_secs, b + p.ref_margin_secs))
            .collect(),
        0.0,
    );
    let fidx = |t: f64| (((t - t0) * rate as f64 - (n / 2) as f64) / hop as f64).max(0.0) as usize;
    for (a, z) in runs {
        if z - a < p.min_span_secs {
            continue;
        }
        let (fa, fz) = (fidx(a).min(frames - 1), fidx(z).min(frames));
        let cnt = (fz.saturating_sub(fa)).max(1) as f64;
        let msh = (fa..fz.max(fa + 1))
            .map(|f| share[f.min(frames - 1)])
            .sum::<f64>()
            / cnt;
        let mlv = (fa..fz.max(fa + 1))
            .map(|f| level[f.min(frames - 1)])
            .sum::<f64>()
            / cnt;
        // The candidate part: [a, z) minus the margined reference speech.
        let mut outside = vec![(a, z)];
        for &(sa, sz) in &speech {
            outside = outside
                .into_iter()
                .flat_map(|(x, y)| {
                    let mut v = Vec::new();
                    if sz <= x || sa >= y {
                        v.push((x, y));
                    } else {
                        if sa > x {
                            v.push((x, sa));
                        }
                        if sz < y {
                            v.push((sz, y));
                        }
                    }
                    v
                })
                .collect();
        }
        outside.retain(|s| s.1 - s.0 >= 0.3);
        report.spans.push(VoiceSpan {
            start: a,
            end: z,
            share: msh,
            level_db: mlv,
            ref_speech_secs: overlap_secs((a, z), &speech),
            outside,
        });
    }
    // 4. Residual audio (masked dub spectrum, overlap-add).
    let mut out = vec![0f32; len];
    let mut wsum = vec![0f32; len];
    let mut obuf = inv.make_output_vec();
    let mut bin_band = vec![usize::MAX; n / 2 + 1];
    for (k, &(lo, hi)) in b.edges.iter().enumerate() {
        for x in bin_band.iter_mut().take(hi.min(n / 2 + 1)).skip(lo) {
            *x = k;
        }
    }
    for (f, mut s) in dspec.into_iter().enumerate() {
        for (i, c) in s.iter_mut().enumerate() {
            let k = bin_band[i];
            let m = if k == usize::MAX {
                0.0
            } else {
                mask[f * nb + k]
            };
            *c *= m;
        }
        s[0].im = 0.0;
        if let Some(l) = s.last_mut() {
            l.im = 0.0;
        }
        let _ = inv.process(&mut s, &mut obuf);
        let st = f * hop;
        let frame = out[st..st + n].iter_mut().zip(&mut wsum[st..st + n]);
        for ((o, ws), (&y, &w)) in frame.zip(obuf.iter().zip(&win)) {
            *o += y * w / n as f32;
            *ws += w * w;
        }
    }
    for (o, w) in out.iter_mut().zip(&wsum) {
        if *w > 1e-3 {
            *o /= *w;
        }
    }
    report.residual[..len].copy_from_slice(&out);
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) as f32 / (1u64 << 31) as f32) - 0.5
        }
    }

    /// A crude "voice": harmonic series at 140–180 Hz with syllable
    /// modulation, band-limited by construction.
    fn voice(n: usize, rate: f32, seed: u64) -> Vec<f32> {
        let mut r = Rng(seed);
        let f0 = 140.0 + 40.0 * (r.next() + 0.5);
        (0..n)
            .map(|i| {
                let t = i as f32 / rate;
                let env = (0.5 + 0.5 * (2.0 * std::f32::consts::PI * 4.0 * t).sin()).powi(2);
                let mut s = 0.0;
                for h in 1..20 {
                    let f = f0 * h as f32 * (1.0 + 0.02 * (t * 3.0).sin());
                    if f > rate / 2.0 * 0.9 {
                        break;
                    }
                    let formant = if (300.0..3000.0).contains(&f) {
                        1.0
                    } else {
                        0.3
                    };
                    s += formant * (2.0 * std::f32::consts::PI * f * t).sin() / h as f32;
                }
                0.15 * env * s
            })
            .collect()
    }

    #[test]
    fn finds_voice_where_the_reference_is_silent() {
        let rate = 8000u32;
        let secs = 60;
        let n = rate as usize * secs;
        let mut rng = Rng(3);
        // Bed: noise plus slow tones (music-ish), at a level of ~ −25 dBFS.
        let bed: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / rate as f32;
                0.05 * rng.next()
                    + 0.03 * (2.0 * std::f32::consts::PI * 220.0 * t).sin()
                    + 0.02 * (2.0 * std::f32::consts::PI * 660.0 * t).sin()
            })
            .collect();
        // Reference = bed + a "Japanese line" 10–14 s (also in the dub).
        let line = voice(rate as usize * 4, rate as f32, 11);
        let mut refr = bed.clone();
        for (i, v) in line.iter().enumerate() {
            refr[10 * rate as usize + i] += v;
        }
        // Dub = 0.6·ref + a Ukrainian line over the dialogue (10.4–14.8 s)
        // + a promo 30–36 s where the reference has no speech.
        let mut dub: Vec<f32> = refr.iter().map(|x| 0.6 * x).collect();
        let ua = voice(rate as usize * 4 + 3200, rate as f32, 5);
        for (i, v) in ua.iter().enumerate() {
            dub[(10.4 * rate as f32) as usize + i] += v;
        }
        let promo = voice(rate as usize * 6, rate as f32, 9);
        for (i, v) in promo.iter().enumerate() {
            dub[30 * rate as usize + i] += v;
        }
        let rep = residual_voice(
            &dub,
            &refr,
            rate,
            100.0,
            &[(110.0, 114.0)],
            &ResidualParams::default(),
        );
        assert!(
            (rep.median_bed_gain_db - 20.0 * 0.6f64.log10()).abs() < 2.0,
            "{}",
            rep.median_bed_gain_db
        );
        let cands: Vec<&VoiceSpan> = rep.candidates(1.5).collect();
        assert_eq!(cands.len(), 1, "{:#?}", rep.spans);
        let c = cands[0];
        assert!(
            (c.start - 130.0).abs() < 0.3 && (c.end - 136.0).abs() < 0.3,
            "{c:?}"
        );
        // The dialogue line is found but lies over reference speech.
        assert!(
            rep.spans
                .iter()
                .any(|s| s.start < 112.0 && s.end > 112.0 && s.outside_secs() < 1.5),
            "{:#?}",
            rep.spans
        );
        // The residual carries the promo, not the bed.
        let e = |a: usize, z: usize| {
            rep.residual[a..z].iter().map(|x| x * x).sum::<f32>() / (z - a) as f32
        };
        let r = rate as usize;
        assert!(e(31 * r, 35 * r) > 30.0 * e(40 * r, 50 * r));
    }
}
