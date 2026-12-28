//! MSB-first bit reader and writer over byte slices.

/// Error returned when a read runs past the end of the buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutOfBits;

/// MSB-first bit reader. All header syntaxes handled by this crate
/// (A/52, ETSI TS 102 114, ISO 14496-3 ADTS) are big-endian, MSB first.
#[derive(Debug, Clone)]
pub struct BitReader<'a> {
    data: &'a [u8],
    pos: usize, // in bits
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// Current position in bits from the start of the buffer.
    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn bits_left(&self) -> usize {
        (self.data.len() * 8).saturating_sub(self.pos)
    }

    /// Reads `n` bits (0..=32) as an unsigned value.
    pub fn read(&mut self, n: u32) -> Result<u32, OutOfBits> {
        debug_assert!(n <= 32);
        if n == 0 {
            return Ok(0);
        }
        if self.bits_left() < n as usize {
            return Err(OutOfBits);
        }
        let mut v: u64 = 0;
        let mut remaining = n;
        while remaining > 0 {
            let byte = self.data[self.pos / 8];
            let bit_in_byte = (self.pos % 8) as u32;
            let avail = 8 - bit_in_byte;
            let take = avail.min(remaining);
            let shifted = (byte as u32 >> (avail - take)) & ((1u32 << take) - 1);
            v = (v << take) | shifted as u64;
            remaining -= take;
            self.pos += take as usize;
        }
        Ok(v as u32)
    }

    pub fn read_bool(&mut self) -> Result<bool, OutOfBits> {
        Ok(self.read(1)? == 1)
    }

    /// Reads `n` bits if `flag` is set.
    pub fn read_if(&mut self, flag: bool, n: u32) -> Result<Option<u32>, OutOfBits> {
        if flag {
            Ok(Some(self.read(n)?))
        } else {
            Ok(None)
        }
    }

    /// Reads a 1-bit "exists" flag and, if set, an `n`-bit value.
    pub fn read_opt(&mut self, n: u32) -> Result<Option<u32>, OutOfBits> {
        let flag = self.read_bool()?;
        self.read_if(flag, n)
    }

    pub fn skip(&mut self, n: usize) -> Result<(), OutOfBits> {
        if self.bits_left() < n {
            return Err(OutOfBits);
        }
        self.pos += n;
        Ok(())
    }
}

/// MSB-first bit writer (used to build synthetic test frames and to rewrite
/// header fields).
#[derive(Debug, Default, Clone)]
pub struct BitWriter {
    data: Vec<u8>,
    bits: usize,
}

impl BitWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends the low `n` bits of `value`, MSB first.
    pub fn put(&mut self, n: u32, value: u32) {
        for i in (0..n).rev() {
            let bit = (value >> i) & 1;
            if self.bits.is_multiple_of(8) {
                self.data.push(0);
            }
            if bit == 1 {
                let last = self.data.len() - 1;
                self.data[last] |= 0x80 >> (self.bits % 8);
            }
            self.bits += 1;
        }
    }

    pub fn bit_len(&self) -> usize {
        self.bits
    }

    /// Pads with zero bits up to a byte boundary and returns the bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.data
    }
}

/// Overwrites `n` bits at bit position `pos` of `data` with `value`.
pub fn write_bits_at(data: &mut [u8], pos: usize, n: u32, value: u32) {
    for i in 0..n as usize {
        let bit = (value >> (n as usize - 1 - i)) & 1;
        let p = pos + i;
        let mask = 0x80u8 >> (p % 8);
        if bit == 1 {
            data[p / 8] |= mask;
        } else {
            data[p / 8] &= !mask;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_write_roundtrip() {
        let mut w = BitWriter::new();
        w.put(16, 0x0B77);
        w.put(3, 5);
        w.put(11, 0x5AB);
        w.put(1, 1);
        w.put(32, 0xDEAD_BEEF);
        let bytes = w.into_bytes();
        let mut r = BitReader::new(&bytes);
        assert_eq!(r.read(16).unwrap(), 0x0B77);
        assert_eq!(r.read(3).unwrap(), 5);
        assert_eq!(r.read(11).unwrap(), 0x5AB);
        assert!(r.read_bool().unwrap());
        assert_eq!(r.read(32).unwrap(), 0xDEAD_BEEF);
        assert!(r.read(8).is_err());
    }

    #[test]
    fn write_at() {
        let mut d = [0u8; 3];
        write_bits_at(&mut d, 5, 6, 0b111111);
        assert_eq!(d, [0b0000_0111, 0b1110_0000, 0]);
        write_bits_at(&mut d, 6, 2, 0);
        assert_eq!(d, [0b0000_0100, 0b1110_0000, 0]);
    }
}
