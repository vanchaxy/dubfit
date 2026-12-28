//! Subtitles you can see and sync by hand: cue rows with their text and
//! checks, hand edits on top of a sync and the per-section confidence of a
//! track.
//!
//! Times here are output **container** seconds (what the map produces);
//! the editor's timeline is container time minus the reference's container
//! delay ([`Session::sub_view_delay`]).

use anyhow::{Result, anyhow, bail};
use project::{StreamKind, SubEdit, Treatment};
use serde::{Deserialize, Serialize};
use subs::{SpanFate, TextCue, TimeMap};

use crate::editor::short_tc;
use crate::pipeline::Session;

/// The map of one hand edit.
pub fn edit_map(e: &SubEdit) -> TimeMap {
    TimeMap::range_edit(e.from, e.to, e.offset, e.scale, e.drop)
}

/// A check on one cue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CueFlag {
    /// `cut` (part of it lies in removed audio), `jump` (it straddles a
    /// jump between sections), `dropped`, `overlap` (with another cue,
    /// after sync or edits), `order` (now before a cue it came after).
    pub kind: String,
    pub message: String,
}

/// One cue: where it is now, where it came from, its text and checks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CueRow {
    /// 1-based, in file order (sorted by source start).
    pub n: usize,
    /// Output seconds; `None` when the cue is dropped (inside a cut).
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub src_start: f64,
    pub src_end: f64,
    pub text: String,
    /// Its text before a hand edit of it; `None` when not edited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<String>,
    /// Tags and drawings in its raw text, kept by a text edit.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tags: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<CueFlag>,
    /// Deleted by hand: no output times, not written.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl CueRow {
    pub fn flagged(&self) -> bool {
        !self.flags.is_empty()
    }
}

const EPS: f64 = 0.01;

/// Time spans in seconds.
type Spans = Vec<(f64, f64)>;

/// The rows of `cues` (file order) through `map` (`None` = untouched),
/// with their checks.
pub fn cue_rows(cues: &[TextCue], map: Option<&TimeMap>) -> Vec<CueRow> {
    let mut rows: Vec<CueRow> = cues
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let (start, end, flag) = match map {
                None => (Some(c.start), Some(c.end), None),
                Some(m) => {
                    let fate = m.span_fate(c.start, c.end);
                    let span = m.map_span(c.start, c.end);
                    let flag = match fate {
                        SpanFate::Whole => None,
                        SpanFate::Cut => Some(CueFlag {
                            kind: "cut".into(),
                            message: "cut by a removed part of the audio (an ad cut): it ends or starts at the cut".into(),
                        }),
                        SpanFate::Jump => Some(CueFlag {
                            kind: "jump".into(),
                            message: "straddles a jump between two sections: shortened to the larger part".into(),
                        }),
                        SpanFate::Dropped => Some(CueFlag {
                            kind: "dropped".into(),
                            message: "dropped: it lies inside removed audio".into(),
                        }),
                    };
                    (span.map(|s| s.0), span.map(|s| s.1), flag)
                }
            };
            CueRow {
                n: i + 1,
                start,
                end,
                src_start: c.start,
                src_end: c.end,
                text: c.text.clone(),
                original: None,
                tags: c.tags,
                flags: flag.into_iter().collect(),
                deleted: false,
            }
        })
        .collect();
    check_order_and_overlap(&mut rows);
    rows
}

