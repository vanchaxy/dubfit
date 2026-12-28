//! BS.1770 short-term loudness and the join-loudness check.

use patch::PcmSource;

use crate::{Check, Status};

/// K-weighting biquads for 48 kHz (ITU-R BS.1770-4 Table 1/2).
const SHELF_B: [f64; 3] = [
    1.535_124_859_586_97,
    -2.691_696_189_406_38,
    1.198_392_810_852_85,
];
const SHELF_A: [f64; 2] = [-1.690_659_293_182_41, 0.732_480_774_215_85];
const HP_B: [f64; 3] = [1.0, -2.0, 1.0];
const HP_A: [f64; 2] = [-1.990_047_454_833_98, 0.990_072_250_366_21];

fn biquad(x: &[f64], b: [f64; 3], a: [f64; 2]) -> Vec<f64> {
    let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
    x.iter()
        .map(|&v| {
            let y = b[0] * v + b[1] * x1 + b[2] * x2 - a[0] * y1 - a[1] * y2;
            x2 = x1;
            x1 = v;
            y2 = y1;
            y1 = y;
            y
        })
        .collect()
}

/// Channel weights: 1 for L/R/C, 1.41 for surrounds, LFE excluded
/// (ffmpeg 5.1 order L R C LFE Ls Rs).
fn weight(ch: usize, channels: usize) -> f64 {
    match (channels, ch) {
        (6, 3) => 0.0,
        (6, 4) | (6, 5) => 1.41,
        _ => 1.0,
    }
}

/// Loudness (LUFS) of interleaved 48 kHz audio.
pub fn loudness(x: &[f32], channels: usize) -> f64 {
    let frames = x.len() / channels.max(1);
    if frames == 0 {
        return f64::NEG_INFINITY;
    }
    let mut sum = 0.0;
    for c in 0..channels {
        let w = weight(c, channels);
        if w == 0.0 {
            continue;
        }
        let v: Vec<f64> = (0..frames).map(|f| x[f * channels + c] as f64).collect();
        let y = biquad(&biquad(&v, SHELF_B, SHELF_A), HP_B, HP_A);
        sum += w * y.iter().map(|s| s * s).sum::<f64>() / frames as f64;
    }
    -0.691 + 10.0 * (sum + 1e-20).log10()
}

/// Short-term loudness 3 s before vs after each boundary.
pub fn join_loudness(output: &dyn PcmSource, boundaries: &[i64]) -> (Check, Vec<(f64, f64, f64)>) {
    let rate = output.rate() as i64;
    let ch = output.channels();
    let w = 3 * rate;
    let mut rows = Vec::new();
    for &b in boundaries {
        let before = loudness(&output.read(b - w, w as usize), ch);
        let after = loudness(&output.read(b, w as usize), ch);
        rows.push((b as f64 / rate as f64, before, after));
    }
    if rows.is_empty() {
        return (
            Check::new("join loudness", Status::Pass, "no fill boundaries"),
            rows,
        );
    }
    let deltas: Vec<f64> = rows
        .iter()
        .map(|r| {
            if r.1.is_finite() && r.2.is_finite() && r.1 > -70.0 && r.2 > -70.0 {
                (r.2 - r.1).abs()
            } else {
                0.0
            }
        })
        .collect();
    let worst = deltas.iter().copied().fold(0.0, f64::max);
    let status = if worst <= 2.0 {
        Status::Pass
    } else if worst <= 4.0 {
        Status::Warn
    } else {
        Status::Fail
    };
    let msg = rows
        .iter()
        .zip(&deltas)
        .map(|(r, d)| format!("@{:.3} s {:.1} → {:.1} LUFS (Δ {d:.1} LU)", r.0, r.1, r.2))
        .collect::<Vec<_>>()
        .join("; ");
    let at = rows
        .iter()
        .zip(&deltas)
        .filter(|(_, d)| **d > 2.0)
        .map(|(r, _)| r.0)
        .collect();
    (
        Check::new("join loudness", status, msg).value(worst).at(at),
        rows,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_scale_1k_sine_is_about_minus_3() {
        // BS.1770: a 0 dBFS 1 kHz sine in one channel reads −3.01 LUFS.
        let x: Vec<f32> = (0..48_000 * 3)
            .map(|i| (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 48_000.0).sin() as f32)
            .collect();
        let l = loudness(&x, 1);
        assert!((l + 3.01).abs() < 0.1, "{l}");
    }
}
