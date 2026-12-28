//! Memory-mapped PCM reader for cache files.

use std::fs::File;
use std::path::{Path, PathBuf};

use memmap2::Mmap;

use crate::error::{PcmError, io_err};
use crate::wav::{SampleFormat, WavInfo, parse_header};

/// A mapped WAV/RF64 file.
pub struct PcmFile {
    path: PathBuf,
    map: Mmap,
    info: WavInfo,
}

impl std::fmt::Debug for PcmFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PcmFile")
            .field("path", &self.path)
            .field("info", &self.info)
            .finish()
    }
}

#[allow(unsafe_code, reason = "memory-mapping a cache file; see SAFETY")]
fn map_file(file: &File) -> std::io::Result<Mmap> {
    // SAFETY: the mapping is read-only. Cache files are written once
    // (to a `.partial` name, then renamed) and never modified in place, so
    // no other writer changes the bytes while they are mapped. Truncation by
    // an external process would be a bug outside this program.
    unsafe { Mmap::map(file) }
}

#[cfg(unix)]
#[allow(unsafe_code, reason = "memory-mapping a cache file; see SAFETY")]
fn release_range(map: &Mmap, offset: usize, len: usize) {
    // SAFETY: a read-only, file-backed private mapping of a cache file that
    // is never modified in place: MADV_DONTNEED only drops the resident
    // copies, and any later access re-reads the same bytes from the file,
    // so outstanding slices keep their values.
    let _ = unsafe { map.unchecked_advise_range(memmap2::UncheckedAdvice::DontNeed, offset, len) };
}

/// A read-only memory map of any file (elementary streams for
/// `bitstream::scan`). Derefs to `[u8]`.
pub struct MappedBytes {
    map: Option<Mmap>,
}

impl MappedBytes {
    pub fn open(path: &Path) -> Result<Self, PcmError> {
        let f = File::open(path).map_err(io_err(path))?;
        let len = f.metadata().map_err(io_err(path))?.len();
        // Mapping an empty file fails on some platforms.
        let map = if len == 0 {
            None
        } else {
            Some(map_file(&f).map_err(io_err(path))?)
        };
        Ok(Self { map })
    }
}

impl std::ops::Deref for MappedBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        self.map.as_deref().unwrap_or(&[])
    }
}

