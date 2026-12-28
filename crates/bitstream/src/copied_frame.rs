//! DTS copied-frame selection.
//!
//! DTS silence is made by repeating an existing silent access unit of the
//! stream itself (as eac3to and delaycut do), never by encoding. The unit
//! keeps the stream's own frame size and, for DTS-HD, its extension
//! substream, so the HD layer stays consistent.
//!
//! This crate does not decode audio: the caller supplies a peak-level probe
//! (`peak_dbfs(unit) -> Option<f32>`), normally backed by the `pcm` crate.

use crate::dts::{ExssAssetInfo, ExssStatic};
use crate::index::{Codec, FrameHeader, FrameIndex};

/// Search options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CopiedFrameSearch {
    /// A unit counts as silent when its decoded peak is below this level.
    pub silence_threshold_dbfs: f32,
    /// Length of the window searched at the start and the end of the stream.
    pub window_secs: f64,
}

impl Default for CopiedFrameSearch {
    fn default() -> Self {
        Self {
            silence_threshold_dbfs: -70.0,
            window_secs: 30.0,
        }
    }
}

/// Where the chosen unit came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopiedFrameOrigin {
    /// The first unit is silent (eac3to / delaycut behaviour).
    First,
    /// Found by searching the first / last window.
    Searched,
}

/// The unit to repeat for DTS silence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopiedFrame {
    pub unit: usize,
    pub origin: CopiedFrameOrigin,
}

/// No usable unit was found.
///
/// Fallbacks (decided by the caller): a leading delay becomes a
/// container delay with a warning; a mid-stream gap becomes a `Patch`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CopiedFrameError {
    #[error("copied-frame silence applies to DTS only (stream is {0})")]
    NotDts(Codec),
    #[error("stream has no units")]
    Empty,
    #[error(
        "no silent unit with matching header fields in the first/last window ({checked} units checked)"
    )]
    NotFound { checked: usize },
}

/// Header fields that must match the stream's reference unit (DTS core:
/// FSIZE, AMODE, SFREQ, RATE, LFF), plus the extension-substream layout.
#[derive(Debug, PartialEq, Eq)]
struct UnitKey {
    fsize: u16,
    amode: u8,
    sfreq: u8,
    rate: u8,
    lff: u8,
    /// nExtSSIndex and static format fields of each extension substream.
    exss: Vec<(u8, Option<ExssStatic>, Option<ExssAssetInfo>)>,
}

fn key(index: &FrameIndex, unit: usize) -> Option<UnitKey> {
    let frames = index.unit_frames(unit);
    let FrameHeader::DtsCore(core) = &frames.first()?.header else {
        return None;
    };
    let exss = frames[1..]
        .iter()
        .filter_map(|f| match &f.header {
            FrameHeader::DtsExss(h) => Some((h.index, h.static_fields, h.asset0)),
            _ => None,
        })
        .collect();
    Some(UnitKey {
        fsize: core.fsize,
        amode: core.amode,
        sfreq: core.sfreq,
        rate: core.rate,
        lff: core.lff,
        exss,
    })
}

/// Selects the access unit to repeat for DTS silence.
///
/// 1. The first unit, if it is silent.
/// 2. Otherwise the first silent unit in the first `window_secs`, then the
///    last silent unit in the last `window_secs`, whose header fields match
///    the first unit's.
pub fn select_copied_frame(
    index: &FrameIndex,
    opts: &CopiedFrameSearch,
    mut peak_dbfs: impl FnMut(usize) -> Option<f32>,
) -> Result<CopiedFrame, CopiedFrameError> {
    if index.codec != Codec::Dts {
        return Err(CopiedFrameError::NotDts(index.codec));
    }
    let n = index.units.len();
    if n == 0 {
        return Err(CopiedFrameError::Empty);
    }
    let reference = key(index, 0);
    let mut is_silent = |u: usize| peak_dbfs(u).is_some_and(|p| p < opts.silence_threshold_dbfs);
    if is_silent(0) {
        return Ok(CopiedFrame {
            unit: 0,
            origin: CopiedFrameOrigin::First,
        });
    }
    let sr = index.sample_rate().max(1) as f64;
    let window = (opts.window_secs * sr) as u64;
    let total = index.total_samples();
    let head = (1..n).take_while(|&u| index.units[u].start_sample < window);
    let tail_start = total.saturating_sub(window);
    let tail = (1..n)
        .rev()
        .take_while(|&u| index.units[u].start_sample + index.units[u].samples as u64 > tail_start);
    let mut checked = 1;
    let mut seen = vec![false; n];
    for u in head.chain(tail) {
        if std::mem::replace(&mut seen[u], true) {
            continue;
        }
        if key(index, u) != reference {
            continue;
        }
        checked += 1;
        if is_silent(u) {
            return Ok(CopiedFrame {
                unit: u,
                origin: CopiedFrameOrigin::Searched,
            });
        }
    }
    Err(CopiedFrameError::NotFound { checked })
}
