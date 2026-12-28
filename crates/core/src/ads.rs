//! Ad and promo detection on a fit, on top of the `ads`
//! crate.
//!
//! Detectors:
//! 1. **Alignment.** Every dub-only span of the MatchMap (cut, intro/outro
//!    cut, overlap, replacement) is an `inserted` candidate. It is already
//!    cut by the EDL; classification labels it (report, season signatures).
//! 2. **Transcript.** One packed whisper run (`uk`) covers the first 90 s,
//!    the last 150 s, every unmatched dub span ±10 s and every residual
//!    voice span; segments of the start/end windows that classify as
//!    promotional become `window` candidates.
//! 3. **Season signatures** from the template (chromaprint).
//! 4. **Voice where the original has no speech**: the residual
//!    r = dub − g·ref of every matched Dub item, against the reference's
//!    whisper speech timeline (`speech_timeline`, cached).
//!
//! Every fit mode: candidates carry output times and times in the dub file.
//! On a retime fit (one exact ratio R) the detectors run on the result in
//! output time, as on a same-fps pair, and spans map back to the dub file
//! by 1/R; nothing is rendered for detection.
//!
//! Classification is the offline keyword classifier, with the in-app LLM
//! classifier's verdict leading when the user turned it on (one batched
//! chat-completions request of candidate texts, cached; the keyword
//! verdict kept next to it and used when the endpoint fails). Claude can
//! relabel through `ads_label` using the `ad.txt` resource; the utp §3.3 policy
//! decides the action. Over-matched promos become `Mute` review items:
//! boundaries at the whisper words ±150 ms, then the quietest point within
//! ±150 ms on the frame grid, and the level-matched original bed (the
//! fill gain estimator) in place of the dub. Items over translated
//! dialogue stay open (default `keep`).

use std::path::PathBuf;

use ads::{Category, Classification, Confidence, Placement, PolicyContext, Transcript};
use anyhow::{Context, Result, anyhow, bail};
use edl::{Edl, EdlItem, Mode, ReviewItem, ReviewKind, ReviewOption};
use patch::{OutputModel, PlaceParams, estimate_gain, place_fill_boundaries};
use project::{AdCandidate, AdsState, Op};
use serde::{Deserialize, Serialize};

use crate::pipeline::{Pcms, Session};

/// Ad detection options.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdsOptions {
    /// Run whisper (when installed) on the candidate spans.
    pub transcribe: bool,
    /// Detector 4 (residual voice).
    pub residual: bool,
    /// Use the reference's whisper speech timeline for detector 4 (else
    /// every residual voice span is a review candidate).
    pub reference_vad: bool,
    /// Transcribe the whole dub instead of the targeted windows.
    pub whole_track: bool,
    /// Whisper model for transcripts (default `large-v3`).
    pub model: String,
    /// Extra whisper flags (e.g. `--ff_vocal_extract mdx_kim2
    /// --vad_method pyannote_v3 --sentence`; those models download on
    /// first use, so they are opt-in).
    pub extra_args: Vec<String>,
    /// Anime with a MAL id (self-promo is only "not recommended").
    pub anime_mal: bool,
    /// Season signatures to search (from the template).
    #[serde(default)]
    pub signatures: Vec<ads::Signature>,
    pub residual_params: ads::ResidualParams,
    /// Season template decisions by category (`(category, action)`), for
    /// candidates over matched content (never by position).
    #[serde(default)]
    pub category_actions: Vec<(String, String)>,
    /// The in-app LLM classifier, resolved by the Api from the app setting
    /// and the secret store. Never serialised (it holds the key).
    #[serde(skip)]
    pub llm: Option<LlmSetup>,
}

/// The in-app LLM classifier's endpoint for one run.
#[derive(Debug, Clone)]
pub struct LlmSetup {
    pub endpoint: tools::llm::Endpoint,
    /// Why it cannot run (e.g. no key saved): every candidate keeps the
    /// keyword verdict and the run says why.
    pub problem: Option<String>,
}

impl PartialEq for LlmSetup {
    fn eq(&self, o: &Self) -> bool {
        self.endpoint.by() == o.endpoint.by()
            && self.endpoint.base_url == o.endpoint.base_url
            && self.problem == o.problem
    }
}

/// What the LLM classifier's cache keeps per request set.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct LlmCached {
    verdicts: Vec<ads::llm::LlmVerdict>,
    invalid: usize,
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    secs: f64,
}

impl Default for AdsOptions {
    fn default() -> Self {
        Self {
            transcribe: true,
            residual: true,
            reference_vad: true,
            whole_track: true,
            model: "large-v3".into(),
            extra_args: vec!["--condition_on_previous_text".into(), "False".into()],
            anime_mal: false,
            signatures: vec![],
            residual_params: ads::ResidualParams::default(),
            category_actions: vec![],
            llm: None,
        }
    }
}

/// The packed transcript of one detection run (the `transcript` resource).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedTranscript {
    pub packed: ads::Packed,
    pub transcript: Transcript,
    pub model: String,
    pub run_secs: f64,
    #[serde(default)]
    pub exit_note: Option<String>,
}

impl PackedTranscript {
    /// Per piece: (tag, source span, its transcript in the source timeline).
    pub fn pieces(&self) -> Vec<(String, ads::Span, Transcript)> {
        (0..self.packed.pieces.len())
            .map(|i| {
                let p = &self.packed.pieces[i];
                (
                    p.tag.clone(),
                    (p.src_start, p.src_end),
                    self.packed.piece_transcript(&self.transcript, i),
                )
            })
            .collect()
    }
}

/// Whether a line has a Cyrillic letter (a Ukrainian line has one; whisper
/// writing other speech or music as words often doesn't).
pub fn has_cyrillic(t: &str) -> bool {
    t.trim().is_empty() || t.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
}

/// The recognised speech of a fit for the editor's Text tab: whisper
/// segments of the dub in order, with their output times and the ad
/// candidate each belongs to.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeechText {
    pub track: String,
    pub model: String,
    /// The transcript covers the whole dub (else only the windows and
    /// candidate spans).
    pub whole: bool,
    pub lines: Vec<SpeechLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeechLine {
    pub n: usize,
    /// Dub (source) seconds.
    pub dub_start: f64,
    pub dub_end: f64,
    /// Output seconds; None when the line was cut from the release.
    pub start: Option<f64>,
    pub end: Option<f64>,
    /// Where it sits on the timeline: its start, or the output point it was
    /// cut at.
    pub at: f64,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ad: Option<SpeechAd>,
    /// Heard only in the residual (the dub minus the base's audio): voice
    /// the whole-track pass missed under music, e.g. a promo over credits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub residual: bool,
    /// Recognition noise: not real Ukrainian speech.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub noise: bool,
    /// Noise because the line has no Cyrillic letter (it can't be
    /// unmarked by hand).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub noise_by_rule: bool,
    /// An ad candidate here was cleared as "not an ad" (P14): its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleared: Option<u32>,
    /// The line's words in output seconds `(start, end, word)`, when the
    /// transcript has word times (mute only the selected words).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<(f64, f64, String)>,
}

/// Is a transcript stretch (dub seconds) inside the noise stretches
/// (more than half of it)?
pub fn in_noise(spans: &[(f64, f64)], d0: f64, d1: f64) -> bool {
    spans
        .iter()
        .any(|&(x, y)| y.min(d1) - x.max(d0) > 0.5 * (d1 - d0).max(0.1))
}

/// The stretches left after unmarking `[d0, d1]` as noise: every stretch
/// that covers most of it is removed.
pub fn without_noise(spans: &[(f64, f64)], d0: f64, d1: f64) -> Vec<(f64, f64)> {
    spans
        .iter()
        .copied()
        .filter(|&(x, y)| y.min(d1) - x.max(d0) <= 0.5 * (d1 - d0).max(0.1))
        .collect()
}

