//! The piecewise time map `out_t = f(src_t)` of an EDL.
//!
//! Every Dub item maps a stretch of the dub's source time onto the output:
//! `out = out_start + (src − src_start) · scale`, where `scale` is the
//! retime ratio (1 for same-fps). Times are **container** times: the dub
//! file's subtitles are relative to its container zero (dub stream time +
//! `src_delay`), and the output plays at output stream time + `out_delay`
//! (the reference container delay the fitted audio is muxed with).

use edl::{Edl, EdlItem, Mode};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    pub src_start: f64,
    pub src_end: f64,
    pub out_start: f64,
    pub scale: f64,
}

impl Piece {
    pub fn map(&self, t: f64) -> f64 {
        self.out_start + (t - self.src_start) * self.scale
    }
    pub fn out_end(&self) -> f64 {
        self.map(self.src_end)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TimeMap {
    /// Ordered by `src_start`, non-overlapping.
    pub pieces: Vec<Piece>,
}

impl TimeMap {
    /// A constant shift (seconds) everywhere.
    pub fn shift(delta: f64) -> Self {
        Self {
            pieces: vec![Piece {
                src_start: -1e9,
                src_end: 1e9,
                out_start: -1e9 + delta,
                scale: 1.0,
            }],
        }
    }

    /// The map of the EDL's Dub items (Fill/Silence/Mute carry no dub
    /// content, so subtitles there are dropped or clamped).
    pub fn from_edl(edl: &Edl, src_delay_secs: f64, out_delay_secs: f64) -> Self {
        let r = edl.rate as f64;
        let k = match edl.mode {
            Mode::Retime { num, den } => num as f64 / den as f64,
            Mode::SameFps | Mode::Variable => 1.0,
        };
        let mut pieces: Vec<Piece> = Vec::new();
        for it in &edl.items {
            if let EdlItem::Dub {
                out_start,
                dub_start,
                len,
                speed,
            } = it
            {
                // In retime mode `dub_start` is a retimed-dub sample; a
                // speed item spans `len · den/num` dub samples.
                let (scale, dub_len) = match speed {
                    Some(s) if !s.is_one() => (s.value(), *len as f64 * s.dub_per_out()),
                    _ => (k, *len as f64),
                };
                let p = Piece {
                    src_start: *dub_start as f64 / r / k + src_delay_secs,
                    src_end: (*dub_start as f64 + dub_len) / r / k + src_delay_secs,
                    out_start: *out_start as f64 / r + out_delay_secs,
                    scale,
                };
                if let Some(last) = pieces.last_mut()
                    && (last.src_end - p.src_start).abs() < 1e-9
                    && (last.out_end() - p.out_start).abs() < 1e-9
                {
                    last.src_end = p.src_end;
                    continue;
                }
                pieces.push(p);
            }
        }
        pieces.sort_by(|a, b| a.src_start.total_cmp(&b.src_start));
        Self { pieces }
    }

    /// `Some(delta)` when the whole map is one same-speed piece: then
    /// `mkvmerge --sync TID:delta_ms` does the job losslessly.
    pub fn constant_shift(&self) -> Option<f64> {
        match self.pieces.as_slice() {
            [p] if (p.scale - 1.0).abs() < 1e-12 => Some(p.out_start - p.src_start),
            _ => None,
        }
    }

    /// Maps an instant; None inside a cut.
    pub fn map_point(&self, t: f64) -> Option<f64> {
        self.pieces
            .iter()
            .find(|p| t >= p.src_start && t < p.src_end)
            .map(|p| p.map(t))
    }

    /// The piece with the largest overlap with `[a, b)` (ties: the first).
    pub fn best_piece(&self, a: f64, b: f64) -> Option<&Piece> {
        let mut best: Option<(&Piece, f64)> = None;
        for p in &self.pieces {
            let ov = b.min(p.src_end) - a.max(p.src_start);
            let ov = if b <= a {
                // Zero-length span: containment.
                if a >= p.src_start && a < p.src_end {
                    0.0
                } else {
                    -1.0
                }
            } else {
                ov
            };
            if ov >= 0.0 && (ov > 0.0 || b <= a) && best.is_none_or(|(_, o)| ov > o) {
                best = Some((p, ov));
            }
        }
        best.map(|(p, _)| p)
    }

    /// Maps a span, clamped to the piece holding most of it. None when it
    /// lies entirely inside a cut. The bool is true when it was clamped.
    /// A span crossing pieces that join without a gap on both sides (a
    /// speed change, a section shift of 0) is mapped whole, not clamped.
    pub fn map_span(&self, a: f64, b: f64) -> Option<(f64, f64, bool)> {
        if b > a
            && let Some(i) = self
                .pieces
                .iter()
                .position(|p| a >= p.src_start && a < p.src_end)
            && let Some(j) = self
                .pieces
                .iter()
                .position(|p| b > p.src_start && b <= p.src_end)
            && j > i
            && self.pieces[i..=j].windows(2).all(|w| joined(&w[0], &w[1]))
        {
            return Some((self.pieces[i].map(a), self.pieces[j].map(b), false));
        }
        let p = self.best_piece(a, b)?;
        let (ca, cb) = (a.max(p.src_start), b.min(p.src_end));
        Some((p.map(ca), p.map(cb), ca != a || cb != b))
    }

    /// How a span fares: [`SpanFate::Whole`], clamped at a cut (part of it
    /// lies where the map has no piece: removed material), clamped at a
    /// jump (pieces join in source time but not in output time), or
    /// dropped.
    pub fn span_fate(&self, a: f64, b: f64) -> SpanFate {
        match self.map_span(a, b) {
            None => SpanFate::Dropped,
            Some((_, _, false)) => SpanFate::Whole,
            Some(_) => {
                // Covered by pieces end to end in source time: a jump.
                let mut t = a;
                let mut ps: Vec<&Piece> = self.pieces.iter().collect();
                ps.sort_by(|x, y| x.src_start.total_cmp(&y.src_start));
                for p in ps {
                    if p.src_end <= t {
                        continue;
                    }
                    if p.src_start > t + 1e-6 {
                        break;
                    }
                    t = p.src_end;
                    if t >= b {
                        break;
                    }
                }
                if t >= b {
                    SpanFate::Jump
                } else {
                    SpanFate::Cut
                }
            }
        }
    }

    /// This map followed by `next`, a map of this map's output time (hand
    /// edits on top of a sync). Pieces of `self` are split where `next`'s
    /// pieces begin and end; output time `next` leaves out is dropped.
    pub fn then(&self, next: &TimeMap) -> TimeMap {
        let mut out: Vec<Piece> = Vec::new();
        for p in &self.pieces {
            if p.scale <= 0.0 {
                continue;
            }
            let (o0, o1) = (p.out_start, p.out_end());
            for q in &next.pieces {
                let (a, b) = (o0.max(q.src_start), o1.min(q.src_end));
                if b <= a {
                    continue;
                }
                out.push(Piece {
                    src_start: p.src_start + (a - p.out_start) / p.scale,
                    src_end: p.src_start + (b - p.out_start) / p.scale,
                    out_start: q.map(a),
                    scale: p.scale * q.scale,
                });
            }
        }
        out.sort_by(|a, b| a.src_start.total_cmp(&b.src_start));
        let mut merged: Vec<Piece> = Vec::new();
        for p in out {
            if let Some(l) = merged.last_mut()
                && (l.scale - p.scale).abs() < 1e-12
                && joined(l, &p)
            {
                l.src_end = p.src_end;
                continue;
            }
            merged.push(p);
        }
        TimeMap { pieces: merged }
    }

    /// A hand edit of output time: inside `[from, to)` (`None` = open)
    /// `t → offset + t·scale`, or nothing (`drop`); identity elsewhere.
    pub fn range_edit(
        from: Option<f64>,
        to: Option<f64>,
        offset: f64,
        scale: f64,
        drop: bool,
    ) -> TimeMap {
        const FAR: f64 = 1e9;
        let (a, b) = (from.unwrap_or(-FAR), to.unwrap_or(FAR));
        let mut pieces = Vec::new();
        if a > -FAR {
            pieces.push(Piece {
                src_start: -FAR,
                src_end: a,
                out_start: -FAR,
                scale: 1.0,
            });
        }
        if !drop && b > a {
            pieces.push(Piece {
                src_start: a,
                src_end: b,
                out_start: offset + a * scale,
                scale,
            });
        }
        if b < FAR {
            pieces.push(Piece {
                src_start: b,
                src_end: FAR,
                out_start: b,
                scale: 1.0,
            });
        }
        TimeMap { pieces }
    }
}

/// What a map does to a cue span ([`TimeMap::span_fate`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpanFate {
    Whole,
    /// Part of it lies in removed material (a cut): the cue is shortened.
    Cut,
    /// It straddles a jump between pieces: shortened to the larger part.
    Jump,
    Dropped,
}

/// `b` starts where `a` ends, in source and output time (within 1 µs).
fn joined(a: &Piece, b: &Piece) -> bool {
    (a.src_end - b.src_start).abs() < 1e-6 && (a.out_end() - b.out_start).abs() < 1e-6
}

#[cfg(test)]
mod tests {
    use super::*;
    use edl::Gains;

