//! Track titles (utp pages/40).
//!
//! Audio: `Language | Format | Channels | Bitrate | Voice-over type |
//! Source | Studio`, one line, ` | ` separated. Translated tracks carry the
//! type (`DUB`/`MVO`/`DVO`/`SVO`); original tracks carry the technical
//! fields only. A commentary ends with `Commentary by …`.
//!
//! Subtitles: `Language | Full/Forced/SDH | Source | Переклад: Name`
//! (source and translator optional), or `Language | Commentary by …`.
//!
//! Format, channels and bitrate are filled from the actual stream
//! ([`StreamFacts`]); type, source and studio come from the project.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::MuxError;
use crate::lang;

pub const SEP: &str = " | ";

/// Format names allowed in titles (pages/40).
pub const FORMATS: &[&str] = &[
    "AC-3",
    "E-AC-3",
    "E-AC-3 JOC",
    "TrueHD",
    "TrueHD Atmos",
    "DTS",
    "DTS-ES",
    "DTS Express",
    "DTS-HD HRA",
    "DTS-HD MA",
    "DTS:X",
    "FLAC",
    "PCM",
    "AAC",
    "HE-AAC",
    "Opus",
    "MP3",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum VoiceType {
    Dub,
    Mvo,
    Dvo,
    Svo,
}

impl VoiceType {
    pub fn as_str(self) -> &'static str {
        match self {
            VoiceType::Dub => "DUB",
            VoiceType::Mvo => "MVO",
            VoiceType::Dvo => "DVO",
            VoiceType::Svo => "SVO",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "DUB" => Some(VoiceType::Dub),
            "MVO" => Some(VoiceType::Mvo),
            "DVO" => Some(VoiceType::Dvo),
            "SVO" => Some(VoiceType::Svo),
            _ => None,
        }
    }

    /// pages/4 §5.4.11 order: DUB → MVO → DVO → SVO.
    pub fn rank(self) -> u8 {
        self as u8
    }
}

/// Technical facts of a stream, as the title shows them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamFacts {
    /// One of [`FORMATS`].
    pub format: String,
    /// `2.0`, `5.1`, …
    pub channels: String,
    pub bitrate_kbps: Option<u32>,
}

/// `2.0` style label from full-bandwidth channels and LFE.
pub fn channels_label(fbw: u16, lfe: bool) -> String {
    format!("{fbw}.{}", u8::from(lfe))
}

/// `2.0` style label from a total channel count (LFE assumed for 6 and 8).
pub fn channels_label_from_count(n: u16) -> String {
    match n {
        6 => "5.1".into(),
        7 => "6.1".into(),
        8 => "7.1".into(),
        n => format!("{n}.0"),
    }
}

impl StreamFacts {
    /// Facts of an elementary stream from its frame index (the rendered
    /// output, so a DTS dub retimed to E-AC-3 gets the right title).
    pub fn from_index(ix: &bitstream::FrameIndex) -> Option<Self> {
        use bitstream::FrameHeader;
        let h = &ix.unit_frames(0).first()?.header;
        // Matroska stores AAC without the ADTS headers: count the payload,
        // so the title matches the muxed track's statistics.
        let headers: u64 = ix
            .frames
            .iter()
            .map(|f| match &f.header {
                FrameHeader::Adts(a) => a.header_len() as u64,
                _ => 0,
            })
            .sum();
        let bytes: u64 = ix.units.iter().map(|u| u.size as u64).sum::<u64>() - headers;
        let measured = (bytes as f64 * 8.0 / ix.duration_secs().max(1e-9) / 1000.0).round() as u32;
        let (format, channels, kbps) = match h {
            FrameHeader::Adts(a) => (
                if a.object_type() == 5 {
                    "HE-AAC"
                } else {
                    "AAC"
                }
                .to_string(),
                match a.channel_config {
                    7 => "7.1".to_string(),
                    6 => "5.1".to_string(),
                    c => format!("{c}.0"),
                },
                measured,
            ),
            FrameHeader::Ac3(a) => (
                "AC-3".into(),
                channels_label(acmod_fbw(a.acmod), a.lfeon),
                a.bitrate_kbps,
            ),
            FrameHeader::Eac3(e) => (
                if e.joc_complexity.is_some() {
                    "E-AC-3 JOC"
                } else {
                    "E-AC-3"
                }
                .into(),
                channels_label(acmod_fbw(e.acmod), e.lfeon),
                measured,
            ),
            FrameHeader::DtsCore(d) => {
                let fmt = match ix.dts_hd_profile() {
                    Some(p) if p.contains("MA") => "DTS-HD MA",
                    Some(p) if p.contains("HRA") || p.contains("High") => "DTS-HD HRA",
                    _ => "DTS",
                };
                let fbw = bitstream::dts::amode_channels(d.amode).unwrap_or(0) as u16;
                (fmt.into(), channels_label(fbw, d.lff != 0), measured)
            }
            FrameHeader::DtsExss(_) => return None,
        };
        Some(Self {
            format,
            channels,
            bitrate_kbps: Some(kbps),
        })
    }
}