/// Flags the cues now out of order or overlapping (again: earlier `order`
/// and `overlap` flags are replaced), e.g. after cues were deleted.
pub fn check_order_and_overlap(rows: &mut [CueRow]) {
    for r in rows.iter_mut() {
        r.flags.retain(|f| f.kind != "order" && f.kind != "overlap");
    }
    // Order: a cue now before the one it came after (deleted cues have no
    // times and are skipped).
    let timed: Vec<usize> = (0..rows.len()).filter(|&i| !rows[i].deleted).collect();
    for w in timed.windows(2) {
        let (p, i) = (w[0], w[1]);
        if let (Some(a), Some(b)) = (rows[p].start, rows[i].start)
            && b < a - 0.001
            && rows[i].src_start >= rows[p].src_start
        {
            let m = format!("out of order: now before #{}", rows[p].n);
            rows[i].flags.push(CueFlag {
                kind: "order".into(),
                message: m,
            });
        }
    }
    // Overlaps that the sync or the edits made (ASS layers that overlap in
    // the source are meant to).
    let mut by_start: Vec<(usize, f64)> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| r.start.map(|s| (i, s)))
        .collect();
    by_start.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut reach: Option<usize> = None; // the row reaching furthest so far
    for (i, _) in by_start {
        if let Some(p) = reach {
            let (pe, cs) = (rows[p].end.unwrap_or(0.0), rows[i].start.unwrap_or(0.0));
            let raw =
                rows[p].src_end.min(rows[i].src_end) - rows[p].src_start.max(rows[i].src_start);
            if pe - cs > EPS && raw <= EPS {
                let m = format!("overlaps #{} by {:.1} s", rows[p].n, pe - cs);
                rows[i].flags.push(CueFlag {
                    kind: "overlap".into(),
                    message: m,
                });
            }
        }
        if reach.is_none_or(|p| rows[i].end > rows[p].end) {
            reach = Some(i);
        }
    }
}

impl CueRow {
    /// Output start and end of a live cue; `None` when it is dropped.
    fn live_span(&self) -> Option<(f64, f64)> {
        self.start.map(|s| {
            let e = self
                .end
                .expect("a live cue has an end: start and end are set together");
            (s, e)
        })
    }
}

/// What a hand edit should do (times: output container seconds).
#[derive(Debug, Clone, PartialEq)]
pub enum EditSpec {
    /// Move every cue starting in `[from, to)` (open ends: all) by `delta`.
    Shift {
        delta: f64,
        from: Option<f64>,
        to: Option<f64>,
    },
    /// The same for one section of the track (both ends given).
    Section { delta: f64, from: f64, to: f64 },
    /// Move cue `n` (and cues starting with it) by `delta`.
    MoveCue { n: usize, delta: f64 },
    /// Drop cue `n` from the output.
    DropCue { n: usize },
    /// Cue `a` belongs at `a_at`, cue `b` at `b_at`: one offset and one
    /// stretch over the whole track.
    TwoPoint {
        a: usize,
        a_at: f64,
        b: usize,
        b_at: f64,
    },
}

/// Places a range's ends in the gaps around the cues starting inside it,
/// so each cue moves whole. Returns the ends and the cue count.
pub fn snap_range(
    rows: &[CueRow],
    from: Option<f64>,
    to: Option<f64>,
) -> (Option<f64>, Option<f64>, usize) {
    let inside = |s: f64| from.is_none_or(|f| s >= f) && to.is_none_or(|t| s < t);
    let live: Vec<(f64, f64)> = rows.iter().filter_map(CueRow::live_span).collect();
    let set: Vec<&(f64, f64)> = live.iter().filter(|(s, _)| inside(*s)).collect();
    if set.is_empty() {
        return (from, to, 0);
    }
    let lo = set.iter().map(|(s, _)| *s).fold(f64::MAX, f64::min);
    let hi = set.iter().map(|(_, e)| *e).fold(f64::MIN, f64::max);
    let f = from.map(|_| {
        let prev = live
            .iter()
            .filter(|(s, _)| !inside(*s) && *s < lo)
            .map(|(_, e)| *e)
            .fold(f64::MIN, f64::max);
        if prev == f64::MIN {
            lo - 0.5
        } else if prev <= lo {
            (prev + lo) / 2.0
        } else {
            lo - 0.001
        }
    });
    let t = to.map(|_| {
        let next = live
            .iter()
            .filter(|(s, _)| !inside(*s) && *s >= lo)
            .map(|(s, _)| *s)
            .fold(f64::MAX, f64::min);
        if next == f64::MAX {
            hi + 0.5
        } else if next >= hi {
            (hi + next) / 2.0
        } else {
            next
        }
    });
    (f, t, set.len())
}

/// The output start of cue `n` (1-based), which must be live.
fn cue_start(rows: &[CueRow], n: usize) -> Result<f64> {
    let r = rows
        .get(n.wrapping_sub(1))
        .ok_or_else(|| anyhow!("no cue #{n} (the track has {} cues)", rows.len()))?;
    let Some(start) = r.start else {
        bail!("cue #{n} is dropped (inside removed audio): it has no time to move");
    };
    Ok(start)
}

