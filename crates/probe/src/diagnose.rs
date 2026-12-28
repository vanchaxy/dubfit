//! Import diagnostics. Each is a [`Finding`] with a severity.

use bitstream::{FrameHeader, FrameIndex};
use pcm::PcmFile;
use serde::{Deserialize, Serialize};

use crate::model::{AudioCodec, AudioInfo, MixLevels};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    /// Duration ratio suggests a PAL speed-up (or the reverse).
    FpsHint,
    /// Frames with a CRC mismatch.
    CrcErrors,
    /// Units whose parameters differ from their predecessor.
    MixedParams,
    /// Bytes that are not part of any unit (garbage, truncated tail).
    Junk,
    /// Silence (or priming) at the start.
    LeadingSilence,
    /// The first access unit decodes to silence.
    FirstFrameSilent,
    /// Full-scale samples in the decoded preview.
    Clipping,
    /// The stream starts later/earlier than the container's zero.
    ContainerDelay,
    /// mkvmerge reported warnings/errors for the file.
    ContainerWarning,
    /// The codec has no frame-level support (lossless or unknown codecs).
    NotIndexable,
    /// The decoded preview has a different sample count than the frame
    /// index (e.g. ffmpeg's AAC decoder drops an undecodable first frame),
    /// so decoded PCM and units are offset.
    DecodeLength,
    /// A stereo track whose channels are identical (L−R residual below
    /// −60 dB): a 1.0 output is suggested for an original-language track.
    DualMono,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub kind: FindingKind,
    pub severity: Severity,
    /// ffprobe stream index, if the finding is about one stream.
    pub stream: Option<u32>,
    pub message: String,
    /// Where it happens (seconds into the stream), first few only.
    pub at_secs: Vec<f64>,
    /// The measured quantity (ratio, count, seconds, …).
    pub value: Option<f64>,
}

impl Finding {
    pub fn new(
        kind: FindingKind,
        severity: Severity,
        stream: Option<u32>,
        message: String,
    ) -> Self {
        Self {
            kind,
            severity,
            stream,
            message,
            at_secs: Vec::new(),
            value: None,
        }
    }
    fn at(mut self, t: Vec<f64>) -> Self {
        self.at_secs = t;
        self
    }
    fn value(mut self, v: f64) -> Self {
        self.value = Some(v);
        self
    }
}

/// Positions reported per finding.
const MAX_POSITIONS: usize = 20;

/// Known speed ratios: 25/23.976, 25/24, 24/23.976.
pub const SPEED_RATIOS: [(f64, &str); 3] = [
    (25.0 * 1001.0 / 24000.0, "25 ↔ 23.976"),
    (25.0 / 24.0, "25 ↔ 24"),
    (1001.0 / 1000.0, "24 ↔ 23.976"),
];
pub const SPEED_TOLERANCE: f64 = 0.0005;

/// fps hint from the dub/reference duration ratio (either direction).
/// Confirmed later by the sync slope.
pub fn fps_hint(dub_secs: f64, reference_secs: f64) -> Option<Finding> {
    if dub_secs <= 0.0 || reference_secs <= 0.0 {
        return None;
    }
    let r = dub_secs / reference_secs;
    for (ratio, label) in SPEED_RATIOS {
        for (cand, faster) in [(ratio, false), (1.0 / ratio, true)] {
            if (r - cand).abs() <= SPEED_TOLERANCE {
                let dir = if faster {
                    "dub is shorter (sped up, e.g. PAL)"
                } else {
                    "dub is longer (slowed down)"
                };
                return Some(
                    Finding::new(
                        FindingKind::FpsHint,
                        Severity::Warning,
                        None,
                        format!(
                            "duration ratio dub/ref = {r:.5} matches {label} ({cand:.4}); {dir}; \
                             confirm with the sync slope"
                        ),
                    )
                    .value(r),
                );
            }
        }
    }
    None
}

