//! Subtitles: shift only.
//!
//! * [`TimeMap`]: the EDL's piecewise map `out_t = f(src_t)` (and the
//!   retime ratio), in container time.
//! * SRT/ASS: start/end remapped; events inside a cut are dropped, events
//!   straddling a boundary are clamped ([`text`]).
//! * PGS: PTS/DTS rewritten per epoch, keeping the epoch structure
//!   ([`pgs`]).
//! * A constant shift over the whole file ([`TimeMap::constant_shift`])
//!   should be muxed with `mkvmerge --sync` instead (lossless, simplest).
//!
//! Only subtitles from the dub's source follow the map; subtitles already
//! timed to the base video are not touched.

pub mod cues;
pub mod draw;
mod error;
pub mod events;
pub mod map;
pub mod pgs;
pub mod retext;
pub mod text;

use std::path::Path;

use serde::{Deserialize, Serialize};

pub use cues::{Cue, TextCue, ass_font_cues, ass_fonts, file_cues, file_text_cues};
pub use error::SubsError;
pub use events::{Removal, ScriptInfo, SubEvent, apply_removal, parse_events};
pub use map::{Piece, SpanFate, TimeMap};
pub use pgs::shift_pgs;
pub use retext::{display_text, normalize_text, retext, tag_count};
pub use text::{shift_ass, shift_srt};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubFormat {
    Srt,
    Ass,
    Pgs,
}

impl SubFormat {
    /// From content (PGS magic, `[Script Info]`, `-->`), then extension.
    pub fn detect(bytes: &[u8], path: &Path) -> Option<Self> {
        if bytes.starts_with(b"PG") {
            return Some(SubFormat::Pgs);
        }
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]);
        if head.contains("[Script Info]") || head.contains("[Events]") {
            return Some(SubFormat::Ass);
        }
        if head.contains("-->") {
            return Some(SubFormat::Srt);
        }
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "srt" => Some(SubFormat::Srt),
            "ass" | "ssa" => Some(SubFormat::Ass),
            "sup" => Some(SubFormat::Pgs),
            _ => None,
        }
    }
}

/// What a shift did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShiftReport {
    pub format: String,
    /// Events (SRT cues, ASS lines, PGS display sets) read / written.
    pub events_in: usize,
    pub events_out: usize,
    /// Inside a cut (or before 0 after the shift).
    pub dropped: usize,
    /// Straddling a boundary.
    pub clamped: usize,
    pub unparsed: usize,
    /// PGS epochs written.
    pub epochs: usize,
}

impl ShiftReport {
    fn new(format: &str) -> Self {
        Self {
            format: format.into(),
            events_in: 0,
            events_out: 0,
            dropped: 0,
            clamped: 0,
            unparsed: 0,
            epochs: 0,
        }
    }

    pub fn describe(&self) -> String {
        format!(
            "{}: {} → {} events ({} dropped in cuts, {} clamped at boundaries, {} unparsed{})",
            self.format,
            self.events_in,
            self.events_out,
            self.dropped,
            self.clamped,
            self.unparsed,
            if self.format == "pgs" {
                format!(", {} epochs", self.epochs)
            } else {
                String::new()
            }
        )
    }
}

/// Shifts a subtitle file of any supported format.
pub fn shift_file(input: &Path, output: &Path, map: &TimeMap) -> Result<ShiftReport, SubsError> {
    shift_file_with(input, output, map, &Removal::default())
}

/// [`shift_file`] after removing events or parts of their text (ad
/// removal) and writing the texts edited by hand; PGS is never
/// changed by it.
pub fn shift_file_with(
    input: &Path,
    output: &Path,
    map: &TimeMap,
    removal: &Removal,
) -> Result<ShiftReport, SubsError> {
    let mut bytes = std::fs::read(input).map_err(|e| SubsError::Io(input.to_owned(), e))?;
    if !removal.is_empty()
        && let Some(f @ (SubFormat::Srt | SubFormat::Ass)) = SubFormat::detect(&bytes, input)
    {
        let text = String::from_utf8(bytes)
            .map_err(|_| SubsError::Format(format!("{}: not UTF-8", input.display())))?;
        bytes = apply_removal(&text, f, removal).0.into_bytes();
    }
    let fmt = SubFormat::detect(&bytes, input).ok_or_else(|| {
        SubsError::Format(format!("{}: unknown subtitle format", input.display()))
    })?;
    let (out, rep) = match fmt {
        SubFormat::Pgs => shift_pgs(&bytes, map)?,
        SubFormat::Srt | SubFormat::Ass => {
            let text = String::from_utf8(bytes)
                .map_err(|_| SubsError::Format(format!("{}: not UTF-8", input.display())))?;
            let (o, r) = if fmt == SubFormat::Srt {
                shift_srt(&text, map)
            } else {
                shift_ass(&text, map)
            };
            (o.into_bytes(), r)
        }
    };
    std::fs::write(output, out).map_err(|e| SubsError::Io(output.to_owned(), e))?;
    Ok(rep)
}
