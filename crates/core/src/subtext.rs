//! A cue's text edited by hand: the plan of an edit (the new raw text with
//! the cue's tags kept), the rows and checks that show it, and what the
//! writer puts into the file (with ad removal).
//!
//! An edit is keyed by the cue's number in its file, so a new sync, a hand
//! timing edit or a followed audio edit keeps it. It is checked against
//! the file's event (its raw text at the stored position): a changed file
//! makes it stale, and a stale edit is neither shown nor written.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow, bail};
use project::{CueKey, CueText};
use serde::{Deserialize, Serialize};
use subs::{Removal, SubEvent, SubFormat};

use crate::pipeline::Session;
use crate::subedit::CueRow;

/// One edited cue as the checks list it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CueTextInfo {
    pub cue: usize,
    pub text: String,
    pub original: String,
    /// Tags of the cue kept around the new text.
    pub tags: usize,
    /// The cue is dropped from the output (inside a cut, dropped by hand
    /// or as an ad): the edit is kept and written again if it comes back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dropped: bool,
    /// The file no longer has this cue as it was edited: not applied.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
}

/// What a text edit would do (nothing recorded).
#[derive(Debug, Clone, PartialEq)]
pub struct TextPlan {
    pub cue: usize,
    /// `None`: back to the original text.
    pub edit: Option<CueText>,
    /// The cue's text before and after.
    pub before: String,
    pub after: String,
    /// The cue's raw text after (tags kept).
    pub raw: String,
    pub tags: usize,
    /// Nothing would change.
    pub unchanged: bool,
}

/// The texts of `edits` shown on `rows` (by cue number) when a row still
/// reads the edit's original; returns the cues whose edit is stale.
pub fn overlay(rows: &mut [CueRow], edits: &BTreeMap<usize, CueText>) -> Vec<usize> {
    let mut stale = Vec::new();
    for (&n, e) in edits {
        match rows.get_mut(n.wrapping_sub(1)) {
            Some(r) if r.text == e.original => {
                r.original = Some(std::mem::replace(&mut r.text, e.text.clone()));
            }
            _ => stale.push(n),
        }
    }
    stale
}

/// Deletes the cues of `deleted` from `rows` (no times, `deleted`) when a
/// row still reads the cue's original text (before a text edit); returns
/// the stale ones. The order and overlap checks are run again.
pub fn overlay_deleted(rows: &mut [CueRow], deleted: &BTreeMap<usize, CueKey>) -> Vec<usize> {
    let mut stale = Vec::new();
    for (&n, k) in deleted {
        match rows.get_mut(n.wrapping_sub(1)) {
            Some(r) if r.original.as_deref().unwrap_or(&r.text) == k.original => {
                r.start = None;
                r.end = None;
                r.deleted = true;
                r.flags.clear();
            }
            _ => stale.push(n),
        }
    }
    if deleted.len() > stale.len() {
        crate::subedit::check_order_and_overlap(rows);
    }
    stale
}

/// One cue deleted by hand as the checks list it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeletedCueInfo {
    pub cue: usize,
    pub text: String,
    /// The file no longer has this cue as it was: not applied.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
}

/// What deleting or restoring cues would do (nothing recorded).
#[derive(Debug, Clone, PartialEq)]
pub struct DeletePlan {
    /// Cue number → its key (to delete) and its text.
    pub cues: Vec<(usize, CueKey, String)>,
}

/// The event of cue `n` (its number among the file's cues).
fn event_of(ev: &[SubEvent], n: usize) -> Option<&SubEvent> {
    ev.iter().find(|e| e.n == n)
}

/// Whether `e` is still the event a stored edit was made on.
fn matches(ev: &[SubEvent], n: usize, e: &CueText) -> bool {
    ev.get(e.ordinal)
        .is_some_and(|x| x.n == n && x.raw == e.original_raw)
}

impl Session {
    /// The cue texts edited by hand on a track (cue number → edit).
    pub fn cue_texts(&self, track: &str) -> BTreeMap<usize, CueText> {
        self.project
            .state()
            .sub_texts
            .get(track)
            .cloned()
            .unwrap_or_default()
    }

    /// The cues deleted by hand on a track (cue number → key).
    pub fn deleted_cues(&self, track: &str) -> BTreeMap<usize, CueKey> {
        self.project
            .state()
            .sub_deleted
            .get(track)
            .cloned()
            .unwrap_or_default()
    }

