//! Import findings in a releaser's words.
//!
//! [`crate::diagnose`] measures; this module judges each finding by what it
//! changes for the release and says it in plain words. Findings that change
//! nothing are hidden; every warning and error says what to do. The raw
//! message stays as [`Note::detail`].

use serde::{Deserialize, Serialize};

use crate::diagnose::{Finding, FindingKind, Severity};
use crate::model::{AudioCodec, AudioInfo, SourceInfo};

/// What Sync measured for the audio of one file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum MeasuredSpeed {
    /// Every fit of the file runs at the base's speed.
    Same,
    /// A constant speed change, e.g. "24/23.976"; `ratio` is dub/base
    /// duration when known.
    Ratio { name: String, ratio: Option<f64> },
    /// The speed changes inside the file.
    Variable,
}

/// What the words depend on besides the findings themselves.
#[derive(Debug, Clone, Default)]
pub struct NoteContext {
    /// The file is the base (its audio is a reference or kept as it is).
    pub is_base: bool,
    /// Sync's result for the file's fits; None before Sync.
    pub speed: Option<MeasuredSpeed>,
}

/// One finding in words.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub kind: FindingKind,
    pub severity: Severity,
    pub stream: Option<u32>,
    /// The plain sentence for a releaser.
    pub text: String,
    /// The measurement behind it (the raw finding's message).
    pub detail: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub at_secs: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
}

/// How a decode-length difference is explained.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DecodeOffset {
    /// The 48 kHz preview's resample rounding (a few samples): nothing.
    Rounding,
    /// The decoder skipped the codec's priming: the container's declared
    /// delay or whole frames at the start, in the stream's samples. The
    /// app takes it as the decoder lead, so nothing shifts.
    Priming { samples: u32, frames: u32 },
    /// The encoder's padding at the end that the container declares
    /// (MP4), left out by the decoder: in the stream's samples. The app
    /// doesn't take it as a lead, so nothing shifts.
    EndPadding { samples: u64, ms: f64 },
    /// Neither: the stream's samples missing (positive) or extra
    /// (negative), and that in ms.
    Unexplained { samples: f64, ms: f64 },
}

/// Preview samples (48 kHz) within which a difference is the resample's
/// rounding.
pub const ROUNDING_SAMPLES: i64 = 2;
/// Stream samples within which a gap matches the priming.
const PRIMING_TOLERANCE: f64 = 2.0;

/// Explains `diff48` (frame index minus decoded preview length, in 48 kHz
/// preview samples) from the stream's codec and container data.
pub fn decode_offset(diff48: i64, audio: &AudioInfo) -> DecodeOffset {
    if diff48.abs() <= ROUNDING_SAMPLES {
        return DecodeOffset::Rounding;
    }
    let sr = audio.sample_rate.max(1) as f64;
    let native = diff48 as f64 * sr / 48_000.0;
    if native > 0.0 {
        if let (Some(n), Some(f)) = (audio.frame_count, audio.frame_samples) {
            let end = audio.end_padding(n * f as u64, f);
            if end > 0 && (native - end as f64).abs() <= PRIMING_TOLERANCE {
                return DecodeOffset::EndPadding {
                    samples: end,
                    ms: end as f64 / sr * 1000.0,
                };
            }
        }
        if let Some(p) = audio.initial_padding
            && (native - p as f64).abs() <= PRIMING_TOLERANCE
        {
            let frames = audio.frame_samples.map_or(0, |f| p / f.max(1));
            return DecodeOffset::Priming { samples: p, frames };
        }
        if let Some(f) = audio.frame_samples.filter(|&f| f > 0) {
            let k = (native / f as f64).round();
            if k >= 1.0 && (native - k * f as f64).abs() <= PRIMING_TOLERANCE {
                return DecodeOffset::Priming {
                    samples: k as u32 * f,
                    frames: k as u32,
                };
            }
        }
    }
    DecodeOffset::Unexplained {
        samples: native,
        ms: native / sr * 1000.0,
    }
}

/// `12:03` or `1:02:03`.
pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn times(at: &[f64], total: usize) -> String {
    let shown: Vec<String> = at.iter().take(5).map(|&t| clock(t)).collect();
    let more = total.saturating_sub(shown.len());
    if shown.is_empty() {
        String::new()
    } else if more > 0 {
        format!(" at {} and {more} more", shown.join(", "))
    } else {
        format!(" at {}", shown.join(", "))
    }
}

