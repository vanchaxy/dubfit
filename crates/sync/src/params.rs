//! Analysis parameters and their defaults.

use serde::{Deserialize, Serialize};

use crate::fingerprint::CoarseParams;

/// A standard speed ratio (`ref_t = ratio · dub_t`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StandardRatio {
    pub name: &'static str,
    pub value: f64,
    /// The exact rational `num/den` (never rounded).
    pub num: u64,
    pub den: u64,
}

/// The exact rational of a standard or variable-speed ratio by its name
/// (`"25/23.976"` → 25025/24000, `"1/1.05"` → 20/21).
pub fn exact_ratio(name: &str) -> Option<(u64, u64)> {
    all_ratios()
        .find(|r| r.name == name)
        .map(|r| (r.num, r.den))
}

/// The ±5 % ratios of variable-speed web dubs: the audio was resampled (or
/// tempo-changed) by 0.95 / 1.05 or their inverses, segment by segment.
pub const VARIABLE_RATIOS: [StandardRatio; 4] = [
    StandardRatio {
        name: "0.95",
        value: 0.95,
        num: 19,
        den: 20,
    },
    StandardRatio {
        name: "1/1.05",
        value: 1.0 / 1.05,
        num: 20,
        den: 21,
    },
    StandardRatio {
        name: "1.05",
        value: 1.05,
        num: 21,
        den: 20,
    },
    StandardRatio {
        name: "1/0.95",
        value: 1.0 / 0.95,
        num: 20,
        den: 19,
    },
];

/// Every exact candidate: the fps ratios, then the ±5 % ratios.
pub fn all_ratios() -> impl Iterator<Item = &'static StandardRatio> {
    STANDARD_RATIOS.iter().chain(VARIABLE_RATIOS.iter())
}

/// Variable-speed analysis: piecewise offset **and** speed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VSpeedParams {
    pub enabled: bool,
    /// Run the speed scan when fewer coarse windows than this fraction
    /// matched at the global speed.
    pub scan_below: f64,
    /// The scan must find at least this many (and this fraction of)
    /// windows that match only at another speed.
    pub min_extra_windows: usize,
    pub min_extra_fraction: f64,
    /// Scan range ±`range` around 1 in `coarse_step` steps (chromaprint),
    /// plus every exact candidate.
    pub range: f64,
    pub coarse_step: f64,
    /// GCC probe search: ±`probe_range` in `probe_step`, then ±4 steps
    /// of `fine_step` around the best, plus exact candidates nearby.
    pub probe_range: f64,
    pub probe_step: f64,
    pub fine_step: f64,
    /// One probe per this many seconds of dub.
    pub probe_hop: f64,
    /// Minimum snap tolerance to an exact candidate ratio (relative).
    pub snap_tol: f64,
    /// First segmentation pass: Huber δ and inlier tolerance (s), loose
    /// enough for slopes known only to the probe grid.
    pub pass1_delta: f64,
    pub pass1_inlier: f64,
    /// Segments shorter than this (s) are dropped.
    pub min_segment_secs: f64,
    /// Pitch classification: frames and decision tolerance (semitones).
    pub pitch_max_frames: usize,
    pub pitch_tolerance: f64,
    /// Below this |speed − 1| no pitch class is computed.
    pub pitch_min_speed_diff: f64,
}

impl Default for VSpeedParams {
    fn default() -> Self {
        Self {
            enabled: true,
            scan_below: 0.85,
            min_extra_windows: 3,
            min_extra_fraction: 0.03,
            range: 0.08,
            coarse_step: 0.01,
            probe_range: 0.01,
            probe_step: 0.0025,
            fine_step: 0.0005,
            probe_hop: 10.0,
            snap_tol: 6e-5,
            pass1_delta: 0.1,
            pass1_inlier: 0.3,
            min_segment_secs: 12.0,
            pitch_max_frames: 600,
            pitch_tolerance: 0.1,
            pitch_min_speed_diff: 2e-4,
        }
    }
}

const NTSC_FILM: f64 = 24000.0 / 1001.0;