    #[test]
    fn from_edl_with_cut_and_fill() {
        let mut e = Edl::new(48000, 1024, 2);
        e.items.push_back(EdlItem::Fill {
            out_start: 0,
            ref_start: 0,
            len: 48000,
            gain: Gains::unity(2),
            xfade_in_ms: 0.0,
            xfade_out_ms: 30.0,
        });
        // out 1..11 s ← dub 0..10 s; out 11..21 s ← dub 20..30 s (cut 10..20).
        e.items.push_back(EdlItem::Dub {
            out_start: 48000,
            dub_start: 0,
            len: 480000,
            speed: None,
        });
        e.items.push_back(EdlItem::Dub {
            out_start: 528000,
            dub_start: 960000,
            len: 480000,
            speed: None,
        });
        let m = TimeMap::from_edl(&e, 0.0, 0.02);
        assert_eq!(m.pieces.len(), 2);
        assert!((m.map_point(5.0).unwrap() - 6.02).abs() < 1e-9);
        assert!(m.map_point(15.0).is_none());
        assert!((m.map_point(25.0).unwrap() - 16.02).abs() < 1e-9);
        assert!(m.constant_shift().is_none());
        // Straddling the cut: clamped to the larger part.
        let (a, b, c) = m.map_span(9.0, 12.0).unwrap();
        assert!(c && (a - 10.02).abs() < 1e-9 && (b - 11.02).abs() < 1e-9);
        assert!(m.map_span(12.0, 14.0).is_none());
    }

