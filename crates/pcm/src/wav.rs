//! WAV / RF64 / BW64 header parsing and an RF64 float writer.
//!
//! The cache stores PCM as RF64 with 32-bit float samples. The writer always
//! emits a 4-byte-aligned data chunk, so a mapped file can be viewed as
//! `&[f32]` directly. Files written by ffmpeg or eac3to are read too (16/24/
//! 32-bit integer or 32/64-bit float, plain or WAVE_FORMAT_EXTENSIBLE).

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{PcmError, format_err, io_err};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SampleFormat {
    I16,
    I24,
    I32,
    F32,
    F64,
}

impl SampleFormat {
    pub fn bytes(self) -> usize {
        match self {
            SampleFormat::I16 => 2,
            SampleFormat::I24 => 3,
            SampleFormat::I32 | SampleFormat::F32 => 4,
            SampleFormat::F64 => 8,
        }
    }

    /// Converts one little-endian sample to f32 (integers scaled to ±1.0).
    #[inline]
    pub fn to_f32(self, b: &[u8]) -> f32 {
        match self {
            SampleFormat::I16 => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
            SampleFormat::I24 => {
                let v = i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8;
                v as f32 / 8_388_608.0
            }
            SampleFormat::I32 => {
                i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0
            }
            SampleFormat::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            SampleFormat::F64 => {
                f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as f32
            }
        }
    }
}

/// Parsed header of a WAV-family file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WavInfo {
    pub channels: u16,
    pub sample_rate: u32,
    pub format: SampleFormat,
    /// WAVE_FORMAT_EXTENSIBLE channel mask, if present.
    pub channel_mask: Option<u32>,
    pub data_offset: u64,
    /// Data chunk length in bytes (clamped to the file).
    pub data_len: u64,
}

impl WavInfo {
    pub fn block_align(&self) -> usize {
        self.channels as usize * self.format.bytes()
    }
    pub fn frames(&self) -> u64 {
        match self.block_align() {
            0 => 0,
            b => self.data_len / b as u64,
        }
    }
}

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(*b[o..].first_chunk().expect("caller checked the length"))
}
fn u64le(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(*b[o..].first_chunk().expect("caller checked the length"))
}

/// Parses the header of a WAV / RF64 / BW64 file. `bytes` is the whole file
/// (or a mapped view of it); `path` is only used in errors.
pub fn parse_header(bytes: &[u8], path: &Path) -> Result<WavInfo, PcmError> {
    let bad = |m: &str| format_err(path, m.to_string());
    if bytes.len() < 12 || &bytes[8..12] != b"WAVE" {
        return Err(bad("not a WAV/RF64 file"));
    }
    let is64 = match &bytes[0..4] {
        b"RIFF" => false,
        b"RF64" | b"BW64" => true,
        _ => return Err(bad("not a WAV/RF64 file")),
    };
    let mut pos = 12usize;
    let mut ds64_data: Option<u64> = None;
    let mut fmt: Option<(u16, u16, u32, u16, Option<u32>)> = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size32 = u32le(bytes, pos + 4);
        let body = pos + 8;
        match id {
            b"ds64" if body + 16 <= bytes.len() => {
                ds64_data = Some(u64le(bytes, body + 8));
            }
            b"fmt " if body + 16 <= bytes.len() => {
                let mut tag = u16le(bytes, body);
                let ch = u16le(bytes, body + 2);
                let sr = u32le(bytes, body + 4);
                let bits = u16le(bytes, body + 14);
                let mut mask = None;
                if tag == WAVE_FORMAT_EXTENSIBLE && size32 >= 40 && body + 40 <= bytes.len() {
                    mask = Some(u32le(bytes, body + 20));
                    tag = u16le(bytes, body + 24);
                }
                fmt = Some((tag, ch, sr, bits, mask));
            }
            b"data" => {
                let (tag, ch, sr, bits, mask) = fmt.ok_or_else(|| bad("data before fmt chunk"))?;
                let format = match (tag, bits) {
                    (WAVE_FORMAT_PCM, 16) => SampleFormat::I16,
                    (WAVE_FORMAT_PCM, 24) => SampleFormat::I24,
                    (WAVE_FORMAT_PCM, 32) => SampleFormat::I32,
                    (WAVE_FORMAT_IEEE_FLOAT, 32) => SampleFormat::F32,
                    (WAVE_FORMAT_IEEE_FLOAT, 64) => SampleFormat::F64,
                    _ => {
                        return Err(bad(&format!(
                            "unsupported sample format tag {tag} / {bits} bits"
                        )));
                    }
                };
                if ch == 0 || sr == 0 {
                    return Err(bad("zero channels or sample rate"));
                }
                let avail = (bytes.len() - body) as u64;
                let declared = if is64 && size32 == u32::MAX {
                    ds64_data.unwrap_or(avail)
                } else if size32 == u32::MAX || size32 == 0 {
                    // Streamed / unfinished header: the data runs to the end.
                    avail
                } else {
                    size32 as u64
                };
                return Ok(WavInfo {
                    channels: ch,
                    sample_rate: sr,
                    format,
                    channel_mask: mask,
                    data_offset: body as u64,
                    data_len: declared.min(avail),
                });
            }
            _ => {}
        }
        pos = body + size32 as usize + (size32 as usize & 1);
    }
    Err(bad("no data chunk"))
}