/// The standard fps ratios and their inverses.
pub const STANDARD_RATIOS: [StandardRatio; 6] = [
    StandardRatio {
        name: "25/23.976",
        value: 25.0 / NTSC_FILM,
        num: 25025,
        den: 24000,
    },
    StandardRatio {
        name: "25/24",
        value: 25.0 / 24.0,
        num: 25,
        den: 24,
    },
    StandardRatio {
        name: "24/23.976",
        value: 24.0 / NTSC_FILM,
        num: 1001,
        den: 1000,
    },
    StandardRatio {
        name: "23.976/25",
        value: NTSC_FILM / 25.0,
        num: 24000,
        den: 25025,
    },
    StandardRatio {
        name: "24/25",
        value: 24.0 / 25.0,
        num: 24,
        den: 25,
    },
    StandardRatio {
        name: "23.976/24",
        value: NTSC_FILM / 24.0,
        num: 1000,
        den: 1001,
    },
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncParams {
    pub coarse: CoarseParams,
    /// Stage B chunk length and hop (dub seconds).
    pub chunk_secs: f64,
    pub hop_secs: f64,
    /// Search radius around the coarse offset.
    pub search_secs: f64,
    pub beta: f64,
    /// β of the retry when PSR is weak but the coarse vote was strong.
    pub retry_beta: f64,
    /// PSR below this is a weak anchor.
    pub strong_psr: f64,
    /// Band-pass applied in the PHAT spectrum (Hz).
    pub band_hz: Option<(f64, f64)>,
    /// |slope − 1| below this is same-fps.
    pub same_fps_tol: f64,
    /// Snap tolerance to a standard ratio.
    pub ratio_tol: f64,
    /// Try the standard ratios in the coarse search when 1.0 matches
    /// fewer than this fraction of windows.
    pub speed_search_below: f64,
    /// PELT: penalty per segment in anchors' worth of capped loss.
    pub penalty_anchors: f64,
    /// Huber δ (seconds) and loss cap (in units of δ).
    pub huber_delta: f64,
    pub loss_cap: f64,
    /// Adjacent segments closer than this are merged (seconds).
    pub merge_tol: f64,
    /// An anchor is an inlier of its segment within this (seconds).
    pub inlier_tol: f64,
    /// Segments need at least this many strong inlier anchors.
    pub min_segment_anchors: usize,
    /// Gaps shorter than this count as zero (seconds).
    pub gap_tol: f64,
    /// Negative reference gaps up to this long are boundary jitter, not a
    /// repeat (seconds).
    pub overlap_min: f64,
    /// Stage E: window, step, search radius (seconds).
    pub refine_window: f64,
    pub refine_step: f64,
    pub refine_radius: f64,
    /// Boundaries with less contrast than this need review.
    pub min_contrast: f64,
    /// Variable speed.
    #[serde(default)]
    pub vspeed: VSpeedParams,
    /// The drift (s over the track) a snap to 1 or a nominal ratio may
    /// cost; `None` = [`crate::speed::MAX_SNAP_DRIFT`] (2 ms). The QC of a
    /// frame-copy drift fit raises it so the remaining sawtooth reads as
    /// speed 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_snap_drift_secs: Option<f64>,
    /// The user's sync points as `(dub_t, ref_t)` stream seconds: fixed strong
    /// anchors that segmentation keeps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixed: Vec<(f64, f64)>,
}

/// The wide search's coarse match threshold, differing bits of 32
/// (the normal one is 11).
pub const WIDE_MAX_BIT_ERROR: f64 = 13.0;
/// The wide search's Stage B radius in seconds (normally 1.5).
pub const WIDE_SEARCH_SECS: f64 = 6.0;

impl SyncParams {
    /// The wider search for a dub the normal settings couldn't match: a looser
    /// coarse match and a larger Stage B radius.
    pub fn wide(mut self) -> Self {
        self.coarse.max_bit_error = WIDE_MAX_BIT_ERROR;
        self.search_secs = WIDE_SEARCH_SECS;
        self
    }
}

impl Default for SyncParams {
    fn default() -> Self {
        Self {
            coarse: CoarseParams::default(),
            chunk_secs: 8.0,
            hop_secs: 4.0,
            search_secs: 1.5,
            beta: 1.0,
            retry_beta: 0.6,
            strong_psr: 6.0,
            band_hz: Some((100.0, 3800.0)),
            same_fps_tol: 2e-5,
            ratio_tol: 3e-5,
            speed_search_below: 0.25,
            penalty_anchors: 8.0,
            huber_delta: 0.02,
            loss_cap: 10.0,
            merge_tol: 0.002,
            inlier_tol: 0.05,
            min_segment_anchors: 3,
            gap_tol: 0.05,
            overlap_min: 0.25,
            refine_window: 0.25,
            refine_step: 0.01,
            refine_radius: 6.0,
            min_contrast: 0.08,
            vspeed: VSpeedParams::default(),
            max_snap_drift_secs: None,
            fixed: Vec::new(),
        }
    }
}