/// The edit for `spec` on the current `rows` (`delay` only for the labels'
/// timeline times).
pub fn make_edit(rows: &[CueRow], spec: &EditSpec, delay: f64) -> Result<SubEdit> {
    let secs = |d: f64| format!("{d:+.3} s");
    let edit = |kind: &str, from, to, offset, scale, drop, cues, label: String| SubEdit {
        kind: kind.into(),
        from,
        to,
        offset,
        scale,
        drop,
        cues,
        label,
    };
    Ok(match *spec {
        EditSpec::Shift { delta, from, to } => {
            let (f, t, n) = snap_range(rows, from, to);
            if n == 0 {
                bail!("no cues start in that range");
            }
            let label = match (from, to) {
                (None, None) => format!("Shift all {}", secs(delta)),
                _ => format!(
                    "Shift {n} cue(s) {}–{} {}",
                    from.map_or("start".into(), |x| short_tc(x - delay)),
                    to.map_or("end".into(), |x| short_tc(x - delay)),
                    secs(delta)
                ),
            };
            edit("shift", f, t, delta, 1.0, false, n, label)
        }
        EditSpec::Section { delta, from, to } => {
            if to <= from {
                bail!("a section needs its end after its start");
            }
            let (f, t, n) = snap_range(rows, Some(from), Some(to));
            if n == 0 {
                bail!("no cues start in that section");
            }
            let label = format!(
                "Section {}–{} {} ({n} cues)",
                short_tc(from - delay),
                short_tc(to - delay),
                secs(delta)
            );
            edit("section", f, t, delta, 1.0, false, n, label)
        }
        EditSpec::MoveCue { n, delta } => {
            let s = cue_start(rows, n)?;
            let (f, t, k) = snap_range(rows, Some(s), Some(s + 0.0005));
            let label = format!("Moved cue #{n} {}", secs(delta));
            edit("move_cue", f, t, delta, 1.0, false, k.max(1), label)
        }
        EditSpec::DropCue { n } => {
            let s = cue_start(rows, n)?;
            let (f, t, k) = snap_range(rows, Some(s), Some(s + 0.0005));
            edit(
                "drop_cue",
                f,
                t,
                0.0,
                1.0,
                true,
                k.max(1),
                format!("Dropped cue #{n}"),
            )
        }
        EditSpec::TwoPoint { a, a_at, b, b_at } => {
            let (ma, mb) = (cue_start(rows, a)?, cue_start(rows, b)?);
            if (mb - ma).abs() < 1.0 {
                bail!(
                    "pick two cues at least 1 s apart (#{a} and #{b} are {:.2} s apart)",
                    (mb - ma).abs()
                );
            }
            let scale = (b_at - a_at) / (mb - ma);
            if !(0.9..=1.1).contains(&scale) {
                bail!("those times give a stretch of ×{scale:.5}: more than 10 %, check the picks");
            }
            let offset = a_at - ma * scale;
            let n = rows.iter().filter(|r| r.start.is_some()).count();
            let label = format!(
                "Two-point sync: shift {}, stretch ×{scale:.5} (#{a} → {}, #{b} → {})",
                secs(a_at - ma),
                short_tc(a_at - delay),
                short_tc(b_at - delay)
            );
            edit("two_point", None, None, offset, scale, false, n, label)
        }
    })
}

/// How many rows an edit moved or dropped (start changed by more than 1 ms).
pub fn moved(before: &[CueRow], after: &[CueRow]) -> usize {
    before
        .iter()
        .zip(after)
        .filter(|(a, b)| match (a.start, b.start) {
            (Some(x), Some(y)) => (x - y).abs() > 0.001,
            (x, y) => x.is_some() != y.is_some(),
        })
        .count()
}

/// What an audio edit did to the subtitles following it: per track, cues
/// moved and cues newly cut or dropped (UI toast "Subtitles updated to
/// follow …").
pub fn followed(
    before: &[(String, Vec<CueRow>)],
    after: &[(String, Vec<CueRow>)],
) -> Vec<serde_json::Value> {
    let cut = |r: &CueRow| {
        r.flags
            .iter()
            .any(|f| f.kind == "cut" || f.kind == "dropped")
    };
    before
        .iter()
        .filter_map(|(t, b)| {
            let (_, a) = after.iter().find(|(x, _)| x == t)?;
            let newly: Vec<usize> = a
                .iter()
                .zip(b)
                .filter(|(x, y)| cut(x) && !cut(y))
                .map(|(x, _)| x.n)
                .collect();
            Some(serde_json::json!({ "track": t, "moved": moved(b, a), "cut": newly }))
        })
        .collect()
}

