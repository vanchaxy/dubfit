//! The EDL model.
//!
//! # Timeline
//!
//! Every `out_*` value is a sample of the **output timeline**, which is the
//! reference track's stream-frame timeline at the EDL `rate` (see the
//! `sync` crate's time-base docs). The output is muxed with the reference's
//! container delay, so it lines up with the base video exactly as the
//! reference does. `dub_start` is a dub stream-frame sample (unit `i` spans
//! `[i·N, (i+1)·N)`), `ref_start` a reference stream-frame sample. Neither
//! includes a decoder lead: decoded PCM index = stream sample − lead.
//!
//! # Speed
//!
//! A `Dub` item may carry a [`Speed`] `num/den` (= ref/dub speed): output
//! sample `out_start + j` plays dub position `dub_start + j·den/num`, so
//! the item is the dub resampled by the exact ratio (libsoxr at render
//! time). `dub_start` is then a position on the EDL's sample grid (dub
//! stream-frame time × `rate`), even when the dub's native rate differs.
//! [`Mode::Variable`] EDLs are rendered as one whole-track encode at sample
//! precision; same-fps EDLs render speed items as patches.

use serde::{Deserialize, Serialize};

use crate::error::EdlError;

/// Samples at the EDL rate.
pub type Samples = i64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Mode {
    /// Lossless fit on whole codec frames.
    SameFps,
    /// fps change: `ref_t = num/den · dub_t`, rendered by the retime
    /// pipeline (`fps` crate).
    Retime { num: i64, den: i64 },
    /// Per-segment speed: Dub items carry their own [`Speed`];
    /// sample-exact edits, rendered as one whole-track encode.
    Variable,
}

/// Exact speed of a Dub item: `num/den` = ref/dub (output samples per dub
/// sample), the total time ratio R.
///
/// **Speed/tempo split:** R = S·T, where the tempo part
/// `tempo` = T (num, den) is pitch-preserving (`sox tempo`, WSOLA) and the
/// rest S = R/T is a libsoxr resample, which moves the pitch. `None` means
/// T = 1 (a plain resample).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Speed {
    pub num: i64,
    pub den: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tempo: Option<(i64, i64)>,
}

impl Speed {
    pub fn new(num: i64, den: i64) -> Self {
        let g = gcd(num.unsigned_abs(), den.unsigned_abs()).max(1) as i64;
        Self {
            num: num / g,
            den: den / g,
            tempo: None,
        }
    }

    /// R = `num/den` with the tempo part T = `t_num/t_den` (reduced; a
    /// T of 1 is no tempo part).
    pub fn with_tempo(num: i64, den: i64, t_num: i64, t_den: i64) -> Self {
        let mut s = Self::new(num, den);
        let g = gcd(t_num.unsigned_abs(), t_den.unsigned_abs()).max(1) as i64;
        let t = (t_num / g, t_den / g);
        s.tempo = (t.0 != t.1).then_some(t);
        s
    }

    /// The tempo factor T (1 without a tempo part).
    pub fn tempo_value(&self) -> f64 {
        self.tempo.map_or(1.0, |(a, b)| a as f64 / b as f64)
    }

    /// The resample part S = R/T as an exact `(num, den)`.
    pub fn resample_part(&self) -> (i64, i64) {
        match self.tempo {
            None => (self.num, self.den),
            Some((a, b)) => {
                let (n, d) = (self.num as i128 * b as i128, self.den as i128 * a as i128);
                let g = gcd(n.unsigned_abs() as u64, d.unsigned_abs() as u64).max(1) as i128;
                ((n / g) as i64, (d / g) as i64)
            }
        }
    }
    pub fn value(&self) -> f64 {
        self.num as f64 / self.den as f64
    }
    pub fn is_one(&self) -> bool {
        self.num == self.den && self.tempo.is_none()
    }
    /// Dub samples per output sample.
    pub fn dub_per_out(&self) -> f64 {
        self.den as f64 / self.num as f64
    }
    pub fn label(&self) -> String {
        match self.tempo {
            None => format!("×{:.6} ({}/{})", self.value(), self.num, self.den),
            Some((a, b)) => {
                let (sn, sd) = self.resample_part();
                format!(
                    "×{:.6} ({}/{}) = tempo {a}/{b} × resample {sn}/{sd}",
                    self.value(),
                    self.num,
                    self.den
                )
            }
        }
    }
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Per-channel gain in dB, ramped linearly from `start_db` to `end_db`
/// across the item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Gains {
    pub start_db: Vec<f32>,
    pub end_db: Vec<f32>,
}

