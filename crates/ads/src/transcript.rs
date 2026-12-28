//! Whisper transcripts of candidate spans, and span packing.
//!
//! faster-whisper-xxl needs about a minute to start, so all spans of an
//! episode (start/end windows, unmatched spans ±10 s, residual voice
//! spans) are packed into **one** input file, separated by silence, and the
//! result is mapped back to each span's own timeline. Text is kept only to
//! classify spans; it is never turned into subtitles.

use serde::{Deserialize, Serialize};

use crate::{AdsError, Span};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub start: f64,
    pub end: f64,
    pub word: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub start: f64,
    pub end: f64,
    pub text: String,
    #[serde(default)]
    pub words: Vec<Word>,
}

/// A transcript in one timeline (seconds).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Transcript {
    pub segments: Vec<TranscriptSegment>,
    #[serde(default)]
    pub language: Option<String>,
}

fn num(v: &serde_json::Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

impl Transcript {
    /// Reads whisper's JSON output (segments with text and words).
    pub fn from_whisper_json(v: &serde_json::Value) -> Result<Self, AdsError> {
        let segs = v
            .get("segments")
            .and_then(|s| s.as_array())
            .ok_or_else(|| AdsError::Whisper("no `segments` array".into()))?;
        let mut out = Vec::new();
        for s in segs {
            let (Some(a), Some(b)) = (s.get("start").and_then(num), s.get("end").and_then(num))
            else {
                continue;
            };
            let words = s
                .get("words")
                .and_then(|w| w.as_array())
                .map(|ws| {
                    ws.iter()
                        .filter_map(|w| {
                            Some(Word {
                                start: w.get("start").and_then(num)?,
                                end: w.get("end").and_then(num)?,
                                word: w
                                    .get("word")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .trim()
                                    .to_string(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            out.push(TranscriptSegment {
                start: a,
                end: b,
                text: s
                    .get("text")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                words,
            });
        }
        Ok(Self {
            segments: out,
            language: v
                .get("language")
                .and_then(|l| l.as_str())
                .map(str::to_string),
        })
    }

    /// Words (or whole segments without word timings) inside `span`
    /// (a word counts when its centre is inside).
    pub fn words_in(&self, span: Span) -> Vec<Word> {
        let mut v = Vec::new();
        for s in &self.segments {
            if s.end < span.0 || s.start > span.1 {
                continue;
            }
            if s.words.is_empty() {
                let c = 0.5 * (s.start + s.end);
                if c >= span.0 && c <= span.1 {
                    v.push(Word {
                        start: s.start,
                        end: s.end,
                        word: s.text.clone(),
                    });
                }
            } else {
                for w in &s.words {
                    let c = 0.5 * (w.start + w.end);
                    if c >= span.0 && c <= span.1 {
                        v.push(w.clone());
                    }
                }
            }
        }
        v
    }

    /// The text spoken inside `span`.
    pub fn text_in(&self, span: Span) -> String {
        self.words_in(span)
            .iter()
            .map(|w| w.word.as_str())
            .collect::<Vec<_>>()
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Shifts every time by `dt` and keeps what lies in `[lo, hi)` after
    /// the shift.
    pub fn shifted(&self, dt: f64, lo: f64, hi: f64) -> Transcript {
        let mut segs = Vec::new();
        for s in &self.segments {
            let (a, b) = (s.start + dt, s.end + dt);
            if b <= lo || a >= hi {
                continue;
            }
            segs.push(TranscriptSegment {
                start: a,
                end: b,
                text: s.text.clone(),
                words: s
                    .words
                    .iter()
                    .map(|w| Word {
                        start: w.start + dt,
                        end: w.end + dt,
                        word: w.word.clone(),
                    })
                    .filter(|w| w.end > lo && w.start < hi)
                    .collect(),
            });
        }
        Transcript {
            segments: segs,
            language: self.language.clone(),
        }
    }

    /// `HH:MM:SS --> HH:MM:SS  text` lines (the `ad.txt` input format).
    pub fn to_prompt_lines(&self) -> String {
        let hms = |t: f64| {
            let t = t.max(0.0).round() as u64;
            format!("{:02}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
        };
        self.segments
            .iter()
            .map(|s| format!("{} --> {}  {}", hms(s.start), hms(s.end), s.text))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// One span in a packed whisper input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackPiece {
    /// A caller tag (which audio the span comes from, e.g. `dub`, `residual`).
    pub tag: String,
    /// Span in the source timeline.
    pub src_start: f64,
    pub src_end: f64,
    /// Start in the packed file.
    pub packed_start: f64,
}

impl PackPiece {
    pub fn len(&self) -> f64 {
        self.src_end - self.src_start
    }
    pub fn is_empty(&self) -> bool {
        self.len() <= 0.0
    }
}

/// A packed whisper input: spans laid end to end with `gap` seconds of
/// silence between them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Packed {
    pub pieces: Vec<PackPiece>,
    pub gap: f64,
    pub total: f64,
}

/// Lays `spans` (tag, span) out with `gap` seconds of silence before each.
pub fn pack_spans(spans: &[(String, Span)], gap: f64) -> Packed {
    let mut t = gap;
    let mut pieces = Vec::new();
    for (tag, (a, b)) in spans {
        if b <= a {
            continue;
        }
        pieces.push(PackPiece {
            tag: tag.clone(),
            src_start: *a,
            src_end: *b,
            packed_start: t,
        });
        t += (b - a) + gap;
    }
    Packed {
        pieces,
        gap,
        total: t,
    }
}

impl Packed {
    /// The transcript of piece `i` in its own source timeline (words that
    /// whisper placed in the silence around it are dropped).
    pub fn piece_transcript(&self, all: &Transcript, i: usize) -> Transcript {
        let p = &self.pieces[i];
        let dt = p.src_start - p.packed_start;
        all.shifted(dt, p.src_start, p.src_end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_unpack() {
        let j: serde_json::Value = serde_json::from_str(
            r#"{"language":"uk","segments":[
              {"start":2.1,"end":4.0,"text":" Підписуйтесь на канал","words":[
                 {"start":2.1,"end":2.9,"word":" Підписуйтесь"},{"start":3.0,"end":3.2,"word":" на"},
                 {"start":3.3,"end":4.0,"word":" канал"}]},
              {"start":15.5,"end":17.0,"text":" Озвучено студією","words":[]}]}"#,
        )
        .unwrap();
        let t = Transcript::from_whisper_json(&j).unwrap();
        assert_eq!(t.segments.len(), 2);
        let p = pack_spans(
            &[
                ("dub".into(), (100.0, 105.0)),
                ("residual".into(), (600.0, 610.0)),
            ],
            2.0,
        );
        assert_eq!(p.pieces[1].packed_start, 9.0);
        assert!((p.total - 21.0).abs() < 1e-9);
        let a = p.piece_transcript(&t, 0);
        assert_eq!(a.text_in((100.0, 105.0)), "Підписуйтесь на канал");
        assert!((a.segments[0].words[0].start - 100.1).abs() < 1e-9);
        let b = p.piece_transcript(&t, 1);
        assert_eq!(b.segments.len(), 1);
        assert!((b.segments[0].start - 606.5).abs() < 1e-9);
        assert_eq!(b.text_in((600.0, 610.0)), "Озвучено студією");
        assert!(
            t.to_prompt_lines()
                .starts_with("00:00:02 --> 00:00:04  Підписуйтесь")
        );
    }
}
