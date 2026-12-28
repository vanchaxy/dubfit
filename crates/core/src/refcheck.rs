//! The reference check: for every fitted track, how closely it matches each
//! of the base's non-Ukrainian audio tracks. The result is shown next to
//! the fit's reference ("Best match: English (84 vs 77)"); nothing is
//! changed — the user picks the reference.

use anyhow::{Result, anyhow};
use project::{ProjectState, StreamKind, TrackId, split_track_id, track_id};
use serde::{Deserialize, Serialize};
use sync::refcheck::{RefCheckParams, check_references};
use sync::{StreamSel, Track, load_track};

use crate::pipeline::Session;
use crate::pool::original_lang;
use crate::roles::track_name;

/// The base's candidate references: its non-commentary, non-Ukrainian audio
/// tracks. The check needs at least two.
pub fn candidates(st: &ProjectState) -> Vec<TrackId> {
    let Some(b) = st.base_source() else {
        return vec![];
    };
    b.streams
        .iter()
        .flatten()
        .filter(|s| {
            s.kind == StreamKind::Audio && !s.commentary && !mux::lang::same(&s.lang, "ukr")
        })
        .map(|s| track_id(b.id, s.index))
        .collect()
}

/// Project meta key of a fit's result.
fn key(fit: &str) -> String {
    format!("refcheck:{fit}")
}

/// One fit's stored result.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BestBase {
    /// The best-matching base track.
    pub track: TrackId,
    pub name: String,
    /// It beats the runner-up by ≥ 5 %.
    pub clear: bool,
    /// Every candidate's median match (GCC-PHAT PSR), best first.
    pub scores: Vec<Score>,
    /// Aligned chunks measured.
    pub chunks: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Score {
    pub track: TrackId,
    pub name: String,
    pub psr: f64,
}

impl BestBase {
    /// "Best match: English audio (84 vs 77 for Japanese audio)".
    pub fn words(&self) -> String {
        let s = &self.scores;
        match (s.first(), s.get(1)) {
            (Some(a), Some(b)) if self.clear => format!(
                "Best match: {} ({:.0} vs {:.0} for {})",
                a.name, a.psr, b.psr, b.name
            ),
            (Some(a), Some(b)) => format!(
                "No clear best match: {} {:.0}, {} {:.0}",
                a.name, a.psr, b.name, b.psr
            ),
            _ => String::new(),
        }
    }
}

/// A fit's stored result, if it was checked against the current
/// candidates.
pub fn result_of(s: &Session, fit: &str) -> Option<BestBase> {
    let v = s.project.meta(&key(fit)).ok()??;
    let b: BestBase = serde_json::from_str(&v).ok()?;
    let mut have: Vec<&str> = b.scores.iter().map(|x| x.track.as_str()).collect();
    let cands = candidates(s.project.state());
    let mut want: Vec<&str> = cands.iter().map(String::as_str).collect();
    have.sort();
    want.sort();
    (have == want).then_some(b)
}

/// Fits in the output not checked yet (against the current candidates).
pub fn pending(s: &Session) -> Vec<TrackId> {
    let st = s.project.state();
    if candidates(st).len() < 2 {
        return vec![];
    }
    st.active_fit_ids()
        .into_iter()
        .filter(|f| result_of(s, f).is_none())
        .collect()
}

impl Session {
    /// Runs the reference check on `tracks` (default: every fit not checked
    /// yet) and stores the results in the project meta (no history change,
    /// no reference changed).
    pub fn reference_check(
        &mut self,
        tracks: Option<Vec<TrackId>>,
    ) -> Result<Vec<(TrackId, BestBase)>> {
        let st = self.project.state().clone();
        let cands = candidates(&st);
        if cands.len() < 2 {
            return Err(anyhow!(
                "the base has only one non-Ukrainian audio track: nothing to compare"
            ));
        }
        let todo = match tracks {
            Some(t) => t,
            None => pending(self),
        };
        if todo.is_empty() {
            return Ok(vec![]);
        }
        let orig = original_lang(&st);
        let align = st
            .default_reference(orig.as_deref())
            .and_then(|t| cands.iter().position(|c| *c == t))
            .unwrap_or(0);
        let prober = self.prober();
        let load = |t: &str| -> Result<Track> {
            split_track_id(t).ok_or_else(|| anyhow!("bad track id {t}"))?;
            let (src, p) = st
                .pool_stream(t)
                .ok_or_else(|| anyhow!("no pool track {t}"))?;
            let p = p.ok_or_else(|| anyhow!("{t}: source not probed"))?;
            Ok(load_track(
                &prober,
                &src.path,
                &StreamSel::Index(p.index),
                "ref",
                false,
            )?)
        };
        self.stage(0.0, "decoding the base's audio tracks")?;
        let refs: Vec<Track> = cands.iter().map(|t| load(t)).collect::<Result<_>>()?;
        let rate = refs[0].analysis.sample_rate();
        let ref_data: Vec<&[f32]> = refs
            .iter()
            .map(|r| r.analysis.as_f32().ok_or_else(|| anyhow!("analysis PCM")))
            .collect::<Result<_>>()?;
        let mut out = Vec::new();
        for (k, fit) in todo.iter().enumerate() {
            self.stage(
                0.1 + 0.9 * k as f32 / todo.len() as f32,
                &format!("checking {}", track_name(&st, fit)),
            )?;
            let d = load(fit)?;
            let dd = d.analysis.as_f32().ok_or_else(|| anyhow!("analysis PCM"))?;
            let Some(r) = check_references(dd, &ref_data, align, rate, &RefCheckParams::default())
            else {
                continue;
            };
            let mut scores: Vec<Score> = cands
                .iter()
                .zip(&r.psr)
                .map(|(t, p)| Score {
                    track: t.clone(),
                    name: track_name(&st, t),
                    psr: (p * 10.0).round() / 10.0,
                })
                .collect();
            scores.sort_by(|a, b| b.psr.total_cmp(&a.psr));
            let b = BestBase {
                track: cands[r.best].clone(),
                name: track_name(&st, &cands[r.best]),
                clear: r.clear,
                scores,
                chunks: r.chunks,
            };
            self.project
                .set_meta(&key(fit), &serde_json::to_string(&b)?)?;
            out.push((fit.clone(), b));
        }
        Ok(out)
    }
}
