//! Speed-mapped dub content on the output timeline.
//!
//! A `Dub` item with a speed `num/den` plays dub position
//! `dub_start + j·den/num` at output sample `out_start + j` (positions on
//! the EDL's sample grid). [`SpeedView`] serves any output range of that
//! mapping from the dub's PCM at its **native** rate with libsoxr (VHQ
//! steep, double precision) at the exact rational ratio
//! `Q = R·num / (r_native·den)` output samples per native sample.
//!
//! Every read starts its own resampler on a fixed phase grid: libsoxr's
//! output `j` lies exactly at input `j/Q`, so starting at native sample
//! `N_ref + k·den_Q` (a whole number of output samples later) keeps every
//! read on the same grid. A warm-up margin on both sides makes reads
//! independent of where they start (the filter history is real input).
//! The sub-sample phase of the item start is rounded to one output sample
//! (≤ 10 µs at 48 kHz).

use edl::{EdlItem, Samples, Speed};
use resample::{Quality, Ratio, Resampler};

use crate::error::PatchError;
use crate::source::PcmSource;

/// Native input samples fed before and after the needed range.
const WARM: i64 = 8192;

/// One Dub item's mapping, readable in output samples.
pub struct SpeedView<'a> {
    dub: &'a dyn PcmSource,
    /// Output samples per native dub sample.
    q: Ratio,
    out_start: Samples,
    /// Native sample of the phase grid's origin.
    n_ref: i64,
    /// Output phase of `out_start` on the grid (whole samples).
    phi: i64,
}

impl<'a> SpeedView<'a> {
    /// The view of Dub item `it` (any speed) for an EDL at `rate`, reading
    /// `dub` at its own rate. None for other items.
    pub fn new(dub: &'a dyn PcmSource, it: &EdlItem, rate: u32) -> Option<Self> {
        let EdlItem::Dub {
            out_start,
            dub_start,
            speed,
            ..
        } = it
        else {
            return None;
        };
        let sp = speed.unwrap_or(Speed::new(1, 1));
        let rn = dub.rate() as u64;
        let q = Ratio::new(rate as u64 * sp.num as u64, rn * sp.den as u64);
        // Native position of out_start: dub_start · rn / rate (exact).
        let num = *dub_start as i128 * rn as i128;
        let den = rate as i128;
        let n_ref = num.div_euclid(den) as i64;
        let frac = num.rem_euclid(den) as f64 / den as f64;
        let phi = (frac * q.as_f64()).round() as i64;
        Some(Self {
            dub,
            q,
            out_start: *out_start,
            n_ref,
            phi,
        })
    }

    /// True when no resampling is needed (unit speed at the native rate).
    pub fn is_identity(&self) -> bool {
        self.q.is_one()
    }

    pub fn channels(&self) -> usize {
        self.dub.channels()
    }

    pub fn ratio(&self) -> Ratio {
        self.q
    }

    /// Output samples `[p0, p0+n)`, interleaved.
    pub fn read(&self, p0: Samples, n: usize) -> Result<Vec<f32>, PatchError> {
        let ch = self.channels();
        // Grid index of p0.
        let j0 = p0 - self.out_start + self.phi;
        if self.q.is_one() {
            return Ok(self.dub.read(self.n_ref + j0, n));
        }
        let (qn, qd) = (self.q.num as i64, self.q.den as i64);
        let warm_out = (WARM as f64 * self.q.as_f64()).ceil() as i64;
        // Start k·den_Q native samples after n_ref (k·num_Q outputs).
        let k = (j0 - warm_out).div_euclid(qn);
        let n0 = self.n_ref + k * qd;
        let jj = j0 - k * qn;
        let n_in = ((jj + n as i64) as f64 / self.q.as_f64()).ceil() as i64 + WARM;
        let input = self.dub.read(n0, n_in as usize);
        let mut rs = Resampler::new(self.q, ch, Quality::VeryHighSteep)
            .map_err(|e| PatchError::Unsupported(format!("libsoxr: {e}")))?;
        let mut out = Vec::with_capacity(((n_in as f64 * self.q.as_f64()) as usize + 64) * ch);
        rs.process(&input, &mut out)
            .and_then(|()| rs.finish(&mut out))
            .map_err(|e| PatchError::Unsupported(format!("libsoxr: {e}")))?;
        let a = jj as usize * ch;
        let b = a + n * ch;
        if out.len() < b {
            out.resize(b, 0.0);
        }
        Ok(out[a..b].to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::VecPcm;

    fn tone(n: usize, rate: f64) -> Vec<f32> {
        (0..n)
            .flat_map(|i| {
                let t = i as f64 / rate;
                let a = (2.0 * std::f64::consts::PI * 440.0 * t).sin() * 0.4
                    + (2.0 * std::f64::consts::PI * 3150.0 * t).sin() * 0.2;
                [a as f32, (a * 0.5) as f32]
            })
            .collect()
    }

    #[test]
    fn reads_follow_the_exact_mapping_and_agree_with_each_other() {
        // 44.1 kHz dub, output 48 kHz, speed 21/20 (dub was slowed: the
        // output plays it 5 % faster).
        let x = tone(44100 * 6, 44100.0);
        let dub = VecPcm {
            channels: 2,
            rate: 44100,
            lead: 0,
            data: x,
        };
        let it = EdlItem::Dub {
            out_start: 4800,
            dub_start: 9601, // 0.200021 s of dub time on the 48 kHz grid
            len: 48000 * 3,
            speed: Some(Speed::new(21, 20)),
        };
        let v = SpeedView::new(&dub, &it, 48000).unwrap();
        let a = v.read(30_000, 20_000).unwrap();
        let b = v.read(40_000, 5_000).unwrap();
        // Overlapping reads agree.
        for i in 0..5_000 * 2 {
            assert!((a[(10_000) * 2 + i] - b[i]).abs() < 2e-6, "{i}");
        }
        // Content: output p plays dub time (9601 + (p − 4800)·20/21)/48000.
        let mut err = 0.0f64;
        for (j, f) in a.chunks(2).enumerate() {
            let p = 30_000 + j as i64;
            let t = (9601.0 + (p - 4800) as f64 * 20.0 / 21.0) / 48000.0;
            let want = (2.0 * std::f64::consts::PI * 440.0 * t).sin() * 0.4
                + (2.0 * std::f64::consts::PI * 3150.0 * t).sin() * 0.2;
            err = err.max((f[0] as f64 - want).abs());
        }
        // The item start phase is rounded to one output sample (≤ 10 µs).
        assert!(err < 6e-3, "{err}");
    }

    #[test]
    fn unit_speed_at_the_native_rate_is_a_plain_read() {
        let dub = VecPcm {
            channels: 1,
            rate: 48000,
            lead: 0,
            data: (0..1000).map(|i| i as f32).collect(),
        };
        let it = EdlItem::Dub {
            out_start: 100,
            dub_start: 300,
            len: 200,
            speed: None,
        };
        let v = SpeedView::new(&dub, &it, 48000).unwrap();
        assert!(v.is_identity());
        assert_eq!(v.read(150, 3).unwrap(), vec![350.0, 351.0, 352.0]);
    }
}
