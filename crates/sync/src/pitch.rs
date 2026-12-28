//! Pitch measurement (QC "Pitch (retime)" and the per-segment pitch class
//! of variable-speed dubs).
//!
//! The retimed dub and the reference share the original bed (music and
//! effects) in matched passages. Each 16384-point frame of both is mapped
//! onto a log-frequency (chroma-resolution, 5-cent) axis between 100 Hz and
//! 4 kHz, log-compressed and whitened along frequency (a ±1 semitone moving
//! average is removed). The per-frame cross-correlation over ±1.5
//! semitones, summed over frames, peaks at the pitch offset of the dub
//! relative to the reference. Unlike folded 12-bin chroma, the unfolded
//! axis has no octave/fifth aliasing. Voices on top are uncorrelated
//! between dub and reference and only lower the peak.
//!
//! A residual offset of ≥ 0.3 semitone after retime means the source was
//! already pitch-corrected (utp 637); the app reports it and asks, never
//! fixes it.

use std::sync::Arc;

use realfft::{RealFftPlanner, RealToComplex};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PitchParams {
    pub fft: usize,
    pub hop: usize,
    pub fmin: f64,
    pub fmax: f64,
    pub cents_step: f64,
    pub max_semitones: f64,
    /// Frames below this RMS (dBFS) in either signal are skipped.
    pub min_rms_db: f64,
    /// Cap on frames used (evenly spread).
    pub max_frames: usize,
    /// Pass threshold.
    pub tolerance_semitones: f64,
}

