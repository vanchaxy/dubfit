//! Per-unit stream parameters used for continuity checks.
//!
//! Every access unit can be summarised as a flat list of named integer
//! parameters. Splices and imports compare consecutive units' lists:
//! a difference in a [`ParamClass::Hard`] parameter (sample rate, channel
//! layout, samples per unit, substream layout...) produces a stream that
//! decoders cannot play seamlessly; a [`ParamClass::Soft`] difference
//! (bitrate, dialnorm, mix levels...) decodes, but some decoders rebuild
//! their pipeline or change level (import diagnostic "mixed parameters",
//! QC check "parameter continuity").

use std::fmt;

/// AC3 fields carried only by the Annex D (`bsid` 6) syntax.
const ANNEX_D_ONLY: [&str; 7] = [
    "dmixmod",
    "ltrtcmixlev",
    "ltrtsurmixlev",
    "lorocmixlev",
    "lorosurmixlev",
    "dsurexmod",
    "dheadphonmod",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ParamClass {
    /// Must be identical across a splice.
    Hard,
    /// May differ, but is reported (warning).
    Soft,
}

/// One named parameter of one frame within an access unit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Param {
    /// Position of the frame inside its access unit (0 = the independent
    /// frame / DTS core; 1.. = dependent substreams / DTS-HD substreams).
    pub slot: u8,
    pub name: &'static str,
    pub value: i64,
    pub class: ParamClass,
}

/// Flat, ordered parameter list of an access unit.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct UnitParams {
    pub params: Vec<Param>,
}

/// One differing parameter between two units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamDiff {
    pub slot: u8,
    pub name: &'static str,
    pub before: Option<i64>,
    pub after: Option<i64>,
    pub class: ParamClass,
}

impl fmt::Display for ParamDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let show = |v: Option<i64>| v.map_or_else(|| "-".to_string(), |v| v.to_string());
        write!(
            f,
            "{}[{}]: {} -> {} ({:?})",
            self.name,
            self.slot,
            show(self.before),
            show(self.after),
            self.class
        )
    }
}

impl UnitParams {
    pub(crate) fn push(&mut self, slot: u8, name: &'static str, value: i64, class: ParamClass) {
        self.params.push(Param {
            slot,
            name,
            value,
            class,
        });
    }

    pub(crate) fn push_opt<T: Into<i64>>(
        &mut self,
        slot: u8,
        name: &'static str,
        value: Option<T>,
        class: ParamClass,
    ) {
        if let Some(v) = value {
            self.push(slot, name, v.into(), class);
        }
    }

    /// Looks up a parameter by slot and name.
    pub fn get(&self, slot: u8, name: &str) -> Option<i64> {
        self.params
            .iter()
            .find(|p| p.slot == slot && p.name == name)
            .map(|p| p.value)
    }

    /// Differences from `self` (before) to `after`. Parameters present on
    /// only one side are reported with `None` on the other side.
    ///
    /// AC3 `bsid` 6 (Annex D alternate syntax, what DEE writes) and the
    /// standard `bsid` ≤ 8 decode identically: a change between them is
    /// not reported, nor are the Annex D-only fields (extended mix levels,
    /// `dsurexmod`, `dheadphonmod`) present on the `bsid` 6 side only.
    /// Every other field must still match.
    pub fn diff(&self, after: &UnitParams) -> Vec<ParamDiff> {
        let mut out = self.raw_diff(after);
        let alt_slots: Vec<u8> = out
            .iter()
            .filter(|d| d.name == "bsid")
            .filter(|d| {
                self.get(d.slot, "syntax") == Some(0) && after.get(d.slot, "syntax") == Some(0)
            })
            .filter(|d| match (d.before, d.after) {
                (Some(a), Some(b)) => (a == 6) != (b == 6) && a.max(b) <= 8,
                _ => false,
            })
            .map(|d| d.slot)
            .collect();
        out.retain(|d| {
            if !alt_slots.contains(&d.slot) {
                return true;
            }
            if d.name == "bsid" {
                return false;
            }
            let six_before = self.get(d.slot, "bsid") == Some(6);
            let only_on_six = if six_before {
                d.after.is_none()
            } else {
                d.before.is_none()
            };
            !(ANNEX_D_ONLY.contains(&d.name) && only_on_six)
        });
        out
    }

