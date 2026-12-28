//! The mux built from the output layout, the layout
//! warnings (the validator warns, never blocks) and the post-mux check of
//! every audio and subtitle track.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use mux::{
    Attachments, AudioTitle, Finding, MkvFile, MuxInput, MuxSpec, MuxTrack, RulesContext, Severity,
    StreamFacts, SubKind, SubTitle, TrackKind, VoiceType,
};
use project::{ChapterChoice, OutputTrack, StreamKind, SubSyncMethod, Treatment};
use subs::TimeMap;
use sync::{StreamSel, load_track};

use crate::pipeline::{Session, absolute, sidecar};
use crate::release::{MuxPlan, MuxReport, MuxedTrack, NamingArgs, SubPrep, TrackVerify};
use crate::roles::track_name;

/// Options of a layout mux.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct LayoutMuxOptions {
    pub out_dir: Option<PathBuf>,
    pub naming: NamingArgs,
    /// The preview: missing naming fields get placeholders and are listed
    /// in `MuxPlan::naming_missing` instead of failing the plan.
    #[serde(default)]
    pub naming_gaps: bool,
}

fn warn(rule: &str, msg: impl Into<String>) -> Finding {
    Finding {
        severity: Severity::Warn,
        rule: rule.into(),
        track: None,
        message: msg.into(),
    }
}

fn kind_of(k: StreamKind) -> TrackKind {
    match k {
        StreamKind::Video => TrackKind::Video,
        StreamKind::Audio => TrackKind::Audio,
        StreamKind::Subtitles => TrackKind::Subtitles,
    }
}

fn facts_of_file(tools: &tools::Tools, p: &Path) -> Result<StreamFacts> {
    let data = std::fs::read(p)?;
    match bitstream::scan(&data) {
        Ok(ix) => {
            StreamFacts::from_index(&ix).ok_or_else(|| anyhow!("{}: no stream facts", p.display()))
        }
        Err(_) => {
            let m = mux::identify(tools, p)?;
            let t = m
                .of_kind(TrackKind::Audio)
                .next()
                .ok_or_else(|| anyhow!("{}: no audio", p.display()))?;
            let mut f = t.facts();
            if f.bitrate_kbps.is_none() {
                let secs = m.duration_ns.unwrap_or(0) as f64 / 1e9;
                if secs > 0.0 {
                    f.bitrate_kbps = Some((data.len() as f64 * 8.0 / secs / 1000.0).round() as u32);
                }
            }
            Ok(f)
        }
    }
}

/// The automatic pages/40 title of an audio output track.
pub fn audio_title(t: &OutputTrack, f: &StreamFacts) -> String {
    let mut a = AudioTitle::new(&t.lang, f);
    if let Some(v) = t.vo_type.as_deref().and_then(VoiceType::parse) {
        a = a.with_voice(v, t.source_label.as_deref(), t.studio.as_deref());
    }
    a.to_string()
}

/// The automatic pages/40 title of a subtitle output track.
pub fn sub_title(t: &OutputTrack) -> String {
    let kind = t
        .sub_kind
        .as_deref()
        .and_then(SubKind::parse)
        .unwrap_or(if t.forced {
            SubKind::Forced
        } else {
            SubKind::Full
        });
    let mut s = SubTitle::new(&t.lang, kind);
    s.source = t.source_label.clone();
    s.translator = t.translator.clone();
    s.to_string()
}

/// [`sub_title`] in its layout: a subtitle track without a source of its
/// own whose language and kind another output subtitle track shares takes
/// the studio of its file (the studio or source of an audio output track
/// from the same file), so three "Ukrainian | Forced" tracks read
/// "Ukrainian | Forced | StudioA", "… | Studio Two".
pub fn sub_title_in(t: &OutputTrack, layout: &[OutputTrack]) -> String {
    sub_title_with(t, layout, None)
}

/// The studio in a dub's file name: the words after the episode
/// ("Show.S01E02.Studio.Two.mkv" → "Studio Two"), technical words left out;
/// None without an episode token.
pub fn studio_of_file_name(name: &str) -> Option<String> {
    // Either separator: a Windows path read anywhere.
    let base = name.rsplit(['/', '\\']).next()?;
    let stem = base.rsplit_once('.').map_or(base, |x| x.0).to_string();
    let words: Vec<&str> = stem
        .split(['.', '_', ' '])
        .filter(|w| !w.is_empty())
        .collect();
    let ep = words.iter().position(|w| {
        let l = w.to_ascii_lowercase();
        let b = l.as_bytes();
        b.len() >= 4
            && b[0] == b's'
            && l[1..].contains('e')
            && l[1..].chars().all(|c| c.is_ascii_digit() || c == 'e')
    })?;
    let tech = |w: &str| {
        let l = w.to_ascii_lowercase();
        l.ends_with('p') && l[..l.len() - 1].chars().all(|c| c.is_ascii_digit())
            || [
                "web", "web-dl", "webrip", "bluray", "bdrip", "x264", "x265", "h264", "aac", "ukr",
                "ua",
            ]
            .contains(&l.as_str())
    };
    let rest: Vec<&str> = words[ep + 1..]
        .iter()
        .copied()
        .take_while(|w| !tech(w))
        .collect();
    (!rest.is_empty()).then(|| rest.join(" "))
}

/// The file name of a track's source.
pub type FileOf<'a> = &'a dyn Fn(&str) -> Option<String>;

/// [`sub_title_in`] with the file name of each source (`file_of(track)`)
/// as the last way to name the studio.
pub fn sub_title_with(
    t: &OutputTrack,
    layout: &[OutputTrack],
    file_of: Option<FileOf<'_>>,
) -> String {
    if t.source_label.is_some() || t.title.is_some() {
        return sub_title(t);
    }
    let kind = |x: &OutputTrack| {
        x.sub_kind
            .clone()
            .unwrap_or_else(|| {
                if x.forced {
                    "forced".into()
                } else {
                    "full".into()
                }
            })
            .to_lowercase()
    };
    let twins = layout
        .iter()
        .filter(|x| {
            x.kind == StreamKind::Subtitles
                && x.track != t.track
                && mux::lang::same(&x.lang, &t.lang)
                && kind(x) == kind(t)
        })
        .count();
    if twins == 0 {
        return sub_title(t);
    }
    let file = |id: &str| id.split(':').next().map(str::to_string);
    let studio = layout
        .iter()
        .filter(|x| x.kind == StreamKind::Audio && file(&x.track) == file(&t.track))
        .find_map(|x| x.studio.clone().or_else(|| x.source_label.clone()))
        .or_else(|| {
            file_of
                .and_then(|f| f(&t.track))
                .and_then(|n| studio_of_file_name(&n))
        });
    match studio {
        Some(st) => {
            let mut x = t.clone();
            x.source_label = Some(st);
            sub_title(&x)
        }
        None => sub_title(t),
    }
}