impl Default for PitchParams {
    fn default() -> Self {
        Self {
            fft: 16384,
            hop: 8192,
            fmin: 100.0,
            fmax: 4000.0,
            cents_step: 5.0,
            max_semitones: 1.5,
            min_rms_db: -45.0,
            max_frames: 2400,
            tolerance_semitones: 0.3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PitchResult {
    /// Dub pitch relative to the reference, semitones (+ = dub higher).
    pub offset_semitones: f64,
    /// Peak correlation (normalised, 0–1).
    pub peak: f64,
    /// Peak over the median of the correlation curve.
    pub contrast: f64,
    pub frames_used: usize,
    pub pass: bool,
    pub message: String,
}

struct Analyzer {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    /// Log-axis bin positions in FFT-bin units.
    pos: Vec<f64>,
    smooth: usize,
}

impl Analyzer {
    fn new(p: &PitchParams, rate: u32) -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(p.fft);
        let window = (0..p.fft)
            .map(|i| {
                (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / p.fft as f64).cos()) as f32
            })
            .collect();
        let n = (1200.0 * (p.fmax / p.fmin).log2() / p.cents_step) as usize;
        let df = rate as f64 / p.fft as f64;
        let pos = (0..n)
            .map(|c| p.fmin * 2f64.powf(c as f64 * p.cents_step / 1200.0) / df)
            .collect();
        Self {
            fft,
            window,
            pos,
            smooth: (100.0 / p.cents_step) as usize,
        }
    }

    /// Whitened log-frequency profile of one mono frame.
    fn profile(&self, x: &[f32]) -> Vec<f64> {
        let mut buf: Vec<f32> = x.iter().zip(&self.window).map(|(a, w)| a * w).collect();
        let mut spec = self.fft.make_output_vec();
        self.fft
            .process(&mut buf, &mut spec)
            .expect("fft sizes match");
        let mag: Vec<f64> = spec.iter().map(|c| c.norm() as f64).collect();
        let l: Vec<f64> = self
            .pos
            .iter()
            .map(|&b| {
                let i = b.floor() as usize;
                let f = b - i as f64;
                let a = mag.get(i).copied().unwrap_or(0.0);
                let c = mag.get(i + 1).copied().unwrap_or(0.0);
                (1.0 + 100.0 * (a + (c - a) * f)).ln()
            })
            .collect();
        // Remove the ±1 semitone moving average (spectral envelope).
        let w = self.smooth;
        let mut pre = vec![0.0; l.len() + 1];
        for (i, v) in l.iter().enumerate() {
            pre[i + 1] = pre[i] + v;
        }
        (0..l.len())
            .map(|i| {
                let a = i.saturating_sub(w);
                let b = (i + w + 1).min(l.len());
                l[i] - (pre[b] - pre[a]) / (b - a) as f64
            })
            .collect()
    }
}

/// Which way the dub's pitch went over a stretch:
/// `measured` against `expected` = 12·log2(speed) (a plain resample) and
/// 0 (pitch preserved). Uncertain when too few frames had signal in both
/// (fewer than 8), the peak sits at the search edge, or the two answers
/// are not clearly apart (confidence < 0.25 of their distance), or neither
/// is within `tolerance` semitones. Returns the class and its confidence
/// (0–1). Shared by variable speed's segments and Check's Speed dialog.
pub fn pitch_class(
    res: &PitchResult,
    expected: f64,
    tolerance: f64,
) -> (crate::model::PitchClass, f64) {
    use crate::model::PitchClass;
    let m = res.offset_semitones;
    let edge = res.message.contains("search edge");
    if !m.is_finite() || res.frames_used < 8 || edge {
        return (PitchClass::Uncertain, 0.0);
    }
    let d_res = (m - expected).abs();
    let d_tmp = m.abs();
    let sep = expected.abs().max(1e-6);
    let conf = ((d_tmp - d_res).abs() / sep).clamp(0.0, 1.0);
    if conf < 0.25 {
        (PitchClass::Uncertain, conf)
    } else if d_res <= d_tmp && d_res < tolerance {
        (PitchClass::Resampled, conf)
    } else if d_tmp < d_res && d_tmp < tolerance {
        (PitchClass::TempoChanged, conf)
    } else {
        (PitchClass::Uncertain, conf * 0.5)
    }
}

/// Channel average of interleaved frames.
pub fn mono(x: &[f32], ch: usize) -> Vec<f32> {
    x.chunks(ch)
        .map(|f| f.iter().sum::<f32>() / ch as f32)
        .collect()
}

pub fn rms_db(x: &[f32]) -> f64 {
    let e = x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64;
    10.0 * e.max(1e-20).log10()
}

/// Pitch offset from pairs of mono frames `(dub, reference)` of `p.fft`
/// samples each, taken at matching positions of a common timeline.
/// Frames below `p.min_rms_db` in either signal are skipped.
pub fn measure<I>(frames: I, rate: u32, p: &PitchParams) -> PitchResult
where
    I: IntoIterator<Item = (Vec<f32>, Vec<f32>)>,
{
    let an = Analyzer::new(p, rate);
    let lags = (p.max_semitones * 100.0 / p.cents_step).round() as i64;
    let mut acc = vec![0.0f64; (2 * lags + 1) as usize];
    let mut used = 0usize;
    for (d, r) in frames {
        if rms_db(&d) < p.min_rms_db || rms_db(&r) < p.min_rms_db {
            continue;
        }
        let pd = an.profile(&d);
        let pr = an.profile(&r);
        let n = pd.len() as i64;
        let norm = (pd.iter().map(|v| v * v).sum::<f64>() * pr.iter().map(|v| v * v).sum::<f64>())
            .sqrt()
            .max(1e-12);
        for (k, lag) in (-lags..=lags).enumerate() {
            let mut sum = 0.0;
            for c in lags..n - lags {
                sum += pd[(c + lag) as usize] * pr[c as usize];
            }
            acc[k] += sum / norm;
        }
        used += 1;
    }
    if used == 0 {
        return PitchResult {
            offset_semitones: f64::NAN,
            peak: 0.0,
            contrast: 0.0,
            frames_used: 0,
            pass: false,
            message: "pitch check: no frame with signal in both tracks".into(),
        };
    }
    for v in &mut acc {
        *v /= used as f64;
    }
    let (k, &peak) = acc
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .expect("lags");
    let mut frac = 0.0;
    if k > 0 && k + 1 < acc.len() {
        let (a, b, c) = (acc[k - 1], acc[k], acc[k + 1]);
        let den = a - 2.0 * b + c;
        if den.abs() > 1e-12 {
            frac = (0.5 * (a - c) / den).clamp(-0.5, 0.5);
        }
    }
    let lag = (k as f64 - lags as f64 + frac) * p.cents_step;
    let mut scratch = acc.clone();
    let mid = scratch.len() / 2;
    let median = *scratch.select_nth_unstable_by(mid, f64::total_cmp).1;
    let semis = lag / 100.0;
    let contrast = peak / median.abs().max(1e-9);
    let edge = k == 0 || k + 1 == acc.len();
    let pass = !edge && semis.abs() < p.tolerance_semitones;
    let message = format!(
        "pitch offset {semis:+.3} semitone ({:+.1} cents) vs reference over {used} frames; peak {peak:.3}, contrast {contrast:.1}{}{}",
        lag,
        if edge {
            "; peak at the search edge (offset may exceed ±1.5 semitone)"
        } else {
            ""
        },
        if pass {
            String::new()
        } else {
            format!(
                "; ≥ {} semitone: the source may already be pitch-corrected (utp 637) — listen and decide",
                p.tolerance_semitones
            )
        }
    );
    PitchResult {
        offset_semitones: semis,
        peak,
        contrast,
        frames_used: used,
        pass,
        message,
    }
}

/// The spectral second opinion's parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpectralParams {
    pub fmin: f64,
    pub fmax: f64,
    /// Log-frequency rows between `fmin` and `fmax`.
    pub rows: usize,
    /// Window length in samples (2048 = 43 ms at 48 kHz).
    pub window: usize,
    /// Column hop, seconds.
    pub hop_secs: f64,
    /// The best offset is searched within ± this, per way.
    pub max_shift_secs: f64,
    /// Cells below this level (dBFS) on either side are not compared.
    pub floor_db: f64,
    /// A way wins when its difference is at least this much lower.
    pub min_margin: f64,
}

