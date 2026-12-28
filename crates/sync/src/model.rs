//! The MatchMap (the sync analysis output) — serde, cached as JSON.
//!
//! # Time base
//!
//! Every time in a MatchMap is **stream-frame time** of the track it refers
//! to, in seconds: `t = s / rate`, where `s` counts samples of the
//! elementary stream from the start of access unit 0 (unit `i` spans
//! `[i·N, (i+1)·N)` for `N` samples per unit). It is *not* decoded-PCM time
//! and *not* container (presentation) time:
//!
//! * **Decoded PCM** sample `k` is stream sample `k + lead_samples`
//!   ([`TrackInfo::lead_samples`]). ffmpeg emits no output for the first
//!   AAC packet of some dubs (the first decoded frame carries packet 1's
//!   pts), so such a dub has `lead_samples = 1024` (21.33 ms at 48 kHz).
//!   The correction is applied once, when the MatchMap is built.
//! * **Container time** = stream-frame time + [`TrackInfo::container_delay_secs`]
//!   (a base's audio track can start at +20 ms, say). It is reported but
//!   not folded in.
//!
//! So the EDL maps a dub time to an access unit with `floor(t · rate / N)` and
//! the sub-unit remainder `t · rate − unit · N`, with no further correction.
//!
//! # Speed
//!
//! Within matched segment `k`: `ref_t = speed_k · dub_t + offset_k`, where
//! `speed_k` is [`Segment::speed`]. For a constant-speed map every segment
//! has [`SpeedModel::applied`] (1 for same-fps); a variable-speed map
//! ([`SpeedKind::Variable`]) has its own exact ratio per segment.

use serde::{Deserialize, Serialize};

use crate::fingerprint::CoarseWindow;
use crate::params::SyncParams;

/// MatchMap layout version (bump on incompatible changes; part of the
/// cache key).
pub const MATCHMAP_VERSION: u32 = 5;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchMap {
    pub version: u32,
    /// Always [`TimeBase::StreamFrame`]; stored so readers can check.
    pub time_base: TimeBase,
    pub reference: TrackInfo,
    pub dub: TrackInfo,
    pub speed: SpeedModel,
    /// Matched intervals, ordered by dub time.
    pub segments: Vec<Segment>,
    /// Everything between, before and after the matched intervals.
    pub gaps: Vec<Gap>,
    /// Stage B anchors (dub-time order).
    pub anchors: Vec<Anchor>,
    /// Stage A windows (dub analysis time in the speed-scaled domain).
    pub coarse: Vec<CoarseWindow>,
    pub warnings: Vec<String>,
    pub timings: Timings,
    pub params: SyncParams,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeBase {
    /// See the module docs.
    StreamFrame,
}

/// Facts about one analysed track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TrackInfo {
    pub label: String,
    /// ffprobe stream index the PCM was decoded from.
    pub stream_index: u32,
    /// Native sample rate of the stream.
    pub rate: u32,
    /// Samples per access unit, if known.
    pub frame_samples: Option<u32>,
    /// Access units, if known.
    pub frame_count: Option<u64>,
    /// Samples (at `rate`) that the decoder did not output at the head:
    /// decoded sample `k` = stream sample `k + lead_samples`.
    pub lead_samples: i64,
    /// Stream start relative to the container's zero.
    pub container_delay_secs: f64,
    /// Stream duration in stream-frame time.
    pub duration_secs: f64,
}

impl TrackInfo {
    pub fn lead_secs(&self) -> f64 {
        self.lead_samples as f64 / self.rate.max(1) as f64
    }

    /// Stream sample (at the native rate) of a stream-frame time.
    pub fn sample_at(&self, t: f64) -> f64 {
        t * self.rate as f64
    }