/// A stretch of cues sharing one piece of the final map.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubSection {
    pub start: f64,
    pub end: f64,
    pub cues: usize,
    /// Offset of its first cue (output − source), ms.
    pub offset_ms: f64,
    pub scale: f64,
    /// Share of cue time inside the reference's activity (base subtitles or
    /// a cached speech timeline); `None` without a reference.
    pub confidence: Option<f64>,
    /// `high` (≥ 0.8), `medium` (≥ 0.5), `low` or `unknown`.
    pub level: String,
}

pub fn level(c: Option<f64>) -> String {
    match c {
        None => "unknown",
        Some(c) if c >= 0.8 => "high",
        Some(c) if c >= 0.5 => "medium",
        Some(_) => "low",
    }
    .into()
}

/// Sections of `rows` (one per piece of `map`) with their confidence
/// against `reference` intervals (output seconds, sorted).
pub fn sections(
    rows: &[CueRow],
    map: Option<&TimeMap>,
    reference: Option<&[(f64, f64)]>,
) -> Vec<SubSection> {
    let mut live: Vec<(&CueRow, (f64, f64))> = rows
        .iter()
        .filter_map(|r| r.live_span().map(|span| (r, span)))
        .collect();
    live.sort_by(|a, b| a.1.0.total_cmp(&b.1.0));
    let piece_of = |r: &CueRow| -> (Option<usize>, f64) {
        match map {
            None => (None, 1.0),
            Some(m) => {
                let p = m.best_piece(r.src_start, r.src_end);
                (
                    p.and_then(|p| m.pieces.iter().position(|q| q == p)),
                    p.map_or(1.0, |p| p.scale),
                )
            }
        }
    };
    let mut out: Vec<(Option<usize>, SubSection, Spans)> = Vec::new();
    for (r, span) in live {
        let (k, scale) = piece_of(r);
        match out.last_mut() {
            Some((pk, s, v)) if *pk == k => {
                s.end = s.end.max(span.1);
                s.cues += 1;
                v.push(span);
            }
            _ => out.push((
                k,
                SubSection {
                    start: span.0,
                    end: span.1,
                    cues: 1,
                    offset_ms: (span.0 - r.src_start) * 1000.0,
                    scale,
                    confidence: None,
                    level: String::new(),
                },
                vec![span],
            )),
        }
    }
    out.into_iter()
        .map(|(_, mut s, v)| {
            s.confidence =
                reference.map(|r| crate::subsync::confidence(&v, r, &TimeMap::shift(0.0)));
            s.level = level(s.confidence);
            s
        })
        .collect()
}

/// A font an ASS track uses and whether the output will have it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubFont {
    pub name: String,
    /// `attached`, `system` or `missing`.
    pub status: String,
    pub cues: usize,
}

/// Everything checked on one subtitle track.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubChecks {
    pub track: String,
    pub method: String,
    /// The fitted audio it follows.
    pub follows: Option<String>,
    pub cues: usize,
    pub cut: usize,
    pub dropped: usize,
    pub jump: usize,
    pub overlap: usize,
    pub order: usize,
    pub edits: Vec<SubEdit>,
    /// Cue texts edited by hand.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub texts: Vec<crate::subtext::CueTextInfo>,
    /// Cues deleted by hand.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deleted: Vec<crate::subtext::DeletedCueInfo>,
    /// What the section confidence is measured against.
    pub reference: Option<String>,
    pub sections: Vec<SubSection>,
    pub fonts: Vec<SubFont>,
    /// The flagged cues.
    pub flagged: Vec<CueRow>,
}

impl Session {
    /// Output container time minus this, is the editor's timeline time.
    pub fn sub_view_delay(&self) -> f64 {
        let st = self.project.state();
        st.fit_ids()
            .first()
            .and_then(|f| st.fits[f].analysis.as_ref())
            .map_or(0.0, |a| a.ref_container_delay_secs)
    }