    /// Shows the track's edited texts and deleted cues on its rows (stale
    /// ones are not).
    pub fn overlay_cue_texts(&self, track: &str, rows: &mut [CueRow]) {
        let t = self.cue_texts(track);
        if !t.is_empty() {
            overlay(rows, &t);
        }
        let d = self.deleted_cues(track);
        if !d.is_empty() {
            overlay_deleted(rows, &d);
        }
    }

    /// The track's deleted cues for the checks, with `rows` (already
    /// overlaid) telling which are stale.
    pub fn deleted_cue_infos(&self, track: &str, rows: &[CueRow]) -> Vec<DeletedCueInfo> {
        self.deleted_cues(track)
            .into_iter()
            .map(|(n, k)| DeletedCueInfo {
                cue: n,
                stale: !rows.get(n.wrapping_sub(1)).is_some_and(|r| r.deleted),
                text: k.original,
            })
            .collect()
    }

    /// The keys to delete cues `ns` of a text track: refused on an image
    /// track, an unknown cue or one already deleted.
    pub fn cue_delete_plan(&self, track: &str, ns: &[usize]) -> Result<DeletePlan> {
        let (fmt, _, ev, _) = self
            .sub_events(track)
            .map_err(|e| anyhow!("{track}: {e:#}"))?;
        if fmt == SubFormat::Pgs {
            bail!("{track} is an image subtitle track: its cues can't be deleted one by one");
        }
        if ns.is_empty() {
            bail!("no cue to delete");
        }
        let done = self.deleted_cues(track);
        let mut cues = Vec::new();
        for &n in ns {
            let e = event_of(&ev, n).ok_or_else(|| anyhow!("{track} has no cue {n}"))?;
            if done.contains_key(&n) {
                bail!("cue {n} is already deleted");
            }
            if cues.iter().any(|(m, _, _)| *m == n) {
                continue;
            }
            let shown = self
                .cue_texts(track)
                .remove(&n)
                .filter(|x| matches(&ev, n, x))
                .map_or(e.text.clone(), |x| x.text);
            cues.push((
                n,
                CueKey {
                    ordinal: e.ordinal,
                    original_raw: e.raw.clone(),
                    original: e.text.clone(),
                },
                shown,
            ));
        }
        Ok(DeletePlan { cues })
    }

    /// The track's edited cues for the checks, with `rows` (already
    /// overlaid) telling which are dropped and which stale.
    pub fn cue_text_infos(&self, track: &str, rows: &[CueRow]) -> Vec<CueTextInfo> {
        self.cue_texts(track)
            .into_iter()
            .map(|(n, e)| {
                let row = rows.get(n.wrapping_sub(1));
                let applied = row.is_some_and(|r| r.original.as_deref() == Some(&e.original));
                CueTextInfo {
                    cue: n,
                    tags: row.map_or(0, |r| r.tags),
                    dropped: applied && row.is_some_and(|r| r.start.is_none()),
                    stale: !applied,
                    text: e.text,
                    original: e.original,
                }
            })
            .collect()
    }

    /// What the writer does to a text track besides its times: the ad
    /// removal and the edited texts. An edited cue is not trimmed as an ad
    /// (the user's text is what they want); a cue deleted as an ad stays
    /// deleted. Stale edits are left out.
    pub fn sub_rewrite(&self, track: &str) -> Result<Removal> {
        let mut r = self.sub_ads_removal(track).unwrap_or_default();
        let texts = self.cue_texts(track);
        let deleted = self.deleted_cues(track);
        if texts.is_empty() && deleted.is_empty() {
            return Ok(r);
        }
        let (_, _, ev, _) = self.sub_events(track)?;
        for (n, e) in texts {
            if matches(&ev, n, &e) {
                r.trim.remove(&e.ordinal);
                r.text.insert(e.ordinal, e.raw);
            }
        }
        // Cues deleted by hand: their events are dropped.
        for (n, k) in deleted {
            if ev
                .get(k.ordinal)
                .is_some_and(|x| x.n == n && x.raw == k.original_raw)
            {
                r.trim.remove(&k.ordinal);
                r.text.remove(&k.ordinal);
                r.drop.insert(k.ordinal);
            }
        }
        Ok(r)
    }

