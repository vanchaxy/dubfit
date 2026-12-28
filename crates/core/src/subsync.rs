//! Subtitle sync on the session: the method cascade,
//! activity alignment (the `sync` engine), the whisper speech timeline and
//! the time map a subtitle track is muxed with.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use project::{
    Actor, MapPiece, NodeId, Op, SourceKind, StreamKind, SubReview, SubSyncMethod, SubSyncResult,
    TrackId, Treatment, split_track_id, track_id,
};
use serde::{Deserialize, Serialize};
use subs::TimeMap;
use sync::activity::{ActivityAlignment, ActivityParams, align};
use tools::whisper::{SpeechTimeline, WhisperOptions};

use crate::pipeline::Session;

/// Activity intervals `(start, end)` in seconds.
pub type Intervals = Vec<(f64, f64)>;

/// What a subtitle sync run did (also the job result).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubSyncReport {
    pub track: TrackId,
    pub result: SubSyncResult,
    pub describe: String,
    pub secs: f64,
    /// Whisper wall-clock seconds (0 when the timeline came from the cache).
    #[serde(default)]
    pub whisper_secs: Option<f64>,
}

pub(crate) fn sub_ext(codec: &str) -> &'static str {
    let c = codec.to_lowercase();
    if c.contains("pgs") || c.contains("hdmv") || c == "sup" {
        "sup"
    } else if c.contains("ass") || c.contains("ssa") || c.contains("substation") {
        "ass"
    } else {
        "srt"
    }
}

fn to_pieces(t: &TimeMap) -> Vec<MapPiece> {
    t.pieces
        .iter()
        .map(|p| MapPiece {
            src_start: p.src_start,
            src_end: p.src_end,
            out_start: p.out_start,
            scale: p.scale,
        })
        .collect()
}

pub fn time_map(pieces: &[MapPiece]) -> TimeMap {
    TimeMap {
        pieces: pieces
            .iter()
            .map(|p| subs::Piece {
                src_start: p.src_start,
                src_end: p.src_end,
                out_start: p.out_start,
                scale: p.scale,
            })
            .collect(),
    }
}

/// Share of cue time inside reference activity, for a map (verification).
pub fn confidence(cues: &[(f64, f64)], reference: &[(f64, f64)], map: &TimeMap) -> f64 {
    let mut r: Vec<(f64, f64)> = reference.to_vec();
    r.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut tot, mut hit) = (0.0, 0.0);
    for &(a, b) in cues {
        let Some((ma, mb, _)) = map.map_span(a, b) else {
            continue;
        };
        tot += mb - ma;
        let i = r.partition_point(|x| x.1 <= ma);
        for x in &r[i..] {
            if x.0 >= mb {
                break;
            }
            hit += (mb.min(x.1) - ma.max(x.0)).max(0.0);
        }
    }
    if tot > 0.0 { (hit / tot).min(1.0) } else { 0.0 }
}

