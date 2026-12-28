//! CRC-16 routines.
//!
//! * AC3 / E-AC3 (ATSC A/52 §5.4.1.4, §7.10, Annex E): generator
//!   x^16 + x^15 + x^2 + 1 (0x8005), initial value 0, MSB first, no final XOR.
//!   A block that ends with (or, for `crc1`, starts with) its own CRC word
//!   has a remainder of zero.
//! * DTS-HD extension substream header (ETSI TS 102 114 §7.5): CRC-16-CCITT
//!   (0x1021), initial value 0xFFFF, over the header after `SYNCEXTSSH` and
//!   `UserDefinedBits`, including the trailing `nCRC16ExtSSHeader`, which
//!   yields zero.

const POLY_ANSI: u16 = 0x8005;
const POLY_CCITT: u16 = 0x1021;

const fn make_table(poly: u16) -> [u16; 256] {
    let mut table = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u16) << 8;
        let mut j = 0;
        while j < 8 {
            c = if c & 0x8000 != 0 {
                (c << 1) ^ poly
            } else {
                c << 1
            };
            j += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

static TABLE_ANSI: [u16; 256] = make_table(POLY_ANSI);
static TABLE_CCITT: [u16; 256] = make_table(POLY_CCITT);

fn crc_with(table: &[u16; 256], init: u16, data: &[u8]) -> u16 {
    data.iter().fold(init, |crc, &b| {
        (crc << 8) ^ table[((crc >> 8) as u8 ^ b) as usize]
    })
}

/// CRC-16/0x8005, init 0 (the A/52 CRC; ffmpeg's `AV_CRC_16_ANSI`).
pub fn crc16_ansi(data: &[u8]) -> u16 {
    crc_with(&TABLE_ANSI, 0, data)
}

/// CRC-16-CCITT/0x1021 with the given initial value.
pub fn crc16_ccitt(init: u16, data: &[u8]) -> u16 {
    crc_with(&TABLE_CCITT, init, data)
}

/// Multiplies two polynomials over GF(2) modulo the A/52 generator.
fn mulmod(mut a: u16, mut b: u16) -> u16 {
    let mut r: u16 = 0;
    while b != 0 {
        if b & 1 != 0 {
            r ^= a;
        }
        b >>= 1;
        a = if a & 0x8000 != 0 {
            (a << 1) ^ POLY_ANSI
        } else {
            a << 1
        };
    }
    r
}

fn powmod(mut base: u16, mut exp: u64) -> u16 {
    let mut r: u16 = 1;
    while exp > 0 {
        if exp & 1 != 0 {
            r = mulmod(r, base);
        }
        base = mulmod(base, base);
        exp >>= 1;
    }
    r
}

/// x^-1 modulo P(x) = x^16 + x^15 + x^2 + 1: (P(x) - 1) / x.
const X_INV: u16 = 0xC002;

/// Computes the value of a CRC word placed *before* `data` so that the CRC
/// over `crc_word || data` is zero (this is how A/52 `crc1` works).
///
/// With init 0, crc(X || D) = X·x^(8n+16) + crc(D) (mod P), so
/// X = crc(D) · x^-(8n+16).
pub fn leading_crc_ansi(data: &[u8]) -> u16 {
    let c = crc16_ansi(data);
    let n = data.len() as u64;
    mulmod(c, powmod(X_INV, 8 * n + 16))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vectors() {
        // CRC-16/UMTS (= poly 0x8005, init 0, no reflection): check = 0xFEE8.
        assert_eq!(crc16_ansi(b"123456789"), 0xFEE8);
        // CRC-16/CCITT-FALSE: check = 0x29B1.
        assert_eq!(crc16_ccitt(0xFFFF, b"123456789"), 0x29B1);
    }

    #[test]
    fn x_inverse() {
        assert_eq!(mulmod(X_INV, 2), 1);
    }

    #[test]
    fn trailing_crc_gives_zero() {
        let mut d = b"hello world, this is a frame".to_vec();
        let c = crc16_ansi(&d);
        d.extend_from_slice(&c.to_be_bytes());
        assert_eq!(crc16_ansi(&d), 0);
    }

    #[test]
    fn leading_crc_gives_zero() {
        let data = b"some payload bytes after the crc word".to_vec();
        let x = leading_crc_ansi(&data);
        let mut full = x.to_be_bytes().to_vec();
        full.extend_from_slice(&data);
        assert_eq!(crc16_ansi(&full), 0);
    }
}