    /// Cues of a pool subtitle track with their text (container seconds).
    pub fn track_text_cues(&self, track: &str) -> Result<Vec<TextCue>> {
        let f = self.subtitle_file(track)?;
        Ok(subs::file_text_cues(&f)?.1)
    }

    /// The track's rows through its current map (sync + hand edits).
    pub fn sub_rows(&self, track: &str) -> Result<(Vec<CueRow>, Option<TimeMap>)> {
        let cues = self.track_text_cues(track)?;
        let map = self.sub_time_map(track)?;
        let mut rows = cue_rows(&cues, map.as_ref());
        self.overlay_cue_texts(track, &mut rows);
        Ok((rows, map))
    }

    /// The edit for `spec` and what it would do: (edit, rows after, cues
    /// moved). Nothing is recorded.
    pub fn sub_edit_plan(
        &self,
        track: &str,
        spec: &EditSpec,
    ) -> Result<(SubEdit, Vec<CueRow>, usize)> {
        let st = self.project.state();
        let (sid, _) =
            project::split_track_id(track).ok_or_else(|| anyhow!("bad track id {track}"))?;
        let ps = st.pool_stream(track).and_then(|(_, p)| p);
        if ps.is_none_or(|p| p.kind != StreamKind::Subtitles) {
            bail!("{track} is not a subtitle track");
        }
        let kept = st
            .output_track(track)
            .map(|t| t.treatment == Treatment::PassThrough)
            .unwrap_or(st.base == Some(sid));
        if kept {
            bail!("{track} is kept as is: give it the Sync role before editing its timing");
        }
        let cues = self.track_text_cues(track)?;
        let map = self
            .sub_time_map(track)?
            .unwrap_or_else(|| TimeMap::shift(0.0));
        let before = cue_rows(&cues, Some(&map));
        let mut e = make_edit(&before, spec, self.sub_view_delay())?;
        let after = cue_rows(&cues, Some(&map.then(&edit_map(&e))));
        let n = moved(&before, &after);
        e.cues = n;
        Ok((e, after, n))
    }

    /// Reference activity for checking a track (output seconds): the base
    /// subtitle track that matches it best, else the base original audio's
    /// speech when its timeline is cached. Never runs whisper.
    fn check_reference(&self, track: &str, rows: &[CueRow]) -> Option<(String, Vec<(f64, f64)>)> {
        let spans: Vec<(f64, f64)> = rows
            .iter()
            .filter_map(|r| Some((r.start?, r.end?)))
            .collect();
        let mut best: Option<(f64, String, Spans)> = None;
        for b in self.base_subtitle_tracks(Some(track)) {
            let Ok(mut rc) = self.track_cues(&b) else {
                continue;
            };
            rc.sort_by(|x, y| x.0.total_cmp(&y.0));
            let c = crate::subsync::confidence(&spans, &rc, &TimeMap::shift(0.0));
            if best.as_ref().is_none_or(|x| c > x.0) {
                best = Some((c, format!("base subtitles {b}"), rc));
            }
        }
        if let Some((_, n, v)) = best {
            return Some((n, v));
        }
        let st = self.project.state();
        let audio = st.default_reference(crate::pool::original_lang(st).as_deref())?;
        let mut iv = self.cached_speech_activity(&audio)?;
        iv.sort_by(|x, y| x.0.total_cmp(&y.0));
        Some((format!("speech of {audio} (cached)"), iv))
    }

    /// Fonts of an ASS track and whether any file of the project (or the
    /// user's font files) has them.
    pub fn sub_fonts(&self, track: &str) -> Vec<SubFont> {
        let Ok(used) = self.ass_track_fonts(track) else {
            return vec![];
        };
        let st = self.project.state();
        let mut have: Vec<String> = Vec::new();
        for s in &st.sources {
            for (_, names) in self.attachment_fonts(s.id).unwrap_or_default() {
                have.extend(names);
            }
        }
        for p in &st.mux_extras.fonts {
            if let Ok(b) = std::fs::read(p) {
                have.extend(crate::fonts::font_names(&b));
            }
        }
        used.into_iter()
            .map(|(name, cues)| {
                let status = if have.iter().any(|h| crate::fonts::same_font(h, &name)) {
                    "attached"
                } else if crate::fonts::is_core_font(&name) {
                    "system"
                } else {
                    "missing"
                };
                SubFont {
                    name,
                    status: status.into(),
                    cues,
                }
            })
            .collect()
    }

