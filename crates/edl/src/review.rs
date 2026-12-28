//! Review items (the ad review list, `needs_review` / `Ask`).
//!
//! Each item carries its alternatives as concrete EDL items, precomputed
//! at derivation time, so resolving one is a deterministic op that just
//! splices the chosen items into the EDL.

use serde::{Deserialize, Serialize};

use crate::model::{EdlItem, Samples};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewKind {
    /// A MatchMap gap (`Ask`, replacement, overlap, …).
    Gap,
    /// A segment boundary with low contrast.
    Boundary,
    /// A variable-speed segment whose pitch was preserved (tempo-changed)
    /// or is unclear: `keep`, `fill` or `resample`.
    Speed,
    /// An ad / promo candidate over matched content (ad detector 4):
    /// `mute` (the level-matched original bed replaces the span) or `keep`.
    Ad,
    /// A whole-frame correction of a small-drift frame copy: the options
    /// are quiet points (`at_1`, …) where one frame is dropped or a
    /// silence frame inserted.
    FrameFix,
    /// A stretch of the predicted final sync over the sync tolerance:
    /// `shift` (a jump's whole-frame fix), `joins` (a wander's steps) and
    /// `keep`.
    SyncStep,
    /// Sound in the dub's result at the start or end where the base is
    /// silent (a sting or click of a WEB source): `silence` (whole frames,
    /// 0 s re-encoded), `base` (the base's sound, fading into the dub) and
    /// `keep`.
    Sting,
}

/// One way to resolve a review item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewOption {
    /// Short name used on the CLI/MCP: `keep`, `fill`, `silence`, `cut`,
    /// `accept`.
    pub name: String,
    pub description: String,
    /// Items that replace `[out_start, out_end)` (or everything from
    /// `out_start` for a tail item). Empty for `accept` on a boundary.
    pub items: Vec<EdlItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewItem {
    pub id: u32,
    pub kind: ReviewKind,
    pub message: String,
    pub out_start: Samples,
    pub out_end: Samples,
    /// True when the range runs to the end of the output (the options may
    /// make the output shorter).
    pub tail: bool,
    pub options: Vec<ReviewOption>,
    /// The option whose items the derived EDL already contains.
    pub default_option: String,
    /// The chosen option once resolved.
    pub resolved: Option<String>,
    /// Why it was kept as it is (`review_accept {reason}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ReviewItem {
    pub fn option(&self, name: &str) -> Option<&ReviewOption> {
        self.options.iter().find(|o| o.name == name)
    }

    pub fn is_resolved(&self) -> bool {
        self.resolved.is_some()
    }

    pub fn option_names(&self) -> Vec<&str> {
        self.options.iter().map(|o| o.name.as_str()).collect()
    }
}

/// The description of the outro option `keep_silence` (shared by the
/// derivation and the migration of older items).
pub fn keep_silence_description(silence_secs: f64) -> String {
    format!(
        "keep the dub to its end, then silence to the reference end ({silence_secs:.3} s of silence)"
    )
}

impl ReviewItem {
    /// Adds the outro option `keep_silence` ("the dub's end, then
    /// silence") to an outro item derived before that option existed: the
    /// `keep` items, then silence to the item's end, after `keep` in the
    /// option list. The default and a confirmed choice are not touched.
    /// Returns whether the item changed; no change when the item is not an
    /// outro, already has the option, or `keep` already reaches the end.
    pub fn add_missing_keep_silence(&mut self, rate: u32) -> bool {
        if self.kind != ReviewKind::Gap
            || !self.tail
            || self.option("keep_silence").is_some()
            || self.option("silence").is_none()
        {
            return false;
        }
        let Some(pos) = self.options.iter().position(|o| o.name == "keep") else {
            return false;
        };
        let keep = &self.options[pos];
        let keep_end = keep
            .items
            .last()
            .map_or(self.out_start, |x| x.out_end())
            .max(self.out_start);
        if keep_end >= self.out_end {
            return false;
        }
        let mut items = keep.items.clone();
        items.push(EdlItem::Silence {
            out_start: keep_end,
            len: self.out_end - keep_end,
        });
        let secs = (self.out_end - keep_end) as f64 / rate.max(1) as f64;
        self.options.insert(
            pos + 1,
            ReviewOption {
                name: "keep_silence".into(),
                description: keep_silence_description(secs),
                items,
            },
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An outro item as derived before `keep_silence` existed.
    fn old_outro(resolved: Option<&str>) -> ReviewItem {
        let o = |name: &str, items: Vec<EdlItem>| ReviewOption {
            name: name.into(),
            description: name.into(),
            items,
        };
        ReviewItem {
            id: 3,
            kind: ReviewKind::Gap,
            message:
                "outro: reference runs 7.083 s past the last match (dub has 2.000 s more) [Ask]"
                    .into(),
            out_start: 48_000,
            out_end: 48_000 * 8,
            tail: true,
            options: vec![
                o(
                    "keep",
                    vec![EdlItem::Dub {
                        out_start: 48_000,
                        dub_start: 47_000,
                        len: 48_000 * 2,
                        speed: None,
                    }],
                ),
                o("fill", vec![]),
                o(
                    "silence",
                    vec![EdlItem::Silence {
                        out_start: 48_000,
                        len: 48_000 * 7,
                    }],
                ),
                o("cut", vec![]),
            ],
            default_option: "keep".into(),
            resolved: resolved.map(Into::into),
            reason: None,
        }
    }

    #[test]
    fn old_outro_gets_keep_silence_after_keep() {
        for resolved in [None, Some("fill")] {
            let mut r = old_outro(resolved);
            assert!(r.add_missing_keep_silence(48_000));
            assert_eq!(
                r.option_names(),
                ["keep", "keep_silence", "fill", "silence", "cut"]
            );
            let ks = r.option("keep_silence").unwrap();
            assert_eq!(ks.items[0], r.option("keep").unwrap().items[0]);
            assert_eq!(
                ks.items[1],
                EdlItem::Silence {
                    out_start: 48_000 * 3,
                    len: 48_000 * 5
                }
            );
            assert!(
                ks.description.contains("5.000 s of silence"),
                "{}",
                ks.description
            );
            // The default and a confirmed choice stay.
            assert_eq!(r.default_option, "keep");
            assert_eq!(r.resolved.as_deref(), resolved);
            // Once only.
            assert!(!r.add_missing_keep_silence(48_000));
        }
    }

    #[test]
    fn keep_silence_is_not_added_where_it_does_not_apply() {
        // Keep already reaches the end.
        let mut r = old_outro(None);
        if let EdlItem::Dub { len, .. } = &mut r.options[0].items[0] {
            *len = 48_000 * 7;
        }
        assert!(!r.add_missing_keep_silence(48_000));
        // Not an outro.
        let mut r = old_outro(None);
        r.tail = false;
        assert!(!r.add_missing_keep_silence(48_000));
        let mut r = old_outro(None);
        r.kind = ReviewKind::Ad;
        assert!(!r.add_missing_keep_silence(48_000));
    }
}