    #[test]
    fn retime_scales() {
        let mut e = Edl::new(48000, 1, 2);
        e.mode = Mode::Retime {
            num: 25025,
            den: 24000,
        };
        e.items.push_back(EdlItem::Dub {
            out_start: 0,
            dub_start: 0,
            len: 48000 * 100,
            speed: None,
        });
        let m = TimeMap::from_edl(&e, 0.0, 0.0);
        let k = 25025.0 / 24000.0;
        assert!((m.map_point(10.0).unwrap() - 10.0 * k).abs() < 1e-9);
        assert!(m.constant_shift().is_none());
    }

    #[test]
    fn edits_compose_on_a_map() {
        // Base: +2 s everywhere. Edit 1: +0.5 s for output 10..20 s.
        let base = TimeMap::shift(2.0);
        let m = base.then(&TimeMap::range_edit(
            Some(10.0),
            Some(20.0),
            0.5,
            1.0,
            false,
        ));
        assert_eq!(m.pieces.len(), 3);
        assert!((m.map_point(5.0).unwrap() - 7.0).abs() < 1e-9);
        assert!((m.map_point(10.0).unwrap() - 12.5).abs() < 1e-9);
        assert!((m.map_point(20.0).unwrap() - 22.0).abs() < 1e-9);
        // Shift all: still one constant piece (mkvmerge --sync).
        let all = base.then(&TimeMap::range_edit(None, None, -0.25, 1.0, false));
        assert!((all.constant_shift().unwrap() - 1.75).abs() < 1e-9);
        // Two-point: 100 → 101, 1000 → 1002 on top of identity.
        let k = (1002.0 - 101.0) / (1000.0 - 100.0);
        let lin = TimeMap::shift(0.0).then(&TimeMap::range_edit(
            None,
            None,
            101.0 - 100.0 * k,
            k,
            false,
        ));
        assert!((lin.map_point(100.0).unwrap() - 101.0).abs() < 1e-6);
        assert!((lin.map_point(1000.0).unwrap() - 1002.0).abs() < 1e-6);
        // Drop: a hole in output time drops the cue inside it.
        let d = base.then(&TimeMap::range_edit(Some(30.0), Some(32.0), 0.0, 1.0, true));
        assert!(d.map_span(28.5, 29.5).is_none());
        assert_eq!(d.span_fate(28.5, 29.5), SpanFate::Dropped);
        assert_eq!(d.span_fate(10.0, 11.0), SpanFate::Whole);
    }

    #[test]
    fn spans_across_joined_pieces_are_not_clamped() {
        // A speed change at 10 s: pieces join in source and output time.
        let m = TimeMap {
            pieces: vec![
                Piece {
                    src_start: 0.0,
                    src_end: 10.0,
                    out_start: 0.0,
                    scale: 1.0,
                },
                Piece {
                    src_start: 10.0,
                    src_end: 20.0,
                    out_start: 10.0,
                    scale: 1.1,
                },
                // A cut of the source 20..30 s.
                Piece {
                    src_start: 30.0,
                    src_end: 40.0,
                    out_start: 21.0,
                    scale: 1.0,
                },
            ],
        };
        let (a, b, c) = m.map_span(9.0, 11.0).unwrap();
        assert!(!c && (a - 9.0).abs() < 1e-9 && (b - 11.1).abs() < 1e-9);
        assert_eq!(m.span_fate(9.0, 11.0), SpanFate::Whole);
        assert_eq!(m.span_fate(18.0, 21.0), SpanFate::Cut);
        assert_eq!(m.span_fate(22.0, 24.0), SpanFate::Dropped);
        // A jump: pieces join in source time but not in output time.
        let j = TimeMap::shift(0.0).then(&TimeMap::range_edit(Some(10.0), None, 0.5, 1.0, false));
        assert_eq!(j.span_fate(9.0, 11.0), SpanFate::Jump);
    }
}