fn acmod_fbw(acmod: u8) -> u16 {
    [2, 1, 2, 3, 3, 4, 4, 5][(acmod & 7) as usize]
}

/// An audio track title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTitle {
    pub language: String,
    pub format: String,
    pub channels: String,
    pub bitrate_kbps: Option<u32>,
    pub voice: Option<VoiceType>,
    pub source: Option<String>,
    pub studio: Option<String>,
    /// `Commentary by …` (the text after "by ").
    pub commentary: Option<String>,
}

impl AudioTitle {
    /// A title from the stream facts plus the project's translation fields.
    pub fn new(language_code: &str, facts: &StreamFacts) -> Self {
        Self {
            language: lang::english_name(language_code)
                .unwrap_or(language_code)
                .to_string(),
            format: facts.format.clone(),
            channels: facts.channels.clone(),
            bitrate_kbps: facts.bitrate_kbps,
            voice: None,
            source: None,
            studio: None,
            commentary: None,
        }
    }

    pub fn with_voice(mut self, v: VoiceType, source: Option<&str>, studio: Option<&str>) -> Self {
        self.voice = Some(v);
        self.source = source.map(str::to_string);
        self.studio = studio.map(str::to_string);
        self
    }

    pub fn parse(s: &str) -> Result<Self, MuxError> {
        let bad = |m: &str| MuxError::Parse(format!("audio title '{s}': {m}"));
        if s.contains('\n') {
            return Err(bad("must be one line"));
        }
        let f: Vec<&str> = s.split(SEP).collect();
        if f.len() < 3 {
            return Err(bad("needs at least Language | Format | Channels"));
        }
        if f.iter().any(|x| x.trim() != *x || x.is_empty()) {
            return Err(bad("fields are separated by ' | ' with no extra spaces"));
        }
        let language = f[0].to_string();
        if lang::code_of(&language).is_none() {
            return Err(bad(&format!(
                "unknown language '{language}' (English name expected)"
            )));
        }
        let format = f[1].to_string();
        if !FORMATS.contains(&format.as_str()) {
            return Err(bad(&format!("unknown format '{format}'")));
        }
        let channels = f[2].to_string();
        if !is_channels(&channels) {
            return Err(bad(&format!("bad channels '{channels}'")));
        }
        let mut i = 3;
        let mut bitrate_kbps = None;
        if let Some(b) = f.get(i).and_then(|x| x.strip_suffix(" kbps")) {
            bitrate_kbps = Some(
                b.parse()
                    .map_err(|_| bad(&format!("bad bitrate '{}'", f[i])))?,
            );
            i += 1;
        }
        let mut t = AudioTitle {
            language,
            format,
            channels,
            bitrate_kbps,
            voice: None,
            source: None,
            studio: None,
            commentary: None,
        };
        let rest = &f[i..];
        let (rest, commentary) = match rest.last().and_then(|x| x.strip_prefix("Commentary by ")) {
            Some(c) => (&rest[..rest.len() - 1], Some(c.to_string())),
            None => (rest, None),
        };
        t.commentary = commentary;
        let mut rest = rest.iter();
        let mut next = rest.next();
        if let Some(v) = next.and_then(|x| VoiceType::parse(x)) {
            t.voice = Some(v);
            next = rest.next();
        }
        if let Some(x) = next {
            if is_studio(x) {
                t.studio = Some(x.to_string());
            } else {
                t.source = Some(x.to_string());
                if let Some(y) = rest.next() {
                    t.studio = Some(y.to_string());
                }
            }
        }
        if rest.next().is_some() {
            return Err(bad("too many fields"));
        }
        for x in [&t.source, &t.studio].into_iter().flatten() {
            if VoiceType::parse(x).is_some() {
                return Err(bad(&format!("voice type '{x}' out of place")));
            }
            if x.to_ascii_lowercase().contains("kbps") {
                return Err(bad(&format!(
                    "bitrate '{x}' must be '<N> kbps' after the channels"
                )));
            }
        }
        Ok(t)
    }

    /// The technical fields agree with the stream (bitrate within 3 % or
    /// 3 kbps; VBR averages differ slightly between tools).
    pub fn check_facts(&self, facts: &StreamFacts) -> Vec<String> {
        let mut v = Vec::new();
        if !format_compatible(&self.format, &facts.format) {
            v.push(format!(
                "format '{}' but the stream is {}",
                self.format, facts.format
            ));
        }
        if self.channels != facts.channels {
            v.push(format!(
                "channels '{}' but the stream is {}",
                self.channels, facts.channels
            ));
        }
        if let (Some(a), Some(b)) = (self.bitrate_kbps, facts.bitrate_kbps) {
            let tol = (b as f64 * 0.03).max(3.0);
            if (a as f64 - b as f64).abs() > tol {
                v.push(format!("bitrate {a} kbps but the stream averages {b} kbps"));
            }
        }
        v
    }
}