struct Inputs {
    list: Vec<MuxInput>,
}

impl Inputs {
    /// Index of the input reading `path` (added on first use).
    fn of(&mut self, path: &Path) -> usize {
        if let Some(i) = self.list.iter().position(|x| x.path == path) {
            return i;
        }
        self.list.push(MuxInput {
            path: path.to_owned(),
            tracks: vec![],
            chapters: false,
            attachments: Attachments::None,
            global_tags: false,
            track_tags_off: vec![],
            track_tags: vec![],
        });
        self.list.len() - 1
    }
    /// A separate input for a file that must not share (rendered ES,
    /// shifted subtitles).
    fn own(&mut self, path: &Path) -> usize {
        self.list.push(MuxInput {
            path: path.to_owned(),
            tracks: vec![],
            chapters: false,
            attachments: Attachments::None,
            global_tags: false,
            track_tags_off: vec![],
            track_tags: vec![],
        });
        self.list.len() - 1
    }
}

/// Tolerance of a kept subtitle track's cue times after the mux (ASS keeps
/// centiseconds).
pub const KEPT_CUE_TOL_MS: f64 = 10.0;

/// A kept subtitle track's muxed cues against its source's.
#[derive(Debug, Clone, PartialEq)]
pub struct KeptCues {
    /// Median start difference (muxed − source) of the paired cues.
    pub median_ms: Option<f64>,
    /// Largest start or end difference.
    pub max_ms: f64,
    /// Same cue count and every difference within `KEPT_CUE_TOL_MS`.
    pub pass: bool,
}

/// Pairs the muxed and the source cues in time order and measures how far
/// they moved.
pub fn kept_cues_check(muxed: &[(f64, f64)], source: &[(f64, f64)]) -> KeptCues {
    let sorted = |v: &[(f64, f64)]| {
        let mut v = v.to_vec();
        v.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        v
    };
    let (m, s) = (sorted(muxed), sorted(source));
    let mut starts = Vec::new();
    let mut max_ms: f64 = 0.0;
    for (a, b) in m.iter().zip(&s) {
        let ds = (a.0 - b.0) * 1000.0;
        let de = (a.1 - b.1) * 1000.0;
        starts.push(ds);
        max_ms = max_ms.max(ds.abs()).max(de.abs());
    }
    let median_ms = (!starts.is_empty()).then(|| sync::stats::median(&starts));
    KeptCues {
        median_ms,
        max_ms,
        pass: !m.is_empty() && m.len() == s.len() && max_ms <= KEPT_CUE_TOL_MS,
    }
}

impl Session {
    /// Warnings about the layout before a mux (none block).
    pub fn layout_check(&self) -> Vec<Finding> {
        let st = self.project.state();
        let mut v = Vec::new();
        let videos = st
            .layout
            .iter()
            .filter(|t| t.kind == StreamKind::Video)
            .count();
        if videos != 1 {
            v.push(warn(
                "output layout",
                if videos == 0 {
                    "No video in the output — the release keeps the base video.".to_string()
                } else {
                    format!(
                        "{} videos in the output — the release keeps one.",
                        if videos == 2 {
                            "Two".to_string()
                        } else {
                            videos.to_string()
                        }
                    )
                },
            ));
        }
        if st.layout.iter().all(|t| t.kind != StreamKind::Audio) {
            v.push(warn("output layout", "No audio in the output."));
        }
        for (name, n) in self.sub_ads_open() {
            v.push(warn(
                "pages/4 §3.3",
                format!(
                    "{name}: {n} subtitle ad {} to check.",
                    if n == 1 { "finding" } else { "findings" }
                ),
            ));
        }
        for k in [StreamKind::Audio, StreamKind::Subtitles] {
            let d = st
                .layout
                .iter()
                .filter(|t| t.kind == k && t.default)
                .count();
            if d > 1 {
                v.push(warn(
                    "pages/4 §5.4.11",
                    if k == StreamKind::Audio {
                        "Only the first audio may be Default.".to_string()
                    } else {
                        "Only one subtitle track may be Default.".to_string()
                    },
                ));
            }
        }
        for t in &st.layout {
            match &t.treatment {
                Treatment::Fit => {
                    if let Some(f) = st.fits.get(&t.track) {
                        if f.edl.is_none() {
                            v.push(warn(
                                "output layout",
                                format!("{} isn't analyzed yet.", track_name(st, &t.track)),
                            ));
                        } else if f.unresolved_review().count() > 0 {
                            v.push(warn("output layout", {
                                let n = f.unresolved_review().count();
                                format!(
                                    "{}: {n} {} to check.",
                                    track_name(st, &t.track),
                                    if n == 1 { "thing" } else { "things" }
                                )
                            }));
                        } else if self.rendered_for(&t.track).is_err() {
                            v.push(warn(
                                "output layout",
                                format!("{} isn't rendered yet.", track_name(st, &t.track)),
                            ));
                        }
                    }
                }
                Treatment::SubSync => {
                    let s = st.sub_syncs.get(&t.track);
                    let synced = s.is_some_and(|s| s.result.is_some());
                    let follow = s.is_none_or(|s| {
                        matches!(s.method, SubSyncMethod::Auto | SubSyncMethod::Follow { .. })
                    });
                    if !synced && !follow {
                        v.push(warn(
                            "subtitle sync",
                            format!("{} isn't synced yet.", track_name(st, &t.track)),
                        ));
                    }
                    if let Some(r) = s.and_then(|s| s.result.as_ref())
                        && !r.review.is_empty()
                    {
                        v.push(warn(
                            "subtitle sync",
                            format!(
                                "{}: {} unsure — check {}.",
                                track_name(st, &t.track),
                                if r.review.len() == 1 {
                                    "1 stretch is".to_string()
                                } else {
                                    format!("{} stretches are", r.review.len())
                                },
                                if r.review.len() == 1 { "it" } else { "them" }
                            ),
                        ));
                    }
                }
                Treatment::Derived { from, .. } => {
                    if st.output_track(from).is_none() {
                        v.push(warn(
                            "mux",
                            format!(
                                "{} has no main track in the output.",
                                track_name(st, &t.track)
                            ),
                        ));
                    }
                }
                Treatment::PassThrough => {}
            }
            if t.kind == StreamKind::Audio && t.forced {
                v.push(warn(
                    "pages/4 §5.4.11",
                    format!(
                        "{} is Forced — audio is never Forced.",
                        track_name(st, &t.track)
                    ),
                ));
            }
        }
        v
    }