/// The ad candidate (not cleared) over most of a dub stretch.
pub fn candidate_over(c: &[AdCandidate], d0: f64, d1: f64) -> Option<u32> {
    c.iter()
        .filter(|c| c.category != "none")
        .find(|c| c.dub_end.min(d1) - c.dub_start.max(d0) > 0.3 * (d1 - d0).max(0.1))
        .map(|c| c.id)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeechAd {
    pub id: u32,
    pub category: String,
    pub action: String,
    pub by: String,
    pub review: bool,
}

impl Session {
    /// The fit's recognised speech (from its last ad detection), or None
    /// before any transcript exists.
    pub fn speech_text(&self) -> Result<Option<SpeechText>> {
        let Some(t) = self.ads_transcript()? else {
            return Ok(None);
        };
        let fit = self.fit()?;
        let edl = self.edl()?;
        // The edit list first: what the release plays (a span the analysis
        // left dub-only but the user kept is in the release). A muted or
        // replaced range has no Dub item but is still where the sync
        // analysis put it; only what neither places is cut.
        let map = self.matchmap().ok();
        let to_out =
            |d: f64| out_of_dub(edl, d).or_else(|| map.as_ref().and_then(|m| m.dub_to_ref(d)));
        // Recognition noise: the stretches detection marked, or a line with
        // no Cyrillic letter.
        let noise_spans: Vec<(f64, f64)> = fit
            .ads
            .as_ref()
            .map(|a| a.noise.clone())
            .unwrap_or_default();
        let is_noise = |d0: f64, d1: f64, text: &str| -> bool {
            !has_cyrillic(text) || in_noise(&noise_spans, d0, d1)
        };
        let cleared_at = |d0: f64, d1: f64| -> Option<u32> {
            fit.ads.as_ref().and_then(|a| {
                a.candidates
                    .iter()
                    .filter(|c| c.category == "none")
                    .find(|c| c.dub_end.min(d1) - c.dub_start.max(d0) > 0.3 * (d1 - d0).max(0.1))
                    .map(|c| c.id)
            })
        };
        let cands = fit
            .ads
            .as_ref()
            .map(|a| a.candidates.clone())
            .unwrap_or_default();
        let mut lines = Vec::new();
        let mut covered = 0.0;
        let mut last_out = 0.0;
        for (tag, span, tr) in t.pieces() {
            if tag != TAG_DUB {
                continue;
            }
            covered += span.1 - span.0;
            for seg in &tr.segments {
                let text = seg.text.trim();
                if text.is_empty() || ads::is_hallucination(text) {
                    continue;
                }
                let (a, b) = (to_out(seg.start), to_out(seg.end));
                let (start, end) = match (a, b) {
                    (Some(a), Some(b)) if b >= a => (Some(a), Some(b)),
                    (Some(a), _) => (Some(a), None),
                    (_, Some(b)) => (None, Some(b)),
                    _ => (None, None),
                };
                let at = start.or(end).unwrap_or(last_out);
                last_out = end.or(start).unwrap_or(last_out);
                let ad = cands
                    .iter()
                    .filter(|c| c.category != "none")
                    .find(|c| {
                        let ov = c.dub_end.min(seg.end) - c.dub_start.max(seg.start);
                        ov > 0.3 * (seg.end - seg.start).max(0.1)
                    })
                    .map(|c| SpeechAd {
                        id: c.id,
                        category: c.category.clone(),
                        action: c.action.clone(),
                        by: c.by.clone(),
                        review: c.review,
                    });
                lines.push(SpeechLine {
                    n: lines.len() + 1,
                    dub_start: seg.start,
                    dub_end: seg.end,
                    start,
                    end,
                    at,
                    text: text.to_string(),
                    noise: is_noise(seg.start, seg.end, text),
                    noise_by_rule: !has_cyrillic(text),
                    cleared: cleared_at(seg.start, seg.end),
                    words: seg
                        .words
                        .iter()
                        .filter_map(|w| {
                            Some((to_out(w.start)?, to_out(w.end)?, w.word.trim().to_string()))
                        })
                        .collect(),
                    ad: if is_noise(seg.start, seg.end, text) {
                        None
                    } else {
                        ad
                    },
                    residual: false,
                });
            }
        }
        // Residual pieces are in output time: add what the whole-track
        // pass didn't hear there.
        for (tag, _, tr) in t.pieces() {
            if tag != TAG_RES {
                continue;
            }
            for seg in &tr.segments {
                let text = seg.text.trim();
                if text.is_empty() || ads::is_hallucination(text) {
                    continue;
                }
                let (a, b) = (seg.start, seg.end.max(seg.start));
                // Covered by the transcript lines together (not one by one):
                // a long residual clip over several short lines is no news.
                let covered: f64 = lines
                    .iter()
                    .filter_map(|l| Some((l.start?, l.end?)))
                    .map(|(x, y)| (y.min(b) - x.max(a)).max(0.0))
                    .sum();
                let heard = covered > 0.5 * (b - a).max(0.1);
                if heard {
                    continue;
                }
                let (d0, d1) = match (dub_map(edl, a), dub_map(edl, (b - 1e-6).max(a))) {
                    (Some(x), Some(y)) => (x.dub_of(a), y.dub_of(b)),
                    _ => (a, b),
                };
                let ad = cands
                    .iter()
                    .filter(|c| c.category != "none")
                    .find(|c| c.out_end.min(b) - c.out_start.max(a) > 0.3 * (b - a).max(0.1))
                    .map(|c| SpeechAd {
                        id: c.id,
                        category: c.category.clone(),
                        action: c.action.clone(),
                        by: c.by.clone(),
                        review: c.review,
                    });
                lines.push(SpeechLine {
                    n: 0,
                    dub_start: d0,
                    dub_end: d1,
                    start: Some(a),
                    end: Some(b),
                    at: a,
                    text: text.to_string(),
                    noise: is_noise(d0, d1, text),
                    noise_by_rule: !has_cyrillic(text),
                    cleared: cleared_at(d0, d1),
                    words: seg
                        .words
                        .iter()
                        .map(|w| (w.start, w.end, w.word.trim().to_string()))
                        .collect(),
                    ad: if is_noise(d0, d1, text) { None } else { ad },
                    residual: true,
                });
            }
        }
        lines.sort_by(|x, y| {
            x.at.total_cmp(&y.at)
                .then(x.dub_start.total_cmp(&y.dub_start))
        });
        for (i, l) in lines.iter_mut().enumerate() {
            l.n = i + 1;
        }
        let dub_secs = self
            .matchmap()
            .map(|m| m.dub.duration_secs)
            .unwrap_or(covered);
        Ok(Some(SpeechText {
            track: self.fit_id()?,
            model: t.model.clone(),
            whole: covered >= 0.95 * dub_secs,
            lines,
        }))
    }

    /// A candidate for an output range the user marked as an ad by hand:
    /// the dub range under it and the transcript text there.
    pub fn manual_ad_candidate(
        &self,
        out_start: f64,
        out_end: f64,
        id: u32,
    ) -> Result<project::AdCandidate> {
        if out_end <= out_start {
            anyhow::bail!("the range is empty");
        }
        let edl = self.edl()?;
        let a = dub_map(edl, out_start).ok_or_else(|| {
            anyhow::anyhow!("{out_start:.3} s isn't over the dub's audio (a fill or silence)")
        })?;
        let b = dub_map(edl, (out_end - 1e-6).max(out_start)).ok_or_else(|| {
            anyhow::anyhow!("{out_end:.3} s isn't over the dub's audio (a fill or silence)")
        })?;
        let (d0, d1) = (a.dub_of(out_start), b.dub_of(out_end));
        let text = self
            .ads_transcript()?
            .map(|t| {
                t.pieces()
                    .into_iter()
                    .filter(|(tag, _, _)| tag == TAG_DUB)
                    .map(|(_, _, tr)| tr.text_in((d0, d1)))
                    .filter(|x| !x.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        Ok(project::AdCandidate {
            id,
            detector: "manual".into(),
            placement: "over_matched".into(),
            out_start,
            out_end,
            dub_start: d0,
            dub_end: d1,
            text,
            category: "none".into(),
            confidence: "high".into(),
            by: "user".into(),
            reason: "Marked as an ad by hand".into(),
            action: "keep".into(),
            review: false,
            rule: "manual".into(),
            review_item: None,
            words: vec![],
            detected: Some(("none".into(), "high".into())),
            classifier: "manual".into(),
            alt: None,
        })
    }
}

/// Ads closer than this are muted as one region.
pub const JOIN_GAP_SECS: f64 = 1.0;

fn conf_rank(c: &str) -> u8 {
    match c {
        "high" => 2,
        "medium" => 1,
        _ => 0,
    }
}

/// Joins runs of neighbouring ad candidates: candidates over the
/// release (not cut), classified as some kind of ad (credits included),
/// less than `gap` seconds apart and with at least one muted among them
/// become one candidate muted over the whole run, the gaps between them
/// included — muting line by line left slivers with parts of words. The
/// joined candidate keeps the first muted member's category and rule, the
/// highest confidence, every line's text and words; it is open for review
/// only when every muted member was.
pub fn join_ad_runs(cands: Vec<project::AdCandidate>, gap: f64) -> Vec<project::AdCandidate> {
    let joinable = |c: &project::AdCandidate| c.placement != "inserted" && c.category != "none";
    let (mut pool, rest): (Vec<_>, Vec<_>) = cands.into_iter().partition(|c| joinable(c));
    pool.sort_by(|a, b| a.out_start.total_cmp(&b.out_start));
    let mut runs: Vec<Vec<project::AdCandidate>> = Vec::new();
    for c in pool {
        match runs.last_mut() {
            Some(r) if c.out_start - r.iter().map(|x| x.out_end).fold(f64::MIN, f64::max) < gap => {
                r.push(c)
            }
            _ => runs.push(vec![c]),
        }
    }
    let mut out = rest;
    for r in runs {
        let mutes: Vec<&project::AdCandidate> = r.iter().filter(|c| c.action == "mute").collect();
        if r.len() < 2 || mutes.is_empty() {
            out.extend(r);
            continue;
        }
        let lead = mutes[0];
        let mut j = r[0].clone();
        j.out_start = r.iter().map(|c| c.out_start).fold(f64::MAX, f64::min);
        j.out_end = r.iter().map(|c| c.out_end).fold(f64::MIN, f64::max);
        j.dub_start = r.iter().map(|c| c.dub_start).fold(f64::MAX, f64::min);
        j.dub_end = r.iter().map(|c| c.dub_end).fold(f64::MIN, f64::max);
        j.text = r
            .iter()
            .map(|c| c.text.trim())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        j.words = r.iter().flat_map(|c| c.words.iter().copied()).collect();
        j.words.sort_by(|a, b| a.0.total_cmp(&b.0));
        j.category = lead.category.clone();
        j.by = lead.by.clone();
        j.classifier = lead.classifier.clone();
        j.rule = lead.rule.clone();
        j.placement = lead.placement.clone();
        j.alt = lead.alt.clone();
        j.confidence = r
            .iter()
            .max_by_key(|c| conf_rank(&c.confidence))
            .map(|c| c.confidence.clone())
            .unwrap_or_default();
        j.action = "mute".into();
        j.review = mutes.iter().all(|c| c.review);
        j.review_item = None;
        let cats: Vec<String> = r.iter().map(|c| c.category.replace('_', " ")).collect();
        j.reason = format!(
            "{} neighbouring lines (< {gap} s apart) muted as one: {}",
            r.len(),
            cats.join(", ")
        );
        out.push(j);
    }
    out.sort_by(|a, b| a.out_start.total_cmp(&b.out_start).then(a.id.cmp(&b.id)));
    out
}

/// What `ads_detect` returns.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdsReport {
    pub track: String,
    pub candidates: Vec<AdCandidate>,
    pub review_items: usize,
    pub notes: Vec<String>,
    pub summary: String,
    /// Residual detector statistics per analysed item.
    pub residual: Vec<ResidualStat>,
    pub history_node: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResidualStat {
    pub out_start: f64,
    pub out_end: f64,
    pub voice_spans: usize,
    pub candidates: usize,
    pub median_bed_gain_db: f64,
}

const TAG_DUB: &str = "dub";
const TAG_RES: &str = "residual";
const MARGIN: f64 = 0.15;
/// Residual audio around a voice span given to whisper: voice activity
/// ends on the last stressed syllable, the words run on a little.
const RES_PAD: f64 = 1.5;

fn hash_f32(x: &[f32], extra: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    x.len().hash(&mut h);
    for v in x.iter().step_by(7) {
        v.to_bits().hash(&mut h);
    }
    extra.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn conf_name(c: Confidence) -> &'static str {
    match c {
        Confidence::Low => "low",
        Confidence::Medium => "medium",
        Confidence::High => "high",
    }
}

fn placement_name(p: Placement) -> &'static str {
    match p {
        Placement::Inserted => "inserted",
        Placement::OverMatched => "over_matched",
        Placement::OverDialogue => "over_dialogue",
    }
}

fn action_name(a: ads::Action) -> &'static str {
    match a {
        ads::Action::Cut => "cut",
        ads::Action::Mute => "mute",
        ads::Action::Keep => "keep",
    }
}

/// Reads `[a, a+n)` of a mono analysis signal at stream-frame sample `a`
/// (decoded index = stream sample − lead), zero-padded.
fn read_mono(sig: &sync::Signal<'_>, a: f64, n: usize) -> Vec<f32> {
    let lead = sig.lead_samples.round() as i64;
    let s0 = a.round() as i64 - lead;
    (0..n as i64)
        .map(|k| {
            let i = s0 + k;
            if i < 0 {
                0.0
            } else {
                sig.data.get(i as usize).copied().unwrap_or(0.0)
            }
        })
        .collect()
}

/// Output samples per dub sample of a Dub item (its speed).
fn item_speed(speed: &Option<edl::Speed>) -> f64 {
    speed.map_or(1.0, |s| s.value())
}

/// The rate of whisper inputs.
pub const WHISPER_RATE: u32 = 16_000;

/// 8 kHz → 16 kHz (linear interpolation; the content is band-limited).
pub fn upsample2(x: &[f32]) -> Vec<f32> {
    let mut y = Vec::with_capacity(x.len() * 2);
    for (i, &v) in x.iter().enumerate() {
        y.push(v);
        y.push(0.5 * (v + x.get(i + 1).copied().unwrap_or(v)));
    }
    y
}

/// `[a, b)` seconds (stream-frame time) of a 48 kHz preview signal as
/// 16 kHz mono for whisper: channel average, then a windowed-sinc low-pass
/// (7.2 kHz) and 3:1 decimation. Other preview rates are resampled
/// linearly.
pub fn whisper_audio(p: &sync::Signal<'_>, a: f64, b: f64) -> Vec<f32> {
    let ch = p.channels.max(1);
    let rate = p.rate as f64;
    let lead = p.lead_samples.round() as i64;
    let s0 = (a * rate).round() as i64 - lead;
    let n = ((b - a) * rate).max(0.0) as i64;
    let frames = p.data.len() as i64 / ch as i64;
    let mono: Vec<f32> = (s0..s0 + n)
        .map(|i| {
            if i < 0 || i >= frames {
                0.0
            } else {
                let k = i as usize * ch;
                p.data[k..k + ch].iter().sum::<f32>() / ch as f32
            }
        })
        .collect();
    if p.rate == 48_000 {
        const TAPS: i64 = 31;
        let fc = 7_200.0 / 48_000.0;
        let h: Vec<f32> = (0..TAPS)
            .map(|k| {
                let m = (k - TAPS / 2) as f64;
                let sinc = if m == 0.0 {
                    2.0 * fc
                } else {
                    (2.0 * std::f64::consts::PI * fc * m).sin() / (std::f64::consts::PI * m)
                };
                let w =
                    0.54 - 0.46 * (2.0 * std::f64::consts::PI * k as f64 / (TAPS - 1) as f64).cos();
                (sinc * w) as f32
            })
            .collect();
        (0..mono.len() / 3)
            .map(|j| {
                let c = (j * 3) as i64;
                h.iter()
                    .enumerate()
                    .map(|(k, hk)| {
                        let i = c + k as i64 - TAPS / 2;
                        if i < 0 || i as usize >= mono.len() {
                            0.0
                        } else {
                            hk * mono[i as usize]
                        }
                    })
                    .sum()
            })
            .collect()
    } else {
        let out = ((b - a) * WHISPER_RATE as f64) as usize;
        (0..out)
            .map(|j| {
                let t = j as f64 * rate / WHISPER_RATE as f64;
                let i = t.floor() as usize;
                let f = (t - i as f64) as f32;
                let x0 = mono.get(i).copied().unwrap_or(0.0);
                let x1 = mono.get(i + 1).copied().unwrap_or(x0);
                x0 + (x1 - x0) * f
            })
            .collect()
    }
}

/// Output seconds per EDL dub second of the whole fit: the exact ratio
/// R = num/den of a retime EDL (its `dub_start` values are samples of the
/// dub resampled by R), else 1.
fn retime_scale(edl: &Edl) -> f64 {
    match edl.mode {
        Mode::Retime { num, den } if num > 0 && den > 0 => num as f64 / den as f64,
        _ => 1.0,
    }
}

/// A Dub item in detector terms: output span `[out0, out1)` seconds, the
/// original-dub time `dub0` (stream-frame seconds of the dub file) at
/// `out0`, and the output seconds per original-dub second `speed` (the
/// item's speed × the retime ratio). Dub time = `dub0 + (t − out0)/speed`;
/// output time = `out0 + (d − dub0)·speed`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct DubSpan {
    out0: f64,
    out1: f64,
    dub0: f64,
    speed: f64,
    /// The item has a pitch-preserving tempo part (not a plain resample).
    tempo: bool,
}

impl DubSpan {
    fn dub_of(&self, t: f64) -> f64 {
        self.dub0 + (t - self.out0) / self.speed
    }
    fn out_of(&self, d: f64) -> f64 {
        self.out0 + (d - self.dub0) * self.speed
    }
    fn dub_end(&self) -> f64 {
        self.dub_of(self.out1)
    }
}

/// The Dub items of `edl` as [`DubSpan`]s, in output order.
fn dub_spans(edl: &Edl) -> Vec<DubSpan> {
    let r = edl.rate as f64;
    let k = retime_scale(edl);
    edl.items
        .iter()
        .filter_map(|it| match it {
            EdlItem::Dub {
                out_start,
                dub_start,
                len,
                speed,
            } => Some(DubSpan {
                out0: *out_start as f64 / r,
                out1: (out_start + len) as f64 / r,
                dub0: *dub_start as f64 / r / k,
                speed: item_speed(speed) * k,
                tempo: speed.is_some_and(|s| s.tempo.is_some()),
            }),
            _ => None,
        })
        .collect()
}

/// The Dub item covering output time `t`.
fn dub_map(edl: &Edl, t: f64) -> Option<DubSpan> {
    dub_spans(edl)
        .into_iter()
        .find(|s| s.out0 <= t && t < s.out1)
}

/// Output time of original-dub time `d` (through the Dub item mapping it).
/// The rule of an inserted span that is not an ad: what the release does
/// there is the sync decision's, not the ad's.
pub const INSERTED_NOT_AD_RULE: &str = "not an ad: no counterpart in the base, so what the release does here is a sync decision (Check)";

/// The reason of an inserted span's non-ad lines.
pub const UNMATCHED_DIALOGUE: &str =
    "unmatched dialogue: speech the base has no counterpart for here — a sync question, not an ad";

fn confidence_rank(c: ads::Confidence) -> u8 {
    match c {
        ads::Confidence::High => 2,
        ads::Confidence::Medium => 1,
        ads::Confidence::Low => 0,
    }
}

/// One transcript line of an inserted span: start, end, text, verdict and
/// the alternative verdict.
type InsertedLine<T> = (f64, f64, String, Classification, T);

/// An inserted span's lines in runs of ad lines and of other lines, in time
/// order.
fn inserted_runs<T>(lines: &[InsertedLine<T>]) -> Vec<(bool, &[InsertedLine<T>])> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let ad = lines[i].3.category != Category::None;
        let mut j = i + 1;
        while j < lines.len() && (lines[j].3.category != Category::None) == ad {
            j += 1;
        }
        out.push((ad, &lines[i..j]));
        i = j;
    }
    out
}

