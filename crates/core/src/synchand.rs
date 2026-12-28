//! Sync by hand: a fit's matched sections read from its edit list, and the
//! edit-list ops of a hand change — a section's offset, a boundary, a
//! split, a sync point and its removal — with the change in words. Pure:
//! the API records the ops and the sync state as one history node.

use edl::{Edl, EdlItem, EdlOp, Mode, Samples};
use project::SyncPoint;
use serde::Serialize;

use crate::editor::{short_tc, tc};

/// One matched section: a run of Dub items with one mapping (fills or
/// mutes inside it don't break it).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Section {
    /// 1-based, in output order.
    pub number: usize,
    pub base_start: f64,
    pub base_end: f64,
    pub file_start: f64,
    pub file_end: f64,
    /// `file − base` in seconds (positive: the dub is late).
    pub offset: f64,
    /// The same in edit-list samples.
    pub offset_samples: Samples,
    /// Output samples per dub sample, when not 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    /// "late 3.430 s".
    pub words: String,
    #[serde(skip)]
    pub items: Vec<usize>,
    #[serde(skip)]
    pub out: (Samples, Samples),
}

/// An offset in words with milliseconds: "late 3.430 s", "early 0.200 s".
pub fn offset3(d: f64) -> String {
    if d.abs() < 0.0005 {
        "in sync".into()
    } else if d > 0.0 {
        format!("late {:.3} s", d)
    } else {
        format!("early {:.3} s", -d)
    }
}

/// The edit grid a hand change keeps: the codec frame of a same-fps fit,
/// else one sample.
pub fn grid(edl: &Edl) -> Samples {
    if edl.mode == Mode::SameFps {
        edl.frame_samples.max(1) as Samples
    } else {
        1
    }
}

fn snap(x: Samples, n: Samples) -> Samples {
    (x as f64 / n as f64).round() as Samples * n
}

/// The matched sections of an edit list, in output order.
pub fn sections(edl: &Edl) -> Vec<Section> {
    let rate = edl.rate as f64;
    let mut out: Vec<Section> = Vec::new();
    for (i, it) in edl.items.iter().enumerate() {
        let EdlItem::Dub { .. } = it else { continue };
        let off = it.dub_offset();
        let sp = it.speed();
        let (a, b) = (it.out_start(), it.out_end());
        let fa = it.dub_pos(a).unwrap_or(0.0) / rate;
        let fb = it.dub_pos(b).unwrap_or(0.0) / rate;
        if let (Some(o), Some(last)) = (off, out.last_mut())
            && last.speed.is_none()
            && last.offset_samples == o
        {
            last.out.1 = b;
            last.base_end = b as f64 / rate;
            last.file_end = fb;
            last.items.push(i);
            continue;
        }
        let o = off.unwrap_or_else(|| (it.dub_pos(a).unwrap_or(a as f64) - a as f64) as Samples);
        out.push(Section {
            number: out.len() + 1,
            base_start: a as f64 / rate,
            base_end: b as f64 / rate,
            file_start: fa,
            file_end: fb,
            offset: o as f64 / rate,
            offset_samples: o,
            speed: sp.map(|s| s.value()),
            words: match sp {
                Some(s) => format!("{} at ×{:.4}", offset3(o as f64 / rate), s.value()),
                None => offset3(o as f64 / rate),
            },
            items: vec![i],
            out: (a, b),
        });
    }
    out
}

/// The section holding output second `t`.
pub fn section_at(secs: &[Section], rate: u32, t: f64) -> Option<&Section> {
    let s = (t * rate as f64).round() as Samples;
    secs.iter().find(|x| x.out.0 <= s && s < x.out.1)
}