/// Streams interleaved f32 samples into an RF64 file.
pub struct Rf64Writer {
    path: PathBuf,
    out: BufWriter<File>,
    channels: u16,
    data_bytes: u64,
    header_len: u64,
}

impl Rf64Writer {
    pub fn create(
        path: &Path,
        channels: u16,
        sample_rate: u32,
        channel_mask: Option<u32>,
    ) -> Result<Self, PcmError> {
        let f = File::create(path).map_err(io_err(path))?;
        let mut w = Rf64Writer {
            path: path.to_owned(),
            out: BufWriter::with_capacity(1 << 20, f),
            channels,
            data_bytes: 0,
            header_len: 0,
        };
        let hdr = header_bytes(channels, sample_rate, channel_mask, 0);
        w.header_len = hdr.len() as u64;
        w.out.write_all(&hdr).map_err(io_err(path))?;
        Ok(w)
    }

    /// Appends interleaved samples (`len` must be a multiple of channels).
    pub fn write(&mut self, samples: &[f32]) -> Result<(), PcmError> {
        debug_assert_eq!(samples.len() % self.channels as usize, 0);
        let bytes: &[u8] = bytemuck::cast_slice(samples);
        if cfg!(target_endian = "little") {
            self.out.write_all(bytes).map_err(io_err(&self.path))?;
        } else {
            for s in samples {
                self.out
                    .write_all(&s.to_le_bytes())
                    .map_err(io_err(&self.path))?;
            }
        }
        self.data_bytes += bytes.len() as u64;
        Ok(())
    }

    /// Patches the sizes into the header and flushes.
    pub fn finish(mut self) -> Result<PathBuf, PcmError> {
        let p = self.path.clone();
        self.out.flush().map_err(io_err(&p))?;
        let mut f = self.out.into_inner().map_err(|e| PcmError::Io {
            path: p.clone(),
            source: e.into_error(),
        })?;
        let block = self.channels as u64 * 4;
        let riff = self.header_len - 8 + self.data_bytes;
        let mut ds64 = Vec::with_capacity(24);
        ds64.extend_from_slice(&riff.to_le_bytes());
        ds64.extend_from_slice(&self.data_bytes.to_le_bytes());
        ds64.extend_from_slice(&(self.data_bytes / block).to_le_bytes());
        f.seek(SeekFrom::Start(20)).map_err(io_err(&p))?;
        f.write_all(&ds64).map_err(io_err(&p))?;
        f.flush().map_err(io_err(&p))?;
        Ok(p)
    }
}