pub(crate) fn out_of_dub(edl: &Edl, d: f64) -> Option<f64> {
    dub_spans(edl)
        .into_iter()
        .find(|s| s.dub0 <= d && d < s.dub_end())
        .map(|s| s.out_of(d))
}

/// Analysis samples of the dub as heard in output time over a Dub item:
/// `n` samples from original-dub time `d` (seconds) on, played at `speed`
/// output seconds per dub second. Speed 1 is a plain copy; otherwise the
/// analysis signal is resampled locally (windowed sinc), so no render or
/// whole-track resample is needed.
fn read_dub_at(sig: &sync::Signal<'_>, d: f64, speed: f64, n: usize) -> Vec<f32> {
    let rate = sig.rate as f64;
    if (speed - 1.0).abs() < 1e-12 {
        return read_mono(sig, d * rate, n);
    }
    // Decoded index t = d·rate − lead + m/speed for output sample m.
    let start = ((d * rate - sig.lead_samples) * speed).round() as i64;
    sig.scaled_range(speed, start, n)
}

impl Session {
    fn ads_whisper_options(&self, o: &AdsOptions) -> tools::whisper::WhisperOptions {
        let words = self.episode_hotwords();
        tools::whisper::WhisperOptions {
            model: o.model.clone(),
            language: Some("uk".into()),
            extra_args: o.extra_args.clone(),
            prompt: (!words.is_empty()).then(|| words.join(", ")),
            ..Default::default()
        }
    }

