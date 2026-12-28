//! Cover images: the kind and pixel size of a JPEG or PNG
//! file, read from its header, and the Matroska cover names.

use serde::{Deserialize, Serialize};

/// A cover image's kind and size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageInfo {
    pub png: bool,
    pub width: u32,
    pub height: u32,
}

impl ImageInfo {
    pub fn mime(&self) -> &'static str {
        if self.png { "image/png" } else { "image/jpeg" }
    }

    pub fn ext(&self) -> &'static str {
        if self.png { "png" } else { "jpg" }
    }
}

/// Reads a JPEG (SOF marker) or PNG (IHDR) header; anything else is
/// `None`.
pub fn image_info(b: &[u8]) -> Option<ImageInfo> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        if b.get(12..16)? != b"IHDR" {
            return None;
        }
        let w = u32::from_be_bytes(b.get(16..20)?.try_into().ok()?);
        let h = u32::from_be_bytes(b.get(20..24)?.try_into().ok()?);
        return (w > 0 && h > 0).then_some(ImageInfo {
            png: true,
            width: w,
            height: h,
        });
    }
    if !b.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut i = 2;
    while i + 4 <= b.len() {
        if b[i] != 0xFF {
            i += 1;
            continue;
        }
        let m = b[i + 1];
        // Fill bytes and markers without a length.
        if m == 0xFF {
            i += 1;
            continue;
        }
        if m == 0xD8 || m == 0x01 || (0xD0..=0xD7).contains(&m) {
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([b[i + 2], *b.get(i + 3)?]) as usize;
        // SOF0–SOF15 except DHT (C4), JPG (C8) and DAC (CC).
        if (0xC0..=0xCF).contains(&m) && !matches!(m, 0xC4 | 0xC8 | 0xCC) {
            let h = u16::from_be_bytes([*b.get(i + 5)?, *b.get(i + 6)?]) as u32;
            let w = u16::from_be_bytes([*b.get(i + 7)?, *b.get(i + 8)?]) as u32;
            return (w > 0 && h > 0).then_some(ImageInfo {
                png: false,
                width: w,
                height: h,
            });
        }
        if m == 0xD9 || m == 0xDA {
            return None;
        }
        i += 2 + len;
    }
    None
}

/// The Matroska cover attachment names (portrait, landscape and their
/// small variants), `.jpg`, `.jpeg` or `.png`.
pub fn is_cover_name(file_name: &str) -> bool {
    let n = file_name.to_ascii_lowercase();
    let Some((stem, ext)) = n.rsplit_once('.') else {
        return false;
    };
    matches!(
        stem,
        "cover" | "cover_land" | "small_cover" | "small_cover_land"
    ) && matches!(ext, "jpg" | "jpeg" | "png")
}

/// Base64 (standard alphabet, padded) for `data:` URLs.
pub fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        s.push(A[(n >> 18) as usize & 63] as char);
        s.push(A[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 {
            A[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        s.push(if c.len() > 2 {
            A[n as usize & 63] as char
        } else {
            '='
        });
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_jpeg_and_png_sizes() {
        // JPEG: SOI, APP0 (len 16), SOF0 600×882.
        let mut j = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        j.extend([0u8; 14]);
        j.extend([0xFF, 0xC0, 0x00, 0x11, 0x08, 0x03, 0x72, 0x02, 0x58, 0x03]);
        j.extend([0u8; 9]);
        let i = image_info(&j).unwrap();
        assert_eq!(
            (i.png, i.width, i.height, i.mime()),
            (false, 600, 882, "image/jpeg")
        );
        // PNG 1920×1080.
        let mut p = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
        p.extend(1920u32.to_be_bytes());
        p.extend(1080u32.to_be_bytes());
        let i = image_info(&p).unwrap();
        assert_eq!(
            (i.png, i.width, i.height, i.ext()),
            (true, 1920, 1080, "png")
        );
        // GIF, a truncated JPEG, an empty file.
        assert!(image_info(b"GIF89a\x01\x00\x01\x00").is_none());
        assert!(image_info(&j[..22]).is_none());
        assert!(image_info(b"").is_none());
        assert!(is_cover_name("cover.jpg") && is_cover_name("Cover_Land.PNG"));
        assert!(!is_cover_name("poster.jpg") && !is_cover_name("cover.gif"));
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }
}