/// RF64 header for f32 data: RF64 + ds64 + fmt (+extensible above 2
/// channels or with a mask) + data. Its length is a multiple of 4.
fn header_bytes(channels: u16, sample_rate: u32, mask: Option<u32>, data_len: u64) -> Vec<u8> {
    let extensible = channels > 2 || mask.is_some();
    let block = channels as u32 * 4;
    let mut h = Vec::with_capacity(104);
    h.extend_from_slice(b"RF64");
    h.extend_from_slice(&u32::MAX.to_le_bytes());
    h.extend_from_slice(b"WAVE");
    h.extend_from_slice(b"ds64");
    h.extend_from_slice(&28u32.to_le_bytes());
    h.extend_from_slice(&0u64.to_le_bytes()); // riff size (patched)
    h.extend_from_slice(&data_len.to_le_bytes()); // data size (patched)
    h.extend_from_slice(&0u64.to_le_bytes()); // sample count (patched)
    h.extend_from_slice(&0u32.to_le_bytes()); // table length
    h.extend_from_slice(b"fmt ");
    h.extend_from_slice(&(if extensible { 40u32 } else { 16 }).to_le_bytes());
    h.extend_from_slice(
        &(if extensible {
            WAVE_FORMAT_EXTENSIBLE
        } else {
            WAVE_FORMAT_IEEE_FLOAT
        })
        .to_le_bytes(),
    );
    h.extend_from_slice(&channels.to_le_bytes());
    h.extend_from_slice(&sample_rate.to_le_bytes());
    h.extend_from_slice(&(sample_rate * block).to_le_bytes());
    h.extend_from_slice(&(block as u16).to_le_bytes());
    h.extend_from_slice(&32u16.to_le_bytes());
    if extensible {
        h.extend_from_slice(&22u16.to_le_bytes());
        h.extend_from_slice(&32u16.to_le_bytes()); // valid bits
        h.extend_from_slice(&mask.unwrap_or(0).to_le_bytes());
        // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        h.extend_from_slice(&[
            0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38,
            0x9B, 0x71,
        ]);
    }
    h.extend_from_slice(b"data");
    h.extend_from_slice(&u32::MAX.to_le_bytes());
    debug_assert_eq!(h.len() % 4, 0);
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_round_trip_mono_and_51() {
        let tmp = tempfile::tempdir().unwrap();
        for (ch, mask) in [(1u16, None), (6, Some(0x60F))] {
            let p = tmp.path().join(format!("t{ch}.rf64"));
            let mut w = Rf64Writer::create(&p, ch, 48_000, mask).unwrap();
            let s: Vec<f32> = (0..ch as usize * 100).map(|i| i as f32 / 1000.0).collect();
            w.write(&s).unwrap();
            w.finish().unwrap();
            let bytes = std::fs::read(&p).unwrap();
            let info = parse_header(&bytes, &p).unwrap();
            assert_eq!(info.channels, ch);
            assert_eq!(info.format, SampleFormat::F32);
            assert_eq!(info.frames(), 100);
            assert_eq!(info.channel_mask, mask);
            assert_eq!(info.data_offset % 4, 0);
            let off = info.data_offset as usize;
            assert_eq!(SampleFormat::F32.to_f32(&bytes[off + 4..]), s[1]);
        }
    }

    #[test]
    fn int_conversions() {
        assert_eq!(SampleFormat::I16.to_f32(&(-32768i16).to_le_bytes()), -1.0);
        let v: i32 = -8_388_608;
        assert_eq!(SampleFormat::I24.to_f32(&v.to_le_bytes()[..3]), -1.0);
        let v: i32 = 4_194_304;
        assert_eq!(SampleFormat::I24.to_f32(&v.to_le_bytes()[..3]), 0.5);
    }

    #[test]
    fn rejects_garbage() {
        let p = Path::new("x");
        assert!(parse_header(b"hello world, not a wav", p).is_err());
    }
}
