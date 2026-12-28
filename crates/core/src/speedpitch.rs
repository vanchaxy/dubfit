//! The pitch of a selected stretch for Check's Speed / tempo dialog:
//! the dub against the base over the selection, measured with the core's
//! pitch measurement (`sync::pitch`, as variable speed classifies its
//! segments). A pitch that moved with the speed (a resample: +0.73 semitone
//! for 25 → 23.976) asks for a
//! **speed change**; a pitch already corrected (about 0) for a **tempo
//! change**; too little shared bed or music is **uncertain**.
//!
//! The dub is only time-aligned to the base (never resampled), two ways:
//! from the selection start at the dialog's ratio, and through the current
//! edit list (when it differs). The one whose frames correlate better is
//! kept, so a stretch the edit list already plays at its speed and one
//! still drifting are both measured on matching frames.
//!
//! When that measurement is uncertain or near the line between its two
//! classes, a spectral second opinion renders the selection's dub both ways
//! and asks which one lines its spectrum up with the base's. The dialog's
//! picture lays each way on the base in match colours.

use anyhow::{Result, anyhow, bail};
use edl::Edl;
use patch::PcmSource;
use serde::{Deserialize, Serialize};
use sync::model::PitchClass;
use sync::pitch::{
    PitchParams, PitchResult, SpectralParams, SpectralVote, measure, mono, pitch_class, rms_db,
    spectral_vote, window_at,
};

use crate::editor as ed;
use crate::pipeline::{Session, take_pcm};

/// A measurement this close (semitones) to the line between its two
/// classes (halfway) also asks the spectrum.
pub const NEAR_LINE: f64 = 0.15;

/// The spectral vote reads at most this many seconds of the selection.
pub const VOTE_SECS: usize = 30;

/// The dialog's picture is at most this many seconds wide.
pub const PICTURE_SECS: usize = 10;

/// The dialog's picture: the base and the selection's dub three ways on one
/// grid (`editor_spectrogram`'s: base64 of `columns × bins` bytes,
/// column-major, low band first), drawn in match colours.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Picture {
    pub start: f64,
    pub end: f64,
    pub columns: usize,
    pub bins: usize,
    pub base: String,
    /// The dub resampled at the ratio (Speed change).
    pub speed: String,
    /// The dub at the ratio with its pitch kept (Tempo change).
    pub tempo: String,
    /// The dub as the edit list plays it now.
    pub as_is: String,
}

/// At most this many frame pairs are measured (evenly spread).
pub const MAX_FRAMES: usize = 240;

/// What the dialog shows and preselects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeedPitch {
    pub track: String,
    /// The selection (timeline seconds).
    pub start: f64,
    pub end: f64,
    /// The ratio asked about: output / dub duration, as `edit_range`
    /// `speed` takes it (25 → 23.976 is 1.0427: the dub ran fast).
    pub ratio: f64,
    /// What a resample by `ratio` moves the pitch: 12·log2(ratio).
    pub expected_semitones: f64,
    /// The dub's pitch against the base (+ = dub higher); `None` when
    /// nothing could be measured.
    pub measured_semitones: Option<f64>,
    /// `speed` (pitch moved: resample), `tempo` (pitch kept) or
    /// `uncertain`.
    pub suggest: String,
    /// 0–1: how clearly the measurement picks one.
    pub confidence: f64,
    pub frames_used: usize,
    pub peak: f64,
    /// `ratio` (from the selection start at the ratio) or `edl` (the
    /// current edit list).
    pub aligned_by: String,
    /// The answer in words.
    pub words: String,
    /// The spectral second opinion, when the pitch was uncertain or near
    /// the line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spectral: Option<SpectralVote>,
    /// The second opinion in words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spectral_words: Option<String>,
    /// What the dialog preselects (`speed` or `tempo`), if anything: the
    /// pitch when it is clear and the spectrum does not disagree, the
    /// spectrum's winner when the pitch is uncertain.
    pub preselect: Option<String>,
    /// The match picture, when asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<Picture>,
}

/// A choice's name in words.
fn choice_words(c: &str) -> &'static str {
    if c == "tempo" {
        "Tempo change"
    } else {
        "Speed change"
    }
}