    /// The edit that gives cue `n` the text `text` (lines separated by
    /// `\n`), keeping its tags. Typing the original text back is "back to
    /// the original".
    pub fn cue_text_plan(&self, track: &str, n: usize, text: Option<&str>) -> Result<TextPlan> {
        let (fmt, _, ev, _) = self
            .sub_events(track)
            .map_err(|e| anyhow!("{track}: {e:#}"))?;
        if fmt == SubFormat::Pgs {
            bail!("{track} is an image subtitle track: it has no text to edit");
        }
        let e = event_of(&ev, n).ok_or_else(|| anyhow!("{track} has no cue {n}"))?;
        let cur = self
            .cue_texts(track)
            .remove(&n)
            .filter(|x| matches(&ev, n, x));
        let before = cur.as_ref().map_or(e.text.clone(), |c| c.text.clone());
        let before_raw = cur.as_ref().map_or(e.raw.clone(), |c| c.raw.clone());
        let Some(text) = text else {
            return Ok(TextPlan {
                cue: n,
                edit: None,
                before,
                after: e.text.clone(),
                raw: e.raw.clone(),
                tags: subs::tag_count(&e.raw, fmt),
                unchanged: cur.is_none(),
            });
        };
        let want = subs::normalize_text(text, fmt);
        if want == subs::normalize_text(&e.text, fmt) {
            return Ok(TextPlan {
                cue: n,
                edit: None,
                before,
                after: e.text.clone(),
                raw: e.raw.clone(),
                tags: subs::tag_count(&e.raw, fmt),
                unchanged: cur.is_none(),
            });
        }
        let raw = subs::retext(&before_raw, fmt, &want).map_err(|x| anyhow!("cue {n}: {x}"))?;
        let after = subs::display_text(&raw, fmt);
        Ok(TextPlan {
            cue: n,
            unchanged: raw == before_raw,
            tags: subs::tag_count(&raw, fmt),
            edit: Some(CueText {
                ordinal: e.ordinal,
                original_raw: e.raw.clone(),
                original: e.text.clone(),
                raw: raw.clone(),
                text: after.clone(),
            }),
            before,
            after,
            raw,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(n: usize, text: &str) -> CueRow {
        CueRow {
            n,
            start: Some(n as f64),
            end: Some(n as f64 + 1.0),
            src_start: n as f64,
            src_end: n as f64 + 1.0,
            text: text.into(),
            original: None,
            tags: 0,
            flags: vec![],
            deleted: false,
        }
    }

    /// An edit shows on its row by number; a row that no longer reads the
    /// original (another file) is not changed and is stale.
    #[test]
    fn edited_texts_show_on_their_rows() {
        let mut rows = vec![row(1, "Перша"), row(2, "Друга\nрядок"), row(3, "Третя")];
        let e = |o: &str, t: &str| CueText {
            ordinal: 0,
            original_raw: o.into(),
            original: o.into(),
            raw: t.into(),
            text: t.into(),
        };
        let edits: BTreeMap<usize, CueText> = [
            (2, e("Друга\nрядок", "Друга\nзмінена")),
            (3, e("Не та", "x")),
            (9, e("Немає", "y")),
        ]
        .into();
        let stale = overlay(&mut rows, &edits);
        assert_eq!(stale, [3, 9]);
        assert_eq!(rows[1].text, "Друга\nзмінена");
        assert_eq!(rows[1].original.as_deref(), Some("Друга\nрядок"));
        assert_eq!(rows[2].text, "Третя");
        assert!(rows[2].original.is_none());
    }

    /// A deleted cue loses its times and its flags, also when its text was
    /// edited; the overlap it made with its neighbour goes; a row that no
    /// longer reads the deleted cue's text is stale.
    #[test]
    fn deleted_cues_leave_the_rows() {
        let mut rows = vec![row(1, "Перша"), row(2, "Друга"), row(3, "Третя")];
        // Cue 2 overlaps cue 3 by half a second.
        rows[1].end = Some(3.5);
        crate::subedit::check_order_and_overlap(&mut rows);
        assert!(rows[2].flags.iter().any(|f| f.kind == "overlap"));
        rows[1].original = Some("Друга".into());
        rows[1].text = "Змінена".into();
        let k = |o: &str| CueKey {
            ordinal: 0,
            original_raw: o.into(),
            original: o.into(),
        };
        let del: BTreeMap<usize, CueKey> = [(2, k("Друга")), (3, k("Інша"))].into();
        let stale = overlay_deleted(&mut rows, &del);
        assert_eq!(stale, [3]);
        assert!(rows[1].deleted && rows[1].start.is_none() && rows[1].end.is_none());
        assert!(rows[1].flags.is_empty());
        assert!(rows[2].flags.is_empty(), "no overlap with a deleted cue");
        assert!(!rows[2].deleted && rows[2].start.is_some());
    }
}
