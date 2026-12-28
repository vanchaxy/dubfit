//! Min/max peak pyramids for waveform drawing.
//!
//! Level `n` holds one `(min, max)` pair per channel for every block of
//! `64·4ⁿ` frames. Levels are added until one block covers the whole file.

use std::io::{Read, Write};
use std::path::Path;

use crate::error::{PcmError, format_err, io_err};
use crate::mmap::PcmFile;

/// Frames per block at level 0.
pub const BASE_BLOCK: u64 = 64;
const MAGIC: &[u8; 8] = b"DFPEAKS1";

#[derive(Debug, Clone, PartialEq)]
pub struct PeakLevel {
    /// Frames per block.
    pub block: u64,
    /// `blocks × channels` entries, block-major: `[min, max]`.
    pub data: Vec<[f32; 2]>,
}

impl PeakLevel {
    pub fn blocks(&self, channels: usize) -> usize {
        self.data.len() / channels.max(1)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PeakPyramid {
    pub channels: u16,
    pub sample_rate: u32,
    pub frames: u64,
    pub levels: Vec<PeakLevel>,
}

impl PeakPyramid {
    /// Builds the pyramid from a mapped file in one pass.
    pub fn build(pcm: &PcmFile) -> Self {
        let ch = pcm.channels();
        let mut b = Builder::new(ch);
        // One pass over the whole file: the pages read are released behind
        // it, so building the peaks of every lane doesn't keep the decoded
        // audio resident.
        let chunk = BASE_BLOCK * 4096;
        pcm.for_each_chunk(chunk, |f0, s| {
            b.push(s);
            pcm.release(f0, chunk);
        });
        b.finish(pcm.channels() as u16, pcm.sample_rate(), pcm.frames())
    }

    /// Builds the pyramid from interleaved samples.
    pub fn from_interleaved(samples: &[f32], channels: u16, sample_rate: u32) -> Self {
        let mut b = Builder::new(channels as usize);
        b.push(samples);
        b.finish(
            channels,
            sample_rate,
            (samples.len() / channels.max(1) as usize) as u64,
        )
    }

    /// The coarsest level whose block is not larger than
    /// `frames_per_pixel` (level 0 when zoomed in further).
    pub fn level_for(&self, frames_per_pixel: f64) -> usize {
        let mut best = 0;
        for (i, l) in self.levels.iter().enumerate() {
            if l.block as f64 <= frames_per_pixel {
                best = i;
            }
        }
        best
    }

    /// `(min, max)` of `channel` over frames `start..end`, using the blocks
    /// of `level` that overlap the range (so it can be up to one block
    /// wider than asked). `None` for an empty range.
    pub fn min_max(&self, level: usize, channel: usize, start: u64, end: u64) -> Option<[f32; 2]> {
        let l = self.levels.get(level)?;
        let ch = self.channels as usize;
        let end = end.min(self.frames);
        if start >= end || channel >= ch {
            return None;
        }
        let b0 = (start / l.block) as usize;
        let b1 = end.div_ceil(l.block) as usize;
        let mut acc = [f32::INFINITY, f32::NEG_INFINITY];
        for b in b0..b1.min(l.blocks(ch)) {
            let [lo, hi] = l.data[b * ch + channel];
            acc[0] = acc[0].min(lo);
            acc[1] = acc[1].max(hi);
        }
        (acc[0] <= acc[1]).then_some(acc)
    }

    /// Writes the pyramid to a small binary file.
    pub fn write(&self, path: &Path) -> Result<(), PcmError> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&self.channels.to_le_bytes());
        out.extend_from_slice(&self.sample_rate.to_le_bytes());
        out.extend_from_slice(&self.frames.to_le_bytes());
        out.extend_from_slice(&(self.levels.len() as u32).to_le_bytes());
        for l in &self.levels {
            out.extend_from_slice(&l.block.to_le_bytes());
            out.extend_from_slice(&(l.data.len() as u64).to_le_bytes());
            for [a, b] in &l.data {
                out.extend_from_slice(&a.to_le_bytes());
                out.extend_from_slice(&b.to_le_bytes());
            }
        }
        let mut f = std::fs::File::create(path).map_err(io_err(path))?;
        f.write_all(&out).map_err(io_err(path))
    }

    pub fn read(path: &Path) -> Result<Self, PcmError> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|mut f| f.read_to_end(&mut bytes))
            .map_err(io_err(path))?;
        let bad = || format_err(path, "corrupt peak file");
        let mut r = Cursor { b: &bytes, pos: 0 };
        if r.take(8).ok_or_else(bad)? != MAGIC {
            return Err(bad());
        }
        let channels = u16::from_le_bytes(r.arr().ok_or_else(bad)?);
        let sample_rate = u32::from_le_bytes(r.arr().ok_or_else(bad)?);
        let frames = u64::from_le_bytes(r.arr().ok_or_else(bad)?);
        let n = u32::from_le_bytes(r.arr().ok_or_else(bad)?);
        let mut levels = Vec::new();
        for _ in 0..n {
            let block = u64::from_le_bytes(r.arr().ok_or_else(bad)?);
            let len = u64::from_le_bytes(r.arr().ok_or_else(bad)?) as usize;
            let raw = r
                .take(len.checked_mul(8).ok_or_else(bad)?)
                .ok_or_else(bad)?;
            let data = raw
                .as_chunks::<8>()
                .0
                .iter()
                .map(|&[a0, a1, a2, a3, b0, b1, b2, b3]| {
                    [
                        f32::from_le_bytes([a0, a1, a2, a3]),
                        f32::from_le_bytes([b0, b1, b2, b3]),
                    ]
                })
                .collect();
            levels.push(PeakLevel { block, data });
        }
        Ok(Self {
            channels,
            sample_rate,
            frames,
            levels,
        })
    }
}