/// What changes at the edges of section `k` between two section lists, in
/// words ("removed 0.640 s → 0.619 s"). The lists have the same sections.
fn edge_words(before: &[Section], after: &[Section], k: usize) -> Vec<String> {
    let gap = |v: &[Section], a: usize| -> Option<f64> {
        let (x, y) = (v.get(a)?, v.get(a + 1)?);
        Some(y.offset - x.offset)
    };
    let words = |g: f64| {
        if g >= 0.0 {
            format!("removed {:.3} s", g)
        } else {
            format!("repeated {:.3} s", -g)
        }
    };
    let mut v = Vec::new();
    for a in [k.wrapping_sub(1), k] {
        if a == usize::MAX {
            continue;
        }
        if let (Some(g0), Some(g1)) = (gap(before, a), gap(after, a))
            && (g0 - g1).abs() > 1e-6
        {
            v.push(format!("{} → {}", words(g0), words(g1)));
        }
    }
    v
}

/// A hand change: its edit-list ops and what it does in words.
#[derive(Debug, Clone, PartialEq)]
pub struct HandOps {
    pub ops: Vec<EdlOp>,
    pub words: String,
}

/// Applies `ops` to a copy, so a refusal is found before anything is
/// recorded.
pub fn apply_all(edl: &Edl, ops: &[EdlOp]) -> Result<Edl, String> {
    let mut e = edl.clone();
    for op in ops {
        op.apply(&mut e).map_err(|x| x.to_string())?;
    }
    Ok(e)
}

/// The offset to give a section: an absolute offset or a change.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    Set(f64),
    Delta(f64),
}

/// Slip every Dub item of the section at `at` to the new offset (whole
/// frames in a same-fps fit).
pub fn offset_ops(edl: &Edl, at: f64, target: Target) -> Result<HandOps, String> {
    let secs = sections(edl);
    let s = section_at(&secs, edl.rate, at).ok_or_else(|| {
        format!(
            "no matched section at {}: nothing of the dub plays there",
            tc(at)
        )
    })?;
    if s.speed.is_some() {
        return Err("this section plays at another speed: change its offset with Speed…".into());
    }
    let n = grid(edl);
    let rate = edl.rate as f64;
    let want = match target {
        Target::Set(o) => (o * rate).round() as Samples,
        Target::Delta(d) => s.offset_samples + (d * rate).round() as Samples,
    };
    let delta = snap(want - s.offset_samples, n);
    if delta == 0 {
        return Err(format!(
            "section {} is already {} (the nearest whole frame)",
            s.number,
            offset3(s.offset)
        ));
    }
    let ops: Vec<EdlOp> = s
        .items
        .iter()
        .map(|&item| EdlOp::Slip { item, delta })
        .collect();
    let after = apply_all(edl, &ops)?;
    let secs2 = sections(&after);
    let new = s.offset_samples + delta;
    let k = s.number - 1;
    let mut words = format!(
        "section {}: {} → {}",
        s.number,
        offset3(s.offset),
        offset3(new as f64 / rate)
    );
    if secs2.len() == secs.len() {
        for w in edge_words(&secs, &secs2, k) {
            words.push_str(&format!("; {w}"));
        }
    }
    Ok(HandOps { ops, words })
}

/// Move the item boundary nearest `at` (within 0.5 s) to `to`, snapped to
/// the grid.
pub fn boundary_ops(edl: &Edl, at: f64, to: f64) -> Result<HandOps, String> {
    let rate = edl.rate as f64;
    let n = grid(edl);
    let a = (at * rate).round() as Samples;
    let tol = (0.5 * rate) as Samples;
    let b = (1..edl.items.len())
        .min_by_key(|&b| (edl.items[b].out_start() - a).abs())
        .filter(|&b| (edl.items[b].out_start() - a).abs() <= tol)
        .ok_or_else(|| format!("no boundary near {}", tc(at)))?;
    let pos = edl.items[b].out_start();
    let new = snap((to * rate).round() as Samples, n);
    let delta = new - pos;
    if delta == 0 {
        return Err(format!(
            "the boundary is already at {}",
            tc(pos as f64 / rate)
        ));
    }
    let ops = vec![EdlOp::MoveBoundary { boundary: b, delta }];
    apply_all(edl, &ops).map_err(|e| {
        if e.contains("empty") {
            "that would remove a whole piece: move it less far".to_string()
        } else {
            e
        }
    })?;
    Ok(HandOps {
        ops,
        words: format!(
            "boundary {} → {}",
            tc(pos as f64 / rate),
            tc(new as f64 / rate)
        ),
    })
}

