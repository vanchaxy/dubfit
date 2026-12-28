//! Loading analysis / preview PCM through `probe` + the `pcm` cache, and
//! caching MatchMaps.

use std::path::Path;
use std::time::Instant;

use pcm::{CacheDir, PcmFile, Purpose};
use probe::{AudioCodec, Prober, Source, StreamInfo};

use crate::error::SyncError;
use crate::model::{MATCHMAP_VERSION, MatchMap, TrackInfo};
use crate::params::SyncParams;
use crate::signal::Signal;

/// Which audio stream of a source to use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamSel {
    /// ffprobe stream index.
    Index(u32),
    /// First audio stream with this language tag (e.g. `jpn`).
    Lang(String),
    /// First audio stream.
    First,
}

impl StreamSel {
    /// `"3"` → index, `"jpn"` → language, `""` → first.
    pub fn parse(s: &str) -> Self {
        if s.is_empty() {
            StreamSel::First
        } else if let Ok(i) = s.parse() {
            StreamSel::Index(i)
        } else {
            StreamSel::Lang(s.to_string())
        }
    }

    /// The audio stream of `source` this selector picks.
    pub fn pick<'a>(&self, source: &'a Source) -> Option<&'a StreamInfo> {
        let mut audio = source.info.audio_streams();
        match self {
            StreamSel::Index(i) => audio.find(|s| s.index == *i),
            StreamSel::Lang(l) => audio.find(|s| s.lang.as_deref() == Some(l.as_str())),
            StreamSel::First => audio.next(),
        }
    }
}

/// One track ready for analysis: mapped PCM plus its [`TrackInfo`].
#[derive(Debug)]
pub struct Track {
    pub source: Source,
    pub info: TrackInfo,
    pub analysis: PcmFile,
    pub preview: Option<PcmFile>,
    /// Lead at the analysis rate (may be fractional).
    pub analysis_lead: f64,
    /// Lead at the preview rate.
    pub preview_lead: f64,
    pub warnings: Vec<String>,
    pub load_secs: f64,
}

impl Track {
    pub fn analysis_signal(&self) -> Result<Signal<'_>, SyncError> {
        let data = self.analysis.as_f32().ok_or(SyncError::BadAnalysisPcm {
            channels: self.analysis.channels(),
            rate: self.analysis.sample_rate(),
        })?;
        if self.analysis.channels() != 1 {
            return Err(SyncError::BadAnalysisPcm {
                channels: self.analysis.channels(),
                rate: self.analysis.sample_rate(),
            });
        }
        Ok(Signal::mono(data, self.analysis.sample_rate()).with_lead(self.analysis_lead))
    }

    pub fn preview_signal(&self) -> Option<Signal<'_>> {
        let p = self.preview.as_ref()?;
        Some(Signal {
            data: p.as_f32()?,
            channels: p.channels(),
            rate: p.sample_rate(),
            lead_samples: self.preview_lead,
        })
    }
}

/// Samples per access unit by codec (when the index has not been built).
fn default_frame_samples(codec: &AudioCodec) -> Option<u32> {
    match codec {
        AudioCodec::Aac { .. } => Some(1024),
        AudioCodec::Ac3 | AudioCodec::Eac3 { .. } => Some(1536),
        AudioCodec::Dts { .. } => Some(512),
        _ => None,
    }
}