impl Default for SpectralParams {
    fn default() -> Self {
        Self {
            fmin: 100.0,
            fmax: 8000.0,
            rows: 96,
            window: 2048,
            hop_secs: 0.01,
            max_shift_secs: 0.06,
            floor_db: -50.0,
            min_margin: 0.08,
        }
    }
}

/// Which way of changing the dub's speed lines its spectrum up with the
/// base's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpectralVote {
    /// Mean squared level difference (dB², level offset removed) of the
    /// dub resampled at the ratio (the pitch moves) against the base.
    pub speed: f64,
    /// The same for the dub tempo-changed (the pitch kept).
    pub tempo: f64,
    /// `speed` or `tempo` when it is at least `min_margin` lower, else
    /// `None` ("can't tell").
    pub winner: Option<String>,
    /// How much lower the winner's difference is (0–1 of the other's).
    pub closer: f64,
    /// Columns compared (of the selection's chosen parts).
    pub columns: usize,
    /// Each way's best offset (seconds, output time).
    pub speed_shift: f64,
    pub tempo_shift: f64,
}

/// Log-frequency magnitude rows (dBFS) of one mono window.
pub struct LogSpectrum {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    pos: Vec<f64>,
    norm: f32,
}

impl LogSpectrum {
    pub fn new(rate: u32, p: &SpectralParams) -> Self {
        let n = p.window;
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(n);
        let window: Vec<f32> = (0..n)
            .map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos()) as f32)
            .collect();
        let norm = 2.0 / window.iter().sum::<f32>();
        let df = rate as f64 / n as f64;
        let pos = (0..p.rows)
            .map(|r| p.fmin * (p.fmax / p.fmin).powf((r as f64 + 0.5) / p.rows as f64) / df)
            .collect();
        Self {
            fft,
            window,
            pos,
            norm,
        }
    }

    /// The rows of one window of `window` samples (zero-padded).
    pub fn column(&self, x: &[f32]) -> Vec<f32> {
        let mut buf: Vec<f32> = self
            .window
            .iter()
            .enumerate()
            .map(|(i, w)| x.get(i).copied().unwrap_or(0.0) * w)
            .collect();
        let mut spec = self.fft.make_output_vec();
        if self.fft.process(&mut buf, &mut spec).is_err() {
            return vec![-200.0; self.pos.len()];
        }
        let mag: Vec<f32> = spec.iter().map(|c| c.norm() * self.norm).collect();
        self.pos
            .iter()
            .map(|&b| {
                let i = b.floor() as usize;
                let f = (b - i as f64) as f32;
                let a = mag.get(i).copied().unwrap_or(0.0);
                let c = mag.get(i + 1).copied().unwrap_or(0.0);
                20.0 * (a + (c - a) * f).max(1e-10).log10()
            })
            .collect()
    }
}

/// `n` samples of `x` centred on fractional index `centre`, read every
/// `step` samples with linear interpolation (zeros outside): `step` 1 is
/// the audio as it is, `1/ratio` a local resample that undoes a speed-up
/// by `ratio` (its pitch moves down with it).
pub fn window_at(x: &[f32], centre: f64, n: usize, step: f64) -> Vec<f32> {
    let at = |k: f64| {
        if k < 0.0 {
            return 0.0;
        }
        let i = k.floor() as usize;
        let f = (k - i as f64) as f32;
        let a = x.get(i).copied().unwrap_or(0.0);
        let b = x.get(i + 1).copied().unwrap_or(0.0);
        a + (b - a) * f
    };
    let half = n as f64 / 2.0;
    (0..n)
        .map(|j| at(centre + (j as f64 - half) * step))
        .collect()
}