/// Whether the pitch answer asks for a second opinion: it is uncertain, or
/// within [`NEAR_LINE`] of halfway between its classes.
pub fn needs_second_opinion(suggest: &str, measured: Option<f64>, expected: f64) -> bool {
    suggest == "uncertain" || measured.is_none_or(|m| (m - expected / 2.0).abs() < NEAR_LINE)
}

/// What to preselect and the second opinion's words: the spectrum never
/// overrides a clear pitch; when they disagree nothing is preselected.
pub fn spectral_words(
    suggest: &str,
    vote: Option<&SpectralVote>,
) -> (Option<String>, Option<String>) {
    let pitch = (suggest != "uncertain").then(|| suggest.to_string());
    let Some(v) = vote else {
        return (pitch, None);
    };
    match (&v.winner, &pitch) {
        (Some(w), Some(p)) if w != p => (
            None,
            Some(format!(
                "The pitch says {}, the spectrum lines up with {} ({:.0} % closer) — listen and choose",
                choice_words(p),
                choice_words(w),
                v.closer * 100.0
            )),
        ),
        (Some(w), _) => (
            Some(w.clone()),
            Some(format!(
                "Spectrum lines up with {} ({:.0} % closer)",
                choice_words(w),
                v.closer * 100.0
            )),
        ),
        (None, _) => (pitch, Some("Spectrum can't tell either".to_string())),
    }
}

/// The selection's 1 s blocks with the most sound in both: the indices of
/// at most `max` of `scores` (the quieter side's level, dBFS) above
/// `floor`, in time order.
pub fn loudest_blocks(scores: &[f64], max: usize, floor: f64) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..scores.len()).filter(|&i| scores[i] > floor).collect();
    idx.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
    idx.truncate(max);
    idx.sort_unstable();
    idx
}

/// The first of `len` consecutive blocks with the most sound in both (the
/// picture's span).
pub fn loudest_run(scores: &[f64], len: usize) -> usize {
    if scores.len() <= len {
        return 0;
    }
    (0..=scores.len() - len)
        .max_by(|&a, &b| {
            let s = |i: usize| scores[i..i + len].iter().map(|x| x.max(-90.0)).sum::<f64>();
            s(a).total_cmp(&s(b)).then(b.cmp(&a))
        })
        .unwrap_or(0)
}

/// The base and each way on one spectrogram grid: `cols` columns of `w`
/// seconds from `start`. Returns the base's bytes and one set per way.
pub fn preview_columns(
    sp: &ed::Spectro,
    start: f64,
    w: f64,
    cols: usize,
    base_at: &dyn Fn(f64) -> Vec<f32>,
    ways: &[&dyn Fn(f64) -> Vec<f32>],
) -> (Vec<u8>, Vec<Vec<u8>>) {
    let mut base = Vec::new();
    let mut out = Vec::new();
    for (k, way) in ways.iter().enumerate() {
        let (d, b) = ed::pair_columns(sp, start, w, cols, *way, base_at);
        if k == 0 {
            base = b;
        }
        out.push(d);
    }
    if ways.is_empty() {
        base = ed::pair_columns(sp, start, w, cols, base_at, |_| Vec::new()).0;
    }
    (base, out)
}

/// A mono window of `n` samples of `src` centred on stream second `secs`,
/// read every `step` samples (1 = as it is; `1/ratio` = resampled back by
/// the ratio).
pub fn window_of(src: &dyn PcmSource, secs: f64, n: usize, step: f64) -> Vec<f32> {
    let rate = src.rate() as f64;
    let span = (n as f64 * step).ceil() as i64 + 4;
    let c = secs * rate;
    let s0 = (c - span as f64 / 2.0).floor() as i64;
    let v = mono(&src.read(s0, span as usize), src.channels());
    window_at(&v, c - s0 as f64, n, step)
}