/// Splits the item at `at` (snapped), so one part can get its own offset.
pub fn split_ops(edl: &Edl, at: f64) -> Result<HandOps, String> {
    let rate = edl.rate as f64;
    let s = snap((at * rate).round() as Samples, grid(edl));
    let i = edl
        .item_at(s)
        .ok_or_else(|| format!("nothing at {}", tc(at)))?;
    if edl.items[i].out_start() == s {
        return Err(format!("a piece already starts at {}", tc(s as f64 / rate)));
    }
    let ops = vec![EdlOp::Split { at: s }];
    apply_all(edl, &ops)?;
    Ok(HandOps {
        ops,
        words: format!("split at {}", tc(s as f64 / rate)),
    })
}

/// A sync point's wanted offset in edit-list samples.
fn want_of(rate: u32, base_t: f64, file_t: f64) -> Samples {
    ((file_t - base_t) * rate as f64).round() as Samples
}

/// The quiet-point search a split uses: `(lo, hi, dub offset)` → the
/// quietest output sample between, if it can tell.
pub type Quiet<'a> = &'a dyn Fn(Samples, Samples, Samples) -> Option<Samples>;

/// A sync point's ops and what it did: the slip it made and the offset it
/// set.
#[derive(Debug, Clone, PartialEq)]
pub struct PointOps {
    pub hand: HandOps,
    pub delta: Samples,
    pub offset: Samples,
    /// The output range of the items it slipped.
    pub moved: (Samples, Samples),
}

/// Slip the section at `base_t` so it plays the dub at `file_t`; when
/// another point in the section wants another offset (more than one frame
/// apart), split at the quietest point between them first and slip only
/// this point's side.
pub fn point_ops(
    edl: &Edl,
    others: &[SyncPoint],
    base_t: f64,
    file_t: f64,
    quiet: Option<Quiet<'_>>,
) -> Result<PointOps, String> {
    let secs = sections(edl);
    let rate = edl.rate as f64;
    let s = section_at(&secs, edl.rate, base_t)
        .ok_or_else(|| {
            format!(
                "no matched section at {}: nothing of the dub plays there",
                tc(base_t)
            )
        })?
        .clone();
    if s.speed.is_some() {
        return Err("a sync point in a section at another speed isn't supported".into());
    }
    let n = grid(edl);
    let want = want_of(edl.rate, base_t, file_t);
    let delta = snap(want - s.offset_samples, n);
    let residual = want - (s.offset_samples + delta);
    let bt = (base_t * rate).round() as Samples;
    let other = others
        .iter()
        .filter(|q| {
            let qb = (q.base_t * rate).round() as Samples;
            s.out.0 <= qb
                && qb < s.out.1
                && (want_of(edl.rate, q.base_t, q.file_t) - want).abs() > n
        })
        .min_by(|a, b| {
            (a.base_t - base_t)
                .abs()
                .total_cmp(&(b.base_t - base_t).abs())
        });
    let mut words = format!(
        "sync point {} ↔ file {}",
        short_tc(base_t),
        short_tc(file_t)
    );
    let mut ops = Vec::new();
    let mut moved = s.out;
    if let Some(q) = other {
        let qb = (q.base_t * rate).round() as Samples;
        let (lo, hi) = (bt.min(qb), bt.max(qb));
        let mid = quiet
            .and_then(|f| f(lo, hi, s.offset_samples))
            .filter(|x| *x > lo && *x < hi)
            .unwrap_or((lo + hi) / 2);
        let mut at = snap(mid, n);
        if at <= lo || at >= hi {
            at = (lo / n + 1) * n;
        }
        if at <= s.out.0 || at >= s.out.1 || at >= hi {
            return Err("the two sync points are too close to split between them".into());
        }
        ops.push(EdlOp::Split { at });
        moved = if bt < at {
            (s.out.0, at)
        } else {
            (at, s.out.1)
        };
        let split = apply_all(edl, &ops)?;
        let mine = |it: &EdlItem| {
            if bt < at {
                it.out_end() <= at && it.out_start() >= s.out.0
            } else {
                it.out_start() >= at && it.out_end() <= s.out.1
            }
        };
        if delta != 0 {
            for (i, it) in split.items.iter().enumerate() {
                if it.dub_offset() == Some(s.offset_samples) && mine(it) {
                    ops.push(EdlOp::Slip { item: i, delta });
                }
            }
        }
        words.push_str(&format!(
            "; section {} split at {}",
            s.number,
            tc(at as f64 / rate)
        ));
    } else if delta != 0 {
        ops.extend(s.items.iter().map(|&item| EdlOp::Slip { item, delta }));
    }
    if delta != 0 {
        words.push_str(&format!(
            "; {} → {}",
            offset3(s.offset),
            offset3((s.offset_samples + delta) as f64 / rate)
        ));
    } else {
        words.push_str("; the section already plays it there");
    }
    if residual.abs() > 0 && n > 1 {
        words.push_str(&format!(
            " (whole frames: {:.1} ms off)",
            residual.abs() as f64 / rate * 1000.0
        ));
    }
    apply_all(edl, &ops)?;
    Ok(PointOps {
        hand: HandOps { ops, words },
        delta,
        offset: s.offset_samples + delta,
        moved,
    })
}

