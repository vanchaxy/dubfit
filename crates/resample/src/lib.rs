//! Exact-ratio resampling with an in-process libsoxr (the retime and
//! speed paths use it instead of running the sox executable).
//!
//! * libsoxr 0.1.3 is vendored (`libsoxr/`, LGPL-2.1) and built with the
//!   plain-C engines, including the **double-precision** constant-rate
//!   engine: [`Quality::VeryHighSteep`] is VHQ (28-bit), steep filter
//!   (passband to 99 % of Nyquist, ≈ sox `rate -v -s`), linear phase, with
//!   `SOXR_DOUBLE_PRECISION` and the high-precision clock.
//! * The ratio is given as an exact rational `out/in` ([`Ratio`]); libsoxr
//!   receives the two integers as the two rates, so the only rounding is
//!   libsoxr's own (no decimal ratio is ever typed in).
//! * I/O is interleaved f32; processing is in f64.
//! * The resampler is streaming ([`Resampler::process`] /
//!   [`Resampler::finish`]); output is aligned to the input (libsoxr
//!   compensates its own filter delay), so output sample `j` is input time
//!   `j · in/out`.

mod ffi;

use std::ffi::CStr;

/// An exact rational `num/den`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ratio {
    pub num: u64,
    pub den: u64,
}

impl Ratio {
    pub fn new(num: u64, den: u64) -> Self {
        assert!(num > 0 && den > 0, "ratio terms must be positive");
        let g = gcd(num, den);
        Self {
            num: num / g,
            den: den / g,
        }
    }

    pub fn as_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }

    pub fn inverse(self) -> Self {
        Self::new(self.den, self.num)
    }

    pub fn is_one(self) -> bool {
        self.num == self.den
    }

    /// `round(x · num/den)` without floating point.
    pub fn scale_round(self, x: i64) -> i64 {
        let n = x as i128 * self.num as i128;
        let d = self.den as i128;
        let q = n.div_euclid(d);
        let r = n.rem_euclid(d);
        (if 2 * r >= d { q + 1 } else { q }) as i64
    }
}

impl std::fmt::Display for Ratio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.num, self.den)
    }
}

pub fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

/// Resampling quality recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    /// VHQ, steep (99 % passband), linear phase, double precision.
    VeryHighSteep,
    /// HQ (20-bit), for previews and tests.
    High,
}

#[derive(Debug, thiserror::Error)]
pub enum ResampleError {
    #[error("libsoxr: {0}")]
    Soxr(String),
    #[error("input length {0} is not a multiple of the channel count {1}")]
    Interleave(usize, usize),
}

/// A streaming libsoxr resampler: output rate / input rate = `ratio`.
pub struct Resampler {
    raw: ffi::Soxr,
    channels: usize,
    ratio: Ratio,
    consumed: u64,
    produced: u64,
}

// The soxr handle is owned exclusively and libsoxr keeps no thread-local
// state; moving it between threads is sound.
#[allow(unsafe_code, reason = "libsoxr FFI; see SAFETY")]
// SAFETY: see above; `Resampler` is not `Sync`.
unsafe impl Send for Resampler {}

impl Resampler {
    /// `ratio` = output samples per input sample (e.g. 25025/24000 to
    /// stretch a 25 fps dub to 23.976 fps at the same sample rate).
    pub fn new(ratio: Ratio, channels: usize, quality: Quality) -> Result<Self, ResampleError> {
        let raw = ffi::Soxr::create(ratio.den as f64, ratio.num as f64, channels, quality)
            .map_err(ResampleError::Soxr)?;
        Ok(Self {
            raw,
            channels,
            ratio,
            consumed: 0,
            produced: 0,
        })
    }

    pub fn ratio(&self) -> Ratio {
        self.ratio
    }

    /// libsoxr's engine name (`cr64` for the double-precision VHQ path).
    pub fn engine(&self) -> String {
        let p = self.raw.engine();
        if p.is_null() {
            return String::new();
        }
        #[allow(unsafe_code, reason = "libsoxr FFI; see SAFETY")]
        // SAFETY: libsoxr returns a static NUL-terminated string.
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }

