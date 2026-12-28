//! A minimal 16-bit PCM mono WAV writer (whisper inputs).

use std::io::Write;
use std::path::Path;

/// Writes `x` (mono, −1..1) as 16-bit PCM at `rate`.
pub fn write_mono_s16(path: &Path, x: &[f32], rate: u32) -> std::io::Result<()> {
    let data_len = (x.len() * 2) as u32;
    let mut w = std::io::BufWriter::new(std::fs::File::create(path)?);
    w.write_all(b"RIFF")?;
    w.write_all(&(36 + data_len).to_le_bytes())?;
    w.write_all(b"WAVEfmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?;
    w.write_all(&rate.to_le_bytes())?;
    w.write_all(&(rate * 2).to_le_bytes())?;
    w.write_all(&2u16.to_le_bytes())?;
    w.write_all(&16u16.to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&data_len.to_le_bytes())?;
    for &v in x {
        let s = (v * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
        w.write_all(&s.to_le_bytes())?;
    }
    w.flush()
}

#[cfg(test)]
mod tests {
    #[test]
    fn header_and_length() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.wav");
        super::write_mono_s16(&p, &[0.0, 0.5, -1.0], 16000).unwrap();
        let b = std::fs::read(&p).unwrap();
        assert_eq!(b.len(), 44 + 6);
        assert_eq!(&b[..4], b"RIFF");
        assert_eq!(i16::from_le_bytes([b[46], b[47]]), 16384);
        assert_eq!(i16::from_le_bytes([b[48], b[49]]), -32767);
    }
}
