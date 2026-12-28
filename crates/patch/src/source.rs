//! Decoded PCM addressed in stream-frame samples.

use pcm::PcmFile;

/// Interleaved PCM of one track (any rate the EDL uses), addressed by
/// stream-frame sample: decoded index = stream sample − `lead`.
pub trait PcmSource: Send + Sync {
    fn channels(&self) -> usize;
    fn rate(&self) -> u32;
    /// Decoded frames available.
    fn frames(&self) -> i64;
    /// Samples the decoder dropped at the head.
    fn lead(&self) -> i64;
    /// Reads decoded frames `[start, start+n)` (decoded index), zero-padded
    /// outside the data, interleaved.
    fn read_decoded(&self, start: i64, n: usize) -> Vec<f32>;

    /// Reads stream-frame samples `[s, s+n)`, interleaved, zero-padded.
    fn read(&self, s: i64, n: usize) -> Vec<f32> {
        self.read_decoded(s - self.lead(), n)
    }
}

/// A memory-mapped cache file plus its decoder lead.
pub struct FilePcm {
    pub file: PcmFile,
    pub lead: i64,
    /// Drop the mapped pages behind every read (long sequential passes:
    /// keeps the RSS bounded).
    pub streaming: bool,
}

impl FilePcm {
    pub fn new(file: PcmFile, lead: i64) -> Self {
        Self {
            file,
            lead,
            streaming: false,
        }
    }

    /// Reads release their pages (see [`PcmFile::release`]).
    pub fn streaming(mut self) -> Self {
        self.streaming = true;
        self
    }
}

impl PcmSource for FilePcm {
    fn channels(&self) -> usize {
        self.file.channels()
    }
    fn rate(&self) -> u32 {
        self.file.sample_rate()
    }
    fn frames(&self) -> i64 {
        self.file.frames() as i64
    }
    fn lead(&self) -> i64 {
        self.lead
    }
    fn read_decoded(&self, start: i64, n: usize) -> Vec<f32> {
        let ch = self.channels();
        let mut out = vec![0f32; n * ch];
        let total = self.frames();
        let a = start.max(0);
        let b = (start + n as i64).min(total);
        if b > a {
            let data = self.file.read_interleaved(a as u64, (b - a) as u64);
            let off = ((a - start) as usize) * ch;
            out[off..off + data.len()].copy_from_slice(&data);
            if self.streaming {
                self.file.release(a as u64, (b - a) as u64);
            }
        }
        out
    }
}

/// In-memory PCM (tests, synthetic signals).
pub struct VecPcm {
    pub channels: usize,
    pub rate: u32,
    pub lead: i64,
    pub data: Vec<f32>,
}

impl PcmSource for VecPcm {
    fn channels(&self) -> usize {
        self.channels
    }
    fn rate(&self) -> u32 {
        self.rate
    }
    fn frames(&self) -> i64 {
        (self.data.len() / self.channels) as i64
    }
    fn lead(&self) -> i64 {
        self.lead
    }
    fn read_decoded(&self, start: i64, n: usize) -> Vec<f32> {
        let ch = self.channels;
        let mut out = vec![0f32; n * ch];
        let a = start.max(0);
        let b = (start + n as i64).min(self.frames());
        if b > a {
            let off = ((a - start) as usize) * ch;
            out[off..off + (b - a) as usize * ch]
                .copy_from_slice(&self.data[a as usize * ch..b as usize * ch]);
        }
        out
    }
}
