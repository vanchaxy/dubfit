//! The predicted final sync of an edit list and the fixes of its stretches:
//! plain data kept with the analysis, and the edit-list items of a
//! whole-frame shift over a range.

use serde::{Deserialize, Serialize};

use crate::error::EdlError;
use crate::model::{Edl, EdlItem, Samples};

/// The default sync tolerance of a new project, ms.
pub const DEFAULT_SYNC_TOLERANCE_MS: f64 = 40.0;
/// The tolerance of a project saved without one (QC's old limit).
pub const LEGACY_SYNC_TOLERANCE_MS: f64 = 20.0;
/// The allowed range of the sync tolerance, ms.
pub const SYNC_TOLERANCE_RANGE_MS: (f64, f64) = (0.0, 100.0);

/// What kind of stretch the anchors show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StretchKind {
    /// A constant step against the rest of its section.
    Jump,
    /// A slowly changing offset.
    Wander,
    /// Flipping between levels or scattered: listen.
    Unsure,
}

impl StretchKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            StretchKind::Jump => "jump",
            StretchKind::Wander => "wander",
            StretchKind::Unsure => "unsure",
        }
    }
}

/// The main level of one matched section of the result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SectionLevel {
    /// Output seconds.
    pub start_secs: f64,
    pub end_secs: f64,
    /// Offset of most of its anchors, ms (`ref − out`: positive = the
    /// result plays early).
    pub level_ms: f64,
    pub anchors: usize,
}

/// A stretch whose offset differs from its section's main level.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stretch {
    /// Output seconds.
    pub start_secs: f64,
    pub end_secs: f64,
    pub kind: StretchKind,
    /// Its offset against its section's main level, ms (jump: the step;
    /// wander: end minus start of its line; unsure: the level furthest
    /// from the main one).
    pub offset_ms: f64,
    /// Its worst error against the base, ms (absolute).
    pub total_ms: f64,
    /// The distinct levels seen in it, ms (`ref − out`).
    #[serde(default)]
    pub levels_ms: Vec<f64>,
    pub anchors: usize,
    /// Index into the prediction's sections.
    pub section: usize,
    /// It runs to the end of its section.
    #[serde(default)]
    pub to_end: bool,
    /// A whole-frame fix, when one exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<StretchFix>,
}

/// A whole-frame fix of a stretch: pieces of the range with their change of
/// level (`dub − out`, samples, a multiple of the frame).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StretchFix {
    /// `shift` (a jump) or `joins` (a wander).
    pub option: String,
    /// `(piece start, level change)`; the first starts the range.
    pub pieces: Vec<(Samples, Samples)>,
    /// The range's end (output samples).
    pub end: Samples,
    /// Whole frames moved (the largest piece).
    pub frames: i64,
    /// The error left against the base, ms.
    pub residual_ms: f64,
    /// Re-encoded seconds the fix adds (the render planner's), if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reencoded_secs: Option<f64>,
    /// Quiet seconds around each step point.
    #[serde(default)]
    pub quiet_secs: Vec<f64>,
}

/// The predicted final sync of one fit.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SyncPrediction {
    /// SHA-256 of the edit list it was measured on.
    pub edl_hash: String,
    /// The tolerance it was judged with, ms.
    pub tolerance_ms: f64,
    /// The worst error against the base over every section and stretch, ms.
    pub worst_ms: f64,
    /// The dub's codec frame, ms.
    pub frame_ms: f64,
    pub sections: Vec<SectionLevel>,
    pub stretches: Vec<Stretch>,
    /// Strong anchors used.
    #[serde(default)]
    pub anchors: usize,
    /// Why it was not predicted, or a remark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Free improvements: a whole section shifted by whole frames
    /// toward the base at 0 s re-encoded, even under the tolerance. Each
    /// is a jump over its section with `offset_ms` its level.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub improvements: Vec<Stretch>,
}

/// The measurement margin of the sync rule: anchors are measured to about a
/// millisecond, so a stretch fails only beyond the tolerance by more than
/// this, ms.
pub const SYNC_MARGIN_MS: f64 = 3.0;

/// The one sync rule of Sync's prediction and Render's QC: a stretch or a
/// section's main level fails when its error is over the tolerance by more
/// than [`SYNC_MARGIN_MS`].
pub fn over_tolerance(total_ms: f64, tolerance_ms: f64) -> bool {
    total_ms > tolerance_ms + SYNC_MARGIN_MS
}

/// The verdict of a sync measurement: fail when a section's main level or a
/// stretch (several anchors in a row) is over the tolerance; isolated
/// anchors never fail. `over_at` lists where (the starts), empty on a pass.
#[derive(Debug, Clone, PartialEq)]
pub struct SyncVerdict {
    pub fail: bool,
    pub worst_ms: f64,
    pub over_at: Vec<f64>,
}