/// Title format vs the codec a container/tool reports (which cannot see
/// JOC/Atmos or HE signalling).
pub fn format_compatible(title: &str, stream: &str) -> bool {
    fn fam(f: &str) -> &str {
        match f {
            "E-AC-3 JOC" => "E-AC-3",
            "TrueHD Atmos" => "TrueHD",
            "HE-AAC" => "AAC",
            "DTS:X" => "DTS-HD MA",
            "DTS-ES" => "DTS",
            x => x,
        }
    }
    title == stream || fam(title) == fam(stream)
}

fn is_channels(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 3 && b[0].is_ascii_digit() && b[1] == b'.' && b[2].is_ascii_digit()
}

fn is_studio(s: &str) -> bool {
    s.starts_with("Студія") || s.starts_with("Studio")
}

impl fmt::Display for AudioTitle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut v = vec![
            self.language.clone(),
            self.format.clone(),
            self.channels.clone(),
        ];
        if let Some(b) = self.bitrate_kbps {
            v.push(format!("{b} kbps"));
        }
        if let Some(t) = self.voice {
            v.push(t.as_str().into());
        }
        v.extend(self.source.clone());
        v.extend(self.studio.clone());
        if let Some(c) = &self.commentary {
            v.push(format!("Commentary by {c}"));
        }
        f.write_str(&v.join(SEP))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SubKind {
    Forced,
    Full,
    Sdh,
}

impl SubKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SubKind::Forced => "Forced",
            SubKind::Full => "Full",
            SubKind::Sdh => "SDH",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "Forced" => Some(SubKind::Forced),
            "Full" => Some(SubKind::Full),
            "SDH" => Some(SubKind::Sdh),
            _ => None,
        }
    }
}

/// A subtitle track title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubTitle {
    pub language: String,
    pub kind: Option<SubKind>,
    pub source: Option<String>,
    pub translator: Option<String>,
    pub commentary: Option<String>,
}

pub const TRANSLATOR_PREFIX: &str = "Переклад: ";

impl SubTitle {
    pub fn new(language_code: &str, kind: SubKind) -> Self {
        Self {
            language: lang::english_name(language_code)
                .unwrap_or(language_code)
                .to_string(),
            kind: Some(kind),
            source: None,
            translator: None,
            commentary: None,
        }
    }

    pub fn parse(s: &str) -> Result<Self, MuxError> {
        let bad = |m: &str| MuxError::Parse(format!("subtitle title '{s}': {m}"));
        let f: Vec<&str> = s.split(SEP).collect();
        if f.len() < 2 || f.iter().any(|x| x.trim() != *x || x.is_empty()) {
            return Err(bad("expected 'Language | Full/Forced/SDH | …'"));
        }
        if lang::code_of(f[0]).is_none() {
            return Err(bad(&format!("unknown language '{}'", f[0])));
        }
        let mut t = SubTitle {
            language: f[0].into(),
            kind: None,
            source: None,
            translator: None,
            commentary: None,
        };
        if let Some(c) = f[1].strip_prefix("Commentary by ") {
            if f.len() > 2 {
                return Err(bad("nothing may follow 'Commentary by …'"));
            }
            t.commentary = Some(c.into());
            return Ok(t);
        }
        t.kind = Some(
            SubKind::parse(f[1]).ok_or_else(|| bad("second field must be Full, Forced or SDH"))?,
        );
        for x in &f[2..] {
            if let Some(n) = x.strip_prefix(TRANSLATOR_PREFIX) {
                if t.translator.is_some() {
                    return Err(bad("two translators"));
                }
                t.translator = Some(n.into());
            } else if t.source.is_none() && t.translator.is_none() {
                t.source = Some(x.to_string());
            } else {
                return Err(bad(&format!("unexpected field '{x}'")));
            }
        }
        Ok(t)
    }
}

impl fmt::Display for SubTitle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut v = vec![self.language.clone()];
        if let Some(c) = &self.commentary {
            v.push(format!("Commentary by {c}"));
            return f.write_str(&v.join(SEP));
        }
        if let Some(k) = self.kind {
            v.push(k.as_str().into());
        }
        v.extend(self.source.clone());
        if let Some(t) = &self.translator {
            v.push(format!("{TRANSLATOR_PREFIX}{t}"));
        }
        f.write_str(&v.join(SEP))
    }
}
