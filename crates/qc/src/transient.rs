//! Splice transient detector.
//!
//! At each join the decoded output is compared with the intended output
//! (`patch::OutputModel`) over ±100 ms:
//!
//! * **Spectral flux** (256-point STFT, hop 64): the largest flux within
//!   ±1 codec frame of the join divided by the median flux of the window,
//!   for the output and for the intended signal. `excess` is their ratio
//!   in dB; a join clicks when the output's spike stands out from what the
//!   programme itself does there.
//! * **Join SNR**: intended energy over residual energy within ±1 frame.
//!   Copied frames decode bit-exactly, so a raw AAC join's uncancelled
//!   MDCT aliasing shows up directly as a low SNR.
//!
//! A join fails when `excess > fail_excess_db` with a real spike, or when
//! its SNR is below `fail_snr_db`; quiet joins (< −60 dBFS) pass.

use std::sync::Arc;

use patch::{OutputModel, PcmSource};
use realfft::{RealFftPlanner, RealToComplex};
use serde::{Deserialize, Serialize};

use crate::{Check, Status};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransientParams {
    pub window_ms: f64,
    pub fft: usize,
    pub hop: usize,
    pub fail_excess_db: f64,
    pub warn_excess_db: f64,
    pub min_ratio: f64,
    pub fail_snr_db: f64,
    pub warn_snr_db: f64,
    pub quiet_dbfs: f64,
}

/// A track edge sounds above this (peak, dBFS) where the base is silent:
/// a sting or a click of the dub's own (what the editor calls "loud" too).
pub const EDGE_LOUD_DBFS: f64 = -45.0;