    fn raw_diff(&self, after: &UnitParams) -> Vec<ParamDiff> {
        let mut out = Vec::new();
        for p in &self.params {
            match after
                .params
                .iter()
                .find(|q| q.slot == p.slot && q.name == p.name)
            {
                Some(q) if q.value == p.value => {}
                Some(q) => out.push(ParamDiff {
                    slot: p.slot,
                    name: p.name,
                    before: Some(p.value),
                    after: Some(q.value),
                    class: p.class.min(q.class),
                }),
                None => out.push(ParamDiff {
                    slot: p.slot,
                    name: p.name,
                    before: Some(p.value),
                    after: None,
                    class: p.class,
                }),
            }
        }
        for q in &after.params {
            if !self
                .params
                .iter()
                .any(|p| p.slot == q.slot && p.name == q.name)
            {
                out.push(ParamDiff {
                    slot: q.slot,
                    name: q.name,
                    before: None,
                    after: Some(q.value),
                    class: q.class,
                });
            }
        }
        out
    }

    /// True if no hard parameter differs.
    pub fn hard_compatible(&self, other: &UnitParams) -> bool {
        self.diff(other).iter().all(|d| d.class == ParamClass::Soft)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_reports_changes_and_missing() {
        let mut a = UnitParams::default();
        a.push(0, "acmod", 7, ParamClass::Hard);
        a.push(0, "dialnorm", 27, ParamClass::Soft);
        a.push(0, "cmixlev", 1, ParamClass::Soft);
        let mut b = UnitParams::default();
        b.push(0, "acmod", 7, ParamClass::Hard);
        b.push(0, "dialnorm", 31, ParamClass::Soft);
        b.push(1, "acmod", 2, ParamClass::Hard);
        let d = a.diff(&b);
        assert_eq!(d.len(), 3);
        assert!(
            d.iter()
                .any(|x| x.name == "dialnorm" && x.after == Some(31))
        );
        assert!(d.iter().any(|x| x.name == "cmixlev" && x.after.is_none()));
        assert!(
            d.iter()
                .any(|x| x.slot == 1 && x.before.is_none() && x.class == ParamClass::Hard)
        );
        assert!(!a.hard_compatible(&b));
        assert!(a.diff(&a).is_empty());
    }

    fn ac3(bsid: i64, extra: &[(&'static str, i64)]) -> UnitParams {
        let mut p = UnitParams::default();
        p.push(0, "syntax", 0, ParamClass::Hard);
        p.push(0, "acmod", 7, ParamClass::Hard);
        p.push(0, "bsid", bsid, ParamClass::Soft);
        p.push(0, "dialnorm", 27, ParamClass::Soft);
        p.push(0, "cmixlev", 0, ParamClass::Soft);
        for (n, v) in extra {
            p.push(0, n, *v, ParamClass::Soft);
        }
        p
    }

    #[test]
    fn bsid_6_and_8_are_equivalent_when_the_rest_matches() {
        let src = ac3(8, &[]);
        let dee = ac3(6, &[("dmixmod", 2), ("lorocmixlev", 4), ("dsurexmod", 1)]);
        assert!(src.diff(&dee).is_empty(), "{:?}", src.diff(&dee));
        assert!(dee.diff(&src).is_empty());
        // Anything else still counts: dialnorm, and compre presence.
        let mut other = ac3(6, &[("dmixmod", 2)]);
        other.params[3].value = 31;
        other.push(0, "compre", 1, ParamClass::Soft);
        let d = src.diff(&other);
        assert_eq!(
            d.iter().map(|x| x.name).collect::<Vec<_>>(),
            ["dialnorm", "compre"]
        );
        // 6 ↔ 6 with different extended levels is a real change.
        let a = ac3(6, &[("lorocmixlev", 4)]);
        let b = ac3(6, &[("lorocmixlev", 5)]);
        assert_eq!(a.diff(&b).len(), 1);
        // E-AC3 bsid changes are not affected.
        let mut e1 = UnitParams::default();
        e1.push(0, "syntax", 1, ParamClass::Hard);
        e1.push(0, "bsid", 16, ParamClass::Soft);
        let mut e2 = e1.clone();
        e2.params[1].value = 6;
        assert_eq!(e1.diff(&e2).len(), 1);
    }
}