/// CRC errors, mixed parameters and junk from a frame index.
pub fn index_findings(stream: u32, ix: &FrameIndex) -> Vec<Finding> {
    let mut out = Vec::new();
    let sr = ix.sample_rate().max(1) as f64;
    let t = |unit: usize| ix.units[unit].start_sample as f64 / sr;

    let crc = ix.crc_errors();
    if !crc.is_empty() {
        out.push(
            Finding::new(
                FindingKind::CrcErrors,
                Severity::Error,
                Some(stream),
                format!("{} corrupted unit(s) (CRC mismatch)", crc.len()),
            )
            .at(crc.iter().take(MAX_POSITIONS).map(|&u| t(u)).collect())
            .value(crc.len() as f64),
        );
    }

    let changes = ix.param_changes();
    if !changes.is_empty() {
        let mut names: Vec<&str> = changes
            .iter()
            .flat_map(|c| c.diffs.iter().map(|d| d.name))
            .collect();
        names.sort_unstable();
        names.dedup();
        let hard = changes.iter().any(|c| {
            c.diffs
                .iter()
                .any(|d| d.class == bitstream::ParamClass::Hard)
        });
        let first = changes[0]
            .diffs
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        out.push(
            Finding::new(
                FindingKind::MixedParams,
                if hard {
                    Severity::Warning
                } else {
                    Severity::Info
                },
                Some(stream),
                format!(
                    "{} parameter change(s) ({}); first: {first}. ffmpeg 8 rebuilds its filter \
                     graph on these",
                    changes.len(),
                    names.join(", ")
                ),
            )
            .at(changes
                .iter()
                .take(MAX_POSITIONS)
                .map(|c| t(c.unit))
                .collect())
            .value(changes.len() as f64),
        );
    }

    if !ix.junk.is_empty() {
        let bytes: u64 = ix.junk.iter().map(|r| r.end - r.start).sum();
        let lead = ix.junk.first().is_some_and(|r| r.start == 0);
        let tail = ix.junk.last().is_some_and(|r| r.end == ix.data_len);
        out.push(
            Finding::new(
                FindingKind::Junk,
                Severity::Warning,
                Some(stream),
                format!(
                    "{bytes} byte(s) in {} range(s) outside any frame{}{}",
                    ix.junk.len(),
                    if lead { "; leading garbage" } else { "" },
                    if tail { "; truncated tail" } else { "" }
                ),
            )
            .value(bytes as f64),
        );
    }
    out
}

/// Fills index-derived facts into `AudioInfo`: frame length and count,
/// dialnorm, bsmod, mix levels, DRC presence, JOC, DTS-HD profile.
pub fn apply_index(audio: &mut AudioInfo, ix: &FrameIndex) {
    audio.frame_samples = ix.unit_samples();
    audio.frame_count = Some(ix.units.len() as u64);
    let Some(first) = ix.units.first().map(|_| ix.unit_frames(0)) else {
        return;
    };
    let mix = |m: &bitstream::ac3::MixLevels| MixLevels {
        cmixlev: m.cmixlev,
        surmixlev: m.surmixlev,
        dmixmod: m.dmixmod,
        ltrtcmixlev: m.ltrtcmixlev,
        ltrtsurmixlev: m.ltrtsurmixlev,
        lorocmixlev: m.lorocmixlev,
        lorosurmixlev: m.lorosurmixlev,
    };
    let dn = |d: u8| -(if d == 0 { 31 } else { d as i8 });
    match &first[0].header {
        FrameHeader::Ac3(h) => {
            audio.dialnorm = Some(dn(h.dialnorm));
            audio.bsmod = Some(h.bsmod);
            audio.mix_levels = Some(mix(&h.mix));
            audio.drc_present = Some(h.compr.is_some());
            audio.bitrate = audio.bitrate.or(Some(h.bitrate_kbps as u64 * 1000));
        }
        FrameHeader::Eac3(h) => {
            audio.dialnorm = Some(dn(h.dialnorm));
            audio.bsmod = h.bsmod;
            audio.mix_levels = Some(mix(&h.mix));
            audio.drc_present = Some(h.compr.is_some());
            let joc = first
                .iter()
                .any(|f| matches!(&f.header, FrameHeader::Eac3(e) if e.joc_complexity.is_some()));
            audio.codec = AudioCodec::Eac3 { joc };
            audio.atmos |= joc;
        }
        FrameHeader::DtsCore(_) => {
            audio.codec = AudioCodec::Dts {
                hd: ix.dts_hd_profile().map(str::to_string),
            };
        }
        FrameHeader::DtsExss(_) => {
            // Core-less DTS: DTS Express (LBR) when its assets say so.
            let profile = ix.dts_hd_profile().map(str::to_string);
            audio.dts_express |= profile.as_deref() == Some("DTS Express");
            audio.codec = AudioCodec::Dts { hd: profile };
        }
        FrameHeader::Adts(_) => {}
    }
}

