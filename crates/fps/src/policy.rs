//! Format policies for the formats real releases use.
//!
//! * **DTS Express (LBR).** It cannot be frame-spliced with the DTS core
//!   path and there is no legal encoder for it. Same-fps fits may only cut
//!   whole frames, and only after the LBR frames are verified independent
//!   (every unit after a cut is a decoder-init entry point). Anything else
//!   (fills, mutes, silence, bridges, an fps change) converts the track to
//!   E-AC-3, the DTS rule. DTS Express is never the first track
//!   (pages/40).
//! * **E-AC-3 JOC / TrueHD Atmos.** Same-fps fits copy access units, so JOC
//!   is kept; patches carry no objects for the patched span (flagged). An
//!   fps change outputs the channel bed (E-AC-3 5.1 for JOC), and the loss
//!   of Atmos is flagged.
//! * **44.1 kHz.** Frame-copy fits and patches keep the native rate; any
//!   full re-encode outputs 48 kHz (`апсемплено до 48kHz`).

use serde::{Deserialize, Serialize};

/// What the policy needs to know about the dub.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormatFacts {
    /// `codec_label` (e.g. `E-AC-3 JOC`, `DTS Express`, `AAC`).
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub atmos: bool,
    pub dts_express: bool,
    /// DTS Express: (decoder-init units, total units) from the index.
    pub lbr_independence: Option<(usize, usize)>,
}

/// What the fit does to the dub.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct EditFacts {
    /// A retime / whole-track encode (fps change, variable speed).
    pub whole_track: bool,
    /// Patch units of a same-fps plan, and their seconds.
    pub patches: usize,
    pub patched_secs: f64,
    /// Silence frames (gaps) in a same-fps plan.
    pub silence_frames: i64,
    /// Units right after each splice (cut or join) of a same-fps plan.
    pub units_after_cuts: Vec<usize>,
    /// Whether every unit after a cut is an LBR entry point (filled in by
    /// the caller from the index).
    pub cuts_at_entry_points: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warn,
    /// The render path is not allowed: the plan is blocked with the reason.
    Block,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PolicyLine {
    pub code: String,
    pub severity: Severity,
    pub message: String,
}

/// The policy verdict on a fit.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct FormatPolicy {
    pub lines: Vec<PolicyLine>,
    /// The track must not be the first audio track (pages/40).
    pub never_first: bool,
    /// The track must be converted to E-AC-3 (DTS Express that cannot be
    /// frame-cut): render it as a whole-track encode.
    pub convert_to_eac3: bool,
}

impl FormatPolicy {
    pub fn blockers(&self) -> Vec<String> {
        self.lines
            .iter()
            .filter(|l| l.severity == Severity::Block)
            .map(|l| l.message.clone())
            .collect()
    }

    fn push(&mut self, code: &str, severity: Severity, message: impl Into<String>) {
        self.lines.push(PolicyLine {
            code: code.into(),
            severity,
            message: message.into(),
        });
    }
}

