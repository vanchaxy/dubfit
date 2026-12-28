//! Deterministic EDL edit ops (the EDL part of `project::Op`).

use serde::{Deserialize, Serialize};

use crate::error::EdlError;
use crate::model::{Edl, EdlItem, Gains, Samples};
use crate::review::ReviewItem;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "op")]
pub enum EdlOp {
    /// Moves boundary `boundary` (the start of item `boundary`, ≥ 1) by
    /// `delta` samples. Both neighbours keep their source mapping.
    MoveBoundary { boundary: usize, delta: Samples },
    /// Sets the gain of a Fill/Mute item (constant when `end_db` is None).
    SetGain {
        item: usize,
        start_db: Vec<f32>,
        end_db: Option<Vec<f32>>,
    },
    /// Sets the crossfades of a Fill/Mute item (5–80 ms).
    SetCrossfade {
        item: usize,
        in_ms: f32,
        out_ms: f32,
    },
    /// Replaces `[out_start, out_start+len)` by a fill from the reference
    /// at the same position (unity gain unless `gain_db` is given: one
    /// value for every channel, or one per channel).
    InsertFill {
        out_start: Samples,
        len: Samples,
        xfade_ms: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gain_db: Option<Vec<f32>>,
    },
    /// Replaces a range by the original bed (a Mute item: rendered like a
    /// fill from the reference at the same position).
    InsertMute {
        out_start: Samples,
        len: Samples,
        xfade_ms: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gain_db: Option<Vec<f32>>,
        #[serde(default)]
        reason: String,
    },
    /// Removes the dub material in `[out_start, out_start+len)`: the rest
    /// of that Dub item slips by `len` (what follows moves up) and the next
    /// item's start pulls back by `len`, so it keeps its own sync. The
    /// output length never changes.
    DeleteRange { out_start: Samples, len: Samples },
    /// Replaces a range by dub material from `dub_start` at unit speed
    /// ("keep the dub here": undoes a fill, mute or silence).
    RestoreDub {
        out_start: Samples,
        len: Samples,
        dub_start: Samples,
    },
    /// Plays the dub material from the dub position at `out_start` at
    /// ratio `num/den` (output samples per dub sample) over the range; a
    /// `tempo` change keeps the pitch. Items after the range keep their
    /// mapping. A ratio of 1 restores unit speed.
    SetSpeed {
        out_start: Samples,
        len: Samples,
        num: i64,
        den: i64,
        #[serde(default)]
        tempo: bool,
    },
    /// Replaces a range by silence.
    InsertSilence { out_start: Samples, len: Samples },
    /// Splits the item containing `at` into two with the same mapping.
    Split { at: Samples },
    /// Slips a Dub item's source by `delta` (its output range stays): the
    /// content under it comes from `delta` later in the dub.
    Slip { item: usize, delta: Samples },
    /// Replaces `[out_start, out_end)` by `items` (contiguous from
    /// `out_start` to `out_end`): a range found again. In a same-fps edit
    /// list every Dub item keeps its frame phase.
    ReplaceRange {
        out_start: Samples,
        out_end: Samples,
        items: Vec<EdlItem>,
    },
}