impl Gains {
    pub fn unity(channels: usize) -> Self {
        Self {
            start_db: vec![0.0; channels],
            end_db: vec![0.0; channels],
        }
    }

    pub fn constant(db: Vec<f32>) -> Self {
        Self {
            start_db: db.clone(),
            end_db: db,
        }
    }

    pub fn is_ramp(&self) -> bool {
        self.start_db
            .iter()
            .zip(&self.end_db)
            .any(|(a, b)| (a - b).abs() > 1e-6)
    }

    /// Linear gain of channel `ch` at fraction `frac` (0–1) of the item.
    pub fn linear(&self, ch: usize, frac: f64) -> f32 {
        let a = self.start_db.get(ch).or(self.start_db.last()).copied();
        let b = self.end_db.get(ch).or(self.end_db.last()).copied();
        let (a, b) = (a.unwrap_or(0.0) as f64, b.unwrap_or(0.0) as f64);
        let db = a + (b - a) * frac.clamp(0.0, 1.0);
        10f64.powf(db / 20.0) as f32
    }
}

/// One item of the output timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum EdlItem {
    /// Dub content: output `[out_start, out_start+len)` ← dub
    /// `[dub_start, dub_start+len)`, or with a `speed` the dub from
    /// `dub_start` resampled by it (see the module docs).
    Dub {
        out_start: Samples,
        dub_start: Samples,
        len: Samples,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speed: Option<Speed>,
    },
    /// Original audio from the reference (gap fill).
    Fill {
        out_start: Samples,
        ref_start: Samples,
        len: Samples,
        gain: Gains,
        xfade_in_ms: f32,
        xfade_out_ms: f32,
    },
    /// Digital silence.
    Silence { out_start: Samples, len: Samples },
    /// A spoken promo over matched content: rendered exactly like a Fill
    /// over the same range.
    Mute {
        out_start: Samples,
        ref_start: Samples,
        len: Samples,
        gain: Gains,
        xfade_in_ms: f32,
        xfade_out_ms: f32,
        reason: String,
    },
}

impl EdlItem {
    pub fn out_start(&self) -> Samples {
        match self {
            EdlItem::Dub { out_start, .. }
            | EdlItem::Fill { out_start, .. }
            | EdlItem::Silence { out_start, .. }
            | EdlItem::Mute { out_start, .. } => *out_start,
        }
    }

    pub fn len(&self) -> Samples {
        match self {
            EdlItem::Dub { len, .. }
            | EdlItem::Fill { len, .. }
            | EdlItem::Silence { len, .. }
            | EdlItem::Mute { len, .. } => *len,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() <= 0
    }

    pub fn out_end(&self) -> Samples {
        self.out_start() + self.len()
    }

    pub fn kind(&self) -> &'static str {
        match self {
            EdlItem::Dub { .. } => "dub",
            EdlItem::Fill { .. } => "fill",
            EdlItem::Silence { .. } => "silence",
            EdlItem::Mute { .. } => "mute",
        }
    }

    /// Fill or Mute: content from the reference.
    pub fn is_ref(&self) -> bool {
        matches!(self, EdlItem::Fill { .. } | EdlItem::Mute { .. })
    }

    /// `dub − out` for a unit-speed Dub item (None for speed items: use
    /// [`dub_pos`](Self::dub_pos)).
    pub fn dub_offset(&self) -> Option<Samples> {
        match self {
            EdlItem::Dub {
                out_start,
                dub_start,
                speed: None,
                ..
            } => Some(dub_start - out_start),
            _ => None,
        }
    }

    /// The speed of a Dub item that is not 1.
    pub fn speed(&self) -> Option<Speed> {
        match self {
            EdlItem::Dub { speed: Some(s), .. } if !s.is_one() => Some(*s),
            _ => None,
        }
    }

    /// Dub position (EDL samples, fractional) played at output sample `p`
    /// by a Dub item (any speed).
    pub fn dub_pos(&self, p: Samples) -> Option<f64> {
        match self {
            EdlItem::Dub {
                out_start,
                dub_start,
                speed,
                ..
            } => Some(
                *dub_start as f64 + (p - out_start) as f64 * speed.map_or(1.0, |s| s.dub_per_out()),
            ),
            _ => None,
        }
    }

    /// Re-encoded content (reference material or a resampled dub).
    pub fn needs_encode(&self) -> bool {
        self.is_ref() || self.speed().is_some()
    }

    /// `ref − out` for a Fill or Mute item.
    pub fn ref_offset(&self) -> Option<Samples> {
        match self {
            EdlItem::Fill {
                out_start,
                ref_start,
                ..
            }
            | EdlItem::Mute {
                out_start,
                ref_start,
                ..
            } => Some(ref_start - out_start),
            _ => None,
        }
    }