    /// The rare words of the episode's Ukrainian text subtitles (every
    /// subtitle track of the pool in Ukrainian), the whisper hint for its
    /// dubs: coined terms and names, at most 60.
    pub fn episode_hotwords(&self) -> Vec<String> {
        let st = self.project.state();
        let tracks: Vec<String> = st
            .sources
            .iter()
            .flat_map(|src| {
                src.streams
                    .iter()
                    .flatten()
                    .filter(|p| {
                        p.kind == project::StreamKind::Subtitles
                            && mux::lang::same(&p.lang, "ukr")
                            && !crate::subads::is_image_codec(&p.codec)
                    })
                    .map(move |p| project::track_id(src.id, p.index))
            })
            .collect();
        let mut lines: Vec<String> = Vec::new();
        for t in &tracks {
            if let Ok((_, _, ev, _)) = self.sub_events(t) {
                lines.extend(ev.into_iter().map(|e| e.text));
            }
        }
        ads::hotwords::rare_words(lines.iter().map(String::as_str), 60)
    }

    /// Runs whisper once over `pieces` (tag, source span, mono audio at
    /// `rate`), packed with 2 s of silence between them; cached by content.
    pub fn transcribe_packed(
        &self,
        pieces: &[(String, ads::Span, Vec<f32>)],
        rate: u32,
        o: &AdsOptions,
    ) -> Result<(PackedTranscript, PathBuf, bool)> {
        // 4 s of silence between pieces, and no conditioning on the
        // previous piece's text: packed spans otherwise made large-v3 loop on
        // the earlier piece's words.
        let gap = 4.0;
        let packed = ads::pack_spans(
            &pieces
                .iter()
                .map(|(t, s, _)| (t.clone(), *s))
                .collect::<Vec<_>>(),
            gap,
        );
        let mut wav = vec![0f32; (packed.total * rate as f64).ceil() as usize + 1];
        for (p, (_, _, x)) in packed.pieces.iter().zip(pieces) {
            let s = (p.packed_start * rate as f64).round() as usize;
            let n = x.len().min(wav.len().saturating_sub(s));
            wav[s..s + n].copy_from_slice(&x[..n]);
        }
        let wo = self.ads_whisper_options(o);
        let key = hash_f32(&wav, &format!("{}-{rate}", wo.cache_key()));
        let name = format!("{key}-v1.json");
        let tools = self.tools.clone();
        let scratch = self.cache.scratch_dir("whisper-ads")?;
        let packed2 = packed.clone();
        let model = o.model.clone();
        let (p, cached) = self
            .cache
            .get_or_produce("ads", &name, |tmp| -> Result<()> {
                // Named by its content: parallel jobs of one project share
                // the scratch folder and wait for their whisper turn.
                let input = scratch.join(format!("ads-{key}.wav"));
                ads::wav::write_mono_s16(&input, &wav, rate)?;
                let raw = tools::whisper::run_raw(&tools, &input, &scratch, &wo)?;
                let _ = std::fs::remove_file(&input);
                let t = PackedTranscript {
                    packed: packed2,
                    transcript: Transcript::from_whisper_json(&raw.json)?,
                    model,
                    run_secs: raw.run_secs,
                    exit_note: raw.exit_note,
                };
                std::fs::write(tmp, serde_json::to_vec_pretty(&t)?)?;
                Ok(())
            })?;
        let _ = std::fs::remove_dir_all(&scratch);
        let t: PackedTranscript = serde_json::from_slice(&std::fs::read(&p)?)?;
        Ok((t, p, cached))
    }

    /// The stored packed transcript of the selected fit's last detection.
    pub fn ads_transcript(&self) -> Result<Option<PackedTranscript>> {
        let Some(key) = self
            .fit()?
            .ads
            .as_ref()
            .and_then(|a| a.transcript_key.clone())
        else {
            return Ok(None);
        };
        let p = self.cache.path("ads", &key)?;
        if !p.exists() {
            return Ok(None);
        }
        Ok(Some(serde_json::from_slice(&std::fs::read(&p)?)?))
    }

    /// The in-app LLM classifier over `items`: cached verdicts by (items,
    /// base URL, model, prompt version), else one request per
    /// [`ads::llm::MAX_ITEMS`] items. Never fails: a problem makes a
    /// `fallback` run (every candidate keeps its keyword verdict).
    pub fn llm_classify(
        &self,
        setup: &LlmSetup,
        items: &[ads::llm::LlmItem],
    ) -> (
        std::collections::HashMap<u32, ads::llm::LlmVerdict>,
        project::ClassifierRun,
    ) {
        let ep = &setup.endpoint;
        let mut run = project::ClassifierRun {
            by: ep.by(),
            status: "ok".into(),
            items: items.len(),
            prompt_version: ads::llm::PROMPT_VERSION,
            ..Default::default()
        };
        let fallback = |mut run: project::ClassifierRun, why: String| {
            run.status = "fallback".into();
            run.reason = Some(tools::llm::redact(&why, ep.key.as_deref()));
            run.fallback_items = run.items;
            (std::collections::HashMap::new(), run)
        };
        if let Some(p) = &setup.problem {
            return fallback(run, p.clone());
        }
        if items.is_empty() {
            return (std::collections::HashMap::new(), run);
        }
        let system = ads::llm::system_prompt();
        let schema = ads::llm::reply_schema();
        let items_json = serde_json::to_string(items).unwrap_or_default();
        let key = tools::llm::cache_key(&[
            ep.base_url.trim_end_matches('/'),
            &ep.model,
            &ads::llm::PROMPT_VERSION.to_string(),
            &system,
            &items_json,
        ]);
        let name = format!("{key}.json");
        // The job's tool log gets one run per request (the provider, model,
        // lines, tokens, time and outcome; never the key or the text).
        let sink = self.tools.cancel_token().and_then(|t| t.sink().cloned());
        let t0 = std::time::Instant::now();
        let first = items.first().map_or(0.0, |i| i.start);
        let last = items.last().map_or(0.0, |i| i.end);
        let log_run = sink.as_ref().map(|k| {
            let n = k.run_started(
                &format!("{} ({})", ep.provider, ep.model),
                &format!(
                    "POST {}/chat/completions · {} line(s), {:.0}–{:.0} s · prompt v{}",
                    ep.base_url.trim_end_matches('/'),
                    items.len(),
                    first,
                    last,
                    ads::llm::PROMPT_VERSION
                ),
            );
            (k.clone(), n)
        });
        let say = |text: &str| {
            if let Some((k, n)) = &log_run {
                k.run_line(*n, tools::OutputStream::Stdout, text);
            }
            tracing::info!(target: "tools", "ad classifier {}: {text}", ep.by());
        };
        let finish = |ok: bool| {
            if let Some((k, n)) = &log_run {
                k.run_finished(
                    *n,
                    None,
                    if ok {
                        tools::RunOutcome::Ok
                    } else {
                        tools::RunOutcome::Failed
                    },
                    t0.elapsed(),
                );
            }
        };
        let got = self
            .cache
            .get_or_produce("ads-llm", &name, |tmp| -> Result<()> {
                let mut c = LlmCached::default();
                for chunk in items.chunks(ads::llm::MAX_ITEMS) {
                    let ids: Vec<u32> = chunk.iter().map(|i| i.id).collect();
                    let reply = tools::llm::chat(
                        ep,
                        &system,
                        &ads::llm::user_message(chunk),
                        Some(&schema),
                    )?;
                    let parsed =
                        ads::llm::parse_reply(&reply.content, &ids).map_err(|e| anyhow!("{e}"))?;
                    c.invalid += parsed.invalid;
                    c.verdicts.extend(parsed.verdicts.into_values());
                    c.secs += reply.secs;
                    for (sum, n) in [
                        (&mut c.prompt_tokens, reply.prompt_tokens),
                        (&mut c.completion_tokens, reply.completion_tokens),
                    ] {
                        if let Some(n) = n {
                            *sum = Some(sum.unwrap_or(0) + n);
                        }
                    }
                }
                std::fs::write(tmp, serde_json::to_vec_pretty(&c)?)?;
                Ok(())
            });
        let (path, cached) = match got {
            Ok(x) => x,
            Err(e) => {
                let why = tools::llm::redact(&format!("{e:#}"), ep.key.as_deref());
                say(&format!(
                    "failed: {why} — every line keeps its keyword verdict"
                ));
                finish(false);
                return fallback(run, format!("{e:#}"));
            }
        };
        let c: LlmCached = match std::fs::read(&path)
            .map_err(anyhow::Error::from)
            .and_then(|b| Ok(serde_json::from_slice(&b)?))
        {
            Ok(c) => c,
            Err(e) => return fallback(run, format!("the cached reply is unreadable: {e:#}")),
        };
        if cached {
            run.status = "cached".into();
        }
        let flagged: Vec<String> = c
            .verdicts
            .iter()
            .filter(|v| v.category != ads::Category::None)
            .map(|v| {
                let at = items.iter().find(|i| i.id == v.id).map_or(0.0, |i| i.start);
                format!(
                    "#{} at {at:.1} s {} ({})",
                    v.id,
                    v.category.name(),
                    conf_name(v.confidence)
                )
            })
            .collect();
        say(&format!(
            "{}: {} line(s) sent, {} flagged{}; {} + {} tokens, {:.1} s{}",
            if cached { "cached reply" } else { "reply" },
            items.len(),
            flagged.len(),
            if flagged.is_empty() {
                String::new()
            } else {
                format!(": {}", flagged.join(", "))
            },
            c.prompt_tokens.unwrap_or(0),
            c.completion_tokens.unwrap_or(0),
            c.secs,
            if c.invalid > 0 {
                format!("; {} reply entries dropped", c.invalid)
            } else {
                String::new()
            }
        ));
        finish(true);
        run.verdicts = c.verdicts.len();
        run.invalid = c.invalid;
        run.prompt_tokens = c.prompt_tokens;
        run.completion_tokens = c.completion_tokens;
        run.secs = c.secs;
        let mut map: std::collections::HashMap<u32, ads::llm::LlmVerdict> =
            c.verdicts.into_iter().map(|v| (v.id, v)).collect();
        // The model lists only the lines that aren't episode content: every
        // line it left out is its "none" (not the keywords' guess).
        for i in items {
            map.entry(i.id).or_insert_with(|| ads::llm::LlmVerdict {
                id: i.id,
                category: ads::Category::None,
                confidence: ads::Confidence::High,
                reason: "Episode content (not listed by the model)".into(),
                noise: false,
            });
        }
        run.fallback_items = 0;
        (map, run)
    }

