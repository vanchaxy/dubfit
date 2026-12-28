//! Frame-grid helpers.
//!
//! In same-fps mode every edit is made on whole codec frames, so ideal sample
//! positions from the MatchMap have to be snapped to the dub's frame grid.
//! Rounding each edit independently lets errors pile up across many edits;
//! the helpers here pick roundings so the *cumulative* error stays within
//! half a frame everywhere.

use crate::index::FrameIndex;

/// Rounding mode for [`FrameGrid::snap`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rounding {
    /// Nearest boundary; exact halves round up (towards +∞).
    Nearest,
    /// Boundary at or before the sample.
    Down,
    /// Boundary at or after the sample.
    Up,
}

/// A sample position snapped to the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapped {
    /// Boundary index (frames from the grid origin).
    pub frames: i64,
    /// Boundary position in samples (`frames * frame_samples`).
    pub sample: i64,
    /// `sample - ideal`.
    pub error: i64,
}

/// One step of [`FrameGrid::diffuse_lengths`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffusedStep {
    /// The ideal length in samples (as given).
    pub ideal: i64,
    /// Chosen length in whole frames.
    pub frames: i64,
    /// Chosen length in samples.
    pub samples: i64,
    /// `samples - ideal` for this step.
    pub error: i64,
    /// Sum of chosen lengths minus sum of ideal lengths up to and including
    /// this step. Always within ±½ frame.
    pub cumulative_error: i64,
}

/// Result of [`FrameGrid::fit_offsets`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffsetFit {
    /// Common sub-frame shift (container delay) in samples; 0 unless a
    /// global shift was allowed.
    pub shift: i64,
    /// Realised offset of each segment in whole frames.
    pub frames: Vec<i64>,
    /// `ideal - (frames * frame_samples + shift)` per segment.
    pub errors: Vec<i64>,
    pub max_abs_error: i64,
}

/// A codec frame grid starting at sample 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameGrid {
    pub frame_samples: u32,
}

impl FrameGrid {
    pub fn new(frame_samples: u32) -> Self {
        assert!(frame_samples > 0, "frame size must be positive");
        Self { frame_samples }
    }

    /// The grid of a stream whose units all have the same length.
    pub fn for_index(index: &FrameIndex) -> Option<Self> {
        index.unit_samples().map(Self::new)
    }

    fn f(&self) -> i64 {
        self.frame_samples as i64
    }

    /// Boundary index for `sample` under `rounding`.
    pub fn frames(&self, sample: i64, rounding: Rounding) -> i64 {
        let f = self.f();
        match rounding {
            Rounding::Down => sample.div_euclid(f),
            Rounding::Up => (sample + f - 1).div_euclid(f),
            Rounding::Nearest => (2 * sample + f).div_euclid(2 * f),
        }
    }

    /// Snaps `sample` to a frame boundary.
    pub fn snap(&self, sample: i64, rounding: Rounding) -> Snapped {
        let frames = self.frames(sample, rounding);
        let s = frames * self.f();
        Snapped {
            frames,
            sample: s,
            error: s - sample,
        }
    }

    pub fn is_aligned(&self, sample: i64) -> bool {
        sample.rem_euclid(self.f()) == 0
    }

    /// Error-diffusion rounding of a sequence of lengths (cuts, inserts or
    /// segment lengths, in samples; may be negative). Each step's length is
    /// rounded so that the running total tracks the ideal running total to
    /// within ½ frame — errors never accumulate.
    pub fn diffuse_lengths(&self, ideal: &[i64]) -> Vec<DiffusedStep> {
        let f = self.f();
        let mut out = Vec::with_capacity(ideal.len());
        let mut cum_ideal = 0i64;
        let mut cum_frames = 0i64;
        for &len in ideal {
            cum_ideal += len;
            let target = self.frames(cum_ideal, Rounding::Nearest);
            let frames = target - cum_frames;
            cum_frames = target;
            out.push(DiffusedStep {
                ideal: len,
                frames,
                samples: frames * f,
                error: frames * f - len,
                cumulative_error: cum_frames * f - cum_ideal,
            });
        }
        out
    }

    /// Error-diffusion rounding of a sequence of boundaries: each ideal
    /// boundary position (samples, ascending) snaps to the nearest frame
    /// boundary, so the error at every boundary is within ½ frame and does
    /// not depend on earlier roundings. Equivalent to
    /// [`diffuse_lengths`](Self::diffuse_lengths) on the differences.
    pub fn diffuse_boundaries(&self, ideal: &[i64]) -> Vec<Snapped> {
        ideal
            .iter()
            .map(|&b| self.snap(b, Rounding::Nearest))
            .collect()
    }