/// The spectral vote over the selection's chosen columns: the base at output
/// second `t`, the dub at `map(t)`.
pub fn vote_on(
    dub: &dyn PcmSource,
    reference: &dyn PcmSource,
    times: &[f64],
    map: &dyn Fn(f64) -> Option<f64>,
    ratio: f64,
) -> SpectralVote {
    let p = SpectralParams::default();
    let n = p.window;
    let base_at = |t: f64| window_of(reference, t, n, 1.0);
    let dub_at = |t: f64, step: f64| match map(t) {
        Some(d) => window_of(dub, d, n, step),
        None => vec![0.0; n],
    };
    spectral_vote(&base_at, &dub_at, times, ratio, dub.rate(), &p)
}

/// The 1 s blocks of `[start, end)` and their score: the quieter side's
/// level over the block's middle half second (`None` where the dub is not
/// played).
pub fn block_scores(
    dub: &dyn PcmSource,
    reference: &dyn PcmSource,
    start: f64,
    end: f64,
    map: &dyn Fn(f64) -> Option<f64>,
) -> Vec<f64> {
    let n = ((end - start).floor() as usize).max(1);
    let half = (reference.rate() / 2) as usize;
    (0..n)
        .map(|k| {
            let t = start + k as f64 + 0.5;
            let Some(d) = map(t) else { return -200.0 };
            let r = |src: &dyn PcmSource, at: f64| {
                let s = ((at - 0.25) * src.rate() as f64).round() as i64;
                rms_db(&mono(&src.read(s, half), src.channels()))
            };
            r(reference, t).min(r(dub, d))
        })
        .collect()
}

/// The classification's name for the dialog.
fn suggest_of(c: PitchClass) -> &'static str {
    match c {
        PitchClass::Resampled => "speed",
        PitchClass::TempoChanged => "tempo",
        PitchClass::Uncertain => "uncertain",
    }
}

/// The answer in words.
pub fn speed_pitch_words(
    suggest: &str,
    measured: Option<f64>,
    expected: f64,
    frames: usize,
) -> String {
    let st = |x: f64| {
        if x.abs() < 0.005 {
            "0.00 st".to_string()
        } else {
            format!("{}{:.2} st", if x < 0.0 { "−" } else { "+" }, x.abs())
        }
    };
    match (suggest, measured) {
        ("speed", Some(m)) => format!(
            "Measured {} against the base — the pitch moved with the speed (a resample moves it {}): Speed change",
            st(m),
            st(expected)
        ),
        ("tempo", Some(m)) => format!(
            "Measured {} against the base — the pitch is already corrected: Tempo change",
            st(m)
        ),
        (_, Some(m)) if frames >= 8 => format!(
            "Uncertain: measured {} (a resample would be {}, corrected 0) — listen and choose",
            st(m),
            st(expected)
        ),
        _ => format!(
            "Uncertain: too little shared bed or music in the selection ({frames} usable frames) — listen and choose"
        ),
    }
}

/// Frame centres (output seconds) over `[start, end]`: one per hop, at
/// most `max`, evenly spread; none when the stretch is shorter than a
/// frame.
pub fn frame_centres(start: f64, end: f64, frame_secs: f64, hop_secs: f64, max: usize) -> Vec<f64> {
    let half = frame_secs / 2.0;
    let span = end - start - frame_secs;
    if span < 0.0 {
        return Vec::new();
    }
    let n = ((span / hop_secs).floor() as usize + 1).min(max).max(1);
    let step = if n > 1 { span / (n - 1) as f64 } else { 0.0 };
    (0..n).map(|i| start + half + i as f64 * step).collect()
}

/// The dub stream second the edit list plays at output second `t`
/// (`None` on fills, mutes and silences).
fn edl_dub_at(edl: &Edl, t: f64) -> Option<f64> {
    let rate = edl.rate as f64;
    let s = (t * rate).round() as edl::Samples;
    let i = edl.item_at(s)?;
    edl.items[i].dub_pos(s).map(|d| d / rate)
}