/// Applies the format policies to a fit.
pub fn format_policy(f: &FormatFacts, e: &EditFacts) -> FormatPolicy {
    let mut p = FormatPolicy::default();
    if f.dts_express {
        p.never_first = true;
        p.push(
            "dts_express_order",
            Severity::Info,
            "DTS Express must never be the first audio track (pages/40)",
        );
        if e.whole_track {
            p.convert_to_eac3 = true;
            p.push(
                "dts_express_eac3",
                Severity::Info,
                "DTS Express has no legal encoder: the re-encode outputs E-AC-3 (the DTS rule)",
            );
        } else {
            let independent = match f.lbr_independence {
                Some((init, total)) => init == total && total > 0,
                None => false,
            };
            let cuts_ok = e.cuts_at_entry_points.unwrap_or(independent);
            let edits = e.patches > 0 || e.silence_frames > 0;
            if edits {
                p.convert_to_eac3 = true;
                p.push(
                    "dts_express_patch",
                    Severity::Block,
                    format!(
                        "DTS Express cannot be patched ({} patch(es), {} silence frame(s)): convert the track to E-AC-3 with a whole-track encode (analyze with speed_strategy whole)",
                        e.patches, e.silence_frames
                    ),
                );
            } else if !cuts_ok {
                p.convert_to_eac3 = true;
                p.push(
                    "dts_express_dependent",
                    Severity::Block,
                    match f.lbr_independence {
                        Some((i, t)) => format!(
                            "DTS Express frames are not all independent ({i} of {t} decoder-init units): whole-frame cuts are unsafe, convert to E-AC-3 (analyze with speed_strategy whole)"
                        ),
                        None => "DTS Express frame independence could not be verified (no LBR index): convert to E-AC-3 (analyze with speed_strategy whole)".into(),
                    },
                );
            } else {
                p.push(
                    "dts_express_cuts",
                    Severity::Info,
                    "DTS Express: whole-frame cuts only, every unit after a cut is an independent LBR entry point",
                );
            }
        }
    }
    if f.atmos {
        if e.whole_track {
            p.push(
                "atmos_bed",
                Severity::Warn,
                format!(
                    "{}: an fps change / whole-track encode outputs the channel bed ({}); the Atmos objects are lost",
                    f.codec,
                    if f.codec.starts_with("E-AC-3") {
                        "E-AC-3 5.1"
                    } else {
                        "TrueHD bed + compatibility track"
                    }
                ),
            );
        } else if e.patches > 0 {
            p.push(
                "atmos_patches",
                Severity::Warn,
                format!(
                    "{}: access units are copied (JOC kept), but the {} patch(es) ({:.2} s) are channel-based: no objects there",
                    f.codec, e.patches, e.patched_secs
                ),
            );
        } else {
            p.push(
                "atmos_copy",
                Severity::Info,
                format!("{}: access units copied, JOC/Atmos kept", f.codec),
            );
        }
    }
    if f.sample_rate != 48_000 && f.sample_rate != 0 {
        if e.whole_track {
            p.push(
                "rate_upsample",
                Severity::Info,
                format!(
                    "{} Hz source: a full re-encode outputs 48 kHz (upsampled in the same libsoxr pass, as uploaders do)",
                    f.sample_rate
                ),
            );
        } else {
            p.push(
                "rate_native",
                Severity::Info,
                format!(
                    "{} Hz source: frame copy{} at the native rate",
                    f.sample_rate,
                    if e.patches > 0 { " and patches" } else { "" }
                ),
            );
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(codec: &str) -> FormatFacts {
        FormatFacts {
            codec: codec.into(),
            sample_rate: 48_000,
            channels: 6,
            atmos: false,
            dts_express: false,
            lbr_independence: None,
        }
    }

    #[test]
    fn dts_express_rules() {
        let mut f = facts("DTS Express");
        f.dts_express = true;
        f.lbr_independence = Some((100, 100));
        let cut = EditFacts::default();
        let p = format_policy(&f, &cut);
        assert!(p.never_first && !p.convert_to_eac3 && p.blockers().is_empty());
        let patched = EditFacts {
            patches: 1,
            patched_secs: 0.3,
            ..Default::default()
        };
        let p = format_policy(&f, &patched);
        assert!(p.convert_to_eac3);
        assert_eq!(p.blockers().len(), 1);
        f.lbr_independence = Some((3, 100));
        let p = format_policy(&f, &cut);
        assert!(p.convert_to_eac3 && p.blockers()[0].contains("3 of 100"));
        // The cuts happen to land on entry points.
        let p = format_policy(
            &f,
            &EditFacts {
                cuts_at_entry_points: Some(true),
                ..Default::default()
            },
        );
        assert!(p.blockers().is_empty());
        let p = format_policy(
            &f,
            &EditFacts {
                whole_track: true,
                ..Default::default()
            },
        );
        assert!(p.convert_to_eac3 && p.blockers().is_empty());
    }

    #[test]
    fn atmos_and_rate_rules() {
        let mut f = facts("E-AC-3 JOC");
        f.atmos = true;
        let copy = format_policy(&f, &EditFacts::default());
        assert_eq!(copy.lines[0].code, "atmos_copy");
        let patched = format_policy(
            &f,
            &EditFacts {
                patches: 2,
                patched_secs: 0.5,
                ..Default::default()
            },
        );
        assert_eq!(patched.lines[0].code, "atmos_patches");
        assert_eq!(patched.lines[0].severity, Severity::Warn);
        let whole = format_policy(
            &f,
            &EditFacts {
                whole_track: true,
                ..Default::default()
            },
        );
        assert!(whole.lines[0].message.contains("E-AC-3 5.1"));
        let mut a = facts("AAC");
        a.sample_rate = 44_100;
        assert_eq!(
            format_policy(&a, &EditFacts::default()).lines[0].code,
            "rate_native"
        );
        assert_eq!(
            format_policy(
                &a,
                &EditFacts {
                    whole_track: true,
                    ..Default::default()
                }
            )
            .lines[0]
                .code,
            "rate_upsample"
        );
    }
}