/// Removing a sync point: when the section still has the offset the point
/// set, its items are put back on the offset before it (and pieces that
/// continue each other merge again); else nothing is undone. The bool says
/// whether the point's effect was undone.
pub fn point_remove_ops(edl: &Edl, p: &SyncPoint) -> (HandOps, bool) {
    let words = format!(
        "sync point {} ↔ file {} removed",
        short_tc(p.base_t),
        short_tc(p.file_t)
    );
    let changed = || {
        (
            HandOps {
                ops: vec![],
                words: format!("{words}; changed since — Reset the sync to drop its effect"),
            },
            false,
        )
    };
    if p.delta == 0 {
        return (
            HandOps {
                ops: vec![],
                words: words.clone(),
            },
            true,
        );
    }
    let (a, b) = p.moved;
    let inside: Vec<&EdlItem> = edl
        .items
        .iter()
        .filter(|it| it.out_start() < b && it.out_end() > a)
        .collect();
    let dubs: Vec<&&EdlItem> = inside
        .iter()
        .filter(|it| matches!(it, EdlItem::Dub { .. }))
        .collect();
    if dubs.is_empty()
        || inside
            .iter()
            .any(|it| it.out_start() < a || it.out_end() > b)
        || dubs.iter().any(|it| it.dub_offset() != Some(p.offset))
    {
        return changed();
    }
    let back = p.offset - p.delta;
    let ops: Vec<EdlOp> = dubs
        .iter()
        .map(|it| EdlOp::RestoreDub {
            out_start: it.out_start(),
            len: it.len(),
            dub_start: it.out_start() + back,
        })
        .collect();
    if apply_all(edl, &ops).is_err() {
        return changed();
    }
    (
        HandOps {
            ops,
            words: format!("{words}; {} again", offset3(back as f64 / edl.rate as f64)),
        },
        true,
    )
}