impl Default for TransientParams {
    fn default() -> Self {
        Self {
            window_ms: 100.0,
            fft: 256,
            hop: 64,
            fail_excess_db: 6.0,
            warn_excess_db: 3.0,
            min_ratio: 4.0,
            fail_snr_db: 10.0,
            warn_snr_db: 12.0,
            quiet_dbfs: -60.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JoinCheck {
    pub out_sample: i64,
    pub at_secs: f64,
    pub kind: String,
    pub ratio_out: f64,
    pub ratio_intended: f64,
    pub excess_db: f64,
    pub snr_db: f64,
    pub level_dbfs: f64,
    pub status: Status,
}

struct Flux {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
}

impl Flux {
    fn new(n: usize) -> Self {
        let mut p = RealFftPlanner::<f32>::new();
        Self {
            fft: p.plan_fft_forward(n),
            window: (0..n)
                .map(|i| {
                    (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos()) as f32
                })
                .collect(),
        }
    }

    /// (frame centre, flux) over `x`.
    fn flux(&self, x: &[f32], hop: usize) -> Vec<(usize, f64)> {
        let n = self.window.len();
        let mut prev: Option<Vec<f64>> = None;
        let mut out = Vec::new();
        let mut t = 0;
        while t + n <= x.len() {
            let mut buf: Vec<f32> = x[t..t + n]
                .iter()
                .zip(&self.window)
                .map(|(a, w)| a * w)
                .collect();
            let mut spec = self.fft.make_output_vec();
            let _ = self.fft.process(&mut buf, &mut spec);
            let mag: Vec<f64> = spec.iter().map(|c| (c.norm() as f64).max(0.0)).collect();
            if let Some(p) = &prev {
                let f: f64 = mag.iter().zip(p).map(|(a, b)| (a - b).max(0.0)).sum();
                out.push((t + n / 2, f));
            }
            prev = Some(mag);
            t += hop;
        }
        out
    }
}

fn mono(x: &[f32], ch: usize) -> Vec<f32> {
    x.chunks(ch)
        .map(|f| f.iter().sum::<f32>() / ch as f32)
        .collect()
}

fn spike_ratio(flux: &[(usize, f64)], centre: usize, half: usize) -> f64 {
    let mut all: Vec<f64> = flux.iter().map(|f| f.1).collect();
    all.sort_by(f64::total_cmp);
    let med = all.get(all.len() / 2).copied().unwrap_or(0.0).max(1e-9);
    let peak = flux
        .iter()
        .filter(|f| f.0 + half >= centre && f.0 <= centre + half)
        .map(|f| f.1)
        .fold(0.0, f64::max);
    peak / med
}

/// Checks each join (output samples, with a label). `output` is the
/// decoded output addressed in stream-frame samples (its lead applied).
pub fn transients(
    output: &dyn PcmSource,
    model: &OutputModel<'_>,
    joins: &[(i64, String)],
    frame_samples: u32,
    p: &TransientParams,
) -> (Check, Vec<JoinCheck>) {
    let ch = output.channels();
    let rate = output.rate() as f64;
    let half = (p.window_ms / 1000.0 * rate) as i64;
    let fr = frame_samples as i64;
    let flux = Flux::new(p.fft);
    let mut out = Vec::new();
    let out_len = model.edl.out_len();
    for (j, kind) in joins {
        if kind == "start" || kind == "end" {
            // The track's own edge is no join: flag it only when
            // the base is silent there and the dub sounds (a sting or a
            // click of its own); its fix is the start / end moment.
            let k = (2 * fr).min(out_len.max(0));
            let s = if kind == "start" {
                0
            } else {
                (out_len - k).max(0)
            };
            let n = k as usize;
            let rch = model.reference.channels();
            let base = mono(&model.reference.read(s, n), rch);
            let o = mono(&output.read(s, n), ch);
            let peak = |v: &[f32]| v.iter().fold(0f32, |m, x| m.max(x.abs())) as f64;
            let base_db = 20.0 * (peak(&base) + 1e-12).log10();
            let out_db = 20.0 * (peak(&o) + 1e-12).log10();
            let status = if base_db < p.quiet_dbfs && out_db > EDGE_LOUD_DBFS {
                Status::Fail
            } else {
                Status::Pass
            };
            out.push(JoinCheck {
                out_sample: *j,
                at_secs: *j as f64 / rate,
                kind: kind.clone(),
                ratio_out: 0.0,
                ratio_intended: 0.0,
                excess_db: if status == Status::Fail {
                    out_db - base_db
                } else {
                    0.0
                },
                // Finite: the report is JSON.
                snr_db: 99.0,
                level_dbfs: out_db,
                status,
            });
            continue;
        }
        let s = j - half;
        let n = (2 * half) as usize;
        let o = mono(&output.read(s, n), ch);
        let m = mono(&model.render(s, n), model.channels());
        let fo = flux.flux(&o, p.hop);
        let fm = flux.flux(&m, p.hop);
        let centre = half as usize;
        let ro = spike_ratio(&fo, centre, fr as usize);
        let rm = spike_ratio(&fm, centre, fr as usize);
        let excess = 20.0 * ((ro + 1e-6) / (rm + 1e-6)).log10();
        let (a, b) = ((half - fr) as usize, (half + fr) as usize);
        let sig: f64 = m[a..b].iter().map(|v| (*v as f64).powi(2)).sum();
        let err: f64 = m[a..b]
            .iter()
            .zip(&o[a..b])
            .map(|(x, y)| (*x as f64 - *y as f64).powi(2))
            .sum();
        let snr = 10.0 * ((sig + 1e-20) / (err + 1e-20)).log10();
        let level = 10.0 * (sig.max(err) / (b - a) as f64 + 1e-20).log10();
        let status = if level < p.quiet_dbfs {
            Status::Pass
        } else if (excess > p.fail_excess_db && ro > p.min_ratio) || snr < p.fail_snr_db {
            Status::Fail
        } else if excess > p.warn_excess_db || snr < p.warn_snr_db {
            Status::Warn
        } else {
            Status::Pass
        };
        out.push(JoinCheck {
            out_sample: *j,
            at_secs: *j as f64 / rate,
            kind: kind.clone(),
            ratio_out: ro,
            ratio_intended: rm,
            excess_db: excess,
            snr_db: snr,
            level_dbfs: level,
            status,
        });
    }
    let worst = out.iter().map(|j| j.status).max().unwrap_or(Status::Pass);
    let bad: Vec<f64> = out
        .iter()
        .filter(|j| j.status >= Status::Warn)
        .map(|j| j.at_secs)
        .collect();
    let min_snr = out
        .iter()
        .filter(|j| j.level_dbfs >= p.quiet_dbfs && j.kind != "start" && j.kind != "end")
        .map(|j| j.snr_db)
        .fold(f64::INFINITY, f64::min);
    let max_excess = out
        .iter()
        .filter(|j| j.kind != "start" && j.kind != "end")
        .map(|j| j.excess_db)
        .fold(f64::NEG_INFINITY, f64::max);
    let edges: Vec<&str> = out
        .iter()
        .filter(|j| j.status >= Status::Warn && (j.kind == "start" || j.kind == "end"))
        .map(|j| {
            if j.kind == "start" {
                "sting at the start"
            } else {
                "sting at the end"
            }
        })
        .collect();
    let msg = if out.is_empty() {
        "no joins".to_string()
    } else {
        format!(
            "{} joins: {} fail, {} warn; worst flux excess {:+.1} dB, lowest join SNR {} (non-quiet joins){}",
            out.len(),
            out.iter().filter(|j| j.status == Status::Fail).count(),
            out.iter().filter(|j| j.status == Status::Warn).count(),
            max_excess,
            if min_snr.is_finite() {
                format!("{min_snr:.1} dB")
            } else {
                "n/a".into()
            },
            if edges.is_empty() {
                String::new()
            } else {
                format!("; {} (sound where the base is silent)", edges.join(", "))
            }
        )
    };
    (Check::new("splice transients", worst, msg).at(bad), out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use edl::{Edl, EdlItem};
    use patch::VecPcm;

    fn pcm(data: Vec<f32>) -> VecPcm {
        VecPcm {
            channels: 1,
            rate: 48_000,
            lead: 0,
            data,
        }
    }

    /// The track's start is flagged only when the base is silent
    /// there and the dub sounds; never as a join to smooth.
    #[test]
    fn the_start_is_flagged_only_over_a_silent_base() {
        let n = 48_000;
        let mut e = Edl::new(48_000, 1024, 1);
        e.items.push_back(EdlItem::Dub {
            out_start: 0,
            dub_start: 0,
            len: n as i64,
            speed: None,
        });
        let tone: Vec<f32> = (0..n).map(|i| 0.3 * (i as f32 * 0.05).sin()).collect();
        let dub = pcm(tone.clone());
        let joins = vec![(0, "start".to_string())];
        let p = TransientParams::default();
        // The base sounds at the start too: nothing to flag.
        let base = pcm(tone.clone());
        let model = OutputModel::new(&e, &dub, &base).unwrap();
        let (c, j) = transients(&dub, &model, &joins, 1024, &p);
        assert_eq!(c.status, Status::Pass, "{}", c.message);
        assert_eq!(j[0].kind, "start");
        // The base is silent: a sting at the start, named so.
        let base = pcm(vec![0.0; n]);
        let model = OutputModel::new(&e, &dub, &base).unwrap();
        let (c, _) = transients(&dub, &model, &joins, 1024, &p);
        assert_eq!(c.status, Status::Fail);
        assert!(c.message.contains("sting at the start"), "{}", c.message);
        assert_eq!(c.at_secs, vec![0.0]);
        // Both silent: pass.
        let quiet = pcm(vec![0.0; n]);
        let model = OutputModel::new(&e, &quiet, &base).unwrap();
        let (c, _) = transients(&quiet, &model, &joins, 1024, &p);
        assert_eq!(c.status, Status::Pass);
    }
}