fn plural(n: u64, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// The codec's name for people.
pub fn codec_name(c: &AudioCodec) -> String {
    match c {
        AudioCodec::Ac3 => "AC-3".into(),
        AudioCodec::Eac3 { .. } => "E-AC-3".into(),
        AudioCodec::Dts { .. } => "DTS".into(),
        AudioCodec::Aac { .. } => "AAC".into(),
        AudioCodec::TrueHd => "TrueHD".into(),
        AudioCodec::Flac => "FLAC".into(),
        AudioCodec::Pcm => "PCM".into(),
        AudioCodec::Opus => "Opus".into(),
        AudioCodec::Other { name } => name.to_uppercase(),
    }
}

/// Clipping up to this many full-scale samples is harmless.
pub const CLIPPING_INFO_MAX: f64 = 10.0;
/// Leading silence from this long is a warning.
pub const LEADING_SILENCE_WARN_SECS: f64 = 1.0;

/// The findings of one file in words; hidden findings are left out.
pub fn notes(findings: &[Finding], info: &SourceInfo, ctx: &NoteContext) -> Vec<Note> {
    findings.iter().filter_map(|f| note(f, info, ctx)).collect()
}

/// One finding in words, or None when it changes nothing here.
pub fn note(f: &Finding, info: &SourceInfo, ctx: &NoteContext) -> Option<Note> {
    let audio = f
        .stream
        .and_then(|i| info.stream(i))
        .and_then(|s| s.audio.as_ref());
    let v = f.value.unwrap_or(0.0);
    let (severity, text) = match f.kind {
        FindingKind::DecodeLength => {
            let a = audio?;
            match decode_offset(v.round() as i64, a) {
                DecodeOffset::Rounding => return None,
                DecodeOffset::Priming { frames, samples } => (
                    Severity::Info,
                    if matches!(a.codec, AudioCodec::Aac { .. }) && frames <= 1 {
                        "AAC priming frame skipped (normal).".to_string()
                    } else if matches!(a.codec, AudioCodec::Aac { .. }) {
                        format!("AAC priming skipped ({samples} samples, normal).")
                    } else {
                        format!(
                            "The decoder skips the first {} (normal); the app accounts for it.",
                            plural(frames as u64, "frame", "frames")
                        )
                    },
                ),
                DecodeOffset::EndPadding { ms, .. } => (
                    Severity::Info,
                    format!(
                        "The file marks its last {ms:.1} ms as encoder padding; the decode \
                         leaves it out (normal)."
                    ),
                ),
                DecodeOffset::Unexplained { ms, .. } if ms > 0.0 => (
                    Severity::Warning,
                    format!(
                        "Decodes {ms:.1} ms shorter than its audio frames hold (not a whole \
                         frame). The app takes the gap as being at the start, so this track's \
                         cuts may sit up to {ms:.1} ms off. Check the final sync after Render."
                    ),
                ),
                DecodeOffset::Unexplained { ms, .. } => (
                    Severity::Warning,
                    format!(
                        "Decodes {:.1} ms longer than its audio frames hold. The app takes the \
                         extra as being at the end; if it is at the start, this track's cuts \
                         may sit up to {:.1} ms off. Check the final sync after Render.",
                        -ms, -ms
                    ),
                ),
            }
        }
        FindingKind::NotIndexable => {
            if ctx.is_base {
                return None;
            }
            let codec = audio.map_or("This codec".to_string(), |a| codec_name(&a.codec));
            match audio.map(|a| &a.codec) {
                Some(AudioCodec::Flac | AudioCodec::Pcm | AudioCodec::TrueHd) => (
                    Severity::Info,
                    format!(
                        "{codec} can't be cut frame by frame: a fit with a speed change \
                         re-encodes the whole track; a same-speed fit isn't possible yet."
                    ),
                ),
                _ => (
                    Severity::Warning,
                    format!(
                        "{codec} can't be fitted here: it can't be cut frame by frame and the \
                         app has no {codec} encoder. Keep it only if it already matches the \
                         base, or use another release of this dub."
                    ),
                ),
            }
        }
        FindingKind::FpsHint => {
            let d = |r: f64| (v - r).abs().min((v - 1.0 / r).abs());
            let label = crate::diagnose::SPEED_RATIOS
                .iter()
                .min_by(|a, b| d(a.0).total_cmp(&d(b.0)))
                .map_or("", |x| x.1);
            match &ctx.speed {
                None => (
                    Severity::Info,
                    format!(
                        "May run at a different speed than the base ({label}?) — Sync will check."
                    ),
                ),
                Some(MeasuredSpeed::Same) => return None,
                Some(MeasuredSpeed::Variable) => (
                    Severity::Info,
                    "Sync found the speed changing inside this file; its sections are fitted \
                     one by one (see Sync)."
                        .to_string(),
                ),
                Some(MeasuredSpeed::Ratio { name, ratio }) => {
                    let r = ratio.unwrap_or(v);
                    let pct = (1.0 / r - 1.0) * 100.0;
                    let dir = if pct >= 0.0 { "faster" } else { "slower" };
                    (
                        Severity::Warning,
                        format!(
                            "Plays {:.1} % {dir} than the base (Sync measured {name}). Render \
                             retimes it, so it is re-encoded; listen to the voices' pitch on \
                             Check.",
                            pct.abs()
                        ),
                    )
                }
            }
        }
        FindingKind::FirstFrameSilent => {
            // Only a DTS fit copies a silent frame; the base is never fitted.
            if ctx.is_base || !matches!(audio?.codec, AudioCodec::Dts { .. }) {
                return None;
            }
            (
                Severity::Info,
                "The first DTS frame is silent: the fit copies it where it needs silence."
                    .to_string(),
            )
        }
        FindingKind::Clipping => {
            let n = v as u64;
            let peak = f
                .message
                .rsplit("peak ")
                .next()
                .filter(|_| f.message.contains("peak "))
                .unwrap_or("")
                .trim();
            if v <= CLIPPING_INFO_MAX {
                (
                    Severity::Info,
                    format!(
                        "Touches full scale {} (peak {peak}) — harmless.",
                        plural(n, "time", "times")
                    ),
                )
            } else {
                (
                    Severity::Warning,
                    format!(
                        "Clips {} (peaks at full scale, {peak}){}. That's in the source; listen \
                         there on Check, and prefer another release of this dub if it sounds \
                         distorted.",
                        plural(n, "time", "times"),
                        times(&f.at_secs, n as usize)
                    ),
                )
            }
        }
        FindingKind::CrcErrors => {
            let n = v as u64;
            (
                Severity::Error,
                format!(
                    "{} damaged{}. Listen there on Check; if it clicks, take that part from \
                     another release of this dub.",
                    plural(n, "audio frame", "audio frames"),
                    times(&f.at_secs, n as usize)
                ),
            )
        }
        FindingKind::MixedParams => {
            let what = f
                .message
                .split_once('(')
                .and_then(|(_, r)| r.split_once(')'))
                .map_or("its settings", |(w, _)| w);
            let n = v as u64;
            if f.severity >= Severity::Warning {
                (
                    Severity::Warning,
                    format!(
                        "Settings change inside the stream ({what}){} — some players change \
                         volume or drop out there. Listen there on Check.",
                        times(&f.at_secs, n as usize)
                    ),
                )
            } else {
                (
                    Severity::Info,
                    format!(
                        "Settings change inside the stream ({what}){} — usually harmless.",
                        times(&f.at_secs, n as usize)
                    ),
                )
            }
        }
        FindingKind::Junk => {
            let tail = f.message.contains("truncated tail");
            let lead = f.message.contains("leading garbage");
            let where_ = match (lead, tail) {
                (true, true) => " (at the start and a cut-off end)",
                (true, false) => " (at the start)",
                (false, true) => " (a cut-off end)",
                _ => "",
            };
            (
                Severity::Warning,
                format!(
                    "{} of data that isn't audio{where_}; it is skipped. Check that the dub \
                     plays to its end.",
                    plural(v as u64, "byte", "bytes")
                ),
            )
        }
        FindingKind::LeadingSilence => {
            if v >= LEADING_SILENCE_WARN_SECS {
                (
                    Severity::Warning,
                    format!(
                        "Starts with {v:.1} s of silence. Sync places it; if the dub seems to \
                         start late, check its opening on Check."
                    ),
                )
            } else {
                (Severity::Info, format!("Starts with {v:.2} s of silence."))
            }
        }
        FindingKind::DualMono => (
            Severity::Info,
            "Left and right are identical — mono in stereo. Consider 1.0 for an \
             original-language track."
                .to_string(),
        ),
        FindingKind::ContainerDelay => (
            Severity::Info,
            format!(
                "The audio starts {:.0} ms {} the file's start; Sync accounts for it.",
                v.abs(),
                if v >= 0.0 { "after" } else { "before" }
            ),
        ),
        FindingKind::ContainerWarning => (
            Severity::Warning,
            format!(
                "mkvmerge reports a problem with the file ({}). Check that it plays through; \
                 remux it if not.",
                f.message.trim_start_matches("mkvmerge: ")
            ),
        ),
    };
    Some(Note {
        kind: f.kind,
        severity,
        stream: f.stream,
        text,
        detail: f.message.clone(),
        at_secs: f.at_secs.clone(),
        value: f.value,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{StreamInfo, StreamKind};

    fn audio(codec: AudioCodec, sr: u32, frame: Option<u32>, padding: Option<u32>) -> AudioInfo {
        AudioInfo {
            codec,
            sample_rate: sr,
            channels: 2,
            layout: None,
            bitrate: None,
            frame_samples: frame,
            frame_count: None,
            dialnorm: None,
            bsmod: None,
            mix_levels: None,
            drc_present: None,
            container_delay_ns: 0,
            initial_padding: padding,
            declared_samples: None,
            first_frame_silent: None,
            atmos: false,
            dts_express: false,
        }
    }

    fn aac() -> AudioCodec {
        AudioCodec::Aac {
            profile: Some("LC".into()),
        }
    }

    fn file(a: AudioInfo) -> SourceInfo {
        SourceInfo {
            container: "matroska,webm".into(),
            mkv_container: None,
            duration_secs: Some(1400.0),
            size: 0,
            bit_rate: None,
            title: None,
            streams: vec![StreamInfo {
                index: 1,
                kind: StreamKind::Audio,
                codec: "aac".into(),
                codec_long: None,
                profile: None,
                lang: None,
                title: None,
                default: true,
                forced: false,
                fps: None,
                start_secs: None,
                duration_secs: None,
                frame_count: None,
                mkv_track_id: None,
                mkv_codec_id: None,
                audio: Some(a),
            }],
            mkv_warnings: Vec::new(),
        }
    }

    fn finding(kind: FindingKind, stream: Option<u32>, value: f64) -> Finding {
        let mut f = Finding::new(kind, Severity::Warning, stream, "raw".into());
        f.value = Some(value);
        f
    }

    fn dub() -> NoteContext {
        NoteContext::default()
    }

    fn base() -> NoteContext {
        NoteContext {
            is_base: true,
            speed: None,
        }
    }

    #[test]
    fn whole_priming_frame_is_info() {
        // AAC 48 kHz in Matroska declares 1024 samples of priming; ffmpeg
        // skips that frame.
        let a = audio(aac(), 48_000, Some(1024), Some(1024));
        let f = finding(FindingKind::DecodeLength, Some(1), 1024.0);
        let n = note(&f, &file(a), &dub()).unwrap();
        assert_eq!(n.severity, Severity::Info);
        assert_eq!(n.text, "AAC priming frame skipped (normal).");
        assert_eq!(n.detail, "raw");
        // No declared delay, but one whole frame: still the priming.
        let a = audio(aac(), 48_000, Some(1024), None);
        assert_eq!(note(&f, &file(a), &dub()).unwrap().severity, Severity::Info);
        // 44.1 kHz: one frame is 1114.6 preview samples.
        let a = audio(aac(), 44_100, Some(1024), None);
        for d in [1114.0, 1115.0] {
            let f = finding(FindingKind::DecodeLength, Some(1), d);
            let n = note(&f, &file(a.clone()), &dub()).unwrap();
            assert_eq!(n.text, "AAC priming frame skipped (normal).", "{d}");
        }
    }

    #[test]
    fn resample_rounding_is_hidden() {
        // 44.1 kHz: the preview has one sample more than the index implies.
        let a = audio(aac(), 44_100, Some(1024), None);
        for d in [-1.0, 1.0, 2.0, -2.0] {
            let f = finding(FindingKind::DecodeLength, Some(1), d);
            assert!(note(&f, &file(a.clone()), &dub()).is_none(), "{d}");
        }
        assert_eq!(decode_offset(-1, &a), DecodeOffset::Rounding);
    }

    #[test]
    fn a_fractional_gap_is_a_warning_with_ms() {
        let a = audio(aac(), 48_000, Some(1024), None);
        let f = finding(FindingKind::DecodeLength, Some(1), 494.0);
        let n = note(&f, &file(a.clone()), &dub()).unwrap();
        assert_eq!(n.severity, Severity::Warning);
        assert!(n.text.contains("10.3 ms shorter"), "{}", n.text);
        assert!(n.text.contains("Check the final sync after Render"));
        assert_eq!(n.value, Some(494.0));
        // A declared delay that doesn't match the gap explains nothing.
        let a = audio(aac(), 48_000, Some(1024), Some(1024));
        assert!(matches!(
            decode_offset(494, &a),
            DecodeOffset::Unexplained { .. }
        ));
        // Extra samples beyond rounding.
        let f = finding(FindingKind::DecodeLength, Some(1), -480.0);
        let n = note(&f, &file(a), &dub()).unwrap();
        assert!(n.text.contains("10.0 ms longer"), "{}", n.text);
        // A whole-frame gap of another codec is the decoder's lead.
        let a = audio(AudioCodec::Eac3 { joc: false }, 48_000, Some(1536), None);
        let f = finding(FindingKind::DecodeLength, Some(1), 1536.0);
        let n = note(&f, &file(a), &dub()).unwrap();
        assert_eq!(n.severity, Severity::Info);
        assert!(n.text.contains("first 1 frame"), "{}", n.text);
    }

    #[test]
    fn declared_end_padding_is_info() {
        // An MP4 with AAC 48 kHz: 68133 frames, the edit list ends 494
        // samples before the last frame does; ffmpeg 9 leaves them out.
        let mut a = audio(aac(), 48_000, Some(1024), None);
        a.frame_count = Some(68133);
        a.declared_samples = Some(69_767_698);
        assert_eq!(a.end_padding(68133 * 1024, 1024), 494);
        let f = finding(FindingKind::DecodeLength, Some(1), 494.0);
        let n = note(&f, &file(a.clone()), &dub()).unwrap();
        assert_eq!(n.severity, Severity::Info);
        assert!(
            n.text.contains("last 10.3 ms as encoder padding"),
            "{}",
            n.text
        );
        // The decoder lead: none when the end padding is what's missing
        // (ffmpeg 9), and none when the decode keeps it (ffmpeg 8).
        assert_eq!(a.decoder_lead(68133 * 1024, 1024, 69_767_698.0), 0.0);
        assert_eq!(a.decoder_lead(68133 * 1024, 1024, 69_768_192.0), 0.0);
        // A skipped priming frame on top is still a lead.
        assert_eq!(a.decoder_lead(68133 * 1024, 1024, 69_766_674.0), 1024.0);
        // Without a declared length a gap is all lead (the priming).
        a.declared_samples = None;
        assert_eq!(a.decoder_lead(68133 * 1024, 1024, 69_767_168.0), 1024.0);
        // A declared length a whole frame or more short isn't end padding.
        a.declared_samples = Some(69_766_000);
        assert_eq!(a.end_padding(68133 * 1024, 1024), 0);
    }

    #[test]
    fn opus_matters_only_on_a_dub() {
        let f = finding(FindingKind::NotIndexable, Some(1), 0.0);
        let a = audio(AudioCodec::Opus, 48_000, None, Some(312));
        assert!(note(&f, &file(a.clone()), &base()).is_none());
        let n = note(&f, &file(a), &dub()).unwrap();
        assert_eq!(n.severity, Severity::Warning);
        assert!(
            n.text.starts_with("Opus can't be fitted here") && n.text.contains("another release"),
            "{}",
            n.text
        );
        let n = note(
            &f,
            &file(audio(AudioCodec::Flac, 48_000, None, None)),
            &dub(),
        )
        .unwrap();
        assert_eq!(n.severity, Severity::Info);
        assert!(n.text.starts_with("FLAC can't be cut frame by frame"));
    }

    #[test]
    fn speed_hint_before_and_after_sync() {
        let a = audio(aac(), 48_000, Some(1024), None);
        let mut f = finding(FindingKind::FpsHint, None, 0.99882);
        f.message = "duration ratio dub/ref = 0.99882 matches 24 ↔ 23.976".into();
        let n = note(&f, &file(a.clone()), &dub()).unwrap();
        assert_eq!(n.severity, Severity::Info);
        assert_eq!(
            n.text,
            "May run at a different speed than the base (24 ↔ 23.976?) — Sync will check."
        );
        let same = NoteContext {
            is_base: false,
            speed: Some(MeasuredSpeed::Same),
        };
        assert!(note(&f, &file(a.clone()), &same).is_none());
        let pal = NoteContext {
            is_base: false,
            speed: Some(MeasuredSpeed::Ratio {
                name: "25/23.976".into(),
                ratio: Some(24000.0 / 25025.0),
            }),
        };
        let n = note(&f, &file(a), &pal).unwrap();
        assert_eq!(n.severity, Severity::Warning);
        assert!(
            n.text
                .starts_with("Plays 4.3 % faster than the base (Sync measured 25/23.976)"),
            "{}",
            n.text
        );
    }

    #[test]
    fn first_frame_silent_only_for_a_dts_dub() {
        let f = finding(FindingKind::FirstFrameSilent, Some(1), 0.0);
        let a = audio(aac(), 48_000, Some(1024), None);
        assert!(note(&f, &file(a), &dub()).is_none());
        let dts = audio(AudioCodec::Dts { hd: None }, 48_000, Some(512), None);
        assert!(note(&f, &file(dts.clone()), &base()).is_none());
        let n = note(&f, &file(dts), &dub()).unwrap();
        assert_eq!(n.severity, Severity::Info);
        assert!(n.text.contains("DTS"));
    }

    #[test]
    fn clipping_by_count_and_plain_problems() {
        let a = file(audio(aac(), 48_000, Some(1024), None));
        let mut f = finding(FindingKind::Clipping, Some(1), 1.0);
        f.message = "1 full-scale sample(s); peak 0.02 dBFS".into();
        let n = note(&f, &a, &dub()).unwrap();
        assert_eq!(n.severity, Severity::Info);
        assert_eq!(
            n.text,
            "Touches full scale 1 time (peak 0.02 dBFS) — harmless."
        );
        f.value = Some(7950.0);
        f.message = "7950 full-scale sample(s); peak 0.66 dBFS".into();
        f.at_secs = vec![63.0, 723.4];
        let n = note(&f, &a, &dub()).unwrap();
        assert_eq!(n.severity, Severity::Warning);
        assert!(
            n.text.starts_with(
                "Clips 7950 times (peaks at full scale, 0.66 dBFS) at 1:03, 12:03 and 7948 more."
            ),
            "{}",
            n.text
        );

        let mut f = finding(FindingKind::CrcErrors, Some(1), 3.0);
        f.at_secs = vec![723.0, 2417.0, 2462.0];
        let n = note(&f, &a, &dub()).unwrap();
        assert_eq!(n.severity, Severity::Error);
        assert!(
            n.text
                .starts_with("3 audio frames damaged at 12:03, 40:17, 41:02."),
            "{}",
            n.text
        );
        let f = finding(FindingKind::LeadingSilence, Some(1), 1.6);
        assert_eq!(note(&f, &a, &dub()).unwrap().severity, Severity::Warning);
        let f = finding(FindingKind::LeadingSilence, Some(1), 0.21);
        assert_eq!(
            note(&f, &a, &dub()).unwrap().text,
            "Starts with 0.21 s of silence."
        );
        let f = finding(FindingKind::DualMono, Some(1), -98.7);
        assert!(
            note(&f, &a, &dub())
                .unwrap()
                .text
                .starts_with("Left and right are identical")
        );
        assert_eq!(clock(3723.0), "1:02:03");
    }
}