impl EdlOp {
    pub fn apply(&self, edl: &mut Edl) -> Result<(), EdlError> {
        let n = edl.frame_samples.max(1) as Samples;
        let same_fps = edl.mode == crate::Mode::SameFps;
        // Positions may sit off the grid (their frames are re-encoded);
        // lengths that shift later dub material must be whole frames so
        // the dub's frame phase is kept.
        let on_grid = |x: Samples| !same_fps || x % n == 0;
        match self {
            EdlOp::MoveBoundary { boundary, delta } => {
                let b = *boundary;
                if b == 0 || b >= edl.items.len() {
                    return Err(EdlError::Op(format!("no boundary {b}")));
                }
                let mut left = edl.items[b - 1].clone();
                let mut right = edl.items[b].clone();
                left.move_end(*delta);
                right.move_start(*delta);
                if left.len() <= 0 || right.len() <= 0 {
                    return Err(EdlError::Op("the move would empty an item".into()));
                }
                edl.items.set(b - 1, left);
                edl.items.set(b, right);
            }
            EdlOp::SetGain {
                item,
                start_db,
                end_db,
            } => {
                let it = edl
                    .items
                    .get_mut(*item)
                    .ok_or_else(|| EdlError::Op(format!("no item {item}")))?;
                match it {
                    EdlItem::Fill { gain, .. } | EdlItem::Mute { gain, .. } => {
                        *gain = Gains {
                            start_db: start_db.clone(),
                            end_db: end_db.as_ref().unwrap_or(start_db).clone(),
                        };
                    }
                    _ => return Err(EdlError::Op(format!("item {item} has no gain"))),
                }
            }
            EdlOp::SetCrossfade {
                item,
                in_ms,
                out_ms,
            } => {
                for v in [in_ms, out_ms] {
                    if *v != 0.0 && !(5.0..=80.0).contains(v) {
                        return Err(EdlError::Op(format!("crossfade {v} ms outside 5–80")));
                    }
                }
                let it = edl
                    .items
                    .get_mut(*item)
                    .ok_or_else(|| EdlError::Op(format!("no item {item}")))?;
                match it {
                    EdlItem::Fill {
                        xfade_in_ms,
                        xfade_out_ms,
                        ..
                    }
                    | EdlItem::Mute {
                        xfade_in_ms,
                        xfade_out_ms,
                        ..
                    } => {
                        *xfade_in_ms = *in_ms;
                        *xfade_out_ms = *out_ms;
                    }
                    _ => return Err(EdlError::Op(format!("item {item} has no crossfades"))),
                }
            }
            EdlOp::InsertFill {
                out_start,
                len,
                xfade_ms,
                gain_db,
            } => {
                if *len <= 0 {
                    return Err(EdlError::Op("select a range to fill".into()));
                }
                check_xfade(*xfade_ms)?;
                let it = EdlItem::Fill {
                    out_start: *out_start,
                    ref_start: *out_start,
                    len: *len,
                    gain: gains_of(gain_db.as_deref(), edl.channels)?,
                    xfade_in_ms: *xfade_ms,
                    xfade_out_ms: *xfade_ms,
                };
                edl.replace_range(*out_start, Some(out_start + len), &[it])?;
            }
            EdlOp::InsertMute {
                out_start,
                len,
                xfade_ms,
                gain_db,
                reason,
            } => {
                if *len <= 0 {
                    return Err(EdlError::Op("select a range for the original bed".into()));
                }
                check_xfade(*xfade_ms)?;
                let it = EdlItem::Mute {
                    out_start: *out_start,
                    ref_start: *out_start,
                    len: *len,
                    gain: gains_of(gain_db.as_deref(), edl.channels)?,
                    xfade_in_ms: *xfade_ms,
                    xfade_out_ms: *xfade_ms,
                    reason: if reason.is_empty() {
                        "replaced with the original bed".into()
                    } else {
                        reason.clone()
                    },
                };
                edl.replace_range(*out_start, Some(out_start + len), &[it])?;
            }
            EdlOp::DeleteRange { out_start, len } => {
                let (a, d) = (*out_start, *len);
                if d <= 0 {
                    return Err(EdlError::Op("select a range to delete".into()));
                }
                if !on_grid(d) {
                    return Err(EdlError::Op(format!(
                        "a cut must be whole audio frames long ({n} samples each) so the rest of the dub stays copied: the length is not on the {n}-sample grid"
                    )));
                }
                let i = edl
                    .item_at(a)
                    .ok_or_else(|| EdlError::Op("nothing at the range start".into()))?;
                let it = edl.items[i].clone();
                if !matches!(it, EdlItem::Dub { .. }) || it.speed().is_some() {
                    return Err(EdlError::Op(format!(
                        "delete works on dub material at normal speed; here is {}",
                        if it.speed().is_some() {
                            "a speed section"
                        } else {
                            it.kind()
                        }
                    )));
                }
                if a + d >= it.out_end() {
                    return Err(EdlError::Op(
                        "the range must end inside the same matched section".into(),
                    ));
                }
                // Split at a, slip the rest by d, pull the next start back.
                let head = it.clipped(it.out_start(), a);
                let mut rest = it.clipped(a, it.out_end()).expect("a is inside the item");
                if let EdlItem::Dub { dub_start, .. } = &mut rest {
                    *dub_start += d;
                }
                let mut repl: Vec<EdlItem> = head.into_iter().collect();
                let has_next = i + 1 < edl.items.len();
                if has_next {
                    rest.move_end(-d);
                    let mut next = edl.items[i + 1].clone();
                    next.move_start(-d);
                    repl.push(rest);
                    repl.push(next);
                    let end = edl.items[i + 1].out_end();
                    edl.replace_range(it.out_start(), Some(end), &repl)?;
                } else {
                    repl.push(rest);
                    edl.replace_range(it.out_start(), Some(it.out_end()), &repl)?;
                }
            }
            EdlOp::RestoreDub {
                out_start,
                len,
                dub_start,
            } => {
                if !on_grid(*dub_start - *out_start) || *len <= 0 {
                    return Err(EdlError::Op(
                        "the restored dub must keep its frame phase (whole frames from its position)".into(),
                    ));
                }
                edl.replace_range(
                    *out_start,
                    Some(out_start + len),
                    &[EdlItem::Dub {
                        out_start: *out_start,
                        dub_start: *dub_start,
                        len: *len,
                        speed: None,
                    }],
                )?;
            }
            EdlOp::SetSpeed {
                out_start,
                len,
                num,
                den,
                tempo,
            } => {
                let (a, l) = (*out_start, *len);
                if l <= 0 || *num <= 0 || *den <= 0 {
                    return Err(EdlError::Op("select a range and a positive ratio".into()));
                }
                let r = *num as f64 / *den as f64;
                if !(0.5..=2.0).contains(&r) {
                    return Err(EdlError::Op(format!("ratio {r:.4} outside 0.5–2")));
                }
                let i = edl
                    .item_at(a)
                    .ok_or_else(|| EdlError::Op("nothing at the range start".into()))?;
                let it = &edl.items[i];
                let pos = it.dub_pos(a).ok_or_else(|| {
                    EdlError::Op(format!(
                        "speed works on dub material; here is a {}",
                        it.kind()
                    ))
                })?;
                let unit = num == den;
                let dub_start = pos.round() as Samples;
                if unit && (dub_start as f64 - pos).abs() > 1e-6 {
                    return Err(EdlError::Op(
                        "normal speed needs the range to start on the dub's grid".into(),
                    ));
                }
                if unit && !on_grid(dub_start - a) {
                    return Err(EdlError::Op(
                        "normal speed needs the range to start on the dub's frame grid".into(),
                    ));
                }
                let speed = if unit {
                    None
                } else if *tempo {
                    Some(crate::model::Speed::with_tempo(*num, *den, *num, *den))
                } else {
                    Some(crate::model::Speed::new(*num, *den))
                };
                edl.replace_range(
                    a,
                    Some(a + l),
                    &[EdlItem::Dub {
                        out_start: a,
                        dub_start,
                        len: l,
                        speed,
                    }],
                )?;
            }
            EdlOp::InsertSilence { out_start, len } => {
                if *len <= 0 {
                    return Err(EdlError::Op("select a range to silence".into()));
                }
                edl.replace_range(
                    *out_start,
                    Some(out_start + len),
                    &[EdlItem::Silence {
                        out_start: *out_start,
                        len: *len,
                    }],
                )?;
            }
            EdlOp::Split { at } => {
                let i = edl
                    .item_at(*at)
                    .ok_or_else(|| EdlError::Op(format!("nothing at {at}")))?;
                let it = &edl.items[i];
                if it.out_start() == *at {
                    return Ok(());
                }
                let (a, b) = (
                    it.clipped(it.out_start(), *at),
                    it.clipped(*at, it.out_end()),
                );
                let (Some(a), Some(b)) = (a, b) else {
                    return Err(EdlError::Op("bad split".into()));
                };
                edl.items.set(i, a);
                edl.items.insert(i + 1, b);
            }
            EdlOp::Slip { item, delta } => {
                if !on_grid(*delta) {
                    return Err(EdlError::Op(format!(
                        "a slip must be whole audio frames ({n} samples each) so the dub stays copied: {delta} is not on the grid"
                    )));
                }
                let it = edl
                    .items
                    .get_mut(*item)
                    .ok_or_else(|| EdlError::Op(format!("no item {item}")))?;
                match it {
                    EdlItem::Dub { dub_start, .. } => *dub_start += delta,
                    _ => return Err(EdlError::Op(format!("item {item} is not a dub item"))),
                }
            }
            EdlOp::ReplaceRange {
                out_start,
                out_end,
                items,
            } => {
                if out_end <= out_start || items.is_empty() {
                    return Err(EdlError::Op("nothing to replace".into()));
                }
                if items.last().map(|i| i.out_end()) != Some(*out_end) {
                    return Err(EdlError::Op(
                        "the new items must end where the range ends".into(),
                    ));
                }
                for it in items {
                    if let Some(o) = it.dub_offset()
                        && it.speed().is_none()
                        && !on_grid(o)
                    {
                        return Err(EdlError::Op(format!(
                            "a dub item off its frame phase ({n} samples each)"
                        )));
                    }
                }
                edl.replace_range(*out_start, Some(*out_end), items)?;
            }
        }
        edl.validate()
    }
}