    pub fn gain(&self) -> Option<&Gains> {
        match self {
            EdlItem::Fill { gain, .. } | EdlItem::Mute { gain, .. } => Some(gain),
            _ => None,
        }
    }

    /// Crossfade lengths (in, out) in ms for ref items.
    pub fn xfades_ms(&self) -> Option<(f32, f32)> {
        match self {
            EdlItem::Fill {
                xfade_in_ms,
                xfade_out_ms,
                ..
            }
            | EdlItem::Mute {
                xfade_in_ms,
                xfade_out_ms,
                ..
            } => Some((*xfade_in_ms, *xfade_out_ms)),
            _ => None,
        }
    }

    /// Moves the start edge by `delta` (the end stays): source positions
    /// follow, so the content under the remaining samples is unchanged.
    pub(crate) fn move_start(&mut self, delta: Samples) {
        match self {
            EdlItem::Dub {
                out_start,
                dub_start,
                len,
                speed,
            } => {
                *out_start += delta;
                *dub_start += match speed {
                    Some(s) if !s.is_one() => (delta as f64 * s.dub_per_out()).round() as Samples,
                    _ => delta,
                };
                *len -= delta;
            }
            EdlItem::Fill {
                out_start,
                ref_start,
                len,
                ..
            }
            | EdlItem::Mute {
                out_start,
                ref_start,
                len,
                ..
            } => {
                *out_start += delta;
                *ref_start += delta;
                *len -= delta;
            }
            EdlItem::Silence { out_start, len } => {
                *out_start += delta;
                *len -= delta;
            }
        }
    }

    /// Moves the end edge by `delta`.
    pub(crate) fn move_end(&mut self, delta: Samples) {
        match self {
            EdlItem::Dub { len, .. }
            | EdlItem::Fill { len, .. }
            | EdlItem::Silence { len, .. }
            | EdlItem::Mute { len, .. } => *len += delta,
        }
    }

    /// Restricts the item to `[a, b)` of the output timeline.
    pub fn clipped(&self, a: Samples, b: Samples) -> Option<EdlItem> {
        let (s, e) = (self.out_start().max(a), self.out_end().min(b));
        if e <= s {
            return None;
        }
        let mut it = self.clone();
        it.move_start(s - self.out_start());
        it.move_end(e - it.out_end());
        Some(it)
    }
}

/// The Edit Decision List: contiguous items from output sample 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edl {
    pub mode: Mode,
    /// Output (and dub) sample rate.
    pub rate: u32,
    /// Edit grid in samples (codec frame in same-fps mode; 1 = sample-exact).
    pub frame_samples: u32,
    /// Output channel count (the dub's).
    pub channels: u16,
    /// Crossfade at bridges (Dub→Dub and Silence edges), ms.
    pub bridge_xfade_ms: f32,
    pub items: im::Vector<EdlItem>,
}

impl Edl {
    pub fn new(rate: u32, frame_samples: u32, channels: u16) -> Self {
        Self {
            mode: Mode::SameFps,
            rate,
            frame_samples,
            channels,
            bridge_xfade_ms: 20.0,
            items: im::Vector::new(),
        }
    }

    /// Any Dub item with a speed ≠ 1.
    pub fn has_speed_items(&self) -> bool {
        self.items.iter().any(|i| i.speed().is_some())
    }

    pub fn out_len(&self) -> Samples {
        self.items.last().map_or(0, |i| i.out_end())
    }

    pub fn secs(&self, s: Samples) -> f64 {
        s as f64 / self.rate as f64
    }

    pub fn samples_of_ms(&self, ms: f32) -> Samples {
        (ms as f64 * self.rate as f64 / 1000.0).round() as Samples
    }

    /// The same edit list on another sample grid (every position and
    /// length scaled to `rate`, rounded to whole samples, items kept
    /// contiguous). For hearing a 44.1 kHz fit over 48 kHz previews: the
    /// result is approximate to a sample, never for a render.
    pub fn at_rate(&self, rate: u32) -> Edl {
        if rate == self.rate || self.rate == 0 {
            return self.clone();
        }
        let k = rate as f64 / self.rate as f64;
        let at = |s: Samples| (s as f64 * k).round() as Samples;
        let items = self
            .items
            .iter()
            .map(|it| {
                let (a, b) = (at(it.out_start()), at(it.out_end()));
                let mut x = it.clone();
                match &mut x {
                    EdlItem::Dub {
                        out_start,
                        dub_start,
                        len,
                        ..
                    } => {
                        *dub_start = at(*dub_start);
                        (*out_start, *len) = (a, b - a);
                    }
                    EdlItem::Fill {
                        out_start,
                        ref_start,
                        len,
                        ..
                    }
                    | EdlItem::Mute {
                        out_start,
                        ref_start,
                        len,
                        ..
                    } => {
                        *ref_start = at(*ref_start);
                        (*out_start, *len) = (a, b - a);
                    }
                    EdlItem::Silence { out_start, len } => (*out_start, *len) = (a, b - a),
                }
                x
            })
            .filter(|i| !i.is_empty())
            .collect();
        Edl {
            rate,
            frame_samples: (self.frame_samples as f64 * k).round().max(1.0) as u32,
            items,
            ..self.clone()
        }
    }