struct Cursor<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.pos..self.pos.checked_add(n)?)?;
        self.pos += n;
        Some(s)
    }
    fn arr<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }
}

/// Streaming level-0 builder.
struct Builder {
    ch: usize,
    level0: Vec<[f32; 2]>,
    cur: Vec<[f32; 2]>,
    in_block: u64,
}

impl Builder {
    fn new(ch: usize) -> Self {
        Self {
            ch,
            level0: Vec::new(),
            cur: vec![[f32::INFINITY, f32::NEG_INFINITY]; ch],
            in_block: 0,
        }
    }

    fn push(&mut self, interleaved: &[f32]) {
        let ch = self.ch.max(1);
        for frame in interleaved.chunks_exact(ch) {
            for (c, &s) in frame.iter().enumerate() {
                let m = &mut self.cur[c];
                m[0] = m[0].min(s);
                m[1] = m[1].max(s);
            }
            self.in_block += 1;
            if self.in_block == BASE_BLOCK {
                self.flush();
            }
        }
    }

    fn flush(&mut self) {
        self.level0.extend_from_slice(&self.cur);
        self.cur.fill([f32::INFINITY, f32::NEG_INFINITY]);
        self.in_block = 0;
    }

    fn finish(mut self, channels: u16, sample_rate: u32, frames: u64) -> PeakPyramid {
        if self.in_block > 0 {
            self.flush();
        }
        let ch = self.ch.max(1);
        let mut levels = vec![PeakLevel {
            block: BASE_BLOCK,
            data: self.level0,
        }];
        while let Some(prev) = levels.last().filter(|l| l.blocks(ch) > 1) {
            let nb = prev.blocks(ch).div_ceil(4);
            let mut data = Vec::with_capacity(nb * ch);
            for b in 0..nb {
                for c in 0..ch {
                    let mut m = [f32::INFINITY, f32::NEG_INFINITY];
                    for sub in b * 4..(b * 4 + 4).min(prev.blocks(ch)) {
                        let [lo, hi] = prev.data[sub * ch + c];
                        m[0] = m[0].min(lo);
                        m[1] = m[1].max(hi);
                    }
                    data.push(m);
                }
            }
            let block = prev.block * 4;
            levels.push(PeakLevel { block, data });
        }
        PeakPyramid {
            channels,
            sample_rate,
            frames,
            levels,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pyramid_matches_brute_force() {
        // 2 channels, 100_003 frames (not a multiple of any block).
        let n = 100_003usize;
        let mut s = Vec::with_capacity(n * 2);
        for i in 0..n {
            s.push(((i as f32) * 0.001).sin() * (i % 977) as f32 / 977.0);
            s.push(-((i as f32) * 0.0007).cos());
        }
        let p = PeakPyramid::from_interleaved(&s, 2, 48_000);
        assert_eq!(p.levels[0].block, 64);
        assert_eq!(p.levels[0].blocks(2), n.div_ceil(64));
        for (i, l) in p.levels.iter().enumerate() {
            assert_eq!(l.block, 64 * 4u64.pow(i as u32));
        }
        assert_eq!(p.levels.last().unwrap().blocks(2), 1);

        let brute = |c: usize, a: usize, b: usize| {
            let v: Vec<f32> = (a..b).map(|f| s[f * 2 + c]).collect();
            [
                v.iter().copied().fold(f32::INFINITY, f32::min),
                v.iter().copied().fold(f32::NEG_INFINITY, f32::max),
            ]
        };
        // Whole file at the top level is exact.
        let top = p.levels.len() - 1;
        for c in 0..2 {
            assert_eq!(p.min_max(top, c, 0, n as u64).unwrap(), brute(c, 0, n));
        }
        // Block-aligned ranges are exact at every level.
        for lvl in 0..p.levels.len() {
            let blk = p.levels[lvl].block as usize;
            let a = blk.min(n);
            let b = (a + 3 * blk).min(n);
            if a < b {
                assert_eq!(
                    p.min_max(lvl, 1, a as u64, b as u64).unwrap(),
                    brute(1, a, b)
                );
            }
        }
        assert_eq!(p.level_for(10.0), 0);
        assert_eq!(p.level_for(256.0), 1);
        assert_eq!(p.level_for(1000.0), 1);

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("p.peaks");
        p.write(&path).unwrap();
        assert_eq!(PeakPyramid::read(&path).unwrap(), p);
    }
}