/// The pitch of `dub` against `reference` over frames centred at
/// `centres` (output seconds, the reference's stream time), each dub frame
/// at `map(t)` (dub stream seconds; `None` skips the frame). Only time
/// alignment: the dub is never resampled.
pub fn measure_stretch(
    dub: &dyn PcmSource,
    reference: &dyn PcmSource,
    centres: &[f64],
    map: &dyn Fn(f64) -> Option<f64>,
    pp: &PitchParams,
) -> PitchResult {
    let half = pp.fft as f64 / dub.rate() as f64 / 2.0;
    let frame = |src: &dyn PcmSource, at: f64| {
        mono(
            &src.read(((at - half) * src.rate() as f64).round() as i64, pp.fft),
            src.channels(),
        )
    };
    let frames = centres.iter().filter_map(|&t| {
        let d = map(t)?;
        Some((frame(dub, d), frame(reference, t)))
    });
    measure(frames, dub.rate(), pp)
}

/// The measurement's parameters (as variable speed's segments).
pub fn probe_params() -> PitchParams {
    PitchParams {
        max_semitones: 2.0,
        cents_step: 2.0,
        max_frames: MAX_FRAMES,
        ..PitchParams::default()
    }
}

impl Session {
    /// Measures the selection `[start, end]` (timeline seconds) of fit
    /// `track` against its base for a speed change by `ratio` (output /
    /// dub duration). Reads only the frames it measures.
    pub fn speed_pitch(
        &mut self,
        track: &str,
        start: f64,
        end: f64,
        ratio: f64,
        picture: bool,
    ) -> Result<SpeedPitch> {
        if !(0.5..=2.0).contains(&ratio) {
            bail!("ratio {ratio:.4} outside 0.5–2");
        }
        if end - start < 1.0 {
            bail!("select at least a second of the dub");
        }
        self.select_fit(Some(track))?;
        let edl = self.edl()?.clone();
        let d0 = edl_dub_at(&edl, start).ok_or_else(|| {
            anyhow!("the selection starts on original audio or silence: start it on the dub")
        })?;
        let (mut rt, mut dt) = self.load_tracks()?;
        let reference = take_pcm(&mut rt)?;
        let dub = take_pcm(&mut dt)?;
        let rate = dub.rate();
        let pp = probe_params();
        let fsecs = pp.fft as f64 / rate as f64;
        let centres = frame_centres(start, end, fsecs, pp.hop as f64 / rate as f64, MAX_FRAMES);
        let run = |map: &dyn Fn(f64) -> Option<f64>| -> PitchResult {
            measure_stretch(&dub, &reference, &centres, map, &pp)
        };
        let by_ratio = run(&|t| Some(d0 + (t - start) / ratio));
        // The edit list's own mapping, when it plays the stretch otherwise.
        let differs = centres.iter().any(|&t| {
            edl_dub_at(&edl, t).is_none_or(|d| (d - (d0 + (t - start) / ratio)).abs() > 0.05)
        });
        let by_edl = differs.then(|| run(&|t| edl_dub_at(&edl, t)));
        let (res, aligned) = match by_edl {
            Some(e)
                if e.frames_used >= 8 && (e.peak > by_ratio.peak || by_ratio.frames_used < 8) =>
            {
                (e, "edl")
            }
            _ => (by_ratio, "ratio"),
        };
        let expected = 12.0 * ratio.log2();
        let tol = sync::VSpeedParams::default().pitch_tolerance;
        let (class, confidence) = pitch_class(&res, expected, tol);
        let m = res.offset_semitones;
        let measured = (m.is_finite() && res.frames_used > 0).then_some(m);
        let suggest = suggest_of(class);
        // The dub mapping the pitch was measured on.
        let map: Box<dyn Fn(f64) -> Option<f64> + '_> = if aligned == "edl" {
            Box::new(|t| edl_dub_at(&edl, t))
        } else {
            Box::new(move |t| Some(d0 + (t - start) / ratio))
        };
        let need = needs_second_opinion(suggest, measured, expected);
        let scores = if need || picture {
            block_scores(&dub, &reference, start, end, &*map)
        } else {
            Vec::new()
        };
        let sparams = SpectralParams::default();
        let spectral = need.then(|| {
            let times: Vec<f64> = loudest_blocks(&scores, VOTE_SECS, sparams.floor_db)
                .into_iter()
                .flat_map(|b| {
                    let b0 = start + b as f64;
                    (0..100).map(move |k| b0 + 0.005 + k as f64 * sparams.hop_secs)
                })
                .filter(|&t| t < end)
                .collect();
            vote_on(&dub, &reference, &times, &*map, ratio)
        });
        let (preselect, spectral_words) = spectral_words(suggest, spectral.as_ref());
        let picture = picture.then(|| {
            let first = loudest_run(&scores, PICTURE_SECS);
            let ps = start + first as f64;
            let pe = (ps + PICTURE_SECS as f64).min(end);
            let cols = (((pe - ps) / 0.02).round() as usize).clamp(1, 500);
            let bins = 48;
            let n = ed::Spectro::SIZE;
            let sp = ed::Spectro::new(rate, bins);
            let base_at = |t: f64| window_of(&reference, t, n, 1.0);
            let way = |step: f64| {
                let map = &map;
                let dub = &dub;
                move |t: f64| match map(t) {
                    Some(d) => window_of(dub, d, n, step),
                    None => vec![0.0; n],
                }
            };
            let speed_way = way(1.0 / ratio);
            let tempo_way = way(1.0);
            let as_is = |t: f64| match edl_dub_at(&edl, t) {
                Some(d) => window_of(&dub, d, n, 1.0),
                None => vec![0.0; n],
            };
            let (b, w) = preview_columns(
                &sp,
                ps,
                (pe - ps) / cols as f64,
                cols,
                &base_at,
                &[&speed_way, &tempo_way, &as_is],
            );
            Picture {
                start: ps,
                end: pe,
                columns: cols,
                bins,
                base: ed::base64(&b),
                speed: ed::base64(&w[0]),
                tempo: ed::base64(&w[1]),
                as_is: ed::base64(&w[2]),
            }
        });
        Ok(SpeedPitch {
            track: track.into(),
            start,
            end,
            ratio,
            expected_semitones: expected,
            measured_semitones: measured,
            suggest: suggest.into(),
            confidence,
            frames_used: res.frames_used,
            peak: if res.peak.is_finite() { res.peak } else { 0.0 },
            aligned_by: aligned.into(),
            words: speed_pitch_words(suggest, measured, expected, res.frames_used),
            spectral,
            spectral_words,
            preselect,
            picture,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_spread_over_the_selection() {
        let c = frame_centres(10.0, 20.0, 0.34, 0.17, 240);
        assert_eq!(c.len(), 57);
        assert!((c[0] - 10.17).abs() < 1e-9);
        assert!((c.last().unwrap() - 19.83).abs() < 1e-9);
        assert_eq!(frame_centres(0.0, 3600.0, 0.34, 0.17, 240).len(), 240);
        assert!(frame_centres(0.0, 0.2, 0.34, 0.17, 240).is_empty());
    }

    #[test]
    fn words_say_what_to_choose() {
        let e = 0.725;
        assert_eq!(
            speed_pitch_words("speed", Some(0.71), e, 60),
            "Measured +0.71 st against the base — the pitch moved with the speed (a resample moves it +0.72 st): Speed change"
        );
        assert_eq!(
            speed_pitch_words("tempo", Some(-0.02), e, 60),
            "Measured −0.02 st against the base — the pitch is already corrected: Tempo change"
        );
        assert!(speed_pitch_words("tempo", Some(-0.0001), e, 60).starts_with("Measured 0.00 st"));
        assert!(
            speed_pitch_words("uncertain", Some(0.4), e, 60)
                .starts_with("Uncertain: measured +0.40 st")
        );
        assert!(
            speed_pitch_words("uncertain", None, e, 3).contains("too little shared bed or music")
        );
    }

    fn vote(winner: Option<&str>, closer: f64) -> SpectralVote {
        SpectralVote {
            speed: 1.0,
            tempo: 1.0,
            winner: winner.map(String::from),
            closer,
            columns: 3000,
            speed_shift: 0.0,
            tempo_shift: 0.0,
        }
    }

    /// The spectrum's winner is preselected when the pitch is
    /// uncertain; it never overrides a clear pitch (a disagreement
    /// preselects nothing); "can't tell" leaves the pitch's answer.
    #[test]
    fn spectral_words() {
        let e = 0.725;
        assert!(needs_second_opinion("uncertain", Some(0.7), e));
        assert!(needs_second_opinion("speed", Some(0.5), e), "near the line");
        assert!(!needs_second_opinion("speed", Some(0.71), e));
        assert!(needs_second_opinion("tempo", None, e));
        assert_eq!(
            super::spectral_words("uncertain", Some(&vote(Some("speed"), 0.12))),
            (
                Some("speed".into()),
                Some("Spectrum lines up with Speed change (12 % closer)".into())
            )
        );
        assert_eq!(
            super::spectral_words("uncertain", Some(&vote(Some("tempo"), 0.3))).0,
            Some("tempo".into())
        );
        assert_eq!(
            super::spectral_words("uncertain", Some(&vote(None, 0.03))),
            (None, Some("Spectrum can't tell either".into()))
        );
        assert_eq!(
            super::spectral_words("speed", Some(&vote(None, 0.03))).0,
            Some("speed".into())
        );
        let (pre, w) = super::spectral_words("speed", Some(&vote(Some("tempo"), 0.2)));
        assert_eq!(pre, None, "a disagreement preselects nothing");
        assert_eq!(
            w.unwrap(),
            "The pitch says Speed change, the spectrum lines up with Tempo change (20 % closer) — listen and choose"
        );
        assert_eq!(
            super::spectral_words("tempo", None),
            (Some("tempo".into()), None)
        );
        assert_eq!(super::spectral_words("uncertain", None), (None, None));
    }

    /// The loudest blocks in time order and the loudest 10 s run.
    #[test]
    fn blocks_with_the_most_sound_in_both() {
        let s = [-60.0, -20.0, -30.0, -10.0, -200.0, -25.0];
        assert_eq!(loudest_blocks(&s, 3, -50.0), vec![1, 3, 5]);
        assert_eq!(loudest_blocks(&s, 30, -50.0), vec![1, 2, 3, 5]);
        assert_eq!(loudest_run(&s, 2), 2);
        assert_eq!(loudest_run(&s, 10), 0);
    }

    /// The base and the three ways on one grid; a way that is the base
    /// itself gives the base's columns.
    #[test]
    fn preview_columns_for_each_way() {
        let sp = ed::Spectro::new(48_000, 16);
        let tone = |f: f32| {
            move |t: f64| -> Vec<f32> {
                let c = (t * 48_000.0) as i64 - ed::Spectro::SIZE as i64 / 2;
                (0..ed::Spectro::SIZE as i64)
                    .map(|i| 0.3 * ((c + i) as f32 * std::f32::consts::TAU * f / 48_000.0).sin())
                    .collect()
            }
        };
        let base = tone(440.0);
        let same = tone(440.0);
        let high = tone(470.0);
        let none = |_t: f64| vec![0.0f32; ed::Spectro::SIZE];
        let (b, w) = preview_columns(&sp, 5.0, 0.1, 10, &base, &[&same, &high, &none]);
        assert_eq!(b.len(), 160);
        assert_eq!(w.len(), 3);
        assert!(w.iter().all(|x| x.len() == 160));
        assert_eq!(w[0], b);
        assert_eq!(ed::match_share(&b, &w[0]), Some(1.0));
        assert_eq!(ed::match_share(&b, &w[2]), Some(0.0));
    }

    /// A local resample (`window_of` with step 1/ratio) moves a tone down
    /// by the ratio.
    #[test]
    fn a_window_read_slower_moves_the_pitch() {
        let pcm = patch::VecPcm {
            channels: 1,
            rate: 48_000,
            lead: 0,
            data: (0..96_000)
                .map(|i| (i as f32 * std::f32::consts::TAU * 1000.0 / 48_000.0).sin())
                .collect(),
        };
        let w = window_of(&pcm, 1.0, 4800, 0.5);
        // 1 kHz read at half speed: 500 Hz, 96 samples per period.
        let zc = w.windows(2).filter(|p| p[0] <= 0.0 && p[1] > 0.0).count();
        assert!(
            (49..=51).contains(&zc),
            "{zc} rising crossings in 4800 samples"
        );
    }
}
