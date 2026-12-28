//! The intended output signal of an EDL.
//!
//! Every item contributes its content (dub, channel-matched and gained
//! reference, or silence) weighted by equal-power fades centred on its
//! edges: at an edge with crossfade length `x`, the item fades in over
//! `[b − x/2, b + x/2)` with `sin`, its neighbour fades out with `cos`.
//! Content beyond an item's edge continues with the item's own mapping, so
//! the crossfade has real material on both sides. Patch encodes (fills,
//! bridges) and QC both use this model.

use edl::{Edl, EdlItem, Samples};

use crate::channels::ChannelMap;
use crate::error::PatchError;
use crate::source::PcmSource;
use crate::speed::SpeedView;

pub struct OutputModel<'a> {
    pub edl: &'a Edl,
    pub dub: &'a dyn PcmSource,
    pub reference: &'a dyn PcmSource,
    pub map: ChannelMap,
    /// Fade length at each item's (start, end) edge, samples.
    fades: Vec<(Samples, Samples)>,
    /// Pitch-preserving tempo renders of items with a tempo part,
    /// by item index.
    tempo: Vec<Option<TempoSource<'a>>>,
}

/// The `sox tempo` render of a stretch of the dub (speed/tempo split):
/// its sample `m` (at the dub's native rate) is dub native sample
/// `n0 + m/T`, with T = `t.0/t.1` the stretch (out/in duration).
#[derive(Clone, Copy)]
pub struct TempoSource<'a> {
    pub pcm: &'a dyn PcmSource,
    pub n0: i64,
    pub t: (i64, i64),
    /// Measured latency of the render (its samples): content that the
    /// linear map puts at `m` sits at `m + lag`.
    pub lag: i64,
}

/// Crossfade length at the edge between `a` and `b` (ms).
fn edge_ms(edl: &Edl, a: &EdlItem, b: &EdlItem) -> f32 {
    match (a.xfades_ms(), b.xfades_ms()) {
        (Some((_, out)), Some((inn, _))) => out.max(inn),
        (Some((_, out)), None) => out,
        (None, Some((inn, _))) => inn,
        (None, None) => edl.bridge_xfade_ms,
    }
}

/// Fade length (samples) at each item's (start, end) edge: the edge's
/// crossfade, never longer than either neighbour; 0 at the output edges.
pub fn item_fades(edl: &Edl) -> Vec<(Samples, Samples)> {
    let items: Vec<&EdlItem> = edl.items.iter().collect();
    let x = |a: &EdlItem, b: &EdlItem| -> Samples {
        let s = edl.samples_of_ms(edge_ms(edl, a, b));
        s.min(a.len()).min(b.len()).max(0)
    };
    (0..items.len())
        .map(|i| {
            let start = if i > 0 { x(items[i - 1], items[i]) } else { 0 };
            let end = if i + 1 < items.len() {
                x(items[i], items[i + 1])
            } else {
                0
            };
            (start, end)
        })
        .collect()
}

impl<'a> OutputModel<'a> {
    pub fn new(
        edl: &'a Edl,
        dub: &'a dyn PcmSource,
        reference: &'a dyn PcmSource,
    ) -> Result<Self, PatchError> {
        let ch = edl.channels as usize;
        if dub.channels() != ch {
            return Err(PatchError::Channels(format!(
                "dub PCM has {} channels, the EDL {ch}",
                dub.channels()
            )));
        }
        // Speed items and Mode::Variable EDLs read the dub through
        // [`SpeedView`] at its native rate.
        let dub_rate_ok = dub.rate() == edl.rate || edl.mode == edl::Mode::Variable;
        for (what, r) in [("dub", dub.rate()), ("reference", reference.rate())] {
            if r != edl.rate && !(what == "dub" && dub_rate_ok) {
                // TODO(fill-rate): resample the reference for fills when rates
                // differ; until then mismatched rates are refused.
                return Err(PatchError::Unsupported(format!(
                    "{what} PCM is {r} Hz, the EDL {} Hz",
                    edl.rate
                )));
            }
        }
        let map = ChannelMap::new(reference.channels(), ch)?;
        let fades = item_fades(edl);
        Ok(Self {
            edl,
            dub,
            reference,
            map,
            fades,
            tempo: vec![],
        })
    }

    /// Tempo renders for the items with a tempo part (index = item). Items
    /// without one fall back to a plain resample by their whole ratio
    /// (timing right, pitch not), which is enough for gains, placement and
    /// previews.
    pub fn with_tempo(mut self, tempo: Vec<Option<TempoSource<'a>>>) -> Self {
        self.tempo = tempo;
        self
    }

    /// Hard cuts (no crossfade) at these item boundaries: joins a render
    /// left unbridged are plain bitstream splices, not crossfades.
    pub fn with_hard_edges(mut self, edges: &[Samples]) -> Self {
        for i in 1..self.edl.items.len() {
            if edges.contains(&self.edl.items[i].out_start()) {
                self.fades[i].0 = 0;
                self.fades[i - 1].1 = 0;
            }
        }
        self
    }