pub fn sync_verdict(
    levels: &[SectionLevel],
    stretches: &[Stretch],
    tolerance_ms: f64,
) -> SyncVerdict {
    let mut over_at: Vec<f64> = levels
        .iter()
        .filter(|l| l.anchors > 0 && over_tolerance(l.level_ms.abs(), tolerance_ms))
        .map(|l| l.start_secs)
        .chain(
            stretches
                .iter()
                .filter(|s| over_tolerance(s.total_ms, tolerance_ms))
                .map(|s| s.start_secs),
        )
        .collect();
    over_at.sort_by(f64::total_cmp);
    let worst_ms = levels
        .iter()
        .filter(|l| l.anchors > 0)
        .map(|l| l.level_ms.abs())
        .chain(stretches.iter().map(|s| s.total_ms))
        .fold(0.0, f64::max);
    SyncVerdict {
        fail: !over_at.is_empty(),
        worst_ms,
        over_at,
    }
}

impl SyncPrediction {
    /// The stretches over `tolerance_ms` (the sync rule).
    pub fn over(&self, tolerance_ms: f64) -> impl Iterator<Item = &Stretch> {
        self.stretches
            .iter()
            .filter(move |s| over_tolerance(s.total_ms, tolerance_ms))
    }

    /// "within 9 ms" or "up to 31 ms in 1 stretch".
    pub fn words(&self, tolerance_ms: f64) -> String {
        if let Some(n) = &self.note
            && self.sections.is_empty()
        {
            return n.clone();
        }
        let v = sync_verdict(&self.sections, &self.stretches, tolerance_ms);
        let k = v.over_at.len();
        if !v.fail {
            format!("within {:.0} ms", self.worst_ms.ceil())
        } else {
            let worst = self
                .over(tolerance_ms)
                .map(|s| s.total_ms)
                .chain(
                    self.sections
                        .iter()
                        .filter(|l| l.anchors > 0 && over_tolerance(l.level_ms.abs(), tolerance_ms))
                        .map(|l| l.level_ms.abs()),
                )
                .fold(0.0, f64::max);
            format!(
                "up to {:.0} ms in {k} {}",
                worst.ceil(),
                if k == 1 { "stretch" } else { "stretches" }
            )
        }
    }
}