    /// Positions between items (start of item `i`, for `i` in 1..len).
    pub fn boundaries(&self) -> Vec<Samples> {
        self.items.iter().skip(1).map(|i| i.out_start()).collect()
    }

    /// Index of the item containing output sample `s`.
    pub fn item_at(&self, s: Samples) -> Option<usize> {
        self.items
            .iter()
            .position(|i| s >= i.out_start() && s < i.out_end())
    }

    /// Checks contiguity from 0, positive lengths, non-negative sources,
    /// and (same-fps) frame alignment of every edge and dub start.
    pub fn validate(&self) -> Result<(), EdlError> {
        let n = self.frame_samples.max(1) as Samples;
        let mut pos = 0;
        for (i, it) in self.items.iter().enumerate() {
            if it.out_start() != pos {
                return Err(EdlError::Invalid(format!(
                    "item {i} starts at {} but the previous one ends at {pos}",
                    it.out_start()
                )));
            }
            if it.len() <= 0 {
                return Err(EdlError::Invalid(format!(
                    "item {i} has length {}",
                    it.len()
                )));
            }
            if self.mode == Mode::SameFps {
                // Edges may sit off the grid (the frames holding them are
                // re-encoded); unit-speed dub keeps its frame phase so its
                // whole frames copy.
                if let EdlItem::Dub {
                    dub_start,
                    speed: None,
                    ..
                } = it
                    && (dub_start - it.out_start()) % n != 0
                {
                    return Err(EdlError::Invalid(format!(
                        "item {i} dub start {dub_start} is off the frame phase of its position {}",
                        it.out_start()
                    )));
                }
            }
            match it {
                EdlItem::Dub { dub_start, .. } if *dub_start < 0 => {
                    return Err(EdlError::Invalid(format!(
                        "item {i} starts before the dub ({dub_start})"
                    )));
                }
                EdlItem::Fill { ref_start, .. } | EdlItem::Mute { ref_start, .. }
                    if *ref_start < 0 =>
                {
                    return Err(EdlError::Invalid(format!(
                        "item {i} starts before the reference ({ref_start})"
                    )));
                }
                _ => {}
            }
            pos = it.out_end();
        }
        Ok(())
    }

    /// Merges neighbouring items that continue each other (same source
    /// mapping, or both silence).
    pub fn normalize(&mut self) {
        let mut out: im::Vector<EdlItem> = im::Vector::new();
        for it in self.items.iter().filter(|i| !i.is_empty()) {
            if let Some(last) = out.back_mut() {
                let merge = match (&*last, it) {
                    (EdlItem::Dub { .. }, EdlItem::Dub { .. }) => {
                        match (last.speed(), it.speed()) {
                            (None, None) => last.dub_offset() == it.dub_offset(),
                            (Some(a), Some(b)) if a == b => last
                                .dub_pos(it.out_start())
                                .zip(it.dub_pos(it.out_start()))
                                .is_some_and(|(x, y)| (x - y).abs() <= 1.0),
                            _ => false,
                        }
                    }
                    (EdlItem::Silence { .. }, EdlItem::Silence { .. }) => true,
                    (EdlItem::Fill { gain: g1, .. }, EdlItem::Fill { gain: g2, .. }) => {
                        last.ref_offset() == it.ref_offset() && g1 == g2 && !g1.is_ramp()
                    }
                    _ => false,
                };
                if merge && last.out_end() == it.out_start() {
                    last.move_end(it.len());
                    continue;
                }
            }
            out.push_back(it.clone());
        }
        self.items = out;
    }