    /// Access unit containing time `t` and the sample remainder in it.
    pub fn unit_at(&self, t: f64) -> Option<(i64, f64)> {
        let n = self.frame_samples? as f64;
        let s = self.sample_at(t);
        let u = (s / n).floor();
        Some((u as i64, s - u * n))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum SpeedKind {
    /// |slope − 1| < same-fps tolerance.
    Same,
    /// Snapped to a standard ratio.
    Standard,
    /// No standard ratio fits; the measured slope is applied but must be
    /// confirmed by the user.
    NonStandard,
    /// Piecewise speed: every segment has its own ratio
    /// ([`Segment::speed`], [`Segment::ratio`]); `applied` is 1.
    Variable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeedModel {
    pub kind: SpeedKind,
    /// `ref_t = applied · dub_t + offset` inside a segment.
    pub applied: f64,
    /// Name of the standard ratio (`"25/23.976"`, …) when snapped.
    pub ratio_name: Option<String>,
    /// Slope measured by Theil–Sen (in raw dub time).
    pub measured: f64,
    /// Speed tried for the coarse search (1 unless a ratio search won).
    pub search_speed: f64,
    pub anchors_used: usize,
    pub needs_confirmation: bool,
}

/// A refined (or not) segment edge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Boundary {
    /// Dub stream-frame time of the edge.
    pub dub_t: f64,
    /// The estimate before Stage E.
    pub coarse_dub_t: f64,
    pub refined: bool,
    /// Median match likelihood inside minus outside (0–1). Low = vague.
    pub contrast: f64,
    pub needs_review: bool,
    pub note: Option<String>,
}

/// The exact ratio of a segment (`ref_t = num/den · dub_t + offset`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentRatio {
    pub num: u64,
    pub den: u64,
    /// Candidate name (`"1.05"`, `"1/0.95"`, `"25/23.976"`), or None for
    /// a measured non-standard ratio.
    pub name: Option<String>,
}

impl SegmentRatio {
    pub fn value(&self) -> f64 {
        self.num as f64 / self.den as f64
    }
    pub fn is_one(&self) -> bool {
        self.num == self.den
    }
    pub fn label(&self) -> String {
        match &self.name {
            Some(n) => n.clone(),
            None => format!("{}/{}", self.num, self.den),
        }
    }
}

/// How a speed-changed segment was made, from the pitch of the dub's
/// bed against the reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PitchClass {
    /// Pitch moved with the speed (plain resample): fixed by resampling
    /// back with the exact ratio.
    Resampled,
    /// Pitch preserved (time-stretched): flagged for review, never fixed
    /// automatically.
    TempoChanged,
    /// The measurement cannot tell (little shared bed, tiny speed change).
    Uncertain,
}

/// Pitch measurement of one segment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentPitch {
    pub class: PitchClass,
    /// Dub pitch relative to the reference, semitones (+ = dub higher),
    /// with the dub only time-aligned (not resampled).
    pub measured_semitones: f64,
    /// What a plain resample by the segment ratio would show: 12·log2(speed).
    pub expected_semitones: f64,
    pub frames_used: usize,
    pub peak: f64,
    /// 0–1: how clearly the measurement picks one class.
    pub confidence: f64,
}

/// A matched interval `[dub_start, dub_end) ↔ [ref_start, ref_end)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub dub_start: f64,
    pub dub_end: f64,
    pub ref_start: f64,
    pub ref_end: f64,
    /// `ref_t = speed · dub_t + offset` inside the segment. Maps written
    /// before per-segment speed lack it; [`MatchMap::upgrade`] fills it from the global
    /// speed.
    #[serde(default)]
    pub speed: f64,
    /// The exact rational of `speed` (variable-speed maps; None when the
    /// speed is the global one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratio: Option<SegmentRatio>,
    /// Slope measured by Theil–Sen before snapping (variable-speed maps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured_speed: Option<f64>,
    /// 0–1 confidence in the ratio (variable-speed maps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_confidence: Option<f64>,
    /// Resampled vs tempo-changed (variable-speed maps, speed ≠ 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch: Option<SegmentPitch>,
    /// `ref_t − speed · dub_t` (seconds, stream-frame time).
    pub offset: f64,
    /// The offset as estimated from 8 kHz anchors only.
    pub offset_coarse: f64,
    /// True when the offset was re-measured at 48 kHz.
    pub offset_refined: bool,
    pub n_anchors: usize,
    pub n_strong: usize,
    pub median_psr: f64,
    /// Median absolute deviation of anchor offsets, ms.
    pub mad_ms: f64,
    /// 0–1.
    pub confidence: f64,
    pub start: Boundary,
    pub end: Boundary,
    /// Stretches inside the segment without strong anchors (dub time),
    /// bridged because both sides agree on the offset.
    pub weak_spans: Vec<(f64, f64)>,
}