impl PcmFile {
    pub fn open(path: &Path) -> Result<Self, PcmError> {
        let f = File::open(path).map_err(io_err(path))?;
        let map = map_file(&f).map_err(io_err(path))?;
        let info = parse_header(&map, path)?;
        Ok(Self {
            path: path.to_owned(),
            map,
            info,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn info(&self) -> &WavInfo {
        &self.info
    }
    pub fn channels(&self) -> usize {
        self.info.channels as usize
    }
    pub fn sample_rate(&self) -> u32 {
        self.info.sample_rate
    }
    /// Sample frames (samples per channel).
    pub fn frames(&self) -> u64 {
        self.info.frames()
    }
    pub fn duration_secs(&self) -> f64 {
        self.frames() as f64 / self.info.sample_rate as f64
    }

    /// Raw data chunk bytes.
    pub fn data(&self) -> &[u8] {
        let o = self.info.data_offset as usize;
        let n = self.frames() as usize * self.info.block_align();
        &self.map[o..o + n]
    }

    /// Zero-copy view of interleaved samples when the file is 32-bit float
    /// with an aligned data chunk (always true for files this crate writes).
    pub fn as_f32(&self) -> Option<&[f32]> {
        if self.info.format != SampleFormat::F32 || cfg!(target_endian = "big") {
            return None;
        }
        bytemuck::try_cast_slice(self.data()).ok()
    }

    /// One sample, converted to f32.
    pub fn sample(&self, frame: u64, channel: usize) -> f32 {
        let fmt = self.info.format;
        let o = frame as usize * self.info.block_align() + channel * fmt.bytes();
        fmt.to_f32(&self.data()[o..])
    }

    /// Interleaved f32 samples of frames `start..start+count` (clamped).
    pub fn read_interleaved(&self, start: u64, count: u64) -> Vec<f32> {
        let end = (start + count).min(self.frames());
        if start >= end {
            return Vec::new();
        }
        let ch = self.channels();
        if let Some(all) = self.as_f32() {
            return all[start as usize * ch..end as usize * ch].to_vec();
        }
        let fmt = self.info.format;
        let bs = fmt.bytes();
        let ba = self.info.block_align();
        let d = &self.data()[start as usize * ba..end as usize * ba];
        d.chunks_exact(bs).map(|b| fmt.to_f32(b)).collect()
    }

    /// Releases the resident pages of frames `start..start+count`: they are
    /// re-read from the file if touched again. Long sequential passes over
    /// multi-GB caches call it behind themselves so the process RSS stays
    /// bounded (a 2 h film's decodes would otherwise all stay mapped). On
    /// Unix the pages are dropped (`madvise`); elsewhere they leave the
    /// process's working set (`tools::memory`).
    pub fn release(&self, start: u64, count: u64) {
        let end = (start + count).min(self.frames());
        if start >= end {
            return;
        }
        let ba = self.info.block_align() as u64;
        let o = self.info.data_offset + start * ba;
        let len = (end - start) * ba;
        // Whole pages inside the range only (never a neighbour's).
        let page = 4096u64;
        let a = o.div_ceil(page) * page;
        let b = ((o + len) / page) * page;
        if b > a {
            #[cfg(unix)]
            release_range(&self.map, a as usize, (b - a) as usize);
            #[cfg(not(unix))]
            tools::memory::release_from_working_set(&self.map[a as usize..b as usize]);
        }
    }

    /// Releases every page holding frames `start..start+count`, the partial
    /// pages at both ends included, widened by `margin` bytes on each side
    /// (the read-ahead around small reads). For a view's span once it is
    /// drawn (a spectrogram): its many small reads each leave the pages at
    /// their edges and the read-ahead resident, which
    /// [`release`](Self::release) (whole inner pages only) never reaches.
    /// A neighbour's page released here is simply read again when touched.
    pub fn release_span(&self, start: u64, count: u64, margin: u64) {
        let end = (start + count).min(self.frames());
        if start >= end {
            return;
        }
        let ba = self.info.block_align() as u64;
        let (a, b) = span_pages(
            self.info.data_offset + start * ba,
            self.info.data_offset + end * ba,
            margin,
            self.map.len() as u64,
        );
        if b > a {
            #[cfg(unix)]
            release_range(&self.map, a as usize, (b - a) as usize);
            #[cfg(not(unix))]
            tools::memory::release_from_working_set(&self.map[a as usize..b as usize]);
        }
    }

    /// Releases every page of the file (see [`release`](Self::release)).
    pub fn release_all(&self) {
        self.release(0, self.frames());
    }

    /// One channel of frames `start..start+count` (clamped).
    pub fn read_channel(&self, channel: usize, start: u64, count: u64) -> Vec<f32> {
        let end = (start + count).min(self.frames());
        (start..end).map(|f| self.sample(f, channel)).collect()
    }

    /// Calls `f(first_frame, interleaved)` for consecutive chunks of up to
    /// `chunk_frames` frames. Zero-copy for aligned f32 files.
    pub fn for_each_chunk(&self, chunk_frames: u64, mut f: impl FnMut(u64, &[f32])) {
        let total = self.frames();
        let ch = self.channels();
        let chunk = chunk_frames.max(1);
        let mut start = 0;
        let all = self.as_f32();
        while start < total {
            let n = chunk.min(total - start);
            match all {
                Some(a) => f(start, &a[start as usize * ch..(start + n) as usize * ch]),
                None => f(start, &self.read_interleaved(start, n)),
            }
            start += n;
        }
    }
}

/// The page-aligned byte range `[a, b)` of a mapping of `len` bytes that
/// covers `[from, to)` widened by `margin` on each side.
fn span_pages(from: u64, to: u64, margin: u64, len: u64) -> (u64, u64) {
    let page = 4096u64;
    let a = (from.saturating_sub(margin) / page) * page;
    let b = (to + margin).div_ceil(page) * page;
    (a.min(len), b.min(len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wav::Rf64Writer;

    /// A span's pages include the partial pages at its ends and the margin,
    /// clamped to the mapping; reads after a release still see the same
    /// samples.
    #[test]
    fn release_span_covers_partial_pages() {
        assert_eq!(span_pages(5000, 9000, 0, 1 << 20), (4096, 12288));
        assert_eq!(span_pages(5000, 9000, 4096, 1 << 20), (0, 16384));
        assert_eq!(span_pages(5000, 9000, 1 << 20, 10_000), (0, 10_000));
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("r.rf64");
        let mut w = Rf64Writer::create(&p, 2, 8000, None).unwrap();
        let s: Vec<f32> = (0..20_000).map(|i| (i as f32 * 0.01).sin()).collect();
        w.write(&s).unwrap();
        w.finish().unwrap();
        let f = PcmFile::open(&p).unwrap();
        let before = f.read_interleaved(4000, 100);
        f.release_span(3000, 2048, 1 << 20);
        f.release_span(9990, 100, 0);
        assert_eq!(f.read_interleaved(4000, 100), before);
    }

    #[test]
    fn mapped_f32_view_and_chunks() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("s.rf64");
        let mut w = Rf64Writer::create(&p, 2, 8000, None).unwrap();
        let s: Vec<f32> = (0..2000).map(|i| (i as f32 * 0.01).sin()).collect();
        w.write(&s).unwrap();
        w.finish().unwrap();
        let f = PcmFile::open(&p).unwrap();
        assert_eq!(f.frames(), 1000);
        assert_eq!(f.as_f32().unwrap(), &s[..]);
        assert_eq!(f.sample(10, 1), s[21]);
        assert_eq!(f.read_channel(0, 998, 10), vec![s[1996], s[1998]]);
        assert_eq!(f.read_interleaved(1, 1), vec![s[2], s[3]]);
        let mut n = 0;
        f.for_each_chunk(300, |start, c| {
            assert_eq!(start, n);
            n += c.len() as u64 / 2;
        });
        assert_eq!(n, 1000);
    }

    #[test]
    fn reads_24bit_int_wav() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("i24.wav");
        let mut b = Vec::new();
        let data: Vec<u8> = [0i32, 4_194_304, -8_388_608]
            .iter()
            .flat_map(|v| v.to_le_bytes()[..3].to_vec())
            .collect();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&((36 + data.len()) as u32).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&48000u32.to_le_bytes());
        b.extend_from_slice(&(48000u32 * 3).to_le_bytes());
        b.extend_from_slice(&3u16.to_le_bytes());
        b.extend_from_slice(&24u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(&data);
        std::fs::write(&p, b).unwrap();
        let f = PcmFile::open(&p).unwrap();
        assert!(f.as_f32().is_none());
        assert_eq!(f.read_interleaved(0, 10), vec![0.0, 0.5, -1.0]);
    }
}
