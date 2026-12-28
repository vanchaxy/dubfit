//! Small float WAV writer for encoder inputs (patches, silence,
//! calibration signals). Plain RIFF: inputs here are seconds long.

use std::io::Write;
use std::path::Path;

use crate::error::{EncodeError, io_err};

/// Default WAVE_FORMAT_EXTENSIBLE channel masks (ffmpeg/Dolby order).
fn channel_mask(channels: u16) -> u32 {
    match channels {
        1 => 0x4,
        2 => 0x3,
        3 => 0x7,
        4 => 0x33,
        5 => 0x37,
        6 => 0x60F, // L R C LFE Ls Rs (side)
        8 => 0x63F,
        _ => 0,
    }
}

/// Writes interleaved f32 samples as a 32-bit float WAV.
pub fn write_f32(
    path: &Path,
    rate: u32,
    channels: u16,
    samples: &[f32],
) -> Result<(), EncodeError> {
    let data_len = (samples.len() * 4) as u32;
    let ext = channels > 2;
    let fmt_len: u32 = if ext { 40 } else { 16 };
    let mut h = Vec::with_capacity(80);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(4 + 8 + fmt_len + 8 + data_len).to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&fmt_len.to_le_bytes());
    h.extend_from_slice(&(if ext { 0xFFFEu16 } else { 3u16 }).to_le_bytes());
    h.extend_from_slice(&channels.to_le_bytes());
    h.extend_from_slice(&rate.to_le_bytes());
    h.extend_from_slice(&(rate * channels as u32 * 4).to_le_bytes());
    h.extend_from_slice(&(channels * 4).to_le_bytes());
    h.extend_from_slice(&32u16.to_le_bytes());
    if ext {
        h.extend_from_slice(&22u16.to_le_bytes());
        h.extend_from_slice(&32u16.to_le_bytes());
        h.extend_from_slice(&channel_mask(channels).to_le_bytes());
        // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        h.extend_from_slice(&[
            0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38,
            0x9B, 0x71,
        ]);
    }
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data_len.to_le_bytes());
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).map_err(io_err(path))?);
    f.write_all(&h).map_err(io_err(path))?;
    for s in samples {
        f.write_all(&s.to_le_bytes()).map_err(io_err(path))?;
    }
    f.flush().map_err(io_err(path))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_through_pcm_reader() {
        let dir = tempfile::tempdir().unwrap();
        for ch in [2u16, 6] {
            let p = dir.path().join(format!("x{ch}.wav"));
            let x: Vec<f32> = (0..ch as usize * 100).map(|i| i as f32 / 1000.0).collect();
            write_f32(&p, 48_000, ch, &x).unwrap();
            let f = pcm::PcmFile::open(&p).unwrap();
            assert_eq!(f.channels(), ch as usize);
            assert_eq!(f.frames(), 100);
            assert_eq!(f.read_interleaved(0, 100), x);
        }
    }
}