/// Probes `path`, picks the stream, decodes analysis (and preview) PCM
/// through the cache, and works out the decoder lead.
///
/// The lead is `frame_count · frame_samples − decoded_samples` (scaled to
/// the decode rate) less the end padding the container declares
/// ([`probe::AudioInfo::decoder_lead`]), using the `bitstream` index of the
/// demuxed stream (frame codecs) or the container's frame count. A
/// negative difference (decoder output longer than the stream) is not a
/// head lead and is only reported.
pub fn load_track(
    prober: &Prober,
    path: &Path,
    sel: &StreamSel,
    label: &str,
    with_preview: bool,
) -> Result<Track, SyncError> {
    let t = Instant::now();
    let source = prober.probe(path)?;
    let stream = sel.pick(&source).ok_or_else(|| SyncError::Stream {
        path: path.to_owned(),
        index: match sel {
            StreamSel::Index(i) => *i,
            _ => 0,
        },
        message: format!("no audio stream matches {sel:?}"),
    })?;
    let idx = stream.index;
    let audio = stream.audio.clone().ok_or_else(|| SyncError::Stream {
        path: path.to_owned(),
        index: idx,
        message: "not an audio stream".into(),
    })?;
    let mut warnings = Vec::new();
    let mut frame_samples = audio
        .frame_samples
        .or_else(|| default_frame_samples(&audio.codec));
    // The frame index of the demuxed stream is what frame copy cuts, so it
    // wins over the container's count (an MP4's sample table can list a
    // frame past its edit list that the demuxer drops).
    let mut frame_count = audio.frame_count.or(stream.frame_count);
    if audio.codec.bitstream_codec().is_some() {
        let d = prober.demux_audio(&source, idx)?;
        let ix = prober.index(&d)?;
        frame_count = Some(ix.units.len() as u64);
        frame_samples = ix.unit_samples().or(frame_samples);
    }
    let rate = audio.sample_rate;
    let expected = match (frame_count, frame_samples) {
        (Some(c), Some(n)) => Some(c * n as u64),
        _ => None,
    };

    let analysis = prober.decode(&source, idx, Purpose::Analysis)?.open()?;
    let preview = if with_preview {
        Some(prober.decode(&source, idx, Purpose::Preview)?.open()?)
    } else {
        None
    };

    // The lead in the decode's samples: what the decode lacks at its start
    // (end padding the container declares is not a lead, ffmpeg 9 leaves
    // it out).
    let lead_at = |pcm: &PcmFile| -> f64 {
        match (expected, frame_samples) {
            (Some(e), Some(n)) => {
                let scale = pcm.sample_rate() as f64 / rate.max(1) as f64;
                audio.decoder_lead(e, n, pcm.frames() as f64 / scale) * scale
            }
            _ => 0.0,
        }
    };
    let mut lead_native = 0i64;
    let mut analysis_lead = 0.0;
    let mut preview_lead = 0.0;
    if expected.is_none() {
        warnings.push(format!(
            "{label}: unknown frame count; decoded PCM assumed to start at stream sample 0"
        ));
    } else {
        let la = lead_at(&analysis);
        // Prefer the 48 kHz figure; the analysis decode is resampled.
        let native = preview
            .as_ref()
            .map_or(la * rate as f64 / analysis.sample_rate() as f64, |p| {
                lead_at(p) * rate as f64 / p.sample_rate() as f64
            });
        if native < -0.5 {
            warnings.push(format!(
                "{label}: decoded {:.0} samples more than the stream holds; \
                 assumed at the tail, lead = 0",
                -native
            ));
        } else if native > 0.5 {
            lead_native = native.round() as i64;
            analysis_lead = lead_native as f64 * analysis.sample_rate() as f64 / rate as f64;
            preview_lead = preview.as_ref().map_or(0.0, |p| {
                lead_native as f64 * p.sample_rate() as f64 / rate as f64
            });
            if (la - analysis_lead).abs() > 1.0 {
                warnings.push(format!(
                    "{label}: analysis decode lead {la:.1} differs from preview lead \
                     {analysis_lead:.1} (8 kHz samples)"
                ));
            }
            if let Some(n) = frame_samples
                && lead_native % n as i64 != 0
            {
                warnings.push(format!(
                    "{label}: decoder lead of {lead_native} samples is not a whole unit"
                ));
            }
        }
    }
    let duration_secs = match expected {
        Some(e) => e as f64 / rate as f64,
        None => analysis.duration_secs(),
    };
    let info = TrackInfo {
        label: label.to_string(),
        stream_index: idx,
        rate,
        frame_samples,
        frame_count,
        lead_samples: lead_native,
        container_delay_secs: audio.container_delay_ns as f64 / 1e9,
        duration_secs,
    };
    Ok(Track {
        source,
        info,
        analysis,
        preview,
        analysis_lead,
        preview_lead,
        warnings,
        load_secs: t.elapsed().as_secs_f64(),
    })
}

/// Cache name of a MatchMap for a reference / dub pair and parameters.
pub fn matchmap_cache_name(reference: &Track, dub: &Track, params: &SyncParams) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    // Parameters are hashed through their JSON (stable across runs).
    let mut h = DefaultHasher::new();
    serde_json::to_string(params)
        .unwrap_or_default()
        .hash(&mut h);
    // The leads of tracks whose container declares its length (MP4) are in
    // the name: their lead is worked out from it, so a map made with
    // another lead isn't reused.
    let declares = |t: &Track| {
        t.source
            .info
            .stream(t.info.stream_index)
            .and_then(|s| s.audio.as_ref())
            .is_some_and(|a| a.declared_samples.is_some())
    };
    let leads = if declares(reference) || declares(dub) {
        format!(
            "-l{}.{}",
            reference.info.lead_samples, dub.info.lead_samples
        )
    } else {
        String::new()
    };
    format!(
        "{}-s{}-{}-s{}-p{:016x}{leads}-v{MATCHMAP_VERSION}.json",
        reference.source.hash.key(),
        reference.info.stream_index,
        dub.source.hash.key(),
        dub.info.stream_index,
        h.finish()
    )
}

/// Returns the cached MatchMap or runs [`crate::analyze_tracks`] and
/// caches it (`sync/<name>.json`). The bool is true on a cache hit.
pub fn analyze_cached(
    cache: &CacheDir,
    reference: &Track,
    dub: &Track,
    params: &SyncParams,
) -> Result<(MatchMap, bool), SyncError> {
    analyze_cached_with(cache, reference, dub, params, &|_| {})
}

/// [`analyze_cached`] with the matcher's steps reported to `progress`
/// (nothing is reported on a cache hit).
pub fn analyze_cached_with(
    cache: &CacheDir,
    reference: &Track,
    dub: &Track,
    params: &SyncParams,
    progress: crate::Progress<'_>,
) -> Result<(MatchMap, bool), SyncError> {
    let name = matchmap_cache_name(reference, dub, params);
    if let Some(p) = cache.get("sync", &name)
        && let Ok(bytes) = std::fs::read(&p)
        && let Ok(mut m) = serde_json::from_slice::<MatchMap>(&bytes)
        && m.version == MATCHMAP_VERSION
    {
        m.upgrade();
        return Ok((m, true));
    }
    let map = crate::analyze_tracks_with(reference, dub, params, progress)?;
    let json = serde_json::to_vec_pretty(&map)?;
    cache.get_or_produce("sync", &name, |tmp| {
        std::fs::write(tmp, &json).map_err(|e| {
            SyncError::Pcm(pcm::PcmError::Io {
                path: tmp.to_owned(),
                source: e,
            })
        })
    })?;
    Ok((map, false))
}