/// The mean squared level difference of two column sets over the cells
/// where both are above `floor` dB, after removing their mean level
/// difference; `None` with fewer than 50 such cells.
fn spectral_difference<A, B>(a: &[A], b: &[B], floor: f64) -> Option<f64>
where
    A: AsRef<[f32]>,
    B: AsRef<[f32]>,
{
    let floor = floor as f32;
    let (mut n, mut sum, mut sq) = (0usize, 0f64, 0f64);
    for (ca, cb) in a.iter().zip(b) {
        for (&x, &y) in ca.as_ref().iter().zip(cb.as_ref()) {
            if x >= floor && y >= floor {
                let d = (x - y) as f64;
                n += 1;
                sum += d;
                sq += d * d;
            }
        }
    }
    (n >= 50).then(|| {
        let m = sum / n as f64;
        sq / n as f64 - m * m
    })
}

/// Renders the dub both ways at `ratio` and asks which lines its
/// spectrum up with the base's. `base_at(t)` is the base's mono window of
/// `p.window` samples centred on output second `t`; `dub_at(t, step)` the
/// dub's window centred where output second `t` falls in the dub, read
/// every `step` dub samples (1 = tempo-changed: the pitch kept; `1/ratio`
/// = resampled: the pitch moved with the speed). Columns at `times`; each
/// way gets its best offset within ±`max_shift_secs` (10 ms steps on every
/// 4th column, then 1 ms around the best on all).
pub fn spectral_vote(
    base_at: &dyn Fn(f64) -> Vec<f32>,
    dub_at: &dyn Fn(f64, f64) -> Vec<f32>,
    times: &[f64],
    ratio: f64,
    rate: u32,
    p: &SpectralParams,
) -> SpectralVote {
    let ls = LogSpectrum::new(rate, p);
    let base: Vec<Vec<f32>> = times.iter().map(|&t| ls.column(&base_at(t))).collect();
    let coarse: Vec<usize> = (0..times.len()).step_by(4).collect();
    let way = |step: f64| -> (f64, f64) {
        let diff = |o: f64, idx: &[usize]| {
            let d: Vec<Vec<f32>> = idx
                .iter()
                .map(|&i| ls.column(&dub_at(times[i] + o, step)))
                .collect();
            let b: Vec<&[f32]> = idx.iter().map(|&i| base[i].as_slice()).collect();
            spectral_difference(&d, &b, p.floor_db).unwrap_or(f64::INFINITY)
        };
        let steps = (p.max_shift_secs / 0.01).round() as i64;
        let best = (-steps..=steps)
            .map(|k| k as f64 * 0.01)
            .map(|o| (o, diff(o, &coarse)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(0.0, |x| x.0);
        let all: Vec<usize> = (0..times.len()).collect();
        (-5..=5)
            .map(|k| best + k as f64 * 0.001)
            .filter(|o| o.abs() <= p.max_shift_secs + 1e-9)
            .map(|o| (diff(o, &all), o))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap_or((f64::INFINITY, 0.0))
    };
    let (speed, speed_shift) = way(1.0 / ratio);
    let (tempo, tempo_shift) = way(1.0);
    let (lo, hi) = (speed.min(tempo), speed.max(tempo));
    let closer = if hi.is_finite() && hi > 0.0 {
        (hi - lo) / hi
    } else {
        0.0
    };
    let winner = (lo.is_finite() && closer >= p.min_margin)
        .then(|| if speed < tempo { "speed" } else { "tempo" }.to_string());
    SpectralVote {
        speed,
        tempo,
        winner,
        closer,
        columns: times.len(),
        speed_shift,
        tempo_shift,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PitchClass;

    fn res(st: f64, frames: usize) -> PitchResult {
        PitchResult {
            offset_semitones: st,
            peak: 0.5,
            contrast: 3.0,
            frames_used: frames,
            pass: true,
            message: String::new(),
        }
    }

    /// 25 → 23.976 (×1.0427): +0.725 st is a resample, ~0 is a tempo
    /// change; few frames, the middle, or far from both are uncertain.
    #[test]
    fn classes_of_a_pal_speedup() {
        let e = 12.0 * (25.0f64 / (24000.0 / 1001.0)).log2();
        assert!((e - 0.725).abs() < 0.002, "{e}");
        assert_eq!(pitch_class(&res(0.70, 40), e, 0.1).0, PitchClass::Resampled);
        assert_eq!(
            pitch_class(&res(0.02, 40), e, 0.1).0,
            PitchClass::TempoChanged
        );
        assert_eq!(pitch_class(&res(0.36, 40), e, 0.1).0, PitchClass::Uncertain);
        assert_eq!(pitch_class(&res(0.70, 5), e, 0.1).0, PitchClass::Uncertain);
        assert_eq!(
            pitch_class(&res(f64::NAN, 40), e, 0.1).0,
            PitchClass::Uncertain
        );
        assert_eq!(pitch_class(&res(1.4, 40), e, 0.1).0, PitchClass::Uncertain);
        let mut edge = res(0.7, 40);
        edge.message = "peak at the search edge".into();
        assert_eq!(pitch_class(&edge, e, 0.1).0, PitchClass::Uncertain);
        assert!(pitch_class(&res(0.72, 40), e, 0.1).1 > 0.9);
    }

    /// A speech-like harmonic signal: syllables of 120–220 ms with a
    /// gliding f0 (110–240 Hz) and 25 harmonics falling 4 dB/harmonic... at
    /// `time_scale` (> 1 plays it faster) with the pitch scaled by
    /// `pitch_scale`, 48 kHz.
    fn speech(secs: f64, time_scale: f64, pitch_scale: f64) -> Vec<f32> {
        let rate = 48_000.0;
        let n = (secs * rate) as usize;
        let mut phase = 0.0f64;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let t = i as f64 / rate * time_scale; // content time
            let syl = (t / 0.17).floor();
            let u = t / 0.17 - syl;
            let seed = (syl * 12.9898).sin() * 43758.5453;
            let r = seed - seed.floor();
            let f0 = (110.0 + 130.0 * r) * (1.0 + 0.15 * (u - 0.5)) * pitch_scale;
            let env = if (syl as i64) % 7 == 6 {
                0.0
            } else {
                (std::f64::consts::PI * u).sin().powi(2)
            };
            phase += 2.0 * std::f64::consts::PI * f0 / rate;
            let mut x = 0.0;
            for h in 1..=25 {
                x += (h as f64 * phase).sin() * 10f64.powf(-0.2 * h as f64);
            }
            out.push((0.3 * env * x) as f32);
        }
        out
    }

    /// The dub sped up 25/23.976 by a resample (the pitch moved)
    /// is lined up by the speed way; the same sped up with the pitch kept
    /// by the tempo way; each by at least the 8 % margin.
    #[test]
    fn spectral_vote_picks_the_way_that_was_used() {
        let ratio = 25025.0 / 24000.0;
        let rate = 48_000u32;
        let base = speech(12.0, 1.0, 1.0);
        let resampled = speech(12.0 / ratio + 0.5, ratio, ratio);
        let tempo = speech(12.0 / ratio + 0.5, ratio, 1.0);
        let p = SpectralParams::default();
        let times: Vec<f64> = (0..900).map(|k| 1.0 + k as f64 * 0.01).collect();
        let base_at = |t: f64| window_at(&base, t * rate as f64, p.window, 1.0);
        for (name, dub, want) in [
            ("resampled", &resampled, "speed"),
            ("tempo", &tempo, "tempo"),
        ] {
            let dub_at =
                |t: f64, step: f64| window_at(dub, t / ratio * rate as f64, p.window, step);
            let v = spectral_vote(&base_at, &dub_at, &times, ratio, rate, &p);
            println!("{name}: {v:?}");
            assert_eq!(v.winner.as_deref(), Some(want), "{name}: {v:?}");
            assert!(v.closer >= 0.08, "{name}: {v:?}");
            assert!(
                v.speed_shift.abs() < 0.006 && v.tempo_shift.abs() < 0.006,
                "{name}: {v:?}"
            );
        }
        // The same audio both ways can't tell.
        let same = |t: f64, _step: f64| window_at(&base, t * rate as f64, p.window, 1.0);
        let v = spectral_vote(&base_at, &same, &times, ratio, rate, &p);
        assert_eq!(v.winner, None, "{v:?}");
    }
}