    /// Chooses whole-frame offsets for a list of matched segments.
    ///
    /// `ideal` holds each segment's ideal offset in samples (dub position
    /// minus output position). Output is assembled from whole dub frames,
    /// so a realised offset is always a multiple of the frame size (plus an
    /// optional common `shift`, i.e. a container delay below one frame).
    /// Each segment is rounded against its own *absolute* ideal offset, so
    /// the error at every segment is at most ½ frame no matter how many
    /// edits precede it.
    ///
    /// With `allow_shift`, the common shift is chosen to minimise the
    /// largest error (the centre of the tightest arc containing all
    /// residues on the frame circle).
    pub fn fit_offsets(&self, ideal: &[i64], allow_shift: bool) -> OffsetFit {
        let f = self.f();
        let shift = if allow_shift && !ideal.is_empty() {
            let mut r: Vec<i64> = ideal.iter().map(|o| o.rem_euclid(f)).collect();
            r.sort_unstable();
            r.dedup();
            let n = r.len();
            // Largest circular gap between consecutive residues.
            let (mut best_gap, mut best_j) = (-1i64, 0usize);
            for j in 0..n {
                let gap = if j + 1 < n {
                    r[j + 1] - r[j]
                } else {
                    r[0] + f - r[n - 1]
                };
                if gap > best_gap {
                    best_gap = gap;
                    best_j = j;
                }
            }
            let (start, end) = if best_j == n - 1 {
                (r[0], r[n - 1])
            } else {
                (r[best_j + 1], r[best_j] + f)
            };
            let mut c = (start + end).div_euclid(2).rem_euclid(f);
            if 2 * c > f {
                c -= f;
            }
            c
        } else {
            0
        };
        let mut frames = Vec::with_capacity(ideal.len());
        let mut errors = Vec::with_capacity(ideal.len());
        for &o in ideal {
            let q = self.frames(o - shift, Rounding::Nearest);
            frames.push(q);
            errors.push(o - shift - q * f);
        }
        let max_abs_error = errors.iter().map(|e| e.abs()).max().unwrap_or(0);
        OffsetFit {
            shift,
            frames,
            errors,
            max_abs_error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AC3: FrameGrid = FrameGrid {
        frame_samples: 1536,
    };

    #[test]
    fn snap_modes() {
        assert_eq!(AC3.snap(0, Rounding::Nearest).frames, 0);
        assert_eq!(AC3.snap(767, Rounding::Nearest).frames, 0);
        assert_eq!(AC3.snap(768, Rounding::Nearest).frames, 1);
        assert_eq!(AC3.snap(1535, Rounding::Down).frames, 0);
        assert_eq!(AC3.snap(1, Rounding::Up).frames, 1);
        assert_eq!(AC3.snap(1536, Rounding::Up).frames, 1);
        assert_eq!(AC3.snap(-1, Rounding::Down).frames, -1);
        assert_eq!(AC3.snap(-768, Rounding::Nearest).frames, 0);
        assert_eq!(AC3.snap(-769, Rounding::Nearest).frames, -1);
        let s = AC3.snap(48_000, Rounding::Nearest);
        assert_eq!(s.frames, 31);
        assert_eq!(s.sample, 47_616);
        assert_eq!(s.error, -384);
        assert!(AC3.is_aligned(3072));
        assert!(!AC3.is_aligned(3073));
    }

    #[test]
    fn diffusion_bounds_cumulative_error() {
        // Ten ad breaks of 30.5 s at 48 kHz (each 953.125 frames):
        // independent rounding would drift by 10 × 0.125 frames.
        let ideal = vec![1_464_000i64; 10];
        let steps = AC3.diffuse_lengths(&ideal);
        let naive: i64 = ideal
            .iter()
            .map(|&l| AC3.snap(l, Rounding::Nearest).sample - l)
            .sum();
        assert_eq!(naive, -10 * 192);
        for s in &steps {
            assert!(s.cumulative_error.abs() <= 768, "{s:?}");
            assert_eq!(s.samples % 1536, 0);
        }
        let total: i64 = steps.iter().map(|s| s.samples).sum();
        assert!((total - 14_640_000).abs() <= 768);
        // Some steps must round up to compensate.
        assert!(steps.iter().any(|s| s.frames == 954));
        assert!(steps.iter().any(|s| s.frames == 953));
    }

    #[test]
    fn diffusion_matches_boundaries() {
        let lens = [1000i64, -2500, 7777, 1536, 100];
        let steps = AC3.diffuse_lengths(&lens);
        let mut cum = 0;
        let bounds: Vec<i64> = lens
            .iter()
            .map(|l| {
                cum += l;
                cum
            })
            .collect();
        let snapped = AC3.diffuse_boundaries(&bounds);
        for (s, b) in steps.iter().zip(&snapped) {
            assert_eq!(s.cumulative_error, b.error);
        }
    }

    #[test]
    fn fit_offsets_without_shift() {
        let fit = AC3.fit_offsets(&[100, 1536 * 5 + 700, -3000], false);
        assert_eq!(fit.shift, 0);
        assert_eq!(fit.frames, vec![0, 5, -2]);
        assert_eq!(fit.errors, vec![100, 700, 72]);
        assert_eq!(fit.max_abs_error, 700);
    }

    #[test]
    fn fit_offsets_with_shift() {
        // All residues near 700: a shift of ~700 makes everything exact-ish.
        let ideal = [700, 1536 * 3 + 690, -1536 * 2 + 710];
        let fit = AC3.fit_offsets(&ideal, true);
        assert_eq!(fit.shift, 700);
        assert_eq!(fit.frames, vec![0, 3, -2]);
        assert_eq!(fit.max_abs_error, 10);

        // Residues that wrap around the frame edge: 1530 and 10.
        let fit = AC3.fit_offsets(&[1530, 1536 + 10], true);
        assert!(fit.max_abs_error <= 8, "{fit:?}");
        assert!(fit.shift.abs() <= 8);
    }
}