    /// Feeds interleaved input; appends whatever output is ready to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<(), ResampleError> {
        if !input.len().is_multiple_of(self.channels) {
            return Err(ResampleError::Interleave(input.len(), self.channels));
        }
        let frames = input.len() / self.channels;
        self.consumed += frames as u64;
        self.run(Some(input), out)
    }

    /// Flushes the tail. The total output is exactly
    /// `round(input frames · ratio)` frames.
    pub fn finish(&mut self, out: &mut Vec<f32>) -> Result<(), ResampleError> {
        self.run(None, out)?;
        let want = self.ratio.scale_round(self.consumed as i64) as u64;
        // libsoxr may emit a sample more or fewer than the rounded length.
        let have = self.produced;
        if have > want {
            let extra = ((have - want) as usize * self.channels).min(out.len());
            out.truncate(out.len() - extra);
        } else if have < want {
            out.extend(std::iter::repeat_n(
                0.0,
                (want - have) as usize * self.channels,
            ));
        }
        self.produced = want;
        Ok(())
    }

    fn run(&mut self, input: Option<&[f32]>, out: &mut Vec<f32>) -> Result<(), ResampleError> {
        let ch = self.channels;
        let mut pos = 0usize;
        let total = input.map_or(0, |i| i.len() / ch);
        loop {
            let ilen = total - pos;
            let olen = ((ilen as f64 * self.ratio.as_f64()) as usize).max(4096) + 64;
            let start = out.len();
            out.resize(start + olen * ch, 0.0);
            let inp = input.map(|i| &i[pos * ch..]);
            let (idone, odone) = self
                .raw
                .process(inp, ilen, &mut out[start..])
                .map_err(ResampleError::Soxr)?;
            out.truncate(start + odone * ch);
            self.produced += odone as u64;
            pos += idone;
            let flushing = input.is_none();
            if (flushing && odone == 0) || (!flushing && pos >= total && odone < olen) {
                break;
            }
        }
        Ok(())
    }
}

/// One-shot resample of a whole interleaved buffer.
pub fn resample(
    input: &[f32],
    channels: usize,
    ratio: Ratio,
    quality: Quality,
) -> Result<Vec<f32>, ResampleError> {
    let mut r = Resampler::new(ratio, channels, quality)?;
    let mut out = Vec::with_capacity((input.len() as f64 * ratio.as_f64()) as usize + 1024);
    for chunk in input.chunks(65536 * channels) {
        r.process(chunk, &mut out)?;
    }
    r.finish(&mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(f: f64, rate: f64, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (2.0 * std::f64::consts::PI * f * i as f64 / rate).sin() as f32 * 0.5)
            .collect()
    }

    #[test]
    fn ratio_arith() {
        let r = Ratio::new(25025, 24000);
        assert_eq!((r.num, r.den), (1001, 960));
        assert_eq!(r.scale_round(960), 1001);
        assert_eq!(r.scale_round(1), 1);
        assert_eq!(r.inverse().scale_round(1001), 960);
    }

    #[test]
    fn exact_length_and_engine() {
        let r = Ratio::new(25025, 24000);
        let mut rs = Resampler::new(r, 2, Quality::VeryHighSteep).unwrap();
        assert!(rs.engine().contains("cr64"), "engine {}", rs.engine());
        let x: Vec<f32> = sine(1000.0, 48000.0, 96000)
            .into_iter()
            .flat_map(|v| [v, -v])
            .collect();
        let mut out = Vec::new();
        for c in x.chunks(3000 * 2) {
            rs.process(c, &mut out).unwrap();
        }
        rs.finish(&mut out).unwrap();
        assert_eq!(out.len() / 2, r.scale_round(96000) as usize);
    }

    /// A tone stretched by k comes out at f/k and stays aligned: output
    /// sample j equals input time j/k (no filter delay left).
    #[test]
    fn stretch_is_aligned_and_pitch_scaled() {
        let k = Ratio::new(25025, 24000);
        let rate = 48000.0;
        let n = 48000 * 4;
        let x = sine(997.0, rate, n);
        let y = resample(&x, 1, k, Quality::VeryHighSteep).unwrap();
        let f2 = 997.0 / k.as_f64();
        let mut err = 0f64;
        for (j, v) in y.iter().enumerate().skip(4000).take(n) {
            if j + 4000 > y.len() {
                break;
            }
            let t = j as f64 / k.as_f64();
            let want = (2.0 * std::f64::consts::PI * 997.0 * t / rate).sin() * 0.5;
            err = err.max((*v as f64 - want).abs());
        }
        assert!(err < 1e-4, "max error {err} (f2 {f2:.3} Hz)");
    }
}