/// L−R residual (dB relative to the mid signal) below which a stereo track
/// is dual mono.
pub const DUAL_MONO_DB: f64 = -60.0;

/// The L−R residual of a stereo preview in dB relative to its mid signal
/// (L+R)/2, over samples where the mid is above −70 dBFS; `None` for other
/// channel counts or silence.
pub fn side_to_mid_db(preview: &PcmFile) -> Option<f64> {
    if preview.channels() != 2 {
        return None;
    }
    let (mut side, mut mid) = (0f64, 0f64);
    let gate = 10f64.powf(-70.0 / 10.0);
    preview.for_each_chunk(1 << 16, |_, s| {
        for f in s.as_chunks::<2>().0 {
            let (l, r) = (f[0] as f64, f[1] as f64);
            let m = 0.5 * (l + r);
            if m * m > gate {
                mid += m * m;
                side += (0.5 * (l - r)).powi(2);
            }
        }
    });
    (mid > 0.0).then(|| 10.0 * ((side + 1e-30) / mid).log10())
}

/// A [`FindingKind::DualMono`] finding when the stereo preview is dual
/// mono.
pub fn dual_mono(stream: u32, preview: &PcmFile) -> Option<Finding> {
    let db = side_to_mid_db(preview)?;
    (db < DUAL_MONO_DB).then(|| {
        Finding::new(
            FindingKind::DualMono,
            Severity::Info,
            Some(stream),
            format!(
                "dual mono: L−R residual {db:.1} dB (< {DUAL_MONO_DB} dB); for an original-language track a 1.0 output is suggested"
            ),
        )
        .value(db)
    })
}

/// Peak below which a frame counts as silent.
pub const SILENT_DBFS: f32 = -70.0;
/// Threshold for leading-silence detection.
pub const LEADING_SILENCE_DBFS: f32 = -60.0;
/// Shortest leading silence that is reported.
pub const LEADING_SILENCE_MIN_SECS: f64 = 0.05;
/// |x| at or above this counts as full scale (what clips in 16-bit).
pub const FULL_SCALE: f32 = 32767.0 / 32768.0;

fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Seconds before the first sample above [`LEADING_SILENCE_DBFS`] (any
/// channel). The whole duration if everything is quieter.
pub fn leading_silence_secs(pcm: &PcmFile) -> f64 {
    let thr = db_to_lin(LEADING_SILENCE_DBFS);
    let ch = pcm.channels();
    // Scan in growing chunks; stop at the first loud sample.
    let total = pcm.frames();
    let mut start = 0u64;
    let mut chunk = pcm.sample_rate() as u64;
    let mut found = None;
    while start < total && found.is_none() {
        let n = chunk.min(total - start);
        let s = pcm.read_interleaved(start, n);
        if let Some(i) = s.iter().position(|x| x.abs() > thr) {
            found = Some(start + (i / ch) as u64);
        }
        start += n;
        chunk = (chunk * 2).min(pcm.sample_rate() as u64 * 60);
    }
    found.unwrap_or(total) as f64 / pcm.sample_rate() as f64
}

pub fn leading_silence(stream: u32, pcm: &PcmFile) -> Option<Finding> {
    let secs = leading_silence_secs(pcm);
    (secs >= LEADING_SILENCE_MIN_SECS).then(|| {
        Finding::new(
            FindingKind::LeadingSilence,
            Severity::Info,
            Some(stream),
            format!(
                "{secs:.3} s of silence/priming at the start (below {LEADING_SILENCE_DBFS} dBFS)"
            ),
        )
        .value(secs)
    })
}

/// Whether the first `frame_samples` frames of a 48 kHz preview decode are
/// below [`SILENT_DBFS`]. Matters for DTS copied-frame delays.
pub fn first_frame_silent(preview: &PcmFile, frame_samples: u32) -> bool {
    let s = preview.read_interleaved(0, frame_samples as u64);
    !s.is_empty() && pcm::peak_dbfs(&s) < SILENT_DBFS
}

/// Compares the preview decode length (48 kHz) with the frame index.
pub fn decode_length(stream: u32, preview: &PcmFile, ix: &FrameIndex) -> Option<Finding> {
    let sr = ix.sample_rate().max(1) as u64;
    let expect = ix.total_samples() * preview.sample_rate() as u64 / sr;
    let got = preview.frames();
    (got != expect).then(|| {
        let diff = expect as i64 - got as i64;
        Finding::new(
            FindingKind::DecodeLength,
            Severity::Warning,
            Some(stream),
            format!(
                "decoded preview has {got} samples, the frame index implies {expect} \
                 ({diff:+} = {:+.2} unit(s)); decoded PCM is not aligned to unit 0",
                diff as f64
                    / (ix.unit_samples().unwrap_or(1) as u64 * preview.sample_rate() as u64 / sr)
                        as f64
            ),
        )
        .value(diff as f64)
    })
}

/// Counts full-scale samples in a preview decode.
pub fn clipping(stream: u32, preview: &PcmFile) -> Option<Finding> {
    let ch = preview.channels();
    let sr = preview.sample_rate() as f64;
    let mut count = 0u64;
    let mut peak = 0.0f32;
    let mut at = Vec::new();
    preview.for_each_chunk(1 << 16, |start, s| {
        for (i, &x) in s.iter().enumerate() {
            let a = x.abs();
            peak = peak.max(a);
            if a >= FULL_SCALE {
                count += 1;
                if at.len() < MAX_POSITIONS {
                    at.push((start + (i / ch) as u64) as f64 / sr);
                }
            }
        }
    });
    (count > 0).then(|| {
        Finding::new(
            FindingKind::Clipping,
            Severity::Warning,
            Some(stream),
            format!(
                "{count} full-scale sample(s); peak {:.2} dBFS",
                20.0 * peak.log10()
            ),
        )
        .at(at)
        .value(count as f64)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fps_hints() {
        let f = fps_hint(1000.0, 1000.0 * 25.0 * 1001.0 / 24000.0).unwrap();
        assert!(
            f.message.contains("25 ↔ 23.976") && f.message.contains("shorter"),
            "{}",
            f.message
        );
        let f = fps_hint(25.0 / 24.0 * 1000.0, 1000.0).unwrap();
        assert!(f.message.contains("25 ↔ 24") && f.message.contains("longer"));
        assert!(
            fps_hint(1001.0, 1000.0)
                .unwrap()
                .message
                .contains("24 ↔ 23.976")
        );
        assert!(fps_hint(1000.0, 1000.0).is_none());
        assert!(fps_hint(1003.0, 1000.0).is_none());
    }

    fn write_pcm(dir: &std::path::Path, s: &[f32], ch: u16, sr: u32) -> PcmFile {
        let p = dir.join("t.rf64");
        let mut w = pcm::Rf64Writer::create(&p, ch, sr, None).unwrap();
        w.write(s).unwrap();
        w.finish().unwrap();
        PcmFile::open(&p).unwrap()
    }

    #[test]
    fn silence_and_clipping() {
        let tmp = tempfile::tempdir().unwrap();
        // 0.5 s silence, then a tone, with two clipped samples.
        let sr = 8000;
        let mut s = vec![0.0f32; sr / 2];
        s.extend((0..sr).map(|i| 0.5 * (i as f32 * 0.1).sin()));
        s[sr] = 1.0;
        s[sr + 10] = -1.2;
        let f = write_pcm(tmp.path(), &s, 1, sr as u32);
        assert!((leading_silence_secs(&f) - 0.5).abs() < 0.001);
        assert!(leading_silence(1, &f).is_some());
        assert!(first_frame_silent(&f, 1536));
        let c = clipping(1, &f).unwrap();
        assert_eq!(c.value, Some(2.0));
        assert!((c.at_secs[0] - 1.0).abs() < 1e-9);
        assert!(c.message.contains("1.58 dBFS"), "{}", c.message);

        let f = write_pcm(tmp.path(), &[0.3; 100], 1, sr as u32);
        assert!(leading_silence(1, &f).is_none());
        assert!(!first_frame_silent(&f, 50));
        assert!(clipping(1, &f).is_none());
    }

    /// `frames` AC3 frames (48 kHz, 2.0, 192 kbps, dialnorm −27) with valid
    /// CRCs; the audio blocks are filler bytes, which the index never reads.
    fn ac3_stream(frames: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for n in 0..frames {
            let mut w = bitstream::bits::BitWriter::new();
            w.put(16, 0x0B77);
            w.put(16, 0); // crc1, written by `fix_crc`
            w.put(2, 0); // fscod: 48 kHz
            w.put(6, 20); // frmsizecod: 192 kbps
            w.put(5, 8); // bsid
            w.put(3, 0); // bsmod
            w.put(3, 2); // acmod: 2/0
            w.put(2, 0); // dsurmod
            w.put(1, 0); // lfeon
            w.put(5, 27); // dialnorm
            w.put(3, 0); // no compr, langcod, audprodi
            w.put(2, 0b01); // copyrightb, origbs
            w.put(3, 0); // no timecod1, timecod2, addbsi
            let mut frame = w.into_bytes();
            while frame.len() < 768 {
                // 0x20..0x5F: never a sync byte.
                frame.push(0x20 + ((n * 7 + frame.len()) % 64) as u8);
            }
            bitstream::ac3::fix_crc(&mut frame).unwrap();
            out.extend_from_slice(&frame);
        }
        out
    }

    #[test]
    fn index_findings_on_a_synthetic_stream() {
        let data = ac3_stream(188);
        let ix = bitstream::scan(&data).unwrap();
        assert!(index_findings(0, &ix).is_empty());
        // Corrupt one frame and prepend garbage.
        let mut bad = vec![0x55u8; 100];
        let mut d2 = data.clone();
        let u = ix.units[10];
        d2[u.offset as usize + 200] ^= 0x40;
        bad.extend_from_slice(&d2);
        let ix2 = bitstream::scan(&bad).unwrap();
        let f = index_findings(3, &ix2);
        let kinds: Vec<_> = f.iter().map(|f| f.kind).collect();
        assert!(kinds.contains(&FindingKind::CrcErrors), "{f:?}");
        assert!(kinds.contains(&FindingKind::Junk), "{f:?}");
        let crc = f.iter().find(|f| f.kind == FindingKind::CrcErrors).unwrap();
        assert!((crc.at_secs[0] - 10.0 * 0.032).abs() < 1e-9);

        let mut a = AudioInfo {
            codec: AudioCodec::Ac3,
            sample_rate: 48000,
            channels: 2,
            layout: None,
            bitrate: None,
            frame_samples: None,
            frame_count: None,
            dialnorm: None,
            bsmod: None,
            mix_levels: None,
            drc_present: None,
            container_delay_ns: 0,
            initial_padding: None,
            declared_samples: None,
            first_frame_silent: None,
            atmos: false,
            dts_express: false,
        };
        apply_index(&mut a, &ix);
        assert_eq!(a.frame_samples, Some(1536));
        // Dual mono: identical channels vs a real stereo difference.
        let dir = tempfile::tempdir().unwrap();
        let mk = |name: &str, side: f32| {
            let p = dir.path().join(name);
            let mut w = pcm::wav::Rf64Writer::create(&p, 2, 48_000, None).unwrap();
            let x: Vec<f32> = (0..48_000)
                .flat_map(|i| {
                    let m = 0.3 * (i as f32 * 0.03).sin();
                    let s = side * (i as f32 * 0.071).sin();
                    [m + s, m - s]
                })
                .collect();
            w.write(&x).unwrap();
            w.finish().unwrap();
            PcmFile::open(&p).unwrap()
        };
        let f = dual_mono(1, &mk("dm.wav", 0.0)).expect("dual mono");
        assert!(f.value.unwrap() < -100.0, "{f:?}");
        assert!(dual_mono(1, &mk("st.wav", 0.05)).is_none());
        assert!(side_to_mid_db(&mk("st2.wav", 0.05)).unwrap() > -30.0);
        assert_eq!(a.frame_count, Some(188));
        assert_eq!(a.bitrate, Some(192_000));
        assert_eq!(a.dialnorm, Some(-27));
    }
}
