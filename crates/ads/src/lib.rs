//! Ad and promo detection.
//!
//! * [`classify`]: the offline keyword classifier built from the
//!   categories of `ad.txt` (the prompt Claude gets as an MCP resource).
//! * [`llm`]: the in-app LLM classifier's prompt, item lines and reply
//!   parser (OpenAI-compatible chat completions; the HTTP call is in `tools`).
//! * [`policy`]: the utp pages/4 §3.3 policy: which kind of insert is cut,
//!   muted, kept or reviewed.
//! * [`transcript`]: whisper text transcripts of candidate spans and the
//!   span packing that lets one whisper run cover every span of an episode.
//!   Whisper is used for timing and classification only; nothing here
//!   writes subtitles.
//! * [`residual`]: detector 4, Ukrainian voice where the original has no
//!   speech: the residual r = dub − g·ref (bed gain per band, spectral
//!   subtraction), its voice activity, and the residual audio for whisper.
//! * [`signature`]: season signatures, chromaprint fingerprints of
//!   confirmed ads and jingles searched in other episodes.
//! * [`subscan`]: links, handles, payment details and calls for support
//!   in subtitle text (subtitle ad detection).
//! * [`wav`]: a tiny 16-bit WAV writer for whisper inputs.

pub mod classify;
pub mod hotwords;
pub mod llm;
pub mod policy;
pub mod residual;
pub mod signature;
pub mod subscan;
pub mod transcript;
pub mod wav;

pub use classify::{Category, Classification, Confidence, classify, is_hallucination};
pub use policy::{Action, Decision, Placement, PolicyContext, decide};
pub use residual::{ResidualParams, ResidualReport, VoiceSpan, residual_voice};
pub use signature::{Signature, SignatureHit, find_signature};
pub use transcript::{PackPiece, Packed, Transcript, TranscriptSegment, Word, pack_spans};

/// A time span in seconds.
pub type Span = (f64, f64);

#[derive(Debug, thiserror::Error)]
pub enum AdsError {
    #[error("whisper output: {0}")]
    Whisper(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Invalid(String),
}

/// Total overlap of `s` with a sorted, non-overlapping interval list.
pub fn overlap_secs(s: Span, ivs: &[Span]) -> f64 {
    ivs.iter()
        .map(|&(a, b)| (b.min(s.1) - a.max(s.0)).max(0.0))
        .sum()
}

/// Merges intervals closer than `gap` (input in any order).
pub fn merge_spans(mut v: Vec<Span>, gap: f64) -> Vec<Span> {
    v.retain(|s| s.1 > s.0);
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<Span> = Vec::new();
    for s in v {
        match out.last_mut() {
            Some(l) if s.0 - l.1 <= gap => l.1 = l.1.max(s.1),
            _ => out.push(s),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans() {
        let m = merge_spans(vec![(5.0, 6.0), (0.0, 1.0), (1.2, 2.0), (2.0, 1.0)], 0.3);
        assert_eq!(m, vec![(0.0, 2.0), (5.0, 6.0)]);
        assert!((overlap_secs((0.5, 5.5), &m) - 2.0).abs() < 1e-9);
    }
}