    /// The checks of one subtitle track.
    pub fn sub_checks(&self, track: &str) -> Result<SubChecks> {
        let (rows, map) = self.sub_rows(track)?;
        let st = self.project.state();
        let sync = st.sub_syncs.get(track);
        let method = sync
            .and_then(|s| s.result.as_ref().map(|r| r.method.clone()))
            .or_else(|| {
                let m = sync
                    .map(|s| s.method.clone())
                    .unwrap_or(project::SubSyncMethod::Auto);
                self.resolve_sub_method(track, &m)
                    .ok()
                    .map(|m| m.name().to_string())
            })
            .unwrap_or_else(|| "auto".into());
        let follows = self.sub_follows(track);
        let count = |k: &str| {
            rows.iter()
                .filter(|r| r.flags.iter().any(|f| f.kind == k))
                .count()
        };
        let reference = self.check_reference(track, &rows);
        let secs = sections(
            &rows,
            map.as_ref(),
            reference.as_ref().map(|r| r.1.as_slice()),
        );
        Ok(SubChecks {
            track: track.into(),
            method,
            follows,
            cues: rows.len(),
            cut: count("cut"),
            dropped: count("dropped"),
            jump: count("jump"),
            overlap: count("overlap"),
            order: count("order"),
            edits: sync.map(|s| s.edits.clone()).unwrap_or_default(),
            texts: self.cue_text_infos(track, &rows),
            deleted: self.deleted_cue_infos(track, &rows),
            reference: reference.map(|r| r.0),
            sections: secs,
            fonts: self.sub_fonts(track),
            flagged: rows.into_iter().filter(CueRow::flagged).collect(),
        })
    }

    /// Rows of every layout subtitle track that follows `fit` (to say what
    /// an audio edit did to them).
    pub fn follower_rows(&self, fit: &str) -> Vec<(String, Vec<CueRow>)> {
        let st = self.project.state();
        st.layout
            .iter()
            .filter(|t| t.kind == StreamKind::Subtitles)
            .filter(|t| self.sub_follows(&t.track).as_deref() == Some(fit))
            .filter_map(|t| Some((t.track.clone(), self.sub_rows(&t.track).ok()?.0)))
            .collect()
    }

