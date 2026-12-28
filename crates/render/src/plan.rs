//! Render planner: EDL → units + encode budget.
//!
//! Output frame `j` (same-fps) is a dub unit (`j + offset/N`), reference
//! material, or silence. Units are:
//!
//! * `Copy`: byte copies of consecutive dub units;
//! * `Silence`: repeats of the cached silence unit;
//! * `Patch`: frames re-encoded from the intended output PCM
//!   (`patch::OutputModel`), with pre/post-roll.
//!
//! A patch keeping frames `[A, B)` around a crossfade `[c0, c1)` (samples)
//! uses `A = ⌊c0/N⌋ − 1` and `B = ⌈c1/N⌉`: decoded block `j` is the overlap
//! of frames `j−1` and `j`, so the first and last blocks touching original
//! frames (`A` and `B`) carry pure source content on both sides of the
//! join and the MDCT aliasing cancels. Ref items always become patches;
//! Dub→Dub and silence joins become **bridges** when bridges are on (the
//! default for AAC) or when QC forced one.

use std::ops::Range;

use edl::{Edl, EdlItem, Mode, Samples};
use serde::{Deserialize, Serialize};

use crate::error::RenderError;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderSettings {
    /// Bridge every Dub→Dub / silence join (default: on for AAC only).
    pub bridges: bool,
    /// Joins (output frame index) QC proved need a bridge.
    pub force_bridges: Vec<i64>,
    pub pre_roll: i64,
    pub post_roll: i64,
    /// Patches closer than this many frames are merged.
    pub merge_gap_frames: i64,
}