/// After a match: every sync point whose section still disagrees with it
/// by more than one frame is slipped (or split) as when it was added.
/// Returns the edit list and a note per point applied.
pub fn honour_points(
    edl: &Edl,
    points: &[SyncPoint],
    quiet: Option<Quiet<'_>>,
) -> (Edl, Vec<String>) {
    let mut e = edl.clone();
    let mut notes = Vec::new();
    let n = grid(&e);
    let mut sorted: Vec<&SyncPoint> = points.iter().collect();
    sorted.sort_by(|a, b| a.base_t.total_cmp(&b.base_t));
    let mut done: Vec<SyncPoint> = Vec::new();
    for p in sorted {
        let secs = sections(&e);
        let want = want_of(e.rate, p.base_t, p.file_t);
        let ok = section_at(&secs, e.rate, p.base_t)
            .is_some_and(|s| s.speed.is_none() && (s.offset_samples - want).abs() > n / 2);
        if ok {
            match point_ops(&e, &done, p.base_t, p.file_t, quiet) {
                Ok(po) => match apply_all(&e, &po.hand.ops) {
                    Ok(x) => {
                        e = x;
                        notes.push(format!("honoured {}", po.hand.words));
                    }
                    Err(x) => notes.push(format!(
                        "sync point {} not honoured: {x}",
                        short_tc(p.base_t)
                    )),
                },
                Err(x) => notes.push(format!(
                    "sync point {} not honoured: {x}",
                    short_tc(p.base_t)
                )),
            }
        }
        done.push(p.clone());
    }
    (e, notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Samples = 48_000;
    const N: Samples = 1024;

    fn dub(out: Samples, off: Samples, len: Samples) -> EdlItem {
        EdlItem::Dub {
            out_start: out,
            dub_start: out + off,
            len,
            speed: None,
        }
    }

    /// A dub late by 2.790 s (rounded to frames) until 10:09.195, then by
    /// 3.430 s; AAC 48 kHz.
    fn late_dub() -> (Edl, Samples, Samples, Samples) {
        let mut e = Edl::new(48_000, 1024, 2);
        let o1 = snap((2.790 * R as f64) as Samples, N);
        let o2 = o1 + snap((0.640 * R as f64) as Samples, N);
        let b = snap((609.195 * R as f64) as Samples, N);
        let end = 1300 * R;
        e.items.push_back(dub(0, o1, b));
        e.items.push_back(dub(b, o2, end - b));
        e.validate().unwrap();
        (e, o1, o2, b)
    }

    #[test]
    fn sections_and_an_offset_typed_in_whole_frames() {
        let (e, o1, o2, b) = late_dub();
        let s = sections(&e);
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].offset_samples, o2);
        assert_eq!(s[0].out, (0, b));
        // 3.409 s lands one AAC frame below the section's offset.
        let target = (o2 - N) as f64 / R as f64 + 0.0003;
        let h = offset_ops(&e, 700.0, Target::Set(target)).unwrap();
        let after = apply_all(&e, &h.ops).unwrap();
        let s2 = sections(&after);
        assert_eq!(s2[1].offset_samples, o2 - N);
        assert!((s2[1].offset - 3.4087).abs() < 0.01, "{}", s2[1].offset);
        // The removed piece shrinks by the same frame.
        let removed0 = (o2 - o1) as f64 / R as f64;
        let removed1 = (o2 - N - o1) as f64 / R as f64;
        assert!(
            h.words.contains(&format!(
                "removed {removed0:.3} s → removed {removed1:.3} s"
            )),
            "{}",
            h.words
        );
        assert!(h.words.starts_with("section 2: late"), "{}", h.words);
        // The same offset is refused.
        assert!(offset_ops(&e, 700.0, Target::Delta(0.004)).is_err());
        // A delta works the same.
        let d = offset_ops(&e, 10.0, Target::Delta(-0.0213)).unwrap();
        assert_eq!(d.ops, vec![EdlOp::Slip { item: 0, delta: -N }]);
    }

    #[test]
    fn a_boundary_moves_and_keeps_both_offsets() {
        let (e, o1, o2, b) = late_dub();
        let at = b as f64 / R as f64;
        let h = boundary_ops(&e, at + 0.1, at + 0.2).unwrap();
        let after = apply_all(&e, &h.ops).unwrap();
        let s = sections(&after);
        assert_eq!((s[0].offset_samples, s[1].offset_samples), (o1, o2));
        assert_eq!(s[0].out.1, snap(b + (0.2 * R as f64) as Samples, N));
        assert!(h.words.starts_with("boundary 0:10:09."), "{}", h.words);
        assert!(boundary_ops(&e, 300.0, 301.0).is_err());
    }

    #[test]
    fn a_sync_point_slips_its_section_and_a_second_one_splits_it() {
        let (e, o1, _o2, b) = late_dub();
        // The first section is really late 3.0 s at 100 s.
        let truth = 3.0;
        let p = point_ops(&e, &[], 100.0, 100.0 + truth, None).unwrap();
        let after = apply_all(&e, &p.hand.ops).unwrap();
        let s = sections(&after);
        assert!(
            (s[0].offset - truth).abs() <= N as f64 / R as f64,
            "{}",
            s[0].offset
        );
        assert_eq!(p.offset, s[0].offset_samples);
        assert_eq!(p.delta, s[0].offset_samples - o1);
        // Removing it right away gives the edit list back exactly.
        let sp = SyncPoint {
            id: 1,
            base_t: 100.0,
            file_t: 100.0 + truth,
            delta: p.delta,
            offset: p.offset,
            moved: p.moved,
        };
        let (rm, undone) = point_remove_ops(&after, &sp);
        assert!(undone);
        assert_eq!(apply_all(&after, &rm.ops).unwrap(), e);
        // A second point in the same section 0.2 s off splits it between.
        let q = point_ops(
            &after,
            std::slice::from_ref(&sp),
            400.0,
            400.0 + truth + 0.2,
            None,
        )
        .unwrap();
        assert!(q.hand.words.contains("split at"), "{}", q.hand.words);
        let after2 = apply_all(&after, &q.hand.ops).unwrap();
        let s2 = sections(&after2);
        assert_eq!(s2.len(), 3, "{s2:#?}");
        assert!(s2[0].out.1 > 100 * R && s2[0].out.1 < 400 * R);
        assert!((s2[1].offset - (truth + 0.2)).abs() <= N as f64 / R as f64);
        assert_eq!(s2[2].out.0, b);
        // Honouring both on the analysis' own list gives the same mapping.
        let sq = SyncPoint {
            id: 2,
            base_t: 400.0,
            file_t: 400.0 + truth + 0.2,
            delta: q.delta,
            offset: q.offset,
            moved: q.moved,
        };
        let (h, notes) = honour_points(&e, &[sp.clone(), sq], None);
        assert_eq!(notes.len(), 2, "{notes:?}");
        let hs = sections(&h);
        assert_eq!(hs[0].offset_samples, s2[0].offset_samples);
        assert_eq!(hs[1].offset_samples, s2[1].offset_samples);
        // A point the list already honours changes nothing.
        let (same, n0) = honour_points(&after, &[sp], None);
        assert_eq!(same, after);
        assert!(n0.is_empty());
    }

    #[test]
    fn a_point_changed_since_is_only_removed() {
        let (e, _, _, _) = late_dub();
        let p = point_ops(&e, &[], 100.0, 103.43, None).unwrap();
        let after = apply_all(&e, &p.hand.ops).unwrap();
        let moved = apply_all(
            &after,
            &offset_ops(&after, 100.0, Target::Delta(0.1)).unwrap().ops,
        )
        .unwrap();
        let sp = SyncPoint {
            id: 1,
            base_t: 100.0,
            file_t: 103.43,
            delta: p.delta,
            offset: p.offset,
            moved: p.moved,
        };
        let (rm, undone) = point_remove_ops(&moved, &sp);
        assert!(!undone);
        assert!(rm.ops.is_empty());
        assert!(rm.words.contains("Reset the sync"), "{}", rm.words);
    }

    #[test]
    fn a_split_and_a_range_replaced() {
        let (e, o1, o2, _) = late_dub();
        let h = split_ops(&e, 50.0).unwrap();
        let after = apply_all(&e, &h.ops).unwrap();
        assert_eq!(after.items.len(), 3);
        assert_eq!(sections(&after).len(), 2);
        // ReplaceRange keeps frame phase.
        let a = snap(40 * R, N);
        let b = snap(60 * R, N);
        let ok = EdlOp::ReplaceRange {
            out_start: a,
            out_end: b,
            items: vec![dub(a, o2, b - a)],
        };
        let r = apply_all(&e, &[ok]).unwrap();
        assert_eq!(sections(&r).len(), 4);
        assert_eq!(sections(&r)[1].offset_samples, o2);
        let bad = EdlOp::ReplaceRange {
            out_start: a,
            out_end: b,
            items: vec![dub(a, o1 + 7, b - a)],
        };
        assert!(apply_all(&e, &[bad]).is_err());
    }
}
