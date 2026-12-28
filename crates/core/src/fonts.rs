//! Font family names from TrueType / OpenType / TTC files (the `name`
//! table), so the fonts an ASS track uses can be matched to a source's
//! attachments.

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*b.get(o..)?.first_chunk()?))
}

fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*b.get(o..)?.first_chunk()?))
}

/// Family (1), full (4) and typographic family (16) names of one font at
/// offset `base` (the start of its offset table).
fn names_at(b: &[u8], base: usize, out: &mut Vec<String>) -> Option<()> {
    let num_tables = u16_at(b, base + 4)? as usize;
    let mut name_off = None;
    for i in 0..num_tables {
        let rec = base + 12 + i * 16;
        if b.get(rec..rec + 4)? == b"name" {
            name_off = Some(u32_at(b, rec + 8)? as usize);
        }
    }
    let t = name_off?;
    let count = u16_at(b, t + 2)? as usize;
    let strings = t + u16_at(b, t + 4)? as usize;
    for i in 0..count {
        let r = t + 6 + i * 12;
        let platform = u16_at(b, r)?;
        let name_id = u16_at(b, r + 6)?;
        let len = u16_at(b, r + 8)? as usize;
        let off = u16_at(b, r + 10)? as usize;
        if !matches!(name_id, 1 | 4 | 16) {
            continue;
        }
        let raw = b.get(strings + off..strings + off + len)?;
        let s = match platform {
            // Unicode / Windows: UTF-16BE.
            0 | 3 => {
                let u: Vec<u16> = raw
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_be_bytes(*c))
                    .collect();
                String::from_utf16_lossy(&u)
            }
            // Macintosh Roman (ASCII subset is enough for matching).
            1 => raw.iter().map(|&c| c as char).collect(),
            _ => continue,
        };
        let s = s.trim().to_string();
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    }
    Some(())
}

/// Every family / full name in a font file (all fonts of a collection).
pub fn font_names(b: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    if b.starts_with(b"ttcf") {
        let n = u32_at(b, 8).unwrap_or(0) as usize;
        for i in 0..n.min(64) {
            if let Some(o) = u32_at(b, 12 + i * 4) {
                let _ = names_at(b, o as usize, &mut out);
            }
        }
    } else {
        let _ = names_at(b, 0, &mut out);
    }
    out
}

/// The MIME type of a font file from its header: TrueType, OpenType (CFF)
/// or a collection; anything else is `None`.
pub fn font_kind(b: &[u8]) -> Option<&'static str> {
    match b.get(..4)? {
        [0, 1, 0, 0] | b"true" => Some("font/ttf"),
        b"OTTO" => Some("font/otf"),
        b"ttcf" => Some("font/collection"),
        _ => None,
    }
}

/// Windows core fonts: present on every player machine, so an ASS track
/// may use them without an attachment (an Info finding, not a warning).
pub fn is_core_font(name: &str) -> bool {
    const CORE: [&str; 24] = [
        "arial",
        "arial black",
        "arial narrow",
        "book antiqua",
        "calibri",
        "cambria",
        "candara",
        "comic sans ms",
        "consolas",
        "constantia",
        "corbel",
        "courier new",
        "franklin gothic medium",
        "garamond",
        "georgia",
        "impact",
        "lucida console",
        "palatino linotype",
        "segoe ui",
        "tahoma",
        "times new roman",
        "trebuchet ms",
        "verdana",
        "microsoft sans serif",
    ];
    CORE.contains(&name.trim().to_lowercase().as_str())
}

/// Case-insensitive font name match.
pub fn same_font(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal font file with only a `name` table.
    fn fake_font(names: &[(u16, u16, &str)]) -> Vec<u8> {
        let mut strings = Vec::new();
        let mut recs = Vec::new();
        for &(platform, id, s) in names {
            let bytes: Vec<u8> = if platform == 3 {
                s.encode_utf16().flat_map(|u| u.to_be_bytes()).collect()
            } else {
                s.as_bytes().to_vec()
            };
            recs.push((platform, id, strings.len() as u16, bytes.len() as u16));
            strings.extend(bytes);
        }
        let mut name = Vec::new();
        name.extend(0u16.to_be_bytes());
        name.extend((recs.len() as u16).to_be_bytes());
        name.extend((6 + 12 * recs.len() as u16).to_be_bytes());
        for (p, id, off, len) in recs {
            for v in [p, 1, 0x409, id, len, off] {
                name.extend(v.to_be_bytes());
            }
        }
        name.extend(strings);
        let mut f = Vec::new();
        f.extend(0x0001_0000u32.to_be_bytes());
        f.extend(1u16.to_be_bytes());
        f.extend([0u8; 6]);
        f.extend(b"name");
        f.extend(0u32.to_be_bytes());
        f.extend(28u32.to_be_bytes());
        f.extend((name.len() as u32).to_be_bytes());
        f.extend(name);
        f
    }

    #[test]
    fn reads_family_names() {
        let f = fake_font(&[
            (3, 1, "Comic Sans MS"),
            (3, 4, "Comic Sans MS Bold"),
            (1, 1, "Comic Sans MS"),
            (3, 2, "Bold"),
        ]);
        assert_eq!(font_names(&f), ["Comic Sans MS", "Comic Sans MS Bold"]);
        assert!(same_font("comic sans ms", "Comic Sans MS"));
        assert!(font_names(b"junk").is_empty());
    }

    #[test]
    fn font_file_kinds() {
        assert_eq!(font_kind(&fake_font(&[(3, 1, "X")])), Some("font/ttf"));
        assert_eq!(font_kind(b"OTTO\0\0"), Some("font/otf"));
        assert_eq!(font_kind(b"ttcf\0\0"), Some("font/collection"));
        assert_eq!(font_kind(b"true"), Some("font/ttf"));
        assert_eq!(font_kind(b"\xff\xd8\xff\xe0"), None);
        assert_eq!(font_kind(b"OT"), None);
    }
}