    /// Builds the mux from the layout (nothing runs).
    pub fn layout_mux_plan(&self, o: &LayoutMuxOptions) -> Result<MuxPlan> {
        let st = self.project.state().clone();
        if st.layout.is_empty() {
            bail!("the output layout is empty: include tracks first");
        }
        let base_src = st
            .base_source()
            .cloned()
            .ok_or_else(|| anyhow!("no base source"))?;
        let mut mkvs: BTreeMap<u32, MkvFile> = BTreeMap::new();
        let mut identify = |sid: u32, path: &Path| -> Result<MkvFile> {
            if let Some(m) = mkvs.get(&sid) {
                return Ok(m.clone());
            }
            let m = mux::identify(&self.tools, path)?;
            mkvs.insert(sid, m.clone());
            Ok(m)
        };
        let base_mkv = identify(base_src.id, &base_src.path)?;
        let saved: NamingArgs = self
            .project
            .meta("naming")?
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default();
        let original = crate::pool::original_lang(&st);
        let first_ukr = st
            .layout
            .iter()
            .find(|t| t.kind == StreamKind::Audio && mux::lang::same(&t.lang, "ukr"));
        let naming = o.naming.clone().or(&saved).or(&NamingArgs {
            voice: first_ukr.and_then(|t| t.vo_type.clone()),
            dub_source: first_ukr.and_then(|t| t.source_label.clone()),
            studio: first_ukr.and_then(|t| t.studio.clone()),
            original_lang: original.clone(),
            ..Default::default()
        });
        let mut notes = Vec::new();
        let mut findings = self.layout_check();
        let mut inputs = Inputs { list: vec![] };
        let base_in = inputs.of(&base_src.path);
        let mut order: Vec<(usize, u32)> = Vec::new();
        let mut titles = Vec::new();
        let mut tracks: Vec<MuxedTrack> = Vec::new();
        let mut fitted_ids = Vec::new();
        let mut sub_preps = Vec::new();
        let mut best_ukr: Option<StreamFacts> = None;
        let mut first_audio: Option<StreamFacts> = None;
        let mut ass_tracks: Vec<(u32, String)> = Vec::new();
        let mut track_refs: Vec<crate::mux_extras::TrackRef> = Vec::new();
        for t in &st.layout {
            let pool = st.pool_stream(&t.track);
            let (input, id, sync_ms, facts): (usize, u32, Option<i64>, Option<StreamFacts>) =
                match &t.treatment {
                    Treatment::Fit => {
                        let r = self.rendered_for(&t.track)?;
                        let f = facts_of_file(&self.tools, &r.output)?;
                        let ms = r.ref_container_delay_secs * 1000.0;
                        if (ms - ms.round()).abs() > 1e-6 {
                            notes.push(format!(
                                "{}: reference container delay {ms:.3} ms rounded for --sync",
                                t.track
                            ));
                        }
                        (inputs.own(&r.output), 0, Some(ms.round() as i64), Some(f))
                    }
                    Treatment::Derived { from, .. } => {
                        let r = self.rendered_for(from)?;
                        let c = r.compat.ok_or_else(|| {
                            anyhow!("{from}: its render made no compatibility track")
                        })?;
                        let f = facts_of_file(&self.tools, &c)?;
                        let ms = (r.ref_container_delay_secs * 1000.0).round() as i64;
                        (inputs.own(&c), 0, Some(ms), Some(f))
                    }
                    Treatment::PassThrough | Treatment::SubSync => {
                        let (src, ps) = pool.ok_or_else(|| anyhow!("no pool track {}", t.track))?;
                        let ps = ps.ok_or_else(|| anyhow!("{}: source not probed", t.track))?;
                        let mkv = identify(src.id, &src.path)?;
                        let mid = ps.mkv_id.unwrap_or(ps.index);
                        let facts = mkv.track(mid).map(|m| m.facts());
                        let map = if t.treatment == Treatment::SubSync
                            && t.kind == StreamKind::Subtitles
                        {
                            self.sub_time_map(&t.track)?
                        } else {
                            None
                        };
                        // Ad removal and texts edited by hand rewrite the
                        // track, kept ones too.
                        let removal = if t.kind == StreamKind::Subtitles {
                            self.sub_rewrite(&t.track).unwrap_or_default()
                        } else {
                            subs::Removal::default()
                        };
                        let constant = map.as_ref().and_then(|m| m.constant_shift());
                        match (map, removal.is_empty()) {
                            (None, true) => (inputs.of(&src.path), mid, None, facts),
                            (Some(_), true) if constant.is_some() => (
                                inputs.of(&src.path),
                                mid,
                                constant.map(|c| (c * 1000.0).round() as i64),
                                facts,
                            ),
                            (m, _) => {
                                let extracted = self.subtitle_file(&t.track)?;
                                let ext = crate::subsync::sub_ext(&ps.codec);
                                let shifted = self.cache.path(
                                    "subs",
                                    &format!(
                                        "layout-{}-h{}.shifted.{ext}",
                                        t.track.replace(':', "_"),
                                        self.project.head()
                                    ),
                                )?;
                                if !removal.drop.is_empty() || !removal.trim.is_empty() {
                                    notes.push(format!(
                                        "{}: {} subtitle event(s) removed and {} trimmed as ads",
                                        t.track,
                                        removal.drop.len(),
                                        removal.trim.len()
                                    ));
                                }
                                if !removal.text.is_empty() {
                                    notes.push(format!(
                                        "{}: {} cue text(s) edited by hand",
                                        t.track,
                                        removal.text.len()
                                    ));
                                }
                                sub_preps.push(SubPrep {
                                    dub_track: mid,
                                    extracted,
                                    shifted: shifted.clone(),
                                    map: Some(m.unwrap_or_else(|| TimeMap::shift(0.0))),
                                    removal,
                                });
                                (inputs.own(&shifted), 0, None, facts)
                            }
                        }
                    }
                };
            {
                let from_src = pool
                    .map(|(src, _)| (src.id, src.path.clone()))
                    .filter(|(_, p)| inputs.list[input].path == *p);
                let uid = match &from_src {
                    Some((sid, p)) => identify(*sid, p)?.track(id).and_then(|m| m.uid),
                    None => None,
                };
                track_refs.push(crate::mux_extras::TrackRef {
                    track: t.track.clone(),
                    words: track_name(&st, &t.track),
                    input,
                    mkv_id: id,
                    source: from_src.map(|(_, p)| p),
                    uid,
                });
            }
            if t.kind == StreamKind::Subtitles
                && let Some((src, Some(ps))) = pool
                && matches!(ps.codec.as_str(), "ass" | "ssa")
            {
                ass_tracks.push((src.id, t.track.clone()));
            }
            let name = match (&t.title, t.kind) {
                (Some(x), _) => Some(x.clone()),
                (None, StreamKind::Audio) => {
                    let f = facts.clone().unwrap_or(StreamFacts {
                        format: String::new(),
                        channels: String::new(),
                        bitrate_kbps: None,
                    });
                    // A pass-through track keeps a valid title of its own.
                    let own = pool
                        .and_then(|(_, p)| p.and_then(|p| p.title.clone()))
                        .filter(|_| t.treatment == Treatment::PassThrough)
                        .and_then(|x| AudioTitle::parse(&x).ok())
                        .filter(|x| x.check_facts(&f).is_empty())
                        .map(|x| x.to_string());
                    Some(own.unwrap_or_else(|| audio_title(t, &f)))
                }
                (None, StreamKind::Subtitles) => {
                    let file = |id: &str| st.pool_stream(id).map(|(s, _)| s.file_name());
                    Some(sub_title_with(
                        t,
                        &st.layout.iter().cloned().collect::<Vec<_>>(),
                        Some(&file),
                    ))
                }
                (None, StreamKind::Video) => {
                    pool.and_then(|(_, p)| p.and_then(|p| p.title.clone()))
                }
            };
            if t.kind == StreamKind::Audio
                && let Some(f) = &facts
            {
                if first_audio.is_none() {
                    first_audio = Some(f.clone());
                }
                if best_ukr.is_none() && mux::lang::same(&t.lang, "ukr") {
                    best_ukr = Some(f.clone());
                }
            }
            let out_id = order.len() as u32;
            if matches!(t.treatment, Treatment::Fit | Treatment::Derived { .. }) {
                fitted_ids.push(out_id);
            }
            inputs.list[input].tracks.push(MuxTrack {
                id,
                kind: kind_of(t.kind),
                lang: t.lang.clone(),
                name: name.clone(),
                default: t.default,
                forced: t.forced,
                commentary: t.commentary,
                sync_ms,
            });
            order.push((input, id));
            titles.push(format!(
                "#{out_id} {:?} [{}] {}: {}{}{}{}",
                t.kind,
                t.treatment.name(),
                t.track,
                name.clone().unwrap_or_default(),
                if t.default { " [Default]" } else { "" },
                if t.forced { " [Forced]" } else { "" },
                sync_ms
                    .map(|m| format!(" [--sync {m}]"))
                    .unwrap_or_default()
            ));
            tracks.push(MuxedTrack {
                out_id,
                track: t.track.clone(),
                treatment: t.treatment.name().into(),
                kind: format!("{:?}", t.kind).to_lowercase(),
                lang: t.lang.clone(),
                title: name,
            });
        }
        // Attachments: the base's fonts (and the attachments the user
        // keeps), plus the fonts included ASS tracks need from their own
        // sources or the user's font files.
        let ex = st.mux_extras.clone();
        let mut base_keep: Vec<u32> = base_mkv
            .attachments
            .iter()
            .filter(|a| a.is_font() || ex.keep_attachments.contains(&a.id))
            .map(|a| a.id)
            .collect();
        base_keep.sort_unstable();
        for a in base_mkv
            .attachments
            .iter()
            .filter(|a| !base_keep.contains(&a.id))
        {
            notes.push(format!("attachment '{}' of the base left out", a.file_name));
        }
        inputs.list[base_in].attachments = Attachments::Ids(base_keep);
        let base_names: Vec<String> = self
            .attachment_fonts(base_src.id)
            .unwrap_or_default()
            .into_iter()
            .flat_map(|(_, n)| n)
            .collect();
        findings.extend(self.sub_ads_rule_check());
        let (user_fonts, font_findings) = self.user_fonts(&ex);
        findings.extend(font_findings);
        let mut user_used = vec![false; user_fonts.len()];
        let mut font_lines: Vec<crate::mux_extras::FontLine> = Vec::new();
        let mut extra: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (sid, track) in &ass_tracks {
            let used = match self.ass_track_fonts(track) {
                Ok(u) => u,
                Err(e) => {
                    notes.push(format!("{track}: fonts not read ({e:#})"));
                    continue;
                }
            };
            let words = track_name(&st, track);
            // The track's own source first, then any other source of the
            // pool (a raw .ass file has no attachments of its own).
            let mut theirs: Vec<(u32, u32, Vec<String>)> = Vec::new();
            let mut order: Vec<u32> = vec![*sid];
            order.extend(
                st.sources
                    .iter()
                    .map(|x| x.id)
                    .filter(|x| x != sid && *x != base_src.id),
            );
            for o in order {
                if o == base_src.id {
                    continue;
                }
                for (aid, names) in self.attachment_fonts(o).unwrap_or_default() {
                    theirs.push((o, aid, names));
                }
            }
            for (m, cues) in used {
                let usage = crate::mux_extras::FontUse {
                    track: words.clone(),
                    cues,
                };
                if let Some(l) = font_lines
                    .iter_mut()
                    .find(|l| crate::fonts::same_font(&l.name, &m))
                {
                    if !l.tracks.contains(&words) {
                        l.tracks.push(words.clone());
                        l.uses.push(usage);
                    }
                    continue;
                }
                let mut line = crate::mux_extras::FontLine {
                    name: m.clone(),
                    tracks: vec![words.clone()],
                    uses: vec![usage],
                    ..Default::default()
                };
                if base_names.iter().any(|b| crate::fonts::same_font(b, &m)) {
                    line.status = "attached".into();
                    line.from = Some("the base".into());
                } else if let Some((from, aid, _)) = theirs
                    .iter()
                    .find(|(_, _, names)| names.iter().any(|n| crate::fonts::same_font(n, &m)))
                {
                    let v = extra.entry(*from).or_default();
                    if !v.contains(aid) {
                        v.push(*aid);
                    }
                    notes.push(format!(
                        "font '{m}' for {track} attached from source #{from} (attachment {aid})"
                    ));
                    line.status = "attached".into();
                    line.from = st.source(*from).map(|s| s.file_name());
                } else if let Some(k) = user_fonts
                    .iter()
                    .position(|(_, _, names)| names.iter().any(|n| crate::fonts::same_font(n, &m)))
                {
                    user_used[k] = true;
                    line.status = "attached".into();
                    line.from = user_fonts[k]
                        .0
                        .file_name()
                        .map(|x| x.to_string_lossy().into_owned());
                    line.file = Some(user_fonts[k].0.clone());
                } else if crate::fonts::is_core_font(&m) {
                    line.status = "system".into();
                    findings.push(Finding {
                        severity: Severity::Info,
                        rule: "subtitle sync".into(),
                        track: None,
                        message: format!(
                            "Subtitles use the Windows font '{m}', which players have; it isn't attached."
                        ),
                    });
                } else {
                    line.status = "missing".into();
                    findings.push(warn(
                        "subtitle sync",
                        format!("Subtitles use the font '{m}', which is in none of the files."),
                    ));
                }
                font_lines.push(line);
            }
        }
        let mut attach: Vec<mux::AttachFile> = Vec::new();
        for (k, (p, mime, names)) in user_fonts.iter().enumerate() {
            let name = p
                .file_name()
                .map(|x| x.to_string_lossy().into_owned())
                .unwrap_or_else(|| "font".into());
            attach.push(mux::AttachFile {
                path: p.clone(),
                name: name.clone(),
                mime: (*mime).into(),
            });
            if !user_used[k] {
                font_lines.push(crate::mux_extras::FontLine {
                    name: names.first().cloned().unwrap_or_else(|| name.clone()),
                    status: "unused".into(),
                    from: Some(name.clone()),
                    tracks: vec![],
                    uses: vec![],
                    file: Some(p.clone()),
                });
                findings.push(Finding {
                    severity: Severity::Info,
                    rule: "fonts".into(),
                    track: None,
                    message: format!(
                        "The font file {name} is attached but not used by the subtitles."
                    ),
                });
            }
        }
        let (mut attach_lines, mut junk) = self.attachment_part(&ex, &base_mkv);
        for (sid, ids) in &extra {
            let src = st.source(*sid).expect("source");
            for a in src.attachments.iter().filter(|a| ids.contains(&a.id)) {
                attach_lines.push(crate::mux_extras::AttachLine {
                    name: a.file_name.clone(),
                    mime: a.content_type.clone(),
                    from: src.file_name(),
                    kind: "font".into(),
                    kept: true,
                    id: None,
                });
            }
        }
        for f in &attach {
            attach_lines.push(crate::mux_extras::AttachLine {
                name: f.name.clone(),
                mime: f.mime.clone(),
                from: "your file".into(),
                kind: "font".into(),
                kept: true,
                id: None,
            });
        }
        for (sid, ids) in extra {
            let p = st.source(sid).map(|s| s.path.clone()).expect("source");
            let i = inputs.of(&p);
            inputs.list[i].attachments = Attachments::Ids(ids);
        }
        // Covers.
        let (cover_lines, cover_files, cover_findings) = self.cover_part(&ex, Some(&base_mkv));
        findings.extend(cover_findings);
        for f in &cover_files {
            attach_lines.push(crate::mux_extras::AttachLine {
                name: f.name.clone(),
                mime: f.mime.clone(),
                from: f
                    .path
                    .file_name()
                    .map(|x| x.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                kind: "cover".into(),
                kept: true,
                id: None,
            });
        }
        attach.splice(0..0, cover_files);
        // Chapters (an edited list replaces them, below).
        match &st.chapters {
            _ if ex.chapters.is_some() => {}
            ChapterChoice::Base => {
                inputs.list[base_in].chapters = true;
                if base_mkv.chapters == 0 {
                    notes.push("the base has no chapters".into());
                }
            }
            ChapterChoice::Source { source } => {
                let p = st
                    .source(*source)
                    .map(|s| s.path.clone())
                    .ok_or_else(|| anyhow!("no source {source}"))?;
                let i = inputs.of(&p);
                inputs.list[i].chapters = true;
            }
            ChapterChoice::None => notes.push("chapters: none".into()),
        }
        // Naming.
        let facts = best_ukr
            .or(first_audio)
            .ok_or_else(|| anyhow!("the output has no audio track"))?;
        let video = self.video_facts_of(&base_src.path);
        let detail = crate::release::naming_detail(
            &naming,
            &base_mkv,
            &facts,
            &crate::release::NamingInputs {
                video: video.as_ref(),
                default_tag: st.settings.release_tag.as_deref(),
            },
        );
        if !o.naming_gaps && !detail.missing.is_empty() {
            bail!("{}", crate::release::naming_missing_words(&detail.missing));
        }
        let release = detail.release.clone();
        let naming_missing = detail.missing.clone();
        let file_name = release.file_name("mkv");
        let out_dir = match &o.out_dir {
            Some(d) => absolute(d)?,
            None => self
                .project
                .path()
                .parent()
                .unwrap_or(Path::new("."))
                .to_owned(),
        };
        let mkv_title = if release.is_series() {
            let l = release.episode_label().unwrap_or_default();
            match naming
                .episode_name
                .as_ref()
                .or(detail.episode_name.as_ref())
                .filter(|n| !n.is_empty())
            {
                Some(n) => format!("{l} {n}"),
                None => l,
            }
        } else {
            release.release()
        };
        let settings = &st.settings;
        let ids = mux::GlobalIds {
            imdb: settings.imdb.clone(),
            tmdb: settings.tmdb.clone(),
            tvdb: settings.tvdb.clone(),
        };
        // Chapters edited here, tags.
        let duration = base_mkv.duration_ns.map(|n| n as f64 / 1e9);
        let (mut report, chapters_xml, chapter_findings) = self.chapter_part(&ex, duration);
        findings.extend(chapter_findings);
        let mut write_files: Vec<(PathBuf, String)> = Vec::new();
        let chapters_path = match chapters_xml {
            Some(x) => {
                let p = self.cache.path("chapters", &format!("{file_name}.xml"))?;
                write_files.push((p.clone(), x));
                Some(p)
            }
            None => None,
        };
        let id_tags = ids.simple_tags(release.is_series())?;
        let tags = self.tags_part(
            &ex,
            &base_src.path,
            &track_refs,
            &id_tags,
            release.is_series(),
        );
        let (global_tags, global_tags_xml) = match &tags.global {
            None => (None, None),
            Some(groups) => {
                let xml = mux::tags::tags_xml(groups);
                let p = self.cache.path("tags", &format!("{file_name}.xml"))?;
                (Some(p), Some(xml))
            }
        };
        for (input, mkv_id, xml) in &tags.per_track {
            let p = self
                .cache
                .path("tags", &format!("{file_name}.in{input}-t{mkv_id}.xml"))?;
            let inp = &mut inputs.list[*input];
            inp.track_tags_off.push(*mkv_id);
            if let Some(xml) = xml {
                write_files.push((p.clone(), xml.clone()));
                inp.track_tags.push((*mkv_id, p));
            }
        }
        junk.extend(crate::mux_extras::junk_tags(&tags.lines));
        report.cover = cover_lines;
        report.base_images = crate::mux_extras::base_images(&base_mkv);
        report.tags = tags.lines;
        report.fonts_report = font_lines;
        report.attachments_list = attach_lines;
        report.junk = junk;
        let spec = MuxSpec {
            output: out_dir.join(&file_name),
            title: Some(mkv_title.clone()),
            inputs: inputs.list,
            order,
            global_tags,
            chapters: chapters_path,
            attach,
        };
        spec.validate()?;
        Ok(MuxPlan {
            spec,
            release,
            file_name,
            mkv_title,
            titles,
            notes,
            fitted_output_id: fitted_ids.first().copied().unwrap_or(0),
            original_lang: original,
            naming,
            sub_preps,
            global_tags_xml,
            layout_tracks: tracks,
            fitted_ids,
            findings,
            naming_missing: naming_missing.iter().map(|x| x.to_string()).collect(),
            naming_suggested: detail.suggested,
            naming_conflicts: detail.conflicts,
            audio_needed: detail.audio_needed,
            audio_reason: detail.audio_reason,
            audio_value: detail.audio_value,
            extras: report,
            write_files,
        })
    }

    /// Runs a layout mux: shifts subtitles, runs mkvmerge + mkvpropedit,
    /// validates (warnings never block) and checks every track.
    pub fn layout_mux_run(&self, plan: &MuxPlan, verify: bool) -> Result<MuxReport> {
        if let (Some(p), Some(x)) = (&plan.spec.global_tags, &plan.global_tags_xml) {
            std::fs::write(p, x).with_context(|| format!("writing {}", p.display()))?;
        }
        for (p, x) in &plan.write_files {
            std::fs::write(p, x).with_context(|| format!("writing {}", p.display()))?;
        }
        for p in &plan.sub_preps {
            let map = p
                .map
                .as_ref()
                .ok_or_else(|| anyhow!("layout subtitle prep without a map"))?;
            let r = subs::shift_file_with(&p.extracted, &p.shifted, map, &p.removal)?;
            if r.events_out == 0 {
                bail!(
                    "{}: every subtitle event fell into a cut",
                    p.extracted.display()
                );
            }
        }
        let run = plan.spec.run(&self.tools)?;
        self.project
            .set_meta("naming", &serde_json::to_string(&plan.naming)?)?;
        self.project
            .set_meta("mux_output", &plan.spec.output.to_string_lossy())?;
        let file = mux::identify(&self.tools, &plan.spec.output)?;
        let (file, after) = self.after_mux(&plan.spec.output, file, Some(&plan.release))?;
        let ctx = RulesContext {
            original_lang: plan.original_lang.clone(),
            release: Some(plan.release.clone()),
            fitted_audio: plan.fitted_ids.clone(),
            is_remux: plan.release.kind.contains("Remux"),
        };
        let mut validation = mux::validate(&file, &ctx);
        validation.findings.extend(plan.findings.iter().cloned());
        validation.findings.extend(after.findings());
        let tracks = if verify {
            self.verify_muxed(plan, &file)?
        } else {
            vec![]
        };
        let rep = MuxReport {
            plan: plan.clone(),
            run,
            validation,
            sync: None,
            tracks,
            after_mux: after,
        };
        std::fs::write(
            sidecar(&plan.spec.output, "mux.json"),
            serde_json::to_vec_pretty(&rep)?,
        )?;
        Ok(rep)
    }

    /// Post-mux check of every audio track (the `sync` engine against the
    /// base reference, in container time) and every subtitle track (cue
    /// activity against the base subtitles or the speech timeline).
    pub fn verify_muxed(&self, plan: &MuxPlan, muxed: &MkvFile) -> Result<Vec<TrackVerify>> {
        let st = self.project.state();
        let original = crate::pool::original_lang(st);
        let base_ref = st
            .default_reference(original.as_deref())
            .ok_or_else(|| anyhow!("the base has no reference audio"))?;
        let rref = st.stream_ref(&base_ref).expect("pool track");
        let prober = self.prober();
        let r = load_track(
            &prober,
            &rref.path,
            &StreamSel::parse(&rref.stream),
            "ref",
            true,
        )?;
        let mut out = Vec::new();
        for mt in &plan.layout_tracks {
            let t = st.output_track(&mt.track);
            match mt.kind.as_str() {
                "audio" => {
                    let d = load_track(
                        &prober,
                        &muxed.path,
                        &StreamSel::Index(mt.out_id),
                        "muxed",
                        true,
                    )?;
                    let fit_analysis = st.fits.get(&mt.track).and_then(|f| f.analysis.as_ref());
                    let m =
                        sync::analyze_tracks(&r, &d, &crate::drift::check_params(fit_analysis))?;
                    let n = d.info.frame_samples.unwrap_or(1024).max(1024);
                    // Expected: the fit's EDL residual when it was fitted
                    // against the same reference; 0 for the reference itself.
                    // Expected: the fit's EDL residuals when it was fitted
                    // against the same reference (the median must lie in
                    // their range); 0 for the reference itself.
                    let residuals: Vec<f64> = match st.fits.get(&mt.track) {
                        Some(f) if f.reference == base_ref => f
                            .analysis
                            .as_ref()
                            .map(|a| a.residuals.iter().map(|x| x.error_ms).collect())
                            .unwrap_or_default(),
                        _ if mt.track == base_ref => vec![0.0],
                        _ => vec![],
                    };
                    let lo = residuals.iter().copied().fold(f64::INFINITY, f64::min);
                    let hi = residuals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                    let expected = (!residuals.is_empty()).then(|| sync::stats::median(&residuals));
                    // A frame-copy drift fit passes within its plan and fails
                    // above the sync tolerance.
                    let limits = crate::drift::frame_copy_plan(fit_analysis).map(|_| {
                        crate::drift::check_limits(
                            fit_analysis,
                            n,
                            d.info.rate,
                            st.settings.sync_tolerance(),
                        )
                    });
                    let (_, sum) = qc::final_sync_with(&m, n, d.info.rate, expected, limits);
                    let delta =
                        (r.info.container_delay_secs - d.info.container_delay_secs) * 1000.0;
                    let offs: Vec<f64> = m
                        .segments
                        .iter()
                        .map(|g| g.offset * 1000.0 + delta)
                        .collect();
                    let median = sum.median_ms + delta;
                    let tol = sum.tolerance_ms;
                    // A variable-speed fit re-encodes everything: its
                    // anchors keep the source's time-stretch jitter, so the
                    // median is judged against the tolerance, not the
                    // (sample-exact, ≈ 0) EDL residuals.
                    let variable = st
                        .fits
                        .get(&mt.track)
                        .and_then(|f| f.edl.as_ref())
                        .is_some_and(|e| e.mode == edl::Mode::Variable);
                    let slack = if variable || limits.is_some() {
                        tol
                    } else {
                        1.0
                    };
                    let pass = !offs.is_empty()
                        && offs.iter().all(|o| o.abs() <= tol)
                        && (residuals.is_empty() || (median >= lo - slack && median <= hi + slack));
                    out.push(TrackVerify {
                        out_id: mt.out_id,
                        track: mt.track.clone(),
                        treatment: mt.treatment.clone(),
                        kind: mt.kind.clone(),
                        lang: mt.lang.clone(),
                        title: mt.title.clone(),
                        reference: format!("base audio {base_ref}"),
                        message: format!(
                            "#{} {} ({}): container-time offset median {median:+.3} ms over {} strong anchors, segments [{}] ms{}, tolerance {tol:.2} ms: {}",
                            mt.out_id,
                            mt.track,
                            mt.treatment,
                            sum.strong_anchors,
                            offs.iter().map(|o| format!("{o:+.3}")).collect::<Vec<_>>().join(", "),
                            if residuals.len() > 1 {
                                format!(", EDL residuals {lo:+.3}…{hi:+.3} ms")
                            } else {
                                expected.map(|e| format!(", expected {e:+.3} ms")).unwrap_or_default()
                            },
                            if pass { "PASS" } else { "FAIL" }
                        ),
                        offsets_ms: offs,
                        median_ms: Some(median),
                        expected_ms: expected,
                        count: sum.strong_anchors,
                        confidence: None,
                        tolerance_ms: tol,
                        pass,
                    });
                }
                "subtitles" => {
                    let dir = self.cache.scratch_dir("verify-subs")?;
                    let codec = muxed
                        .track(mt.out_id)
                        .map(|x| x.codec.clone())
                        .unwrap_or_default();
                    let f = dir.join(format!(
                        "t{}.{}",
                        mt.out_id,
                        crate::subsync::sub_ext(&codec)
                    ));
                    self.tools
                        .command(tools::ToolId::Mkvextract)?
                        .path_arg(&muxed.path)
                        .arg("tracks")
                        .prefixed_path_arg(format!("{}:", mt.out_id), &f)
                        .run_checked()?;
                    let (_, cues) = subs::file_cues(&f)?;
                    let _ = std::fs::remove_dir_all(&dir);
                    let cues: Vec<(f64, f64)> =
                        cues.into_iter().map(|c| (c.start, c.end)).collect();
                    if t.is_some_and(|t| t.treatment == Treatment::PassThrough) {
                        // A kept track is muxed unchanged: compared cue by
                        // cue with its own source track, never aligned
                        // against another subtitle track.
                        let mut own = self.track_cues(&mt.track)?;
                        // Cues removed as ads are not expected.
                        for d in self.sub_ads_dropped_spans(&mt.track) {
                            if let Some(i) = own.iter().position(|c| {
                                (c.0 - d.0).abs() < 0.0005 && (c.1 - d.1).abs() < 0.0005
                            }) {
                                own.remove(i);
                            }
                        }
                        let k = kept_cues_check(&cues, &own);
                        out.push(TrackVerify {
                            out_id: mt.out_id,
                            track: mt.track.clone(),
                            treatment: mt.treatment.clone(),
                            kind: mt.kind.clone(),
                            lang: mt.lang.clone(),
                            title: mt.title.clone(),
                            message: format!(
                                "#{} {} ({}): {} cues vs {} in its source track, start/end differences {}: {}",
                                mt.out_id,
                                mt.track,
                                mt.treatment,
                                cues.len(),
                                own.len(),
                                k.median_ms.map_or("n/a".into(), |m| format!(
                                    "median {m:+.1} ms, largest {:.1} ms",
                                    k.max_ms
                                )),
                                if k.pass { "PASS" } else { "FAIL" }
                            ),
                            reference: format!("its source track {}", mt.track),
                            offsets_ms: k.median_ms.into_iter().collect(),
                            median_ms: k.median_ms,
                            expected_ms: Some(0.0),
                            count: cues.len(),
                            confidence: Some(crate::subsync::confidence(
                                &cues,
                                &own,
                                &TimeMap::shift(0.0),
                            )),
                            tolerance_ms: KEPT_CUE_TOL_MS,
                            pass: k.pass,
                        });
                        continue;
                    }
                    let sync = st.sub_syncs.get(&mt.track).and_then(|s| s.result.as_ref());
                    // Reference: the speech timeline when it was synced to
                    // speech, else the best-matching base subtitle track
                    // (other than itself).
                    let (refname, reference) = match sync {
                        Some(s) if s.method == "speech" => {
                            let a = s.reference.clone().unwrap_or(base_ref.clone());
                            (format!("speech of {a}"), self.speech_activity(&a)?.0)
                        }
                        Some(s)
                            if s.reference.as_deref().is_some_and(|r| {
                                self.base_subtitle_tracks(None).iter().any(|b| b == r)
                            }) =>
                        {
                            let b = s.reference.clone().expect("checked");
                            (format!("base subtitles {b}"), self.track_cues(&b)?)
                        }
                        _ => {
                            // The base subtitle track the cues align with
                            // best (strong anchors, then confidence).
                            let mut best: Option<(
                                String,
                                crate::subsync::Intervals,
                                (usize, f64),
                            )> = None;
                            for b in self.base_subtitle_tracks(Some(&mt.track)) {
                                let rc = self.track_cues(&b)?;
                                let a = sync::activity::align(
                                    &cues,
                                    &rc,
                                    &sync::activity::ActivityParams::default(),
                                );
                                let key = (a.strong_anchors, a.confidence_after);
                                if best.as_ref().is_none_or(|x| {
                                    key.0 > x.2.0 || (key.0 == x.2.0 && key.1 > x.2.1)
                                }) {
                                    best = Some((format!("base subtitles {b}"), rc, key));
                                }
                            }
                            match best {
                                Some((n, rc, _)) => (n, rc),
                                None => ("none".into(), vec![]),
                            }
                        }
                    };
                    let conf = crate::subsync::confidence(&cues, &reference, &TimeMap::shift(0.0));
                    let a = sync::activity::align(
                        &cues,
                        &reference,
                        &sync::activity::ActivityParams::default(),
                    );
                    let offs: Vec<f64> = a.segments.iter().map(|g| g.offset * 1000.0).collect();
                    let resid = if a.strong_anchors > 0 {
                        offs.first().copied()
                    } else {
                        None
                    };
                    let expect_conf = sync.and_then(|s| s.confidence_after);
                    let tol = 60.0;
                    let pass = !reference.is_empty()
                        && resid.is_none_or(|r| r.abs() <= tol)
                        && expect_conf.is_none_or(|e| conf >= e - 0.05);
                    out.push(TrackVerify {
                        out_id: mt.out_id,
                        track: mt.track.clone(),
                        treatment: mt.treatment.clone(),
                        kind: mt.kind.clone(),
                        lang: mt.lang.clone(),
                        title: mt.title.clone(),
                        message: format!(
                            "#{} {} ({}{}): {} cues, confidence {conf:.3} vs {refname}{}, residual offset {}: {}",
                            mt.out_id,
                            mt.track,
                            mt.treatment,
                            sync.map(|s| format!(", {}", s.method)).unwrap_or_default(),
                            cues.len(),
                            expect_conf.map(|e| format!(" (sync result {e:.3})")).unwrap_or_default(),
                            resid.map_or("n/a (no strong anchors)".into(), |r| format!("{r:+.1} ms")),
                            if pass { "PASS" } else { "FAIL" }
                        ),
                        reference: refname,
                        offsets_ms: offs,
                        median_ms: resid,
                        expected_ms: Some(0.0),
                        count: cues.len(),
                        confidence: Some(conf),
                        tolerance_ms: tol,
                        pass,
                    });
                }
                _ => {}
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    /// Twin subtitle titles name their studio.
    #[test]
    fn twin_subtitle_titles_name_their_studio() {
        use project::{OutputTrack, StreamKind, Treatment};
        assert_eq!(
            studio_of_file_name("C:\\media\\Show\\Studio Two\\Show.S01E02.Studio.Two.mkv")
                .as_deref(),
            Some("Studio Two")
        );
        assert_eq!(
            studio_of_file_name("/m/Show.S01E02.HBO.mks").as_deref(),
            Some("HBO")
        );
        assert_eq!(studio_of_file_name("Show.S01E02.1080p.BluRay.mkv"), None);
        let sub = |id: &str| {
            let mut t =
                OutputTrack::new(id.into(), Treatment::SubSync, StreamKind::Subtitles, "ukr");
            t.sub_kind = Some("Forced".into());
            t
        };
        let layout = vec![sub("10:3"), sub("7:3"), sub("8:0")];
        let files = |id: &str| -> Option<String> {
            Some(match id.split(':').next()? {
                "10" => "Show.S01E02.StudioA.mkv".to_string(),
                "7" => "Show.S01E02.Studio.Two.mkv".to_string(),
                _ => "Show.S01E02.HBO.mks".to_string(),
            })
        };
        let titles: Vec<String> = layout
            .iter()
            .map(|t| sub_title_with(t, &layout, Some(&files)))
            .collect();
        assert_eq!(
            titles,
            vec![
                "Ukrainian | Forced | StudioA",
                "Ukrainian | Forced | Studio Two",
                "Ukrainian | Forced | HBO"
            ]
        );
        // Alone, no source is added.
        assert_eq!(
            sub_title_with(&layout[0], &layout[..1], Some(&files)),
            "Ukrainian | Forced"
        );
    }

    use super::*;

    /// A kept subtitle track is judged against its own source: unchanged
    /// cues pass at 0 ms, a shift fails with its size, a lost cue fails.
    /// (Aligned against another track, the base's English Forced and Full
    /// would read −18 s / −21 s.)
    #[test]
    fn kept_subtitles_are_compared_with_their_source() {
        let src: Vec<(f64, f64)> = (0..40)
            .map(|i| (4.9 + i as f64 * 31.7, 6.2 + i as f64 * 31.7))
            .collect();
        let same = kept_cues_check(&src, &src);
        assert!(same.pass);
        assert_eq!(same.median_ms, Some(0.0));
        // Centisecond rounding (ASS) stays within the tolerance.
        let rounded: Vec<(f64, f64)> = src
            .iter()
            .map(|c| ((c.0 * 100.0).round() / 100.0, (c.1 * 100.0).round() / 100.0))
            .collect();
        assert!(kept_cues_check(&rounded, &src).pass);
        let shifted: Vec<(f64, f64)> = src.iter().map(|c| (c.0 + 1.0, c.1 + 1.0)).collect();
        let k = kept_cues_check(&shifted, &src);
        assert!(!k.pass);
        assert!((k.median_ms.unwrap() - 1000.0).abs() < 1e-6, "{k:?}");
        assert!(!kept_cues_check(&src[1..], &src).pass);
        assert!(!kept_cues_check(&[], &[]).pass);
    }
}