impl Segment {
    pub fn dub_len(&self) -> f64 {
        self.dub_end - self.dub_start
    }
    pub fn ref_len(&self) -> f64 {
        self.ref_end - self.ref_start
    }
    /// Reference time of dub time `t` on this segment's line.
    pub fn dub_to_ref(&self, t: f64) -> f64 {
        self.speed * t + self.offset
    }
    /// Dub time of reference time `r` on this segment's line.
    pub fn ref_to_dub(&self, r: f64) -> f64 {
        (r - self.offset) / self.speed
    }
    /// Speed differs from 1 (beyond the same-fps tolerance).
    pub fn is_off_speed(&self) -> bool {
        (self.speed - 1.0).abs() >= 2e-5
    }
    /// The segment is time-stretched (or unclear) and must be reviewed.
    pub fn needs_pitch_review(&self) -> bool {
        self.is_off_speed()
            && self
                .pitch
                .as_ref()
                .is_some_and(|p| p.class != PitchClass::Resampled)
    }
    /// Short speed description (`×1.05 (1.05) resampled`).
    pub fn speed_label(&self) -> String {
        let mut s = format!("×{:.6}", self.speed);
        if let Some(r) = &self.ratio {
            s.push_str(&format!(" ({})", r.label()));
        }
        if let Some(p) = &self.pitch {
            s.push_str(&format!(" {}", p.class.label()));
        }
        s
    }
}

impl PitchClass {
    pub fn label(self) -> &'static str {
        match self {
            PitchClass::Resampled => "resampled",
            PitchClass::TempoChanged => "tempo-changed",
            PitchClass::Uncertain => "pitch-uncertain",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GapKind {
    /// Before the first match.
    Intro,
    /// After the last match.
    Outro,
    /// Dub has extra content (ad, studio credits, longer cut).
    Cut,
    /// Dub is missing content.
    Fill,
    /// Both sides have unmatched content.
    Replacement,
    /// Dub repeats content (ref intervals overlap).
    Overlap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GapAction {
    /// Cut `[dub_start, dub_end)` from the dub.
    CutDub,
    /// Fill `[ref_start, ref_end)` from the reference.
    FillFromRef,
    CutAndFill,
    /// Cut the dub's repeat: `[dub_start, dub_end)` already includes the
    /// repeated part.
    CutRepeat,
    /// Default is to ask (e.g. ref content beyond the dub's end).
    Ask,
    /// Nothing to do (below the tolerance).
    None,
}

/// What lies between matched intervals (diff-style).
///
/// `dub_*` / `ref_*` are the unmatched spans. For [`GapKind::Overlap`]
/// the reference span is empty and `overlap_secs` is the length of the
/// repeated content; `[dub_start, dub_end)` is then the whole span to cut
/// (the dub gap plus the repeat), and the following segment's start has
/// been moved past the repeat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Gap {
    pub kind: GapKind,
    pub action: GapAction,
    /// Index of the segment before / after (None at the ends).
    pub before: Option<usize>,
    pub after: Option<usize>,
    pub dub_start: f64,
    pub dub_end: f64,
    pub ref_start: f64,
    pub ref_end: f64,
    pub overlap_secs: f64,
    pub needs_review: bool,
}

impl Gap {
    pub fn dub_len(&self) -> f64 {
        self.dub_end - self.dub_start
    }
    pub fn ref_len(&self) -> f64 {
        self.ref_end - self.ref_start
    }
}

/// A Stage B fine anchor. Times are stream-frame time (dub raw, unscaled).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    /// Chunk start in the dub.
    pub dub_t: f64,
    /// Where it was found in the reference.
    pub ref_t: f64,
    pub psr: f64,
    /// PHAT β that produced it (1.0, or the retry β).
    pub beta: f64,
    /// PSR ≥ the strong threshold.
    pub strong: bool,
}

/// Wall-clock seconds per stage.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Timings {
    pub load: f64,
    pub fingerprint: f64,
    pub coarse: f64,
    pub anchors: f64,
    pub speed: f64,
    pub segment: f64,
    pub refine: f64,
    pub total: f64,
}

impl MatchMap {
    /// Fills fields that older maps lack (per-segment speed).
    pub fn upgrade(&mut self) {
        for s in &mut self.segments {
            if s.speed == 0.0 || !s.speed.is_finite() {
                s.speed = self.speed.applied;
            }
        }
    }

    /// True for a piecewise-speed map.
    pub fn is_variable(&self) -> bool {
        self.speed.kind == SpeedKind::Variable
    }

    /// Segment containing dub time `t`.
    pub fn segment_at_dub(&self, t: f64) -> Option<&Segment> {
        self.segments
            .iter()
            .find(|s| t >= s.dub_start && t < s.dub_end)
    }

    /// Maps a dub time to the reference, if it is inside a match.
    pub fn dub_to_ref(&self, t: f64) -> Option<f64> {
        self.segment_at_dub(t).map(|s| s.dub_to_ref(t))
    }

    /// Items that need a human look.
    pub fn review_count(&self) -> usize {
        self.segments
            .iter()
            .map(|s| s.start.needs_review as usize + s.end.needs_review as usize)
            .sum::<usize>()
            + self.gaps.iter().filter(|g| g.needs_review).count()
    }
}