    /// Replaces `[a, b)` (or `[a, end)` with `b = None`) by `new_items`,
    /// clipping items that straddle the edges. The new items must start at
    /// `a`; they may end before `b` only when nothing follows (a shorter
    /// output).
    pub fn replace_range(
        &mut self,
        a: Samples,
        b: Option<Samples>,
        new_items: &[EdlItem],
    ) -> Result<(), EdlError> {
        let b = b.unwrap_or(Samples::MAX);
        let mut out = im::Vector::new();
        for it in &self.items {
            if let Some(c) = it.clipped(Samples::MIN, a) {
                out.push_back(c);
            }
        }
        let mut end = a;
        for it in new_items {
            if it.out_start() != end {
                return Err(EdlError::Invalid(format!(
                    "replacement item at {} does not continue {end}",
                    it.out_start()
                )));
            }
            end = it.out_end();
            out.push_back(it.clone());
        }
        let tail: Vec<EdlItem> = self
            .items
            .iter()
            .filter_map(|it| it.clipped(b, Samples::MAX))
            .collect();
        if !tail.is_empty() && end != b {
            return Err(EdlError::Invalid(format!(
                "replacement ends at {end} but items follow from {b}"
            )));
        }
        out.extend(tail);
        self.items = out;
        self.normalize();
        self.validate()
    }

    /// Human-readable listing.
    pub fn describe(&self) -> String {
        use std::fmt::Write;
        let mut s = String::new();
        for (i, it) in self.items.iter().enumerate() {
            let _ = write!(
                s,
                "#{i:<3} {:<7} out {:>11.6}–{:<11.6} ({:.3} s)",
                it.kind(),
                self.secs(it.out_start()),
                self.secs(it.out_end()),
                self.secs(it.len())
            );
            match it {
                EdlItem::Dub {
                    dub_start,
                    speed: Some(sp),
                    ..
                } if !sp.is_one() => {
                    let _ = write!(
                        s,
                        "  dub {:.6}–{:.6} speed {}",
                        self.secs(*dub_start),
                        it.dub_pos(it.out_end()).unwrap_or(0.0) / self.rate as f64,
                        sp.label()
                    );
                }
                EdlItem::Dub { dub_start, .. } => {
                    let _ = write!(
                        s,
                        "  dub {:.6} (dub = out {:+.3} ms",
                        self.secs(*dub_start),
                        self.secs(it.dub_offset().unwrap_or(0)) * 1000.0
                    );
                    if self.frame_samples > 1 {
                        let _ = write!(
                            s,
                            ", units {}..{}",
                            dub_start / self.frame_samples as i64,
                            (dub_start + it.len()) / self.frame_samples as i64
                        );
                    }
                    s.push(')');
                }
                EdlItem::Fill {
                    ref_start,
                    gain,
                    xfade_in_ms,
                    xfade_out_ms,
                    ..
                }
                | EdlItem::Mute {
                    ref_start,
                    gain,
                    xfade_in_ms,
                    xfade_out_ms,
                    ..
                } => {
                    let _ = write!(
                        s,
                        "  ref {:.6} gain {:?}→{:?} dB xfade {}/{} ms",
                        self.secs(*ref_start),
                        gain.start_db,
                        gain.end_db,
                        xfade_in_ms,
                        xfade_out_ms
                    );
                }
                EdlItem::Silence { .. } => {}
            }
            s.push('\n');
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 44.1 kHz edit list on the 48 kHz grid: the same seconds, items
    /// contiguous, the source offsets scaled.
    #[test]
    fn at_rate_keeps_the_seconds_and_contiguity() {
        let mut e = Edl::new(44_100, 1024, 2);
        e.items.push_back(EdlItem::Dub {
            out_start: 0,
            dub_start: 44_100,
            len: 3 * 44_100 + 7,
            speed: None,
        });
        e.items.push_back(EdlItem::Silence {
            out_start: 3 * 44_100 + 7,
            len: 1000,
        });
        e.items.push_back(EdlItem::Fill {
            out_start: 3 * 44_100 + 1007,
            ref_start: 3 * 44_100 + 1007 + 441,
            len: 44_100,
            gain: Gains::unity(2),
            xfade_in_ms: 10.0,
            xfade_out_ms: 10.0,
        });
        let r = e.at_rate(48_000);
        assert_eq!((r.rate, r.frame_samples, r.items.len()), (48_000, 1115, 3));
        let mut pos = 0;
        for (a, b) in e.items.iter().zip(r.items.iter()) {
            assert_eq!(b.out_start(), pos, "contiguous");
            pos = b.out_end();
            assert!((e.secs(a.out_end()) - r.secs(b.out_end())).abs() < 1.0 / 44_100.0);
        }
        assert_eq!(r.items[0].dub_offset(), Some(48_000));
        assert_eq!(r.items[2].ref_offset(), Some(480));
        assert!(e.at_rate(44_100) == e, "same rate: unchanged");
    }
}