    /// Runs the detectors on the selected fit and records the result (one
    /// `SetAds` node, actor `Auto` unless the session is MCP).
    pub fn ads_detect(&mut self, o: &AdsOptions) -> Result<AdsReport> {
        let track = self.fit_id()?;
        let map = self.matchmap()?;
        let edl = self.edl()?.clone();
        let mut notes: Vec<String> = Vec::new();
        if let Mode::Retime { num, den } = edl.mode {
            // The result is the dub at one exact ratio, so the
            // detectors run in output time and every span maps back.
            notes.push(format!(
                "retime fit {num}/{den}: detectors run in output time; spans map back to the original dub by {den}/{num}"
            ));
        }
        self.stage(0.02, "loading analysis PCM")?;
        let (mut rt, mut dt) = self.load_tracks()?;
        let rsig = rt.analysis_signal()?;
        let dsig = dt.analysis_signal()?;
        let arate = dsig.rate;
        let dub_secs = (dsig.data.len() as f64 + dsig.lead_samples) / arate as f64;
        let whisper_ok = o.transcribe && self.tools.is_available(tools::ToolId::Whisper);
        if o.transcribe && !whisper_ok {
            notes.push("whisper is not installed: no transcripts (alignment, residual and signature detectors only)".into());
        }

        // Detector 4 inputs: the reference's speech timeline.
        let fit = self.fit()?.clone();
        let mut ref_speech: Option<Vec<ads::Span>> = None;
        if o.residual && o.reference_vad && self.tools.is_available(tools::ToolId::Whisper) {
            self.stage(0.05, "reference speech timeline (whisper, cached)")?;
            match self.speech_timeline(&fit.reference) {
                Ok((tl, cached)) => {
                    notes.push(format!(
                        "reference speech: {} words, {:.0} s of speech ({})",
                        tl.word_count(),
                        tl.speech_secs(),
                        if cached { "cached" } else { "whisper" }
                    ));
                    ref_speech = Some(tl.intervals(0.15));
                }
                Err(e) => notes.push(format!("reference speech timeline failed: {e:#}")),
            }
        }
        if o.residual && ref_speech.is_none() {
            notes.push(
                "no reference speech timeline: every residual voice span is a review candidate"
                    .into(),
            );
        }

        // Detector 4: residual voice per matched Dub item.
        let mut residual_stats = Vec::new();
        let mut res_spans: Vec<(ads::VoiceSpan, Vec<f32>, f64)> = Vec::new();
        if o.residual {
            self.stage(0.15, "residual voice (dub − g·ref)")?;
            let chunk = 300.0;
            let overlap = 6.0;
            for sp in dub_spans(&edl) {
                if sp.tempo {
                    // A pitch-preserving tempo part is not a resample:
                    // the resampled dub would not cancel the bed.
                    notes.push(format!(
                        "residual detector skipped the tempo item at {:.1} s (pitch-preserved stretch)",
                        sp.out0
                    ));
                    continue;
                }
                let (o0, o1) = (sp.out0, sp.out1);
                let mut c0 = o0;
                let mut stat = ResidualStat {
                    out_start: o0,
                    out_end: o1,
                    voice_spans: 0,
                    candidates: 0,
                    median_bed_gain_db: f64::NAN,
                };
                let mut gains = Vec::new();
                while c0 < o1 {
                    let c1 = (c0 + chunk).min(o1);
                    let a = (c0 - overlap).max(o0);
                    let z = (c1 + overlap).min(o1);
                    let n = ((z - a) * arate as f64) as usize;
                    let dub = read_dub_at(&dsig, sp.dub_of(a), sp.speed, n);
                    let refr = read_mono(&rsig, a * arate as f64, n);
                    let speech = ref_speech.clone().unwrap_or_default();
                    let rep =
                        ads::residual_voice(&dub, &refr, arate, a, &speech, &o.residual_params);
                    if rep.median_bed_gain_db.is_finite() {
                        gains.push(rep.median_bed_gain_db);
                    }
                    for s in &rep.spans {
                        let mid = 0.5 * (s.start + s.end);
                        if mid < c0 || mid >= c1 {
                            continue;
                        }
                        stat.voice_spans += 1;
                        if s.outside_secs() >= o.residual_params.min_outside_secs {
                            stat.candidates += 1;
                            let k0 = ((s.start - RES_PAD - a) * arate as f64).max(0.0) as usize;
                            let k1 = (((s.end + RES_PAD - a) * arate as f64) as usize)
                                .min(rep.residual.len());
                            res_spans.push((
                                s.clone(),
                                rep.residual[k0..k1].to_vec(),
                                a + k0 as f64 / arate as f64,
                            ));
                        }
                    }
                    c0 = c1;
                }
                if !gains.is_empty() {
                    gains.sort_by(f64::total_cmp);
                    stat.median_bed_gain_db = gains[gains.len() / 2];
                }
                residual_stats.push(stat);
            }
        }

        // Detector 1: dub-only spans.
        let mut inserted: Vec<(f64, f64, f64)> = Vec::new(); // dub a, dub b, out point
        for g in &map.gaps {
            if g.dub_len() >= 0.5 {
                inserted.push((g.dub_start, g.dub_end, g.ref_start.max(0.0)));
            }
        }

        // Detector 2: transcripts.
        let mut transcript: Option<PackedTranscript> = None;
        let mut transcript_key = None;
        if whisper_ok {
            self.stage(0.4, "whisper on the candidate spans")?;
            let hint = self.episode_hotwords();
            if !hint.is_empty() {
                notes.push(format!(
                    "whisper hint words from the Ukrainian subtitles ({}): {}",
                    hint.len(),
                    hint.join(", ")
                ));
            }
            let mut dub_windows: Vec<ads::Span> = if o.whole_track {
                vec![(0.0, dub_secs)]
            } else {
                let mut v = vec![
                    (0.0, 90.0f64.min(dub_secs)),
                    ((dub_secs - 150.0).max(0.0), dub_secs),
                ];
                v.extend(
                    inserted
                        .iter()
                        .map(|&(a, b, _)| ((a - 10.0).max(0.0), (b + 10.0).min(dub_secs))),
                );
                v
            };
            dub_windows = ads::merge_spans(dub_windows, 1.0);
            // Whisper hears 16 kHz: the dub windows from the 48 kHz preview
            // (on 8 kHz analysis audio large-v3 hallucinates), the 8 kHz
            // residual pieces upsampled.
            let psig = dt.preview_signal();
            let mut pieces: Vec<(String, ads::Span, Vec<f32>)> = dub_windows
                .iter()
                .map(|&(a, b)| {
                    let x = match &psig {
                        Some(p) => whisper_audio(p, a, b),
                        None => upsample2(&read_mono(
                            &dsig,
                            a * arate as f64,
                            ((b - a) * arate as f64) as usize,
                        )),
                    };
                    (TAG_DUB.to_string(), (a, b), x)
                })
                .collect();
            for (_, audio, t0) in &res_spans {
                let len = audio.len() as f64 / arate as f64;
                pieces.push((TAG_RES.to_string(), (*t0, t0 + len), upsample2(audio)));
            }
            match self.transcribe_packed(&pieces, WHISPER_RATE, o) {
                Ok((t, path, cached)) => {
                    notes.push(format!(
                        "whisper {} on {} span(s), {:.0} s packed: {} segment(s){}{}",
                        o.model,
                        pieces.len(),
                        t.packed.total,
                        t.transcript.segments.len(),
                        if cached {
                            " (cached)".to_string()
                        } else {
                            format!(", {:.0} s", t.run_secs)
                        },
                        t.exit_note
                            .as_ref()
                            .map(|n| format!("; {n}"))
                            .unwrap_or_default()
                    ));
                    transcript_key = path.file_name().map(|n| n.to_string_lossy().into_owned());
                    transcript = Some(t);
                }
                Err(e) => notes.push(format!("whisper failed: {e:#}")),
            }
        }
        let pieces = transcript.as_ref().map(|t| t.pieces()).unwrap_or_default();
        let transcribed = transcript.is_some();
        let text_in = |tag: &str, span: ads::Span| -> (String, Vec<ads::Word>) {
            let mut text = Vec::new();
            let mut words = Vec::new();
            for (t, s, tr) in &pieces {
                if t == tag && s.1 > span.0 && s.0 < span.1 {
                    let w = tr.words_in(span);
                    text.push(tr.text_in(span));
                    words.extend(w);
                }
            }
            (
                text.into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
                words,
            )
        };
        // The transcript lines (whisper segments) of a dub span, each
        // clipped to it: an inserted span is classified line by line,
        // so only the ad lines are ads.
        let lines_in = |span: ads::Span| -> Vec<(f64, f64, String)> {
            let mut v = Vec::new();
            for (t, s, tr) in &pieces {
                if t != TAG_DUB || s.1 <= span.0 || s.0 >= span.1 {
                    continue;
                }
                for seg in &tr.segments {
                    let (a, b) = (seg.start.max(span.0), seg.end.min(span.1));
                    if b - a < 0.5 * (seg.end - seg.start).max(0.05) {
                        continue;
                    }
                    let text = tr.text_in((a, b));
                    if !text.trim().is_empty() && !ads::is_hallucination(&text) {
                        v.push((a, b, text));
                    }
                }
            }
            v.sort_by(|x, y| x.0.total_cmp(&y.0));
            v
        };
        let speech = ref_speech.clone().unwrap_or_default();
        let placement_of = |a: f64, b: f64| -> Placement {
            if ref_speech.is_none() {
                return Placement::OverMatched;
            }
            let ov = ads::overlap_secs((a, b), &speech);
            if ov > 0.25 * (b - a).max(0.1) {
                Placement::OverDialogue
            } else {
                Placement::OverMatched
            }
        };

        // The in-app LLM classifier: one request over every candidate text,
        // keyed `i<k>` (inserted), `w<piece>.<segment>` (window segments),
        // `r<k>` (residual spans).
        let mut llm_keys: std::collections::HashMap<String, u32> = Default::default();
        let mut llm_verdicts: std::collections::HashMap<u32, ads::llm::LlmVerdict> =
            Default::default();
        let mut classifier_run: Option<project::ClassifierRun> = None;
        let llm_by = o.llm.as_ref().map(|l| l.endpoint.by()).unwrap_or_default();
        if let Some(setup) = &o.llm {
            let mut items: Vec<ads::llm::LlmItem> = Vec::new();
            let mut add = |key: String, a: f64, b: f64, text: &str| {
                if text.trim().is_empty() || ads::is_hallucination(text) {
                    return;
                }
                let id = items.len() as u32 + 1;
                items.push(ads::llm::LlmItem {
                    id,
                    start: a,
                    end: b,
                    text: text.to_string(),
                });
                llm_keys.insert(key, id);
            };
            for (k, &(a, b, _)) in inserted.iter().enumerate() {
                for (j, (la, lb, text)) in lines_in((a, b)).into_iter().enumerate() {
                    add(format!("i{k}.{j}"), la, lb, &text);
                }
            }
            for (pi, (tag, _span, tr)) in pieces.iter().enumerate() {
                if tag != TAG_DUB {
                    continue;
                }
                for (si, seg) in tr.segments.iter().enumerate() {
                    if let (Some(oa), Some(ob)) =
                        (out_of_dub(&edl, seg.start), out_of_dub(&edl, seg.end))
                        && ob > oa
                    {
                        add(format!("w{pi}.{si}"), seg.start, seg.end, &seg.text);
                    }
                }
            }
            for (k, (sp, _, _)) in res_spans.iter().enumerate() {
                let a = sp.outside.first().map_or(sp.start, |x| x.0);
                let b = sp.outside.last().map_or(sp.end, |x| x.1);
                let (text, _) = text_in(TAG_RES, (a - RES_PAD, b + RES_PAD));
                let (d0, d1) = dub_map(&edl, a).map_or((a, b), |m| (m.dub_of(a), m.dub_of(b)));
                add(format!("r{k}"), d0, d1, &text);
            }
            self.stage(0.6, "LLM ad classifier")?;
            let (v, run) = self.llm_classify(setup, &items);
            notes.push(match run.status.as_str() {
                "fallback" => format!(
                    "LLM classifier {}: fell back to keywords for {} candidate text(s): {}",
                    run.by,
                    run.fallback_items,
                    run.reason.clone().unwrap_or_default()
                ),
                st => format!(
                    "LLM classifier {}: {} text(s), {} verdict(s){}{}",
                    run.by,
                    run.items,
                    run.verdicts,
                    if st == "cached" {
                        " (cached)".to_string()
                    } else {
                        format!(
                            ", {:.1} s, {} + {} tokens",
                            run.secs,
                            run.prompt_tokens.unwrap_or(0),
                            run.completion_tokens.unwrap_or(0)
                        )
                    },
                    run.reason
                        .as_ref()
                        .map(|r| format!("; {r} (keywords used there)"))
                        .unwrap_or_default()
                ),
            });
            llm_verdicts = v;
            classifier_run = Some(run);
        }
        // The verdict of a candidate text: the LLM's when it gave one (the
        // keyword verdict kept as the alternative), else the keywords'.
        let verdict = |key: &str, text: &str| -> (Classification, Option<Classification>) {
            let kw = ads::classify(text);
            match llm_keys.get(key).and_then(|id| llm_verdicts.get(id)) {
                Some(v) => (v.classification(&llm_by), Some(kw)),
                None => (kw, None),
            }
        };

        // Recognition noise: the LLM says so, or a line with no
        // Cyrillic letter in a Ukrainian dub (the original voices or music
        // written as English-looking words). Never an ad candidate.
        let is_noise = |key: &str, text: &str| -> bool {
            let t = text.trim();
            let llm = llm_keys
                .get(key)
                .and_then(|id| llm_verdicts.get(id))
                .is_some_and(|v| v.noise);
            llm || !has_cyrillic(t)
        };

        let mut noise_spans: Vec<(f64, f64)> = Vec::new();

        // Candidates.
        let mut cands: Vec<AdCandidate> = Vec::new();
        let mut ctx = PolicyContext {
            anime_mal: o.anime_mal,
            ..Default::default()
        };
        let push = |cands: &mut Vec<AdCandidate>,
                    detector: &str,
                    placement: Placement,
                    out: ads::Span,
                    dub: ads::Span,
                    text: String,
                    words: Vec<(f64, f64)>,
                    cl: Classification,
                    alt: Option<Classification>,
                    ctx: &mut PolicyContext| {
            // Whisper ran on the span: silence there is "no promotional
            // words", not "unknown".
            ctx.transcribed = transcribed || !text.is_empty();
            let mut d = ads::decide(cl.category, cl.confidence, placement, out.1 - out.0, ctx);
            if placement == Placement::OverMatched
                && let Some((_, a)) = o
                    .category_actions
                    .iter()
                    .find(|(c, _)| c == cl.category.name())
            {
                d.action = match a.as_str() {
                    "mute" => ads::Action::Mute,
                    _ => ads::Action::Keep,
                };
                d.review = false;
                d.rule = format!(
                    "season template decision: {} → {a} (by category)",
                    cl.category.name()
                );
            }
            let alt = apply_alt(&mut d, &cl, alt.as_ref(), placement, out.1 - out.0, ctx);
            if cl.category == Category::VoiceoverCredit
                && d.action == ads::Action::Keep
                && !d.review
            {
                ctx.credits_kept_secs += out.1 - out.0;
                ctx.credits_kept_count += 1;
            }
            cands.push(AdCandidate {
                id: cands.len() as u32 + 1,
                detector: detector.into(),
                placement: placement_name(placement).into(),
                out_start: out.0,
                out_end: out.1,
                dub_start: dub.0,
                dub_end: dub.1,
                text,
                category: cl.category.name().into(),
                confidence: conf_name(cl.confidence).into(),
                by: cl.by.clone(),
                reason: cl.reason.clone(),
                action: action_name(d.action).into(),
                review: d.review,
                rule: d.rule,
                review_item: None,
                words,
                detected: None,
                classifier: cl.by.clone(),
                alt,
            });
        };
        for (k, &(a, b, outp)) in inserted.iter().enumerate() {
            let lines: Vec<(f64, f64, String, Classification, Option<Classification>)> =
                lines_in((a, b))
                    .into_iter()
                    .enumerate()
                    .filter(|(j, (_, _, t))| !is_noise(&format!("i{k}.{j}"), t))
                    .map(|(j, (la, lb, t))| {
                        let (cl, alt) = verdict(&format!("i{k}.{j}"), &t);
                        (la, lb, t, cl, alt)
                    })
                    .collect();
            if lines.is_empty() {
                let cl = Classification {
                    reason: if whisper_ok {
                        "no speech in the span".into()
                    } else {
                        "not transcribed".into()
                    },
                    ..Classification::none()
                };
                push(
                    &mut cands,
                    "alignment",
                    Placement::Inserted,
                    (outp, outp),
                    (a, b),
                    String::new(),
                    vec![],
                    cl,
                    None,
                    &mut ctx,
                );
                continue;
            }
            // Runs of ad lines are the ads; the other lines are
            // unmatched dialogue (a sync question), never an ad.
            for (is_ad, run) in inserted_runs(&lines) {
                let (ra, rb) = (run[0].0, run[run.len() - 1].1);
                let text = run
                    .iter()
                    .map(|l| l.2.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                let (cl, alt) = if is_ad {
                    let best = run
                        .iter()
                        .filter(|l| l.3.category != Category::None)
                        .max_by_key(|l| confidence_rank(l.3.confidence))
                        .unwrap_or(&run[0]);
                    (best.3.clone(), best.4.clone())
                } else {
                    (
                        Classification {
                            reason: UNMATCHED_DIALOGUE.into(),
                            ..Classification::none()
                        },
                        None,
                    )
                };
                // The whole span when it is one run (its silences too).
                let dub = if run.len() == lines.len() {
                    (a, b)
                } else {
                    (ra, rb)
                };
                push(
                    &mut cands,
                    "alignment",
                    Placement::Inserted,
                    (outp, outp),
                    dub,
                    text,
                    vec![],
                    cl,
                    alt,
                    &mut ctx,
                );
                if !is_ad && let Some(c) = cands.last_mut() {
                    c.action = "keep".into();
                    c.rule = INSERTED_NOT_AD_RULE.into();
                }
            }
        }
        // Detector 2: promotional segments of the start/end windows over
        // matched content.
        for (pi, (tag, _span, tr)) in pieces.iter().enumerate() {
            if tag != TAG_DUB {
                continue;
            }
            for (si, seg) in tr.segments.iter().enumerate() {
                if is_noise(&format!("w{pi}.{si}"), &seg.text) {
                    noise_spans.push((seg.start, seg.end));
                    continue;
                }
                let (cl, alt) = verdict(&format!("w{pi}.{si}"), &seg.text);
                if cl.category == Category::None
                    && alt.as_ref().is_none_or(|k| k.category == Category::None)
                {
                    continue;
                }
                let (Some(oa), Some(ob)) = (out_of_dub(&edl, seg.start), out_of_dub(&edl, seg.end))
                else {
                    continue; // inside a cut span: covered by detector 1
                };
                if ob <= oa {
                    continue;
                }
                let words: Vec<(f64, f64)> = seg
                    .words
                    .iter()
                    .filter_map(|w| Some((out_of_dub(&edl, w.start)?, out_of_dub(&edl, w.end)?)))
                    .collect();
                push(
                    &mut cands,
                    "window",
                    placement_of(oa, ob),
                    (oa, ob),
                    (seg.start, seg.end),
                    seg.text.clone(),
                    words,
                    cl,
                    alt,
                    &mut ctx,
                );
            }
        }
        // Detector 4 candidates.
        for (k, (s, _, _)) in res_spans.iter().enumerate() {
            let a = s.outside.first().map_or(s.start, |x| x.0);
            let b = s.outside.last().map_or(s.end, |x| x.1);
            let (text, words) = text_in(TAG_RES, (a - RES_PAD, b + RES_PAD));
            if cands
                .iter()
                .any(|c| c.out_end > a && c.out_start < b && c.detector != "alignment")
            {
                continue;
            }
            if is_noise(&format!("r{k}"), &text) {
                if let (Some(x), Some(y)) = (dub_map(&edl, a), dub_map(&edl, b)) {
                    noise_spans.push((x.dub_of(a), y.dub_of(b)));
                }
                continue;
            }
            let (cl, alt) = if text.is_empty() {
                (
                    Classification {
                        reason: "residual voice, not transcribed".into(),
                        ..Classification::none()
                    },
                    None,
                )
            } else {
                verdict(&format!("r{k}"), &text)
            };
            let w: Vec<(f64, f64)> = words.iter().map(|w| (w.start, w.end)).collect();
            let (wa, wb) = w
                .iter()
                .fold((f64::MAX, f64::MIN), |(x, y), &(p, q)| (x.min(p), y.max(q)));
            // Whisper word times drift by a few hundred ms: the span is the
            // union of the words and the residual voice (energy) span.
            let span = if w.is_empty() {
                (a, b)
            } else {
                (wa.min(a), wb.max(b))
            };
            let dub = dub_map(&edl, span.0)
                .map(|m| (m.dub_of(span.0), m.dub_of(span.1)))
                .unwrap_or(span);
            push(
                &mut cands,
                "residual",
                placement_of(span.0, span.1),
                span,
                dub,
                text,
                w,
                cl,
                alt,
                &mut ctx,
            );
        }
        // Detector 3: season signatures.
        if !o.signatures.is_empty() {
            self.stage(0.8, "season signatures")?;
            let fp = sync::fingerprint::fingerprint(dsig.data, arate);
            let lead = dsig.lead_samples / arate as f64;
            for sig in &o.signatures {
                for h in ads::find_signature(&fp, sig, 9.0) {
                    let (a, b) = (h.start + lead, h.end + lead);
                    // Inside a dub-only span: label that candidate.
                    if let Some(c) = cands
                        .iter_mut()
                        .find(|c| c.detector == "alignment" && c.dub_start < b && c.dub_end > a)
                    {
                        c.category = sig.category.name().into();
                        c.confidence = "high".into();
                        c.by = "signature".into();
                        c.classifier = "signature".into();
                        c.alt = None;
                        c.reason = format!(
                            "season signature '{}' from {} ({:.1} of 32 bits differ)",
                            sig.label, sig.source_episode, h.bit_error
                        );
                        continue;
                    }
                    let (Some(oa), Some(ob)) = (out_of_dub(&edl, a), out_of_dub(&edl, b)) else {
                        continue;
                    };
                    let cl = Classification {
                        category: sig.category,
                        confidence: Confidence::High,
                        matched: vec![format!("signature: {}", sig.label)],
                        reason: format!(
                            "season signature '{}' from {} ({:.1} of 32 bits differ)",
                            sig.label, sig.source_episode, h.bit_error
                        ),
                        by: "signature".into(),
                    };
                    push(
                        &mut cands,
                        "signature",
                        placement_of(oa, ob),
                        (oa, ob),
                        (a, b),
                        String::new(),
                        vec![],
                        cl,
                        None,
                        &mut ctx,
                    );
                }
            }
        }

        // Neighbouring ads (< 1 s apart) with a mute among them become one
        // muted region, credits inside included.
        let before = cands.len();
        cands = join_ad_runs(cands, JOIN_GAP_SECS);
        if cands.len() < before {
            notes.push(format!(
                "{} neighbouring ad line(s) joined into muted runs (< {JOIN_GAP_SECS} s apart)",
                before - cands.len()
            ));
        }

        // Mute review items.
        self.stage(0.85, "building mute items (quiet points, bed gain)")?;
        // The PCMs in the EDL's domain only when an item is built (for a
        // retime fit that is the cached retimed preview, as the render uses).
        let mut pcms: Option<Pcms> = None;
        let mut review: Vec<ReviewItem> = Vec::new();
        for c in cands.iter_mut() {
            if c.placement == "inserted" {
                continue;
            }
            let want_mute = c.action == "mute";
            let open = c.review;
            if !want_mute && !open {
                continue;
            }
            if pcms.is_none() {
                // At the EDL's rate: a 44.1 kHz same-fps fit needs the dub
                // at its native rate and the reference at 44.1 kHz.
                pcms = Some(self.pcms_for(&edl, &mut rt, &mut dt)?);
            }
            let Some(pcms) = pcms.as_ref() else {
                continue;
            };
            match mute_item(&edl, pcms, c) {
                Ok(mut item) => {
                    item.id = c.id;
                    item.default_option = if want_mute { "mute" } else { "keep" }.into();
                    item.resolved = (!open).then(|| item.default_option.clone());
                    c.review_item = Some(c.id);
                    review.push(item);
                }
                Err(e) => notes.push(format!("candidate {}: no mute item: {e:#}", c.id)),
            }
        }
        let n_review = review.iter().filter(|r| r.resolved.is_none()).count();
        let summary = format!(
            "{} candidate(s): {} inserted (cut), {} window, {} residual, {} signature; {} mute, {} open review",
            cands.len(),
            cands.iter().filter(|c| c.detector == "alignment").count(),
            cands.iter().filter(|c| c.detector == "window").count(),
            cands.iter().filter(|c| c.detector == "residual").count(),
            cands.iter().filter(|c| c.detector == "signature").count(),
            cands.iter().filter(|c| c.action == "mute").count(),
            n_review
        );
        let state = AdsState {
            candidates: cands.clone(),
            transcript_key,
            notes: notes.clone(),
            summary: summary.clone(),
            classifier: classifier_run,
            noise: noise_spans,
        };
        self.stage(0.95, "recording")?;
        let tr = self.fit_track()?;
        let head = self.apply(
            Op::SetAds {
                ads: state,
                review,
                track: tr,
            },
            project::Actor::Auto,
        )?;
        let cands = self
            .fit()?
            .ads
            .as_ref()
            .map(|a| a.candidates.clone())
            .unwrap_or_default();
        Ok(AdsReport {
            track,
            review_items: self
                .fit()?
                .review
                .iter()
                .filter(|r| r.kind == ReviewKind::Ad)
                .count(),
            candidates: cands,
            notes,
            summary,
            residual: residual_stats,
            history_node: head,
        })
    }
}

/// The keyword verdict `alt` next to the LLM's `cl` (whose decision is
/// `d`): different actions, or a promo against `none`, open the item (never
/// for an inserted span, which is cut whatever it is) and say so in the
/// rule. Returns the verdict to keep on the candidate.
pub fn apply_alt(
    d: &mut ads::Decision,
    cl: &Classification,
    alt: Option<&Classification>,
    placement: Placement,
    secs: f64,
    ctx: &PolicyContext,
) -> Option<project::AltVerdict> {
    let k = alt?;
    let dk = ads::decide(k.category, k.confidence, placement, secs, ctx);
    let disagree =
        dk.action != d.action || (k.category == Category::None) != (cl.category == Category::None);
    // A high-confidence LLM verdict decides on its own: no review item
    // for a keyword match it overrules.
    let llm_sure = cl.by.starts_with("llm:") && cl.confidence == Confidence::High;
    if disagree && !llm_sure && placement != Placement::Inserted {
        d.review = true;
        d.rule = format!(
            "{}; LLM and keywords disagree (keywords: {})",
            d.rule,
            k.category.name()
        );
    }
    Some(project::AltVerdict {
        by: k.by.clone(),
        category: k.category.name().into(),
        confidence: conf_name(k.confidence).into(),
        reason: k.reason.clone(),
        disagree,
    })
}

/// A `mute`/`keep` review item for candidate `c`: the span from its words
/// ±150 ms (or its own range), snapped outward to the frame grid inside
/// its Dub item, the edges moved to the quietest point within ±150 ms,
/// and the bed gain estimated from the neighbouring dub.
pub fn mute_item(edl: &Edl, pcms: &Pcms, c: &AdCandidate) -> Result<ReviewItem> {
    let r = edl.rate as f64;
    let fs = edl.frame_samples.max(1) as i64;
    let (wa, wb) = c
        .words
        .iter()
        .fold((c.out_start, c.out_end), |(x, y), &(p, q)| {
            (x.min(p), y.max(q))
        });
    let DubSpan {
        out0: o0, out1: o1, ..
    } = dub_map(edl, 0.5 * (wa + wb)).ok_or_else(|| anyhow!("not inside a Dub item"))?;
    let lo = ((o0 * r) as i64).div_euclid(fs) * fs;
    let hi = ((o1 * r) as i64).div_euclid(fs) * fs;
    let snap_dn = |t: f64| (((t * r) as i64).div_euclid(fs) * fs).clamp(lo, hi);
    let snap_up = |t: f64| ((((t * r).ceil() as i64) + fs - 1).div_euclid(fs) * fs).clamp(lo, hi);
    let a = snap_dn(wa - MARGIN);
    let b = snap_up(wb + MARGIN);
    if b - a < fs * 4 {
        bail!("span too short ({:.3} s)", (b - a) as f64 / r);
    }
    // The splice range leaves room for the quiet-point moves.
    let pad = ((0.25 * r) as i64).div_euclid(fs) * fs + fs;
    let (ra, rb) = ((a - pad).max(lo), (b + pad).min(hi));
    let keep: Vec<EdlItem> = edl.items.iter().filter_map(|i| i.clipped(ra, rb)).collect();
    let mute = EdlItem::Mute {
        out_start: a,
        ref_start: a,
        len: b - a,
        gain: edl::Gains::unity(edl.channels as usize),
        xfade_in_ms: 30.0,
        xfade_out_ms: 30.0,
        reason: format!("{} ({})", c.category, c.detector),
    };
    let mut e = edl.clone();
    e.replace_range(a, Some(b), &[mute])
        .context("splicing the mute item")?;
    // Quiet points: only this item's two edges move.
    let moves: Vec<_> = {
        let m = OutputModel::new(&e, &pcms.dub, &pcms.reference)?;
        place_fill_boundaries(&m, &PlaceParams::default())
            .into_iter()
            .filter(|(_, pl)| pl.from == a || pl.from == b)
            .collect()
    };
    for (op, _) in moves {
        let _ = op.apply(&mut e);
    }
    let idx = e
        .items
        .iter()
        .position(|i| matches!(i, EdlItem::Mute { .. }) && i.out_start() < b && i.out_end() > a)
        .ok_or_else(|| anyhow!("mute item lost"))?;
    let gain = {
        let m = OutputModel::new(&e, &pcms.dub, &pcms.reference)?;
        estimate_gain(&m, idx, &patch::GainParams::default())
    };
    if let Some(g) = gain {
        let _ = edl::EdlOp::SetGain {
            item: idx,
            start_db: g.gains.start_db.clone(),
            end_db: Some(g.gains.end_db.clone()),
        }
        .apply(&mut e);
        // The fades the estimate chose: short where the bed meets the dub's
        // level, longer to hide a step.
        if let Some((fi, fo)) = g.fades_ms {
            let _ = edl::EdlOp::SetCrossfade {
                item: idx,
                in_ms: fi,
                out_ms: fo,
            }
            .apply(&mut e);
        }
    }
    let muted: Vec<EdlItem> = e.items.iter().filter_map(|i| i.clipped(ra, rb)).collect();
    let (ma, mb) = (e.items[idx].out_start(), e.items[idx].out_end());
    Ok(ReviewItem {
        id: 0,
        kind: ReviewKind::Ad,
        message: format!(
            "{} {} ({}, {}) {:.2}–{:.2} s: \"{}\" — {}",
            c.detector,
            c.category,
            c.placement,
            c.confidence,
            ma as f64 / r,
            mb as f64 / r,
            c.text,
            c.rule
        ),
        out_start: ra,
        out_end: rb,
        tail: false,
        options: vec![
            ReviewOption {
                name: "mute".into(),
                description: "replace the span by the level-matched original bed".into(),
                items: muted,
            },
            ReviewOption {
                name: "keep".into(),
                description: "leave the dub as is".into(),
                items: keep,
            },
        ],
        default_option: "keep".into(),
        resolved: None,
        reason: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An inserted span's lines in runs; only the ad lines are one ad (here
    /// six prologue lines, then the studio credit).
    #[test]
    fn inserted_span_runs_split_ads_from_dialogue() {
        let line = |a: f64, cat: Category| {
            (
                a,
                a + 5.0,
                String::new(),
                Classification {
                    category: cat,
                    ..Classification::none()
                },
                (),
            )
        };
        let mut lines: Vec<_> = (0..6)
            .map(|k| line(k as f64 * 9.0, Category::None))
            .collect();
        lines.push(line(61.0, Category::VoiceoverCredit));
        let runs = inserted_runs(&lines);
        assert_eq!(runs.len(), 2);
        assert!(!runs[0].0 && runs[0].1.len() == 6);
        assert!(runs[1].0 && runs[1].1.len() == 1 && runs[1].1[0].0 == 61.0);
    }

    fn dub_item(out_start: i64, dub_start: i64, len: i64, speed: Option<edl::Speed>) -> EdlItem {
        EdlItem::Dub {
            out_start,
            dub_start,
            len,
            speed,
        }
    }

    #[test]
    fn lines_without_cyrillic_are_noise() {
        assert!(has_cyrillic("Добрий вечір усім"));
        assert!(has_cyrillic("Андрію, OK?"));
        assert!(!has_cyrillic("Blorvin Tam, memes"));
        assert!(!has_cyrillic("fertilizer"));
        assert!(has_cyrillic("   "));
    }

    #[test]
    fn neighbouring_ads_are_muted_as_one() {
        let cand = |id: u32, a: f64, b: f64, cat: &str, action: &str| project::AdCandidate {
            id,
            detector: "window".into(),
            placement: "over_matched".into(),
            out_start: a,
            out_end: b,
            dub_start: a + 3.0,
            dub_end: b + 3.0,
            text: format!("line {id}"),
            category: cat.into(),
            confidence: if id == 3 {
                "high".into()
            } else {
                "medium".into()
            },
            by: "llm:x/y".into(),
            reason: String::new(),
            action: action.into(),
            review: false,
            rule: format!("rule {id}"),
            review_item: None,
            words: vec![(a, b)],
            detected: None,
            classifier: "llm:x/y".into(),
            alt: None,
        };
        // A studio's end: a credit, a donation request, a Telegram promo
        // and a subscribe line, 0.04–0.10 s apart; then a lone line later
        // and a plain line next to it.
        let v = vec![
            cand(1, 1339.808, 1342.348, "voiceover_credit", "keep"),
            cand(2, 1342.448, 1346.848, "donation_request", "mute"),
            cand(3, 1346.888, 1353.728, "telegram_promo", "mute"),
            cand(4, 1353.788, 1358.368, "subscribe_request", "mute"),
            cand(5, 1359.9, 1361.0, "none", "keep"),
            cand(6, 1400.0, 1402.0, "channel_promo", "mute"),
        ];
        let out = join_ad_runs(v, JOIN_GAP_SECS);
        assert_eq!(out.len(), 3, "{out:#?}");
        let j = &out[0];
        assert_eq!((j.id, j.out_start, j.out_end), (1, 1339.808, 1358.368));
        assert_eq!(j.action, "mute");
        assert_eq!(j.category, "donation_request");
        assert_eq!(j.rule, "rule 2");
        assert_eq!(j.confidence, "high");
        assert_eq!(j.text, "line 1 line 2 line 3 line 4");
        assert_eq!(j.words.len(), 4);
        assert!(!j.review);
        assert!(j.reason.starts_with("4 neighbouring lines"));
        // "Not an ad" next to it stays its own; a lone ad stays as it is.
        assert_eq!((out[1].id, out[1].category.as_str()), (5, "none"));
        assert_eq!((out[2].id, out[2].out_start), (6, 1400.0));
        // Credits alone are not joined (nothing to mute).
        let only = join_ad_runs(
            vec![
                cand(1, 10.0, 12.0, "voiceover_credit", "keep"),
                cand(2, 12.2, 14.0, "voiceover_credit", "keep"),
            ],
            JOIN_GAP_SECS,
        );
        assert_eq!(only.len(), 2);
    }

    /// On a retime EDL (dub positions are samples of the dub resampled by
    /// R) output time = dub-file time × R through the item, and back by
    /// 1/R; same-fps and speed items keep their mapping.
    #[test]
    fn retime_spans_map_to_output_and_back() {
        let mut e = Edl::new(48_000, 1, 2);
        e.mode = Mode::Retime { num: 25, den: 24 };
        // Out [0, 10) s plays retimed-dub seconds [5, 15) = dub file
        // [4.8, 14.4) s; out [12, 20) s plays retimed [20, 28).
        e.items
            .push_back(dub_item(0, 5 * 48_000, 10 * 48_000, None));
        e.items
            .push_back(dub_item(12 * 48_000, 20 * 48_000, 8 * 48_000, None));
        let k = 25.0 / 24.0;
        let m = dub_map(&e, 3.0).unwrap();
        assert!((m.dub0 - 4.8).abs() < 1e-9 && (m.speed - k).abs() < 1e-12);
        assert!((m.dub_of(3.0) - (4.8 + 3.0 / k)).abs() < 1e-9);
        assert!((out_of_dub(&e, 10.0).unwrap() - (10.0 - 4.8) * k).abs() < 1e-9);
        // Dub-file 20 s → retimed 20.8333 s → out 12.8333 s.
        assert!((out_of_dub(&e, 20.0).unwrap() - (12.0 + (20.0 * k - 20.0))).abs() < 1e-9);
        // The cut between the items (dub file [14.4, 19.2) s) maps nowhere.
        assert!(out_of_dub(&e, 16.0).is_none());
        // Same-fps: identity offsets; a variable item at its own speed.
        let mut v = Edl::new(48_000, 1, 2);
        v.mode = Mode::Variable;
        v.items.push_back(dub_item(
            0,
            48_000,
            10 * 48_000,
            Some(edl::Speed::new(25, 24)),
        ));
        let m = dub_map(&v, 5.0).unwrap();
        assert!((m.dub_of(5.0) - (1.0 + 5.0 / k)).abs() < 1e-9 && !m.tempo);
        let mut t = v.clone();
        t.items[0] = dub_item(
            0,
            48_000,
            10 * 48_000,
            Some(edl::Speed::with_tempo(25, 24, 25, 24)),
        );
        assert!(dub_map(&t, 5.0).unwrap().tempo);
    }

    /// The residual detector's dub read: the dub analysis audio heard at
    /// `speed` equals the same content resampled, so it lines up with the
    /// reference sample for sample (no whole-track resample).
    #[test]
    fn dub_read_at_speed_lines_up_with_the_output() {
        let rate = 8000u32;
        let k = 25.0 / 24.0;
        let f = 300.0;
        // The dub file: a tone; its output (heard at k) has frequency f·k.
        let dub: Vec<f32> = (0..rate * 20)
            .map(|i| (2.0 * std::f64::consts::PI * f * i as f64 / rate as f64).sin() as f32)
            .collect();
        let mut sig = sync::Signal::mono(&dub, rate);
        sig.lead_samples = 80.0;
        // Output samples from dub-file time 3 s on.
        let n = 4000;
        let got = read_dub_at(&sig, 3.0, k, n);
        let want: Vec<f32> = (0..n)
            .map(|m| {
                // Dub-file time of output sample m; decoded index = stream − lead.
                let t = 3.0 + m as f64 / rate as f64 / k - 80.0 / rate as f64;
                (2.0 * std::f64::consts::PI * f * t).sin() as f32
            })
            .collect();
        let err = got
            .iter()
            .zip(&want)
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(err < 0.08, "max error {err}");
        // Speed 1 is a plain copy at the stream position.
        assert_eq!(read_dub_at(&sig, 1.0, 1.0, 10), read_mono(&sig, 8000.0, 10));
    }
}