/// The items of `[a, b)` with each piece's Dub items moved by its level
/// change: where the level goes down a silence frame is inserted at the
/// piece's start (the dub would repeat itself there), where it goes up the
/// dub skips ahead (a dropped frame). Back to the old level at `b` (unless
/// `b` ends the output) the same rule applies. Unit-speed Dub items only.
pub fn shift_items(
    edl: &Edl,
    pieces: &[(Samples, Samples)],
    b: Samples,
) -> Result<Vec<EdlItem>, EdlError> {
    let Some(&(a, _)) = pieces.first() else {
        return Err(EdlError::Invalid("no pieces".into()));
    };
    if b <= a {
        return Err(EdlError::Invalid(format!("empty range {a}..{b}")));
    }
    let end = edl.out_len();
    let mut t = edl.clone();
    let is_dub_at = |p: Samples| {
        edl.item_at(p)
            .map(|i| matches!(edl.items[i], EdlItem::Dub { .. }))
            .unwrap_or(false)
    };
    let mut prev = 0;
    for (k, &(p, d)) in pieces.iter().enumerate() {
        let q = pieces.get(k + 1).map_or(b, |x| x.0);
        if q <= p {
            return Err(EdlError::Invalid(format!("piece {k} is empty")));
        }
        let mut items = Vec::new();
        for it in edl.items.iter().filter_map(|it| it.clipped(p, q)) {
            match it {
                EdlItem::Dub {
                    out_start,
                    dub_start,
                    len,
                    speed: None,
                } => items.push(EdlItem::Dub {
                    out_start,
                    dub_start: dub_start + d,
                    len,
                    speed: None,
                }),
                EdlItem::Dub { .. } => {
                    return Err(EdlError::Invalid(
                        "a speed section can't be moved by whole frames".into(),
                    ));
                }
                other => items.push(other),
            }
        }
        t.replace_range(p, Some(q), &items)?;
        if d < prev && is_dub_at(p) {
            let s = (prev - d).min(q - p);
            t.replace_range(
                p,
                Some(p + s),
                &[EdlItem::Silence {
                    out_start: p,
                    len: s,
                }],
            )?;
        }
        prev = d;
    }
    let last = pieces.last().map_or(0, |x| x.1);
    if last > 0 && b < end && is_dub_at(b) {
        let s = last.min(b - pieces.last().map_or(a, |x| x.0));
        t.replace_range(
            b - s,
            Some(b),
            &[EdlItem::Silence {
                out_start: b - s,
                len: s,
            }],
        )?;
    }
    Ok(t.items.iter().filter_map(|it| it.clipped(a, b)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edl() -> Edl {
        let mut e = Edl::new(48_000, 1024, 2);
        e.items.push_back(EdlItem::Dub {
            out_start: 0,
            dub_start: 10 * 1024,
            len: 1000 * 1024,
            speed: None,
        });
        e
    }

    #[test]
    fn a_frame_down_inserts_silence_and_comes_back_by_a_drop() {
        let e = edl();
        let n = 1024;
        let v = shift_items(&e, &[(100 * n, -n)], 200 * n).unwrap();
        assert!(
            matches!(v[0], EdlItem::Silence { out_start, len } if out_start == 100 * n && len == n)
        );
        assert_eq!(v[1].dub_offset(), Some(10 * n - n));
        let mut t = e.clone();
        t.replace_range(100 * n, Some(200 * n), &v).unwrap();
        assert_eq!(t.items.len(), 4);
        assert_eq!(t.items[3].dub_offset(), Some(10 * n));
        assert_eq!(t.out_len(), e.out_len());
    }

    #[test]
    fn a_frame_up_drops_and_comes_back_by_a_silence_frame() {
        let e = edl();
        let n = 1024;
        let v = shift_items(&e, &[(100 * n, n)], 200 * n).unwrap();
        assert_eq!(v[0].dub_offset(), Some(11 * n));
        assert!(
            matches!(v.last().unwrap(), EdlItem::Silence { out_start, len } if *out_start == 199 * n && *len == n)
        );
        // To the end of the output: no way back.
        let v = shift_items(&e, &[(100 * n, n)], e.out_len()).unwrap();
        assert_eq!(v.len(), 1);
    }

    #[test]
    fn words_within_and_over() {
        let mut p = SyncPrediction {
            worst_ms: 8.6,
            frame_ms: 21.333,
            sections: vec![SectionLevel {
                start_secs: 0.0,
                end_secs: 100.0,
                level_ms: 8.6,
                anchors: 20,
            }],
            ..Default::default()
        };
        assert_eq!(p.words(40.0), "within 9 ms");
        p.stretches.push(Stretch {
            start_secs: 50.0,
            end_secs: 100.0,
            kind: StretchKind::Jump,
            offset_ms: 21.4,
            total_ms: 30.0,
            levels_ms: vec![30.0],
            anchors: 10,
            section: 0,
            to_end: true,
            fix: None,
        });
        p.worst_ms = 30.0;
        assert_eq!(p.words(20.0), "up to 30 ms in 1 stretch");
        assert_eq!(p.words(40.0), "within 30 ms");
        // Within the measurement margin: not over.
        assert_eq!(p.words(28.0), "within 30 ms");
    }

    fn stretch(a: f64, total: f64) -> Stretch {
        Stretch {
            start_secs: a,
            end_secs: a + 60.0,
            kind: StretchKind::Jump,
            offset_ms: total - 9.6,
            total_ms: total,
            levels_ms: vec![total],
            anchors: 8,
            section: 0,
            to_end: false,
            fix: None,
        }
    }

    #[test]
    fn one_rule_fails_only_stretches_and_levels_over_the_tolerance() {
        // Two stretches of 16.6 and 31.0 ms under 40 ms, the main level
        // +9.6 ms, one isolated anchor at 42.9 ms (not a stretch, so not in
        // the input): a pass with nothing to listen to.
        let levels = vec![SectionLevel {
            start_secs: 0.0,
            end_secs: 1430.0,
            level_ms: 9.6,
            anchors: 260,
        }];
        let st = vec![stretch(58.0, 16.6), stretch(1334.0, 31.0)];
        let v = sync_verdict(&levels, &st, 40.0);
        assert!(!v.fail, "{v:?}");
        assert!(v.over_at.is_empty());
        assert!((v.worst_ms - 31.0).abs() < 1e-9);
        // 42.9 ms over 40 is within the margin; 44 ms is not.
        assert!(!sync_verdict(&levels, &[stretch(400.0, 42.9)], 40.0).fail);
        let v = sync_verdict(&levels, &[stretch(400.0, 44.0)], 40.0);
        assert!(v.fail);
        assert_eq!(v.over_at, vec![400.0]);
        // A whole section off fails too.
        let off = vec![SectionLevel {
            level_ms: -45.0,
            ..levels[0].clone()
        }];
        assert!(sync_verdict(&off, &[], 40.0).fail);
    }
}