impl RenderSettings {
    pub fn for_codec(codec: bitstream::Codec) -> Self {
        Self {
            bridges: codec == bitstream::Codec::Aac,
            force_bridges: vec![],
            pre_roll: 2,
            post_roll: 2,
            merge_gap_frames: 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Unit {
    /// Output frames `out` ← dub units `dub`.
    Copy {
        out: Range<i64>,
        dub: Range<i64>,
    },
    Silence {
        out: Range<i64>,
    },
    Patch {
        out: Range<i64>,
        /// `fill`, `mute`, `speed`, `bridge`, `silence-edge`, `forced-bridge`.
        reasons: Vec<String>,
    },
}

impl Unit {
    pub fn out(&self) -> &Range<i64> {
        match self {
            Unit::Copy { out, .. } | Unit::Silence { out } | Unit::Patch { out, .. } => out,
        }
    }
    pub fn frames(&self) -> i64 {
        let o = self.out();
        o.end - o.start
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Unit::Copy { .. } => "copy",
            Unit::Silence { .. } => "silence",
            Unit::Patch { .. } => "patch",
        }
    }
}

/// A bitstream join between consecutive units.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedJoin {
    /// Output frame after the join.
    pub out_frame: i64,
    /// `copy|patch`, `patch|copy`, `copy|copy`, `copy|silence`, …
    pub kind: String,
    /// One side is a patch encoded with pre/post-roll (MDCT history).
    pub patch_edge: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Budget {
    pub runtime_secs: f64,
    pub reencoded_frames: i64,
    pub reencoded_secs: f64,
    /// `reencoded / runtime`, percent.
    pub percent: f64,
    pub patches: usize,
    /// Patches containing reference material.
    pub fill_patches: usize,
    /// Patches that only bridge joins.
    pub bridges: usize,
    /// Patches holding resampled (speed-corrected) dub audio.
    #[serde(default)]
    pub speed_patches: usize,
    pub silence_frames: i64,
    pub copied_frames: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub rate: u32,
    pub frame_samples: u32,
    pub out_frames: i64,
    pub units: Vec<Unit>,
    pub joins: Vec<PlannedJoin>,
    pub budget: Budget,
    pub settings: RenderSettings,
    /// Worst segment residual from the EDL derivation, ms.
    pub worst_residual_ms: f64,
    /// Encoder command per patch (filled by [`Plan::with_commands`]).
    pub commands: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Src {
    Dub(i64),
    Ref,
    Silence,
}

/// Builds the render plan for `edl` over a dub of `dub_units` units.
pub fn plan(
    edl: &Edl,
    dub_units: i64,
    settings: &RenderSettings,
    worst_residual_ms: f64,
) -> Result<Plan, RenderError> {
    if edl.mode != Mode::SameFps {
        return Err(RenderError::Unsupported(
            "retime EDLs render through the fps pipeline".into(),
        ));
    }
    edl.validate()?;
    let n = edl.frame_samples as Samples;
    let out_frames = edl.out_len() / n;
    let mut warnings = Vec::new();

    // Per-frame source: the item holding the frame's first sample. A
    // frame holding an off-grid edge is re-encoded (a patch below), so
    // its source here only has to be consistent.
    let mut src = Vec::with_capacity(out_frames as usize);
    let up = |s: Samples| (s + n - 1).div_euclid(n);
    for it in &edl.items {
        let (a, b) = (up(it.out_start()), up(it.out_end()).min(out_frames));
        for j in a..b {
            src.push(match it {
                // A resampled dub stretch is re-encoded like a fill.
                EdlItem::Dub { .. } if it.speed().is_some() => Src::Ref,
                EdlItem::Dub { .. } => {
                    let u = j + it.dub_offset().unwrap_or(0) / n;
                    if u < 0 || u >= dub_units {
                        return Err(RenderError::Plan(format!(
                            "output frame {j} maps to dub unit {u} (dub has {dub_units})"
                        )));
                    }
                    Src::Dub(u)
                }
                EdlItem::Fill { .. } | EdlItem::Mute { .. } => Src::Ref,
                EdlItem::Silence { .. } => Src::Silence,
            });
        }
    }

    // Patch ranges.
    let fades = patch::item_fades(edl);
    let floor = |s: Samples| s.div_euclid(n);
    let ceil = |s: Samples| (s + n - 1).div_euclid(n);
    let mut ranges: Vec<(i64, i64, String)> = Vec::new();
    let items: Vec<&EdlItem> = edl.items.iter().collect();
    for (i, it) in items.iter().enumerate() {
        let (xs, xe) = fades[i];
        if it.needs_encode() {
            let a = if i == 0 {
                0
            } else {
                floor(it.out_start() - xs / 2) - 1
            };
            let b = if i + 1 == items.len() {
                out_frames
            } else {
                ceil(it.out_end() + (xe - xe / 2))
            };
            let why = if it.is_ref() { it.kind() } else { "speed" };
            ranges.push((a, b, why.to_string()));
        }
        if i == 0 {
            continue;
        }
        let prev = items[i - 1];
        if prev.needs_encode() || it.needs_encode() {
            continue;
        }
        let bf = it.out_start() / n;
        let forced = settings.force_bridges.contains(&bf);
        if settings.bridges || forced {
            let a = floor(it.out_start() - xs / 2) - 1;
            let b = ceil(it.out_start() + (xs - xs / 2));
            let why = if forced {
                "forced-bridge"
            } else if matches!(prev, EdlItem::Silence { .. })
                || matches!(it, EdlItem::Silence { .. })
            {
                "silence-edge"
            } else {
                "bridge"
            };
            ranges.push((a, b.max(bf + 1), why.to_string()));
        }
    }
    // Edges off the frame grid (manual edits with snapping off): the
    // frame holding the edge is re-encoded, with one frame either side.
    for it in items.iter().skip(1) {
        let s = it.out_start();
        if s % n != 0 {
            ranges.push((floor(s) - 1, floor(s) + 2, "off-grid".to_string()));
        }
    }
    let edl_bounds: Vec<i64> = items.iter().skip(1).map(|i| i.out_start() / n).collect();
    for &f in &settings.force_bridges {
        if f <= 0 || f >= out_frames {
            warnings.push(format!(
                "forced bridge at frame {f} is at the output edge; ignored"
            ));
        } else if !edl_bounds.contains(&f) {
            // A patch edge (or any frame boundary): widen around it.
            ranges.push((f - 2, f + 1, "forced-bridge".to_string()));
        }
    }
    for r in &mut ranges {
        r.0 = r.0.clamp(0, out_frames);
        r.1 = r.1.clamp(0, out_frames);
    }
    ranges.retain(|r| r.1 > r.0);
    ranges.sort_by_key(|r| r.0);
    let mut merged: Vec<(i64, i64, Vec<String>)> = Vec::new();
    for (a, b, why) in ranges {
        if let Some(last) = merged.last_mut()
            && a <= last.1 + settings.merge_gap_frames
        {
            last.1 = last.1.max(b);
            if !last.2.contains(&why) {
                last.2.push(why);
            }
            continue;
        }
        merged.push((a, b, vec![why]));
    }

    // Units.
    let mut units: Vec<Unit> = Vec::new();
    let mut j = 0i64;
    let mut merged = merged.into_iter().peekable();
    while j < out_frames {
        if let Some((a, b, why)) = merged.next_if(|m| m.0 == j) {
            units.push(Unit::Patch {
                out: a..b,
                reasons: why,
            });
            j = b;
            continue;
        }
        let stop = merged.peek().map_or(out_frames, |m| m.0);
        match src[j as usize] {
            Src::Dub(u) => {
                let mut k = j + 1;
                while k < stop && src[k as usize] == Src::Dub(u + (k - j)) {
                    k += 1;
                }
                units.push(Unit::Copy {
                    out: j..k,
                    dub: u..u + (k - j),
                });
                j = k;
            }
            Src::Silence => {
                let mut k = j + 1;
                while k < stop && src[k as usize] == Src::Silence {
                    k += 1;
                }
                units.push(Unit::Silence { out: j..k });
                j = k;
            }
            Src::Ref => {
                return Err(RenderError::Plan(format!(
                    "re-encoded frame {j} (reference or resampled dub) is not inside a patch"
                )));
            }
        }
    }

    let joins: Vec<PlannedJoin> = units
        .windows(2)
        .map(|w| PlannedJoin {
            out_frame: w[1].out().start,
            kind: format!("{}|{}", w[0].kind(), w[1].kind()),
            patch_edge: matches!(w[0], Unit::Patch { .. }) || matches!(w[1], Unit::Patch { .. }),
        })
        .collect();

    let rate = edl.rate as f64;
    let secs = |f: i64| f as f64 * n as f64 / rate;
    let mut b = Budget {
        runtime_secs: secs(out_frames),
        ..Default::default()
    };
    for u in &units {
        match u {
            Unit::Copy { .. } => b.copied_frames += u.frames(),
            Unit::Silence { .. } => b.silence_frames += u.frames(),
            Unit::Patch { reasons, .. } => {
                b.patches += 1;
                b.reencoded_frames += u.frames();
                if reasons.iter().any(|r| r == "speed") {
                    b.speed_patches += 1;
                } else if reasons.iter().any(|r| r == "fill" || r == "mute") {
                    b.fill_patches += 1;
                } else {
                    b.bridges += 1;
                }
            }
        }
    }
    b.reencoded_secs = secs(b.reencoded_frames);
    b.percent = if b.runtime_secs > 0.0 {
        100.0 * b.reencoded_secs / b.runtime_secs
    } else {
        0.0
    };
    if b.percent > 1.0 {
        warnings.push(format!(
            "encode budget {:.3} % exceeds 1 % of the runtime",
            b.percent
        ));
    }
    Ok(Plan {
        rate: edl.rate,
        frame_samples: edl.frame_samples,
        out_frames,
        units,
        joins,
        budget: b,
        settings: settings.clone(),
        worst_residual_ms,
        commands: vec![],
        warnings,
    })
}

impl Plan {
    pub fn patches(&self) -> impl Iterator<Item = (usize, &Unit)> {
        self.units
            .iter()
            .enumerate()
            .filter(|(_, u)| matches!(u, Unit::Patch { .. }))
    }

    /// Fills `commands` with the encoder command line of every patch.
    pub fn with_commands(
        mut self,
        enc: &dyn encode::Encoder,
        p: &encode::EncodeParams,
        scratch: &std::path::Path,
    ) -> Self {
        let cmds: Vec<String> = self
            .patches()
            .map(|(i, _)| {
                let wav = scratch.join(format!("patch-{i:04}.wav"));
                let es = scratch.join(format!("patch-{i:04}.{}", p.codec.extension()));
                enc.command_line(&wav, &es, p)
                    .unwrap_or_else(|e| format!("<{e}>"))
            })
            .collect();
        self.commands = cmds;
        self
    }

    pub fn secs(&self, frame: i64) -> f64 {
        frame as f64 * self.frame_samples as f64 / self.rate as f64
    }

    /// Text listing (CLI `plan`).
    pub fn describe(&self) -> String {
        use std::fmt::Write;
        let mut s = String::new();
        let _ = writeln!(
            s,
            "{} output frames × {} = {:.3} s",
            self.out_frames, self.frame_samples, self.budget.runtime_secs
        );
        for (i, u) in self.units.iter().enumerate() {
            let o = u.out();
            let _ = write!(
                s,
                "  [{i:>3}] {:<7} out {:>7}..{:<7} ({:>10.3}–{:<10.3} s, {:>6} frames)",
                u.kind(),
                o.start,
                o.end,
                self.secs(o.start),
                self.secs(o.end),
                u.frames()
            );
            match u {
                Unit::Copy { dub, .. } => {
                    let _ = write!(s, "  dub units {}..{}", dub.start, dub.end);
                }
                Unit::Patch { reasons, .. } => {
                    let _ = write!(s, "  re-encode [{}]", reasons.join(", "));
                }
                Unit::Silence { .. } => {}
            }
            s.push('\n');
        }
        let b = &self.budget;
        let _ = writeln!(
            s,
            "encode budget: {:.3} s re-encoded ({} frames, {:.4} % of runtime); {} patch(es): {} fill, {} speed, {} bridge; {} silence frames; {} copied frames",
            b.reencoded_secs,
            b.reencoded_frames,
            b.percent,
            b.patches,
            b.fill_patches,
            b.speed_patches,
            b.bridges,
            b.silence_frames,
            b.copied_frames
        );
        let _ = writeln!(
            s,
            "joins: {} ({} at patch edges); worst residual {:+.3} ms",
            self.joins.len(),
            self.joins.iter().filter(|j| j.patch_edge).count(),
            self.worst_residual_ms
        );
        for (i, c) in self.commands.iter().enumerate() {
            let _ = writeln!(s, "  cmd[{i}]: {c}");
        }
        for w in &self.warnings {
            let _ = writeln!(s, "  warning: {w}");
        }
        s
    }
}