/// The fit whose source file has the same name (without extension) as the
/// raw subtitle file `sid`.
pub(crate) fn linked_by_name(st: &project::ProjectState, sid: u32) -> Option<TrackId> {
    let src = st.source(sid)?;
    if src.kind != SourceKind::Subtitles {
        return None;
    }
    let stem = |p: &Path| {
        p.file_stem()
            .map(|x| x.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    let want = stem(&src.path);
    st.fit_ids().into_iter().find(|f| {
        split_track_id(f)
            .and_then(|(s, _)| st.source(s))
            .is_some_and(|a| a.id != sid && stem(&a.path) == want)
    })
}

/// The fitted audio the automatic method follows: a fitted track from the
/// same file (analysed ones first), else the fit of a raw audio file with
/// the same name (`ep01.ass` with `ep01.aac`). None for the base's own
/// subtitles.
/// A Forced (signs) subtitle track: its type is Forced, or it has no type
/// and the Forced flag (the type Track roles shows). Signs don't follow
/// speech.
pub fn is_forced_sub(st: &project::ProjectState, track: &str) -> bool {
    st.layout
        .iter()
        .find(|t| t.track == track)
        .is_some_and(|t| {
            match t
                .sub_kind
                .as_deref()
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("forced") | Some("signs") => true,
                Some("full") | Some("sdh") => false,
                _ => t.forced,
            }
        })
}

/// The method cascade for `Auto` on a state: pass-through (base), follow (a
/// fitted audio of the same file, or of a raw audio file with the same
/// name), base subtitles, base speech (never for a Forced track), manual
/// with the times as delivered.
pub fn auto_method(st: &project::ProjectState, track: &str) -> Result<SubSyncMethod> {
    let (sid, _) = split_track_id(track).ok_or_else(|| anyhow!("bad track id {track}"))?;
    if st.base == Some(sid) {
        return Ok(SubSyncMethod::PassThrough);
    }
    if let Some(fit) = auto_follow_fit(st, track) {
        return Ok(SubSyncMethod::Follow { fit });
    }
    let base_subs = st.base_source().is_some_and(|b| {
        b.streams
            .iter()
            .flatten()
            .any(|s| s.kind == StreamKind::Subtitles && track_id(b.id, s.index) != track)
    });
    if base_subs {
        return Ok(SubSyncMethod::BaseSubs { reference: None });
    }
    // Signs don't follow speech: a Forced track with nothing to follow and
    // no base subtitles keeps its times (manual, 0).
    if !is_forced_sub(st, track)
        && st
            .default_reference(crate::pool::original_lang(st).as_deref())
            .is_some()
    {
        return Ok(SubSyncMethod::Speech { reference: None });
    }
    Ok(SubSyncMethod::Manual {
        offset_ms: 0.0,
        ratio: None,
    })
}

/// The refusal of a speech sync for a Forced track, in words.
pub fn forced_speech_refusal(st: &project::ProjectState, track: &str) -> Option<String> {
    is_forced_sub(st, track).then(|| {
        format!(
            "{} is a Forced (signs) track: signs don't follow speech. Align it to the base's subtitles, link it to a dub, or keep its times as delivered.",
            crate::roles::track_name(st, track)
        )
    })
}

pub fn auto_follow_fit(st: &project::ProjectState, track: &str) -> Option<TrackId> {
    let (sid, _) = split_track_id(track)?;
    if st.base == Some(sid) {
        return None;
    }
    let fits = st.fit_ids();
    fits.iter()
        .find(|f| split_track_id(f).is_some_and(|(s, _)| s == sid) && st.fits[*f].edl.is_some())
        .or_else(|| {
            fits.iter()
                .find(|f| split_track_id(f).is_some_and(|(s, _)| s == sid))
        })
        .cloned()
        .or_else(|| linked_by_name(st, sid))
}

/// The fitted audio a subtitle track's sync follows (its method, or the
/// automatic one), when that audio has no edit list yet: the sync waits for
/// its analysis, which then syncs the subtitles.
pub fn waits_for_fit(st: &project::ProjectState, track: &str) -> Option<TrackId> {
    let m = st
        .sub_syncs
        .get(track)
        .map(|s| s.method.clone())
        .unwrap_or(SubSyncMethod::Auto);
    let fit = match m {
        SubSyncMethod::Follow { fit } | SubSyncMethod::FollowSpeech { fit } => Some(fit),
        SubSyncMethod::Auto => auto_follow_fit(st, track),
        _ => None,
    }?;
    st.fits
        .get(&fit)
        .is_some_and(|f| f.edl.is_none())
        .then_some(fit)
}

/// Merges overlapping intervals (ASS layers) so coverage counts once.
fn merged(mut v: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for x in v {
        match out.last_mut() {
            Some(l) if x.0 <= l.1 => l.1 = l.1.max(x.1),
            _ => out.push(x),
        }
    }
    out
}

impl Session {
    /// The subtitle file of a pool track: a raw file itself, or the track
    /// extracted from its container (mkvextract, cached by source hash).
    pub fn subtitle_file(&self, track: &str) -> Result<PathBuf> {
        let st = self.project.state();
        let (src, ps) = st
            .pool_stream(track)
            .ok_or_else(|| anyhow!("no pool track {track}"))?;
        let ps = ps.ok_or_else(|| anyhow!("{track}: source not probed"))?;
        if ps.kind != StreamKind::Subtitles {
            bail!("{track} is not a subtitle track");
        }
        if src.kind == SourceKind::Subtitles {
            return Ok(src.path.clone());
        }
        let probed = self.prober().probe(&src.path)?;
        let id = ps.mkv_id.unwrap_or(ps.index);
        let name = format!("{}-t{id}.{}", probed.hash.key(), sub_ext(&ps.codec));
        let path = src.path.clone();
        let tools = self.tools.clone();
        let (p, _) = self
            .cache
            .get_or_produce("subs", &name, |tmp| -> Result<()> {
                tools
                    .command(tools::ToolId::Mkvextract)?
                    .path_arg(&path)
                    .arg("tracks")
                    .prefixed_path_arg(format!("{id}:"), tmp)
                    .run_checked()?;
                Ok(())
            })?;
        Ok(p)
    }

    /// Cues (container seconds) of a pool subtitle track.
    pub fn track_cues(&self, track: &str) -> Result<Vec<(f64, f64)>> {
        let f = self.subtitle_file(track)?;
        let (_, c) = subs::file_cues(&f).with_context(|| format!("reading {}", f.display()))?;
        Ok(c.into_iter().map(|c| (c.start, c.end)).collect())
    }

    /// The base's subtitle tracks (excluding `except`).
    pub fn base_subtitle_tracks(&self, except: Option<&str>) -> Vec<TrackId> {
        let st = self.project.state();
        st.base_source()
            .map(|b| {
                b.streams
                    .iter()
                    .flatten()
                    .filter(|s| s.kind == StreamKind::Subtitles)
                    .map(|s| track_id(b.id, s.index))
                    .filter(|t| Some(t.as_str()) != except)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The method cascade for `Auto`: pass-through (base), follow (a fitted
    /// audio of the same file, or of a raw audio file with the same name),
    /// base subtitles, base speech, manual.
    pub fn resolve_sub_method(&self, track: &str, m: &SubSyncMethod) -> Result<SubSyncMethod> {
        if *m != SubSyncMethod::Auto {
            return Ok(m.clone());
        }
        auto_method(self.project.state(), track)
    }

    /// Whisper options for a speech timeline of `audio` (language from the
    /// track, model from the settings).
    fn whisper_options(&self, audio: &str) -> WhisperOptions {
        let st = self.project.state();
        let lang = st
            .pool_stream(audio)
            .and_then(|(_, p)| p.map(|p| p.lang.clone()))
            .and_then(|l| tools::whisper::lang_code(&l).map(str::to_string));
        WhisperOptions {
            model: st
                .settings
                .whisper_model
                .clone()
                .unwrap_or_else(|| "medium".into()),
            language: lang,
            ..Default::default()
        }
    }

    /// The cache name of an audio track's speech timeline.
    fn speech_cache_name(&self, audio: &str) -> Result<(String, PathBuf, u32, WhisperOptions)> {
        let st = self.project.state();
        let (src, ps) = st
            .pool_stream(audio)
            .ok_or_else(|| anyhow!("no pool track {audio}"))?;
        let ps = ps.ok_or_else(|| anyhow!("{audio}: source not probed"))?;
        if ps.kind != StreamKind::Audio {
            bail!("{audio} is not an audio track");
        }
        let o = self.whisper_options(audio);
        let probed = self.prober().probe(&src.path)?;
        let name = format!(
            "{}-s{}-{}-v1.json",
            probed.hash.key(),
            ps.index,
            o.cache_key()
        );
        Ok((name, src.path.clone(), ps.index, o))
    }

    /// The speech activity of an audio track only when its timeline is
    /// already cached (checks never start whisper).
    pub fn cached_speech_activity(&self, audio: &str) -> Option<Intervals> {
        let (name, ..) = self.speech_cache_name(audio).ok()?;
        self.cache.get("whisper", &name)?;
        self.speech_activity(audio).ok().map(|(iv, _, _)| iv)
    }

    /// The whisper speech timeline of an audio pool track (timings only,
    /// cached by source hash + stream + options). The bool is true when it
    /// came from the cache.
    pub fn speech_timeline(&self, audio: &str) -> Result<(SpeechTimeline, bool)> {
        let (name, path, index, o) = self.speech_cache_name(audio)?;
        let tools = self.tools.clone();
        let scratch = self.cache.scratch_dir("whisper")?;
        let (p, cached) = self
            .cache
            .get_or_produce("whisper", &name, |tmp| -> Result<()> {
                // 16 kHz mono PCM of the stream: whisper's own input rate.
                // Named per cache entry: parallel jobs share the folder.
                let wav = scratch.join(format!("speech-{}.wav", name.trim_end_matches(".json")));
                tools
                    .command(tools::ToolId::Ffmpeg)?
                    .args(["-v", "error", "-y", "-i"])
                    .path_arg(&path)
                    .args(["-map", &format!("0:{index}"), "-ac", "1", "-ar", "16000"])
                    .args(["-c:a", "pcm_s16le"])
                    .path_arg(&wav)
                    .run_checked()?;
                let tl = tools::whisper::run(&tools, &wav, &scratch, &o)?;
                let _ = std::fs::remove_file(&wav);
                std::fs::write(tmp, serde_json::to_vec_pretty(&tl)?)?;
                Ok(())
            })?;
        let _ = std::fs::remove_dir_all(&scratch);
        let tl: SpeechTimeline = serde_json::from_slice(&std::fs::read(&p)?)?;
        Ok((tl, cached))
    }

    /// Speech activity of an audio track in container seconds (the
    /// timeline is in stream time; the track's container delay is added).
    pub fn speech_activity(&self, audio: &str) -> Result<(Intervals, SpeechTimeline, bool)> {
        let (tl, cached) = self.speech_timeline(audio)?;
        let delay = self
            .project
            .state()
            .pool_stream(audio)
            .and_then(|(_, p)| p.map(|p| p.delay_ms / 1000.0))
            .unwrap_or(0.0);
        let iv = tl
            .intervals(0.15)
            .into_iter()
            .map(|(a, b)| (a + delay, b + delay))
            .collect();
        Ok((iv, tl, cached))
    }

    /// The best base subtitle reference for `cues`: the base subtitle track
    /// whose activity gives the highest confidence after alignment.
    fn best_base_alignment(
        &self,
        track: &str,
        cues: &[(f64, f64)],
        reference: Option<&TrackId>,
        p: &ActivityParams,
    ) -> Result<(TrackId, ActivityAlignment, Vec<String>)> {
        let cands: Vec<TrackId> = match reference {
            Some(r) => vec![r.clone()],
            None => self.base_subtitle_tracks(Some(track)),
        };
        if cands.is_empty() {
            bail!("the base has no subtitle tracks to sync {track} to");
        }
        let mut notes = Vec::new();
        let mut best: Option<(TrackId, ActivityAlignment)> = None;
        for c in cands {
            let rc = merged(self.track_cues(&c)?);
            let a = align(cues, &rc, p);
            notes.push(format!(
                "candidate reference {c} ({} cues): confidence {:.3} → {:.3}, {} segment(s)",
                rc.len(),
                a.confidence_before,
                a.confidence_after,
                a.segments.len()
            ));
            if best
                .as_ref()
                .is_none_or(|(_, b)| a.confidence_after > b.confidence_after)
            {
                best = Some((c, a));
            }
        }
        let (c, a) = best.expect("non-empty");
        Ok((c, a, notes))
    }

    /// The time map of a fitted track for subtitles of its source file.
    pub fn follow_map(&self, fit: &str) -> Result<TimeMap> {
        let st = self.project.state();
        let f = st
            .fits
            .get(fit)
            .ok_or_else(|| anyhow!("{fit} is not a fitted track"))?;
        let edl = f
            .edl
            .as_ref()
            .ok_or_else(|| anyhow!("fitted track {fit} has no EDL yet: analyse it first"))?;
        let a = f
            .analysis
            .as_ref()
            .ok_or_else(|| anyhow!("fitted track {fit} has no analysis"))?;
        let art = self
            .project
            .artifact(&a.matchmap_key)?
            .ok_or_else(|| anyhow!("MatchMap artifact {} missing", a.matchmap_key))?;
        let map: sync::MatchMap = serde_json::from_slice(&std::fs::read(&art.path)?)?;
        Ok(TimeMap::from_edl(
            edl,
            map.dub.container_delay_secs,
            map.reference.container_delay_secs,
        ))
    }

    /// Computes a subtitle sync (nothing is recorded).
    pub fn sub_sync_compute(&self, track: &str, method: &SubSyncMethod) -> Result<SubSyncReport> {
        let t0 = std::time::Instant::now();
        let m = self.resolve_sub_method(track, method)?;
        let p = ActivityParams::default();
        let cues = merged(self.track_cues(track)?);
        let mut notes = vec![format!("method {} (asked: {})", m.name(), method.name())];
        let mut whisper_secs = None;
        // Verification reference: the best base subtitle track (any method).
        let verify = |map: &TimeMap, notes: &mut Vec<String>| -> (Option<f64>, Option<f64>) {
            let bases = self.base_subtitle_tracks(Some(track));
            let mut best: Option<(f64, f64, TrackId)> = None;
            for b in bases {
                if let Ok(rc) = self.track_cues(&b) {
                    let rc = merged(rc);
                    let before = confidence(&cues, &rc, &TimeMap::shift(0.0));
                    let after = confidence(&cues, &rc, map);
                    if best.as_ref().is_none_or(|x| after > x.1) {
                        best = Some((before, after, b));
                    }
                }
            }
            match best {
                Some((b, a, t)) => {
                    notes.push(format!(
                        "verified against base subtitles {t}: confidence {b:.3} → {a:.3}"
                    ));
                    (Some(b), Some(a))
                }
                None => (None, None),
            }
        };
        let (pieces, reference, before, after, review, describe) = match &m {
            SubSyncMethod::Auto => unreachable!("resolved"),
            SubSyncMethod::PassThrough => (
                vec![],
                None,
                None,
                None,
                vec![],
                "pass-through: untouched".to_string(),
            ),
            SubSyncMethod::Follow { fit } => {
                let map = self.follow_map(fit)?;
                let (b, a) = verify(&map, &mut notes);
                let d = format!(
                    "follow fitted track {fit}: {} piece(s){}",
                    map.pieces.len(),
                    map.constant_shift()
                        .map(|c| format!(", constant shift {:+.3} ms", c * 1000.0))
                        .unwrap_or_default()
                );
                (to_pieces(&map), Some(fit.clone()), b, a, vec![], d)
            }
            SubSyncMethod::FollowSpeech { fit } => {
                // The cues against the speech of the linked audio's own
                // source (its container time), then the live fit map.
                let follow = self.follow_map(fit)?;
                let (iv, tl, cached) = self.speech_activity(fit)?;
                whisper_secs = Some(if cached { 0.0 } else { tl.run_secs });
                notes.push(format!(
                    "whisper {} ({}) of the linked audio {fit}: {} segments, {:.0} s of speech{}",
                    tl.model,
                    tl.language.as_deref().unwrap_or("auto"),
                    tl.segments.len(),
                    tl.speech_secs(),
                    if cached { " (cached)" } else { "" }
                ));
                let a = align(&cues, &iv, &ActivityParams::for_speech());
                notes.extend(a.notes.iter().cloned());
                let pieces: Vec<MapPiece> = a
                    .pieces
                    .iter()
                    .map(|x| MapPiece {
                        src_start: x.src_start,
                        src_end: x.src_end,
                        out_start: x.out_start,
                        scale: x.scale,
                    })
                    .collect();
                // Review regions in output time: through the fit map.
                let review = a
                    .low_regions
                    .iter()
                    .filter_map(|&(s, e, c)| {
                        let (s, e, _) = follow.map_span(s, e)?;
                        Some(SubReview {
                            start_secs: s,
                            end_secs: e,
                            message: format!("low cue/speech overlap {c:.2}"),
                        })
                    })
                    .collect();
                let _ = verify(&time_map(&pieces).then(&follow), &mut notes);
                (
                    pieces,
                    Some(fit.clone()),
                    Some(a.confidence_before),
                    Some(a.confidence_after),
                    review,
                    format!(
                        "speech of the linked audio {fit}, then its fit: {}",
                        a.describe()
                    ),
                )
            }
            SubSyncMethod::Manual { offset_ms, ratio } => {
                let k = ratio.map_or(1.0, |(n, d)| n as f64 / d as f64);
                let map = TimeMap {
                    pieces: vec![subs::Piece {
                        src_start: -1e9,
                        src_end: 1e9,
                        out_start: -1e9 * k + offset_ms / 1000.0,
                        scale: k,
                    }],
                };
                let (b, a) = verify(&map, &mut notes);
                (
                    to_pieces(&map),
                    None,
                    b,
                    a,
                    vec![],
                    format!("manual: offset {offset_ms:+.3} ms, ratio {k:.6}"),
                )
            }
            SubSyncMethod::BaseSubs { reference } => {
                let (r, a, n) = self.best_base_alignment(track, &cues, reference.as_ref(), &p)?;
                notes.extend(n);
                notes.extend(a.notes.iter().cloned());
                let pieces: Vec<MapPiece> = a
                    .pieces
                    .iter()
                    .map(|x| MapPiece {
                        src_start: x.src_start,
                        src_end: x.src_end,
                        out_start: x.out_start,
                        scale: x.scale,
                    })
                    .collect();
                let review = a
                    .low_regions
                    .iter()
                    .map(|&(s, e, c)| SubReview {
                        start_secs: s,
                        end_secs: e,
                        message: format!("low cue/reference overlap {c:.2}"),
                    })
                    .collect();
                (
                    pieces,
                    Some(r.clone()),
                    Some(a.confidence_before),
                    Some(a.confidence_after),
                    review,
                    format!("base subtitles {r}: {}", a.describe()),
                )
            }
            SubSyncMethod::Speech { reference } => {
                let st = self.project.state();
                let audio = match reference {
                    Some(r) => r.clone(),
                    None => st
                        .default_reference(crate::pool::original_lang(st).as_deref())
                        .ok_or_else(|| anyhow!("the base has no audio for a speech timeline"))?,
                };
                let (iv, tl, cached) = self.speech_activity(&audio)?;
                whisper_secs = Some(if cached { 0.0 } else { tl.run_secs });
                notes.push(format!(
                    "whisper {} ({}): {} segments, {} words, {:.0} s of speech{}",
                    tl.model,
                    tl.language.as_deref().unwrap_or("auto"),
                    tl.segments.len(),
                    tl.word_count(),
                    tl.speech_secs(),
                    if cached {
                        " (cached)".to_string()
                    } else {
                        format!(", whisper ran {:.1} s", tl.run_secs)
                    }
                ));
                if let Some(n) = &tl.exit_note {
                    notes.push(n.clone());
                }
                let a = align(&cues, &iv, &ActivityParams::for_speech());
                notes.extend(a.notes.iter().cloned());
                let pieces: Vec<MapPiece> = a
                    .pieces
                    .iter()
                    .map(|x| MapPiece {
                        src_start: x.src_start,
                        src_end: x.src_end,
                        out_start: x.out_start,
                        scale: x.scale,
                    })
                    .collect();
                let review = a
                    .low_regions
                    .iter()
                    .map(|&(s, e, c)| SubReview {
                        start_secs: s,
                        end_secs: e,
                        message: format!("low cue/speech overlap {c:.2}"),
                    })
                    .collect();
                // Evaluation only (not used by the sync): the same map
                // scored against the base subtitles, when there are any.
                let _ = verify(&time_map(&pieces), &mut notes);
                (
                    pieces,
                    Some(audio.clone()),
                    Some(a.confidence_before),
                    Some(a.confidence_after),
                    review,
                    format!("speech timeline of {audio}: {}", a.describe()),
                )
            }
        };
        let result = SubSyncResult {
            method: m.name().to_string(),
            reference,
            pieces,
            confidence_before: before,
            confidence_after: after,
            cues: cues.len(),
            notes,
            review,
        };
        Ok(SubSyncReport {
            track: track.to_string(),
            describe,
            result,
            secs: t0.elapsed().as_secs_f64(),
            whisper_secs,
        })
    }

    /// After `fit`'s analysis: syncs every subtitle track in the output
    /// that follows it (its method, or the automatic one) — they couldn't
    /// run before it had an edit list. Returns (track, outcome).
    pub fn sync_followers(&mut self, fit: &str) -> Vec<(TrackId, Result<String, String>)> {
        let st = self.project.state().clone();
        let tracks: Vec<TrackId> = st
            .layout
            .iter()
            .filter(|e| e.treatment == Treatment::SubSync)
            .map(|e| e.track.clone())
            .filter(|t| {
                let m = st
                    .sub_syncs
                    .get(t)
                    .map(|s| s.method.clone())
                    .unwrap_or(SubSyncMethod::Auto);
                match m {
                    SubSyncMethod::Follow { fit: f } => f == fit,
                    SubSyncMethod::Auto => auto_follow_fit(&st, t).as_deref() == Some(fit),
                    _ => false,
                }
            })
            .collect();
        tracks
            .into_iter()
            .map(|t| {
                let r = self
                    .sub_sync_run(&t, None)
                    .map(|(rep, _)| rep.describe.clone())
                    .map_err(|e| format!("{e:#}"));
                (t, r)
            })
            .collect()
    }

    /// Runs the sync of a subtitle track and accepts the result (one `Auto`
    /// node; with `method`, the method is set first in the same node).
    pub fn sub_sync_run(
        &mut self,
        track: &str,
        method: Option<SubSyncMethod>,
    ) -> Result<(SubSyncReport, NodeId)> {
        let st = self.project.state();
        let current = st
            .sub_syncs
            .get(track)
            .map(|s| s.method.clone())
            .unwrap_or(SubSyncMethod::Auto);
        let m = method.clone().unwrap_or(current);
        let rep = self.sub_sync_compute(track, &m)?;
        let mut ops = Vec::new();
        if let Some(m) = method {
            ops.push(Op::SetSubSync {
                track: track.into(),
                method: m,
            });
        }
        ops.push(Op::AcceptSubSync {
            track: track.into(),
            result: rep.result.clone(),
        });
        let node = self.apply(Op::Batch { ops }, Actor::Auto)?;
        Ok((rep, node))
    }

    /// The sync's own map, before hand edits: `None` = untouched
    /// (pass-through). A follow is recomputed from the linked fit's current
    /// edit list on every call, so later audio edits move the
    /// subtitles; a follow-from-speech result is its speech alignment
    /// followed by that live map.
    pub fn sub_base_map(&self, track: &str) -> Result<Option<TimeMap>> {
        let st = self.project.state();
        let entry = st.output_track(track);
        if entry.is_some_and(|t| t.treatment == Treatment::PassThrough) {
            return Ok(None);
        }
        let sync = st.sub_syncs.get(track);
        let method = sync
            .map(|s| s.method.clone())
            .unwrap_or(SubSyncMethod::Auto);
        match sync.and_then(|s| s.result.as_ref()) {
            Some(r) if r.method == "pass_through" => Ok(None),
            Some(r) if r.method == "follow" => {
                let fit = r
                    .reference
                    .clone()
                    .or_else(|| method.linked_fit().cloned())
                    .ok_or_else(|| anyhow!("{track}: follow result without its fit"))?;
                Ok(Some(self.follow_map(&fit)?))
            }
            Some(r) if r.method == "follow_speech" => {
                let fit = r
                    .reference
                    .clone()
                    .ok_or_else(|| anyhow!("{track}: follow result without its fit"))?;
                Ok(Some(time_map(&r.pieces).then(&self.follow_map(&fit)?)))
            }
            Some(r) => Ok(Some(time_map(&r.pieces))),
            None => match self.resolve_sub_method(track, &method)? {
                SubSyncMethod::PassThrough => Ok(None),
                SubSyncMethod::Follow { fit } => Ok(Some(self.follow_map(&fit)?)),
                other => bail!(
                    "subtitle track {track} is not synced yet (method {}): run subsync_run",
                    other.name()
                ),
            },
        }
    }

    /// The map a subtitle layout track is muxed with: `None` = untouched
    /// (pass-through), else the sync's map ([`Self::sub_base_map`]) with the
    /// track's hand edits on top.
    pub fn sub_time_map(&self, track: &str) -> Result<Option<TimeMap>> {
        let st = self.project.state();
        let edits = st
            .sub_syncs
            .get(track)
            .map(|s| s.edits.clone())
            .unwrap_or_default();
        let kept = st
            .output_track(track)
            .is_some_and(|t| t.treatment == Treatment::PassThrough);
        let base = self.sub_base_map(track)?;
        if edits.is_empty() || kept {
            return Ok(base);
        }
        let mut m = base.unwrap_or_else(|| TimeMap::shift(0.0));
        for e in &edits {
            m = m.then(&crate::subedit::edit_map(e));
        }
        Ok(Some(m))
    }

    /// Fonts an included ASS track uses (family names).
    pub fn ass_track_fonts(&self, track: &str) -> Result<Vec<(String, usize)>> {
        let f = self.subtitle_file(track)?;
        let text = String::from_utf8_lossy(&std::fs::read(&f)?).into_owned();
        let mut v = subs::ass_font_cues(&text);
        // A font only a comment line names is still listed (as before).
        for n in subs::ass_fonts(&text) {
            if !v.iter().any(|(x, _)| x.eq_ignore_ascii_case(&n)) {
                v.push((n, 0));
            }
        }
        Ok(v)
    }

    /// Family names of a source's font attachments (extracted to the cache
    /// once).
    pub fn attachment_fonts(&self, source: u32) -> Result<Vec<(u32, Vec<String>)>> {
        let st = self.project.state();
        let src = st
            .source(source)
            .ok_or_else(|| anyhow!("no source {source}"))?;
        let fonts: Vec<_> = src.attachments.iter().filter(|a| a.font).collect();
        if fonts.is_empty() {
            return Ok(vec![]);
        }
        let key = self.prober().probe(&src.path)?.hash.key();
        let mut out = Vec::new();
        let path = src.path.clone();
        for a in fonts {
            let name = format!("{key}-a{}.font", a.id);
            let tools = self.tools.clone();
            let (p, _) = self
                .cache
                .get_or_produce("fonts", &name, |tmp: &Path| -> Result<()> {
                    tools
                        .command(tools::ToolId::Mkvextract)?
                        .path_arg(&path)
                        .arg("attachments")
                        .prefixed_path_arg(format!("{}:", a.id), tmp)
                        .run_checked()?;
                    Ok(())
                })?;
            let names = crate::fonts::font_names(&std::fs::read(&p)?);
            out.push((a.id, names));
        }
        Ok(out)
    }
}