    /// The fitted audio a subtitle track follows (its method, its accepted
    /// result, or the cascade's choice), if any.
    pub fn sub_follows(&self, track: &str) -> Option<String> {
        let st = self.project.state();
        if st
            .output_track(track)
            .is_some_and(|t| t.treatment == Treatment::PassThrough)
        {
            return None;
        }
        let sync = st.sub_syncs.get(track);
        if let Some(f) = sync.and_then(|s| s.method.linked_fit()) {
            return Some(f.clone());
        }
        if let Some(r) = sync.and_then(|s| s.result.as_ref())
            && (r.method == "follow" || r.method == "follow_speech")
        {
            return r.reference.clone();
        }
        if sync.is_none_or(|s| s.method == project::SubSyncMethod::Auto)
            && let Ok(m) = self.resolve_sub_method(track, &project::SubSyncMethod::Auto)
        {
            return m.linked_fit().cloned();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(a: f64, b: f64, t: &str) -> TextCue {
        TextCue {
            start: a,
            end: b,
            text: t.into(),
            tags: 0,
        }
    }

    fn cues() -> Vec<TextCue> {
        vec![
            cue(10.0, 12.0, "one"),
            cue(13.0, 15.0, "two"),
            cue(16.0, 18.0, "three"),
            cue(30.0, 32.0, "four"),
        ]
    }

    #[test]
    fn rows_flag_cut_overlap_and_order() {
        // A cut of the source 14..20 s: #2 is cut, #3 dropped.
        let m = TimeMap {
            pieces: vec![
                subs::Piece {
                    src_start: 0.0,
                    src_end: 14.0,
                    out_start: 0.0,
                    scale: 1.0,
                },
                subs::Piece {
                    src_start: 20.0,
                    src_end: 100.0,
                    out_start: 14.0,
                    scale: 1.0,
                },
            ],
        };
        let r = cue_rows(&cues(), Some(&m));
        assert_eq!(r[1].flags[0].kind, "cut");
        assert_eq!(r[1].end, Some(14.0));
        assert_eq!(r[2].flags[0].kind, "dropped");
        assert!(r[2].start.is_none());
        assert!(r[0].flags.is_empty() && r[3].flags.is_empty());
        // Moving #4 back onto #1: it overlaps and is out of order.
        let e = make_edit(
            &cue_rows(&cues(), None),
            &EditSpec::MoveCue { n: 4, delta: -19.5 },
            0.0,
        )
        .unwrap();
        let after = cue_rows(&cues(), Some(&TimeMap::shift(0.0).then(&edit_map(&e))));
        let kinds: Vec<&str> = after[3].flags.iter().map(|f| f.kind.as_str()).collect();
        assert!(
            kinds.contains(&"order") && kinds.contains(&"overlap"),
            "{kinds:?}"
        );
        assert_eq!(after[3].start, Some(10.5));
        // Overlaps already in the source (ASS layers) are not flagged.
        let layered = vec![cue(1.0, 5.0, "sign"), cue(2.0, 3.0, "line")];
        assert!(cue_rows(&layered, None).iter().all(|r| r.flags.is_empty()));
    }

    #[test]
    fn edits_move_whole_cues() {
        let rows = cue_rows(&cues(), None);
        // A range shift of #2–#3 places its ends in the gaps.
        let e = make_edit(
            &rows,
            &EditSpec::Section {
                delta: 0.5,
                from: 12.9,
                to: 17.0,
            },
            0.0,
        )
        .unwrap();
        assert_eq!((e.from, e.to), (Some(12.5), Some(24.0)));
        let m = TimeMap::shift(0.0).then(&edit_map(&e));
        let after = cue_rows(&cues(), Some(&m));
        assert_eq!(moved(&rows, &after), 2);
        assert_eq!((after[1].start, after[1].end), (Some(13.5), Some(15.5)));
        assert!(after.iter().all(|r| r.flags.is_empty()));
        // Two-point: #1 → 11 s, #4 → 32 s.
        let e = make_edit(
            &rows,
            &EditSpec::TwoPoint {
                a: 1,
                a_at: 11.0,
                b: 4,
                b_at: 32.0,
            },
            0.0,
        )
        .unwrap();
        let m = TimeMap::shift(0.0).then(&edit_map(&e));
        let after = cue_rows(&cues(), Some(&m));
        assert!((after[0].start.unwrap() - 11.0).abs() < 1e-9);
        assert!((after[3].start.unwrap() - 32.0).abs() < 1e-9);
        assert!(
            e.label
                .starts_with("Two-point sync: shift +1.000 s, stretch ×1.05000")
        );
        // Shift all keeps one constant piece; a drop removes the cue.
        let e = make_edit(
            &rows,
            &EditSpec::Shift {
                delta: -0.25,
                from: None,
                to: None,
            },
            0.0,
        )
        .unwrap();
        assert!(
            (TimeMap::shift(0.0)
                .then(&edit_map(&e))
                .constant_shift()
                .unwrap()
                + 0.25)
                .abs()
                < 1e-9
        );
        let e = make_edit(&rows, &EditSpec::DropCue { n: 2 }, 0.0).unwrap();
        let after = cue_rows(&cues(), Some(&TimeMap::shift(0.0).then(&edit_map(&e))));
        assert!(after[1].start.is_none() && after[0].start.is_some() && after[2].start.is_some());
        // Bad two-point picks are refused.
        assert!(
            make_edit(
                &rows,
                &EditSpec::TwoPoint {
                    a: 1,
                    a_at: 11.0,
                    b: 4,
                    b_at: 60.0
                },
                0.0
            )
            .is_err()
        );
    }

    #[test]
    fn sections_and_their_confidence() {
        let m = TimeMap::shift(0.0).then(&TimeMap::range_edit(Some(20.0), None, 1.0, 1.0, false));
        let rows = cue_rows(&cues(), Some(&m));
        let reference = vec![(10.0, 18.0)];
        let s = sections(&rows, Some(&m), Some(&reference));
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].cues, s[1].cues), (3, 1));
        assert_eq!(s[0].level, "high");
        assert_eq!(s[1].level, "low");
        assert!((s[1].offset_ms - 1000.0).abs() < 1e-6);
        assert_eq!(sections(&rows, Some(&m), None)[0].level, "unknown");
    }
}