fn check_xfade(ms: f32) -> Result<(), EdlError> {
    if ms != 0.0 && !(5.0..=80.0).contains(&ms) {
        return Err(EdlError::Op(format!("crossfade {ms} ms outside 5–80")));
    }
    Ok(())
}

/// Constant gains from one value (every channel) or one per channel.
fn gains_of(db: Option<&[f32]>, channels: u16) -> Result<Gains, EdlError> {
    let ch = channels.max(1) as usize;
    match db {
        None | Some([]) => Ok(Gains::unity(ch)),
        Some([g]) => Ok(Gains::constant(vec![*g; ch])),
        Some(v) if v.len() == ch => Ok(Gains::constant(v.to_vec())),
        Some(v) => Err(EdlError::Op(format!("{} gains for {ch} channels", v.len()))),
    }
}

/// Applies review option `option` of `item` to the EDL.
pub fn resolve_review(edl: &mut Edl, item: &ReviewItem, option: &str) -> Result<(), EdlError> {
    let o = item.option(option).ok_or_else(|| {
        EdlError::Op(format!(
            "review item {} has no option '{option}' (options: {})",
            item.id,
            item.option_names().join(", ")
        ))
    })?;
    if o.items.is_empty() && !item.tail {
        // `accept` on a boundary or a cut: nothing changes.
        return Ok(());
    }
    if option == item.default_option && item.resolved.is_none() {
        // The derived EDL already applies the default (with placed fill
        // boundaries and estimated gains); splicing the precomputed
        // alternative again would undo that placement.
        return Ok(());
    }
    let b = if item.tail { None } else { Some(item.out_end) };
    edl.replace_range(item.out_start, b, &o.items)
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: Samples = 1024;

    /// Two unit-speed sections: offset 0 for frames 0..100, then +10
    /// frames (a 10-frame cut in the dub) for frames 100..200.
    fn two_sections() -> Edl {
        let mut e = Edl::new(48_000, N as u32, 2);
        e.items.push_back(EdlItem::Dub {
            out_start: 0,
            dub_start: 0,
            len: 100 * N,
            speed: None,
        });
        e.items.push_back(EdlItem::Dub {
            out_start: 100 * N,
            dub_start: 110 * N,
            len: 100 * N,
            speed: None,
        });
        e.validate().unwrap();
        e
    }

    #[test]
    fn delete_range_skips_dub_and_keeps_the_next_sync() {
        let mut e = two_sections();
        let len = e.out_len();
        EdlOp::DeleteRange {
            out_start: 40 * N,
            len: 5 * N,
        }
        .apply(&mut e)
        .unwrap();
        assert_eq!(e.out_len(), len, "the output timeline never moves");
        assert_eq!(e.items.len(), 3);
        // Before the range: unchanged.
        assert_eq!(e.items[0].out_end(), 40 * N);
        assert_eq!(e.items[0].dub_offset(), Some(0));
        // The rest of the section plays 5 frames later in the dub.
        assert_eq!(e.items[1].out_start(), 40 * N);
        assert_eq!(e.items[1].dub_offset(), Some(5 * N));
        assert_eq!(e.items[1].out_end(), 95 * N);
        // The next section starts 5 frames earlier with its own mapping.
        assert_eq!(e.items[2].out_start(), 95 * N);
        assert_eq!(e.items[2].dub_offset(), Some(10 * N));
        // An off-grid position is fine (its frames are re-encoded); the
        // length must be whole frames so the dub keeps its frame phase.
        let mut g = two_sections();
        EdlOp::DeleteRange {
            out_start: 40 * N + 7,
            len: N,
        }
        .apply(&mut g)
        .unwrap();
        g.validate().unwrap();
        // Refusals: off-grid length, across a section, not dub material.
        let mut f = two_sections();
        assert!(
            EdlOp::DeleteRange {
                out_start: 40 * N,
                len: N + 7
            }
            .apply(&mut f)
            .unwrap_err()
            .to_string()
            .contains("whole audio frames")
        );
        assert!(
            EdlOp::DeleteRange {
                out_start: 95 * N,
                len: 10 * N
            }
            .apply(&mut f)
            .unwrap_err()
            .to_string()
            .contains("same matched section")
        );
        assert_eq!(f, two_sections(), "a refused op changes nothing");
    }

    #[test]
    fn insert_mute_and_fill_with_gain() {
        let mut e = two_sections();
        EdlOp::InsertMute {
            out_start: 20 * N,
            len: 10 * N,
            xfade_ms: 20.0,
            gain_db: Some(vec![-1.5]),
            reason: String::new(),
        }
        .apply(&mut e)
        .unwrap();
        let m = &e.items[1];
        assert_eq!(m.kind(), "mute");
        assert_eq!(m.gain().unwrap().start_db, vec![-1.5, -1.5]);
        assert_eq!(m.ref_offset(), Some(0));
        assert!(m.needs_encode());
        assert_eq!(e.items[2].dub_offset(), Some(0), "the dub resumes in sync");
        EdlOp::InsertFill {
            out_start: 150 * N,
            len: 4 * N,
            xfade_ms: 30.0,
            gain_db: Some(vec![-1.0, -2.0]),
        }
        .apply(&mut e)
        .unwrap();
        let f = e.items.iter().find(|i| i.kind() == "fill").unwrap();
        assert_eq!(f.gain().unwrap().start_db, vec![-1.0, -2.0]);
        let mut g = two_sections();
        assert!(
            EdlOp::InsertMute {
                out_start: 0,
                len: N,
                xfade_ms: 200.0,
                gain_db: None,
                reason: String::new()
            }
            .apply(&mut g)
            .is_err()
        );
        // Old JSON without a gain still parses.
        let op: EdlOp = serde_json::from_str(
            r#"{"op":"insert_fill","out_start":0,"len":1024,"xfade_ms":20.0}"#,
        )
        .unwrap();
        assert!(matches!(op, EdlOp::InsertFill { gain_db: None, .. }));
    }

    #[test]
    fn set_speed_makes_one_speed_section_and_back() {
        let mut e = two_sections();
        EdlOp::SetSpeed {
            out_start: 10 * N,
            len: 20 * N,
            num: 25_025,
            den: 24_000,
            tempo: true,
        }
        .apply(&mut e)
        .unwrap();
        let s = e.items[1].speed().expect("a speed item");
        assert_eq!(s.tempo_value(), s.value(), "tempo carries the whole ratio");
        assert_eq!(e.items[1].out_start(), 10 * N);
        assert_eq!(e.items[1].len(), 20 * N);
        assert_eq!(
            e.items[2].dub_offset(),
            Some(0),
            "after the range: as before"
        );
        e.validate().unwrap();
        // Ratio 1 restores the plain dub (normalised into one item again).
        EdlOp::SetSpeed {
            out_start: 10 * N,
            len: 20 * N,
            num: 1,
            den: 1,
            tempo: false,
        }
        .apply(&mut e)
        .unwrap();
        assert_eq!(e, two_sections());
        // Not on a fill.
        let mut f = two_sections();
        EdlOp::InsertFill {
            out_start: 0,
            len: 4 * N,
            xfade_ms: 20.0,
            gain_db: None,
        }
        .apply(&mut f)
        .unwrap();
        assert!(
            EdlOp::SetSpeed {
                out_start: 0,
                len: N,
                num: 2,
                den: 1,
                tempo: false
            }
            .apply(&mut f)
            .is_err()
        );
    }
}