    pub fn channels(&self) -> usize {
        self.edl.channels as usize
    }

    /// Crossfade length (samples) at the start of item `i`.
    pub fn fade_at_start(&self, i: usize) -> Samples {
        self.fades.get(i).map_or(0, |f| f.0)
    }

    /// Contribution span of item `i`: `[start − x/2, end + x/2)`.
    pub fn span(&self, i: usize) -> (Samples, Samples) {
        let it = &self.edl.items[i];
        let (xs, xe) = self.fades[i];
        (it.out_start() - xs / 2, it.out_end() + (xe - xe / 2))
    }

    /// Content of item `i` at output `[s, s+n)` (unweighted).
    pub fn content(&self, i: usize, s: Samples, n: usize) -> Vec<f32> {
        let ch = self.channels();
        let it = &self.edl.items[i];
        match it {
            EdlItem::Dub { .. } if it.speed().is_none() && self.dub.rate() == self.edl.rate => {
                self.dub.read(s + it.dub_offset().unwrap_or(0), n)
            }
            EdlItem::Dub {
                out_start,
                dub_start,
                len,
                speed: Some(sp),
            } if sp.tempo.is_some() && self.tempo.get(i).is_some_and(|t| t.is_some()) => {
                let t = self.tempo[i].expect("checked");
                let r = self.edl.rate as f64;
                let rn = self.dub.rate() as f64;
                // Native dub position of out_start, then its place in the
                // tempo render, back on the EDL grid.
                let nat0 = *dub_start as f64 * rn / r;
                let q0 = (nat0 - t.n0 as f64) * t.t.0 as f64 / t.t.1 as f64 + t.lag as f64;
                let (sn, sd) = sp.resample_part();
                let view_item = EdlItem::Dub {
                    out_start: *out_start,
                    dub_start: (q0 * r / rn).round() as Samples,
                    len: *len,
                    speed: Some(edl::Speed::new(sn, sd)),
                };
                SpeedView::new(t.pcm, &view_item, self.edl.rate)
                    .and_then(|v| v.read(s, n).ok())
                    .unwrap_or_else(|| vec![0.0; n * ch])
            }
            EdlItem::Dub { .. } => SpeedView::new(self.dub, it, self.edl.rate)
                .and_then(|v| v.read(s, n).ok())
                .unwrap_or_else(|| vec![0.0; n * ch]),
            EdlItem::Fill { gain, .. } | EdlItem::Mute { gain, .. } => {
                let raw = self.reference.read(s + it.ref_offset().unwrap_or(0), n);
                let mut v = self.map.apply(&raw);
                let len = it.len().max(1) as f64;
                for f in 0..n {
                    let frac = (s + f as Samples - it.out_start()) as f64 / len;
                    for (c, x) in v[f * ch..(f + 1) * ch].iter_mut().enumerate() {
                        *x *= gain.linear(c, frac);
                    }
                }
                v
            }
            EdlItem::Silence { .. } => vec![0.0; n * ch],
        }
    }

    /// Weight of item `i` at output sample `p`.
    pub fn weight(&self, i: usize, p: Samples) -> f32 {
        let it = &self.edl.items[i];
        let (xs, xe) = self.fades[i];
        let ramp = |t: f64| (t.clamp(0.0, 1.0) * std::f64::consts::FRAC_PI_2).sin();
        let mut w = 1.0f64;
        let s0 = it.out_start() - xs / 2;
        if xs > 0 && p < s0 + xs {
            w *= ramp((p - s0) as f64 / xs as f64 + 0.5 / xs as f64);
        } else if p < s0 {
            return 0.0;
        }
        let e0 = it.out_end() - xe / 2;
        if xe > 0 && p >= e0 {
            w *= ramp(1.0 - ((p - e0) as f64 + 0.5) / xe as f64);
        } else if p >= it.out_end() {
            return 0.0;
        }
        w as f32
    }

    /// Intended output `[s, s+n)`, interleaved; zero outside the EDL.
    pub fn render(&self, s: Samples, n: usize) -> Vec<f32> {
        let ch = self.channels();
        let mut out = vec![0f32; n * ch];
        let e = s + n as Samples;
        for i in 0..self.edl.items.len() {
            let (a, b) = self.span(i);
            let (a, b) = (a.max(s), b.min(e));
            if b <= a {
                continue;
            }
            let c = self.content(i, a, (b - a) as usize);
            for f in 0..(b - a) as usize {
                let p = a + f as Samples;
                let w = self.weight(i, p);
                if w == 0.0 {
                    continue;
                }
                let o = (p - s) as usize * ch;
                for (y, x) in out[o..o + ch].iter_mut().zip(&c[f * ch..(f + 1) * ch]) {
                    *y += w * x;
                }
            }
        }
        out
    }
}
