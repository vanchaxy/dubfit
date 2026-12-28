//! The ad-text corpus: every confirmed or rejected ad / promo decision as
//! one JSON line in `<app data>/ads-corpus/<studio>.jsonl`.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use project::ProjectState;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One corpus record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AdRecord {
    pub ts_ms: i64,
    /// The transcript text exactly as recognised.
    pub text: String,
    /// The `ad.txt` category.
    pub category: String,
    /// `cut`, `mute`, `keep`, `not_an_ad`.
    pub decision: String,
    /// `user`, `claude`.
    pub by: String,
    pub studio: Option<String>,
    pub source: Option<String>,
    /// The dub's file name.
    pub file: Option<String>,
    pub duration_secs: f64,
    /// `inserted`, `over_matched`, `over_dialogue`.
    pub position: String,
    pub detector: String,
    /// The classifier's verdict before any relabel.
    pub guess_category: String,
    pub guess_confidence: String,
    /// The classifier of the guess: `offline`, `signature`,
    /// `llm:<provider>/<model>` (empty in records from before it was kept).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub guess_by: String,
    pub project: Option<String>,
    /// The fitted track, or `sub:<subtitle track>` for a subtitle finding.
    pub fit: String,
    pub candidate: u32,
    /// Where the text came from: empty for audio (a transcript),
    /// `subtitles` for subtitle findings.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub media: String,
    /// The decision as first written, when a migration changed it
    /// (`not_an_ad` of a subtitle keep from before the change).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub was: String,
}

/// Marker of the subtitle-keep migration in a corpus folder.
const SUB_KEEP_MARKER: &str = ".subtitle-keep-v2";

/// The subtitle-keep migration, once per corpus folder: before it, a subtitle
/// finding kept with nothing said was recorded `not_an_ad`; now a keep is
/// an ad kept on purpose. Every subtitle record of decision `not_an_ad`
/// becomes `keep` with `was: "not_an_ad"`; other lines stay byte for byte.
/// Returns how many records changed.
pub fn migrate_in(dir: &Path) -> std::io::Result<usize> {
    if !dir.is_dir() || dir.join(SUB_KEEP_MARKER).exists() {
        return Ok(0);
    }
    let mut n = 0;
    for e in std::fs::read_dir(dir)?.flatten() {
        let p = e.path();
        if p.extension().is_none_or(|x| x != "jsonl") {
            continue;
        }
        let text = std::fs::read_to_string(&p)?;
        let mut changed = false;
        let lines: Vec<String> = text
            .lines()
            .map(|l| match serde_json::from_str::<serde_json::Value>(l) {
                Ok(mut v) if v["media"] == "subtitles" && v["decision"] == "not_an_ad" => {
                    v["decision"] = "keep".into();
                    v["was"] = "not_an_ad".into();
                    changed = true;
                    n += 1;
                    v.to_string()
                }
                _ => l.to_string(),
            })
            .collect();
        if changed {
            let tmp = p.with_extension("jsonl.tmp");
            std::fs::write(&tmp, format!("{}\n", lines.join("\n")))?;
            std::fs::rename(&tmp, &p)?;
        }
    }
    std::fs::write(
        dir.join(SUB_KEEP_MARKER),
        format!("done: {n} subtitle record(s) changed to keep\n"),
    )?;
    Ok(n)
}

/// Counts of one studio's file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StudioCount {
    pub studio: String,
    pub entries: usize,
    pub not_an_ad: usize,
}

/// `<app data>/ads-corpus`.
pub fn dir() -> Option<PathBuf> {
    applog::data_dir().map(|d| d.join("ads-corpus"))
}

/// Whether the corpus is on (app setting `ads_corpus`).
pub fn enabled() -> bool {
    applog::AppSettings::load().ads_corpus
}

/// The file name stem for a studio: lower case, runs of other characters
/// → `-` (Cyrillic letters stay).
pub fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.trim().chars() {
        if c.is_alphanumeric() {
            s.extend(c.to_lowercase());
        } else if !s.ends_with('-') {
            s.push('-');
        }
    }
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "unknown".into() } else { s }
}

/// Appends `r` to its studio's file in `dir`.
pub fn append_in(dir: &Path, r: &AdRecord) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    // Before the first new record, so it is never taken for an old one.
    migrate_in(dir)?;
    let name = r
        .studio
        .as_deref()
        .or(r.source.as_deref())
        .map(slug)
        .unwrap_or_else(|| "unknown".into());
    let p = dir.join(format!("{name}.jsonl"));
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&p)?;
    writeln!(
        f,
        "{}",
        serde_json::to_string(r).map_err(std::io::Error::other)?
    )?;
    Ok(p)
}

/// Changes the category and/or studio of a saved record: the newest record
/// of `project`'s candidate `fit#candidate` is taken out of its studio's
/// file and written to the (new) studio's file. `None` when no record
/// matches. A "not an ad" record keeps its category.
pub fn edit_in(
    dir: &Path,
    project: Option<&str>,
    fit: &str,
    candidate: u32,
    category: Option<&str>,
    studio: Option<&str>,
) -> std::io::Result<Option<AdRecord>> {
    migrate_in(dir)?;
    let mut best: Option<(PathBuf, usize, AdRecord)> = None;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.extension().is_none_or(|x| x != "jsonl") {
            continue;
        }
        let text = std::fs::read_to_string(&p)?;
        for (i, l) in text.lines().enumerate() {
            let Ok(r) = serde_json::from_str::<AdRecord>(l) else {
                continue;
            };
            if r.fit == fit
                && r.candidate == candidate
                && r.project.as_deref() == project
                && best.as_ref().is_none_or(|b| r.ts_ms >= b.2.ts_ms)
            {
                best = Some((p.clone(), i, r));
            }
        }
    }
    let Some((file, line, mut r)) = best else {
        return Ok(None);
    };
    if let Some(c) = category.filter(|_| r.decision != "not_an_ad") {
        r.category = c.to_string();
    }
    if let Some(st) = studio.map(str::trim).filter(|s| !s.is_empty()) {
        r.studio = Some(st.to_string());
    }
    let text = std::fs::read_to_string(&file)?;
    let rest: Vec<&str> = text
        .lines()
        .enumerate()
        .filter(|(i, _)| *i != line)
        .map(|(_, l)| l)
        .collect();
    if rest.is_empty() {
        std::fs::remove_file(&file)?;
    } else {
        std::fs::write(&file, format!("{}\n", rest.join("\n")))?;
    }
    append_in(dir, &r)?;
    Ok(Some(r))
}

/// Entries and "not an ad" per studio file in `dir`, most entries first.
pub fn stats_in(dir: &Path) -> Vec<StudioCount> {
    if let Err(e) = migrate_in(dir) {
        tracing::warn!("ads corpus migration: {e}");
    }
    let mut v: Vec<StudioCount> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|e| {
            let text = std::fs::read_to_string(e.path()).ok()?;
            let recs: Vec<AdRecord> = text
                .lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect();
            let studio = recs
                .iter()
                .find_map(|r| r.studio.clone().or(r.source.clone()))
                .unwrap_or_else(|| {
                    e.path()
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default()
                });
            Some(StudioCount {
                studio,
                entries: recs.len(),
                not_an_ad: recs.iter().filter(|r| r.decision == "not_an_ad").count(),
            })
        })
        .collect();
    v.sort_by(|a, b| b.entries.cmp(&a.entries).then(a.studio.cmp(&b.studio)));
    v
}

/// Zips every corpus file of `dir` into `out`.
pub fn export_in(dir: &Path, out: &Path) -> std::io::Result<usize> {
    migrate_in(dir)?;
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect();
    files.sort();
    applog::report::zip_files(out, &files).map_err(std::io::Error::other)?;
    Ok(files.len())
}

/// Project metadata key of the saved marks.
pub const MARKS_KEY: &str = "ads_corpus_saved";

/// What Review shows for a saved candidate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Mark {
    pub category: String,
    pub studio: String,
    pub decision: String,
    pub ts_ms: i64,
}

/// Every ad candidate's decision in `st`, keyed `"<fit>#<candidate>"`.
pub fn decisions(st: &ProjectState) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (fit, f) in st.fits.iter() {
        let Some(ads) = &f.ads else { continue };
        for c in &ads.candidates {
            let labelled = c.by == "user" || c.by == "claude";
            let d = if labelled {
                Some(match c.action.as_str() {
                    "keep" if c.category == "none" => "not_an_ad".to_string(),
                    a => a.to_string(),
                })
            } else {
                c.review_item
                    .and_then(|id| f.review.iter().find(|i| i.id == id))
                    .and_then(|i| {
                        let o = i.resolved.as_deref()?;
                        Some(match o {
                            "keep" if o != i.default_option || c.category == "none" => {
                                "not_an_ad".to_string()
                            }
                            o => o.to_string(),
                        })
                    })
            };
            if let Some(d) = d {
                out.insert(format!("{fit}#{}", c.id), d);
            }
        }
    }
    // Subtitle findings: `delete`, `trim`, `keep`, or `not_an_ad` for a
    // finding kept as not an ad.
    for (track, sa) in st.sub_ads.iter() {
        for f in &sa.scan.findings {
            let Some(d) = sa.decisions.get(&f.key) else {
                continue;
            };
            // "not an ad" is said by the decision (the API sets it for a
            // keep against a delete / trim suggestion unless told it is an
            // ad kept on purpose).
            let v = if d.action == "keep" && d.not_ad {
                "not_an_ad".to_string()
            } else {
                d.action.clone()
            };
            out.insert(format!("sub:{track}#{}", f.id), v);
        }
    }
    out
}

fn sub_record(
    st: &ProjectState,
    track: &str,
    id: u32,
    decision: &str,
    by: &str,
    project: Option<&str>,
) -> Option<AdRecord> {
    let sa = st.sub_ads.get(track)?;
    let f = sa.scan.findings.iter().find(|f| f.id == id)?;
    let lt = st.layout.iter().find(|t| t.track == track);
    // The studio of the release's first Ukrainian audio when the
    // subtitle track names none.
    let audio = st
        .layout
        .iter()
        .find(|t| t.kind == project::StreamKind::Audio && t.studio.is_some());
    let file = track
        .split(':')
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .and_then(|sid| st.sources.iter().find(|s| s.id == sid))
        .map(|s| s.file_name());
    let pick = |a: Option<&String>, b: Option<&String>| {
        a.filter(|x| !x.is_empty())
            .or(b.filter(|x| !x.is_empty()))
            .cloned()
    };
    Some(AdRecord {
        ts_ms: applog::now_ms(),
        text: f.text.clone(),
        category: f.category.clone(),
        decision: decision.into(),
        by: by.into(),
        studio: pick(
            lt.and_then(|t| t.studio.as_ref()),
            audio.and_then(|t| t.studio.as_ref()),
        ),
        source: pick(
            lt.and_then(|t| t.source_label.as_ref()),
            audio.and_then(|t| t.source_label.as_ref()),
        ),
        file,
        duration_secs: ((f.end - f.start) * 1000.0).round() / 1000.0,
        position: if f.credits { "credits" } else { "subtitle" }.into(),
        detector: format!("subtitles:{}", f.kind),
        guess_category: f.category.clone(),
        guess_confidence: f.confidence.clone(),
        guess_by: f.by.clone(),
        project: project.map(str::to_string),
        fit: format!("sub:{track}"),
        candidate: id,
        media: "subtitles".into(),
        was: String::new(),
    })
}

/// The records for the decisions that appeared or changed from `before`
/// to `after`, made by `by` (`user`, `claude`).
pub fn changed(
    before: &BTreeMap<String, String>,
    after_state: &ProjectState,
    by: &str,
    project: Option<&str>,
) -> Vec<AdRecord> {
    let after = decisions(after_state);
    let mut out = Vec::new();
    for (key, d) in &after {
        if before.get(key) == Some(d) {
            continue;
        }
        let Some((fit, id)) = key.rsplit_once('#') else {
            continue;
        };
        let Ok(id) = id.parse::<u32>() else { continue };
        if let Some(track) = fit.strip_prefix("sub:") {
            out.extend(sub_record(after_state, track, id, d, by, project));
            continue;
        }
        let Some(c) = after_state
            .fits
            .get(fit)
            .and_then(|f| f.ads.as_ref())
            .and_then(|a| a.candidates.iter().find(|c| c.id == id))
        else {
            continue;
        };
        let lt = after_state.layout.iter().find(|t| t.track == fit);
        let file = fit
            .split(':')
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .and_then(|sid| after_state.sources.iter().find(|s| s.id == sid))
            .map(|s| s.file_name());
        let (gc, gk) = c
            .detected
            .clone()
            .unwrap_or_else(|| (c.category.clone(), c.confidence.clone()));
        out.push(AdRecord {
            ts_ms: applog::now_ms(),
            text: c.text.clone(),
            category: c.category.clone(),
            decision: d.clone(),
            by: by.into(),
            studio: lt.and_then(|t| t.studio.clone()).filter(|x| !x.is_empty()),
            source: lt
                .and_then(|t| t.source_label.clone())
                .filter(|x| !x.is_empty()),
            file,
            duration_secs: ((c.out_end - c.out_start).max(c.dub_end - c.dub_start) * 1000.0)
                .round()
                / 1000.0,
            position: c.placement.clone(),
            detector: c.detector.clone(),
            guess_category: gc,
            guess_confidence: gk,
            guess_by: if c.classifier.is_empty() {
                // Projects from before the classifier was kept: the
                // current `by` unless it is already a relabel.
                if c.by == "user" || c.by == "claude" {
                    String::new()
                } else {
                    c.by.clone()
                }
            } else {
                c.classifier.clone()
            },
            project: project.map(str::to_string),
            fit: fit.to_string(),
            candidate: id,
            media: String::new(),
            was: String::new(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(studio: Option<&str>, decision: &str) -> AdRecord {
        AdRecord {
            ts_ms: 1,
            text: "Підписуйтесь на наш телеграм".into(),
            category: "channel_promo".into(),
            decision: decision.into(),
            by: "user".into(),
            studio: studio.map(str::to_string),
            source: None,
            file: Some("ukr.aac".into()),
            duration_secs: 5.5,
            position: "over_matched".into(),
            detector: "window".into(),
            guess_category: "channel_promo".into(),
            guess_confidence: "medium".into(),
            guess_by: "offline".into(),
            project: Some("e01.dubfit".into()),
            fit: "2:0".into(),
            media: String::new(),
            candidate: 3,
            was: String::new(),
        }
    }

    /// Once per folder, a subtitle `not_an_ad` record becomes `keep` (the
    /// old one kept in `was`); audio records and other lines stay byte for
    /// byte; records written after the migration are left alone.
    #[test]
    fn old_subtitle_not_an_ad_records_become_keeps_once() {
        let d = tempfile::tempdir().unwrap();
        let sub = |decision: &str| AdRecord {
            media: "subtitles".into(),
            fit: "sub:2:3".into(),
            ..rec(Some("StudioA"), decision)
        };
        // Written by an older version: no marker yet.
        let file = d.path().join("studioa.jsonl");
        let lines = [
            serde_json::to_string(&rec(Some("StudioA"), "not_an_ad")).unwrap(),
            serde_json::to_string(&sub("not_an_ad")).unwrap(),
            serde_json::to_string(&sub("delete")).unwrap(),
            "not json".to_string(),
        ];
        std::fs::write(&file, format!("{}\n", lines.join("\n"))).unwrap();
        assert_eq!(migrate_in(d.path()).unwrap(), 1);
        let text = std::fs::read_to_string(&file).unwrap();
        let after: Vec<&str> = text.lines().collect();
        assert_eq!(after[0], lines[0], "audio stays");
        assert_eq!(after[2], lines[2]);
        assert_eq!(after[3], "not json");
        let r: AdRecord = serde_json::from_str(after[1]).unwrap();
        assert_eq!((r.decision.as_str(), r.was.as_str()), ("keep", "not_an_ad"));
        assert!(d.path().join(SUB_KEEP_MARKER).is_file());
        // Once: a "not an ad" said now stays.
        append_in(d.path(), &sub("not_an_ad")).unwrap();
        assert_eq!(migrate_in(d.path()).unwrap(), 0);
        assert_eq!(stats_in(d.path())[0].not_an_ad, 2);
        // A new folder is marked before its first record.
        let e = d.path().join("new");
        append_in(&e, &sub("not_an_ad")).unwrap();
        assert_eq!(stats_in(&e)[0].not_an_ad, 1);
    }

    #[test]
    fn records_are_appended_per_studio_and_counted() {
        let d = tempfile::tempdir().unwrap();
        let p = append_in(d.path(), &rec(Some("Studio A"), "mute")).unwrap();
        assert_eq!(p.file_name().unwrap(), "studio-a.jsonl");
        append_in(d.path(), &rec(Some("Studio A"), "not_an_ad")).unwrap();
        append_in(d.path(), &rec(None, "cut")).unwrap();
        assert_eq!(slug("Студія «Приклад»"), "студія-приклад");
        let s = stats_in(d.path());
        assert_eq!(
            s,
            [
                StudioCount {
                    studio: "Studio A".into(),
                    entries: 2,
                    not_an_ad: 1
                },
                StudioCount {
                    studio: "unknown".into(),
                    entries: 1,
                    not_an_ad: 0
                },
            ]
        );
        let line = std::fs::read_to_string(&p).unwrap();
        assert!(line.contains("Підписуйтесь"), "text kept as is");
        let z = d.path().join("c.zip");
        assert_eq!(export_in(d.path(), &z).unwrap(), 2);
        assert!(z.metadata().unwrap().len() > 100);
    }

    fn cand(id: u32, by: &str, action: &str, item: Option<u32>) -> project::AdCandidate {
        project::AdCandidate {
            id,
            detector: "window".into(),
            placement: "over_matched".into(),
            out_start: 400.0,
            out_end: 405.5,
            dub_start: 401.0,
            dub_end: 406.5,
            text: "Дивіться нас на сайті".into(),
            category: "website_promo".into(),
            confidence: "medium".into(),
            by: by.into(),
            reason: String::new(),
            action: action.into(),
            review: by == "offline",
            rule: String::new(),
            review_item: item,
            words: vec![],
            detected: None,
            classifier: String::new(),
            alt: None,
        }
    }

    /// A review decision and a label become records; an unchanged decision
    /// does not repeat.
    #[test]
    fn a_saved_record_gets_a_new_category_and_studio() {
        let tmp = tempfile::tempdir().unwrap();
        let mut a = rec(Some("Studio A"), "cut");
        a.project = Some("e01.dubfit".into());
        let mut other = a.clone();
        other.candidate = 9;
        append_in(tmp.path(), &a).unwrap();
        append_in(tmp.path(), &other).unwrap();
        let r = edit_in(
            tmp.path(),
            Some("e01.dubfit"),
            &a.fit,
            a.candidate,
            Some("telegram_promo"),
            Some("Студія Б"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(r.category, "telegram_promo");
        assert_eq!(r.studio.as_deref(), Some("Студія Б"));
        let st = stats_in(tmp.path());
        let n = |s: &str| st.iter().find(|x| x.studio == s).map(|x| x.entries);
        assert_eq!(n("Studio A"), Some(1), "the other candidate stays");
        assert_eq!(n("Студія Б"), Some(1));
        // Only the category: the record stays in its (new) studio's file.
        let r = edit_in(
            tmp.path(),
            Some("e01.dubfit"),
            &a.fit,
            a.candidate,
            Some("other"),
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            (r.category.as_str(), r.studio.as_deref()),
            ("other", Some("Студія Б"))
        );
        assert_eq!(
            stats_in(tmp.path())
                .iter()
                .map(|x| x.entries)
                .sum::<usize>(),
            2
        );
        // A "not an ad" record keeps its category; no match → None.
        let mut n2 = rec(Some("Studio A"), "not_an_ad");
        n2.candidate = 5;
        append_in(tmp.path(), &n2).unwrap();
        let r = edit_in(
            tmp.path(),
            Some("e01.dubfit"),
            &n2.fit,
            5,
            Some("sponsor_ad"),
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(r.category, n2.category);
        assert!(
            edit_in(tmp.path(), Some("x.dubfit"), "f", 77, None, None)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn decisions_diff_to_records() {
        let mut st = ProjectState::default();
        let mut fit = project::Fit::new("1:1".into());
        fit.ads = Some(project::AdsState {
            candidates: vec![
                cand(1, "offline", "mute", Some(5)),
                cand(2, "offline", "mute", None),
            ],
            ..Default::default()
        });
        let opt = |n: &str| edl::ReviewOption {
            name: n.into(),
            description: String::new(),
            items: vec![],
        };
        fit.review.push_back(edl::ReviewItem {
            id: 5,
            kind: edl::ReviewKind::Ad,
            message: "promo".into(),
            out_start: 0,
            out_end: 1,
            tail: false,
            options: vec![opt("mute"), opt("keep")],
            default_option: "mute".into(),
            resolved: None,
            reason: None,
        });
        st.fits.insert("2:0".into(), fit.into());
        let mut t = project::OutputTrack::new(
            "2:0".into(),
            project::Treatment::Fit,
            project::StreamKind::Audio,
            "ukr",
        );
        t.studio = Some("StudioA".into());
        st.layout.push_back(t);
        let before = decisions(&st);
        assert!(before.is_empty());
        // Rejected on its card: "not an ad"; labelled by Claude: mute.
        let f = std::sync::Arc::make_mut(st.fits.get_mut("2:0").unwrap());
        f.review[0].resolved = Some("keep".into());
        let a = f.ads.as_mut().unwrap();
        a.candidates[1].by = "claude".into();
        a.candidates[1].category = "channel_promo".into();
        a.candidates[1].detected = Some(("website_promo".into(), "medium".into()));
        let recs = changed(&before, &st, "claude", Some("e01.dubfit"));
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0].decision, "not_an_ad");
        assert_eq!(recs[0].studio.as_deref(), Some("StudioA"));
        assert_eq!(recs[0].duration_secs, 5.5);
        assert_eq!(recs[1].decision, "mute");
        assert_eq!(recs[1].category, "channel_promo");
        assert_eq!(recs[1].guess_category, "website_promo");
        assert_eq!(recs[1].by, "claude");
        // Nothing changed: nothing new.
        assert!(changed(&decisions(&st), &st, "user", None).is_empty());
    }

    /// An LLM-classified candidate is saved on the user's decision, with
    /// the LLM as the guess's source; the LLM's verdict alone writes
    /// nothing.
    #[test]
    fn llm_guess_is_recorded_on_the_users_decision() {
        let by = "llm:openai/gpt-4o-mini";
        let mut st = ProjectState::default();
        let mut fit = project::Fit::new("1:1".into());
        let mut c = cand(1, by, "mute", Some(4));
        c.category = "telegram_promo".into();
        c.confidence = "high".into();
        c.classifier = by.into();
        c.alt = Some(project::AltVerdict {
            by: "offline".into(),
            category: "none".into(),
            confidence: "low".into(),
            reason: "no promotional keyword".into(),
            disagree: true,
        });
        fit.ads = Some(project::AdsState {
            candidates: vec![c],
            ..Default::default()
        });
        let opt = |n: &str| edl::ReviewOption {
            name: n.into(),
            description: String::new(),
            items: vec![],
        };
        fit.review.push_back(edl::ReviewItem {
            id: 4,
            kind: edl::ReviewKind::Ad,
            message: "promo".into(),
            out_start: 0,
            out_end: 1,
            tail: false,
            options: vec![opt("mute"), opt("keep")],
            default_option: "mute".into(),
            resolved: None,
            reason: None,
        });
        st.fits.insert("2:0".into(), fit.into());
        // Detected, not decided: nothing to record.
        let before = decisions(&st);
        assert!(before.is_empty());
        assert!(changed(&before, &st, "user", None).is_empty());
        // The user accepts the mute.
        std::sync::Arc::make_mut(st.fits.get_mut("2:0").unwrap()).review[0].resolved =
            Some("mute".into());
        let recs = changed(&before, &st, "user", Some("e01.dubfit"));
        assert_eq!(recs.len(), 1);
        let r = &recs[0];
        assert_eq!(r.decision, "mute");
        assert_eq!(r.by, "user");
        assert_eq!(
            (
                r.guess_category.as_str(),
                r.guess_confidence.as_str(),
                r.guess_by.as_str()
            ),
            ("telegram_promo", "high", by)
        );
        let line = serde_json::to_string(r).unwrap();
        assert!(line.contains("\"guess_by\":\"llm:openai/gpt-4o-mini\""));
        assert!(!line.contains("http"));
        // A later relabel by the user keeps the LLM as the guess's source.
        let a = std::sync::Arc::make_mut(st.fits.get_mut("2:0").unwrap())
            .ads
            .as_mut()
            .unwrap();
        a.candidates[0].by = "user".into();
        a.candidates[0].detected = Some(("telegram_promo".into(), "high".into()));
        a.candidates[0].category = "channel_promo".into();
        let recs = changed(&BTreeMap::new(), &st, "user", None);
        assert_eq!(recs[0].guess_by, by);
        assert_eq!(recs[0].guess_category, "telegram_promo");
    }

    /// A decided subtitle finding is saved with the source marked as
    /// subtitles; an undecided one writes nothing.
    #[test]
    fn subtitle_decisions_are_saved_as_subtitles() {
        let mut st = ProjectState::default();
        let mut a = project::OutputTrack::new(
            "2:0".into(),
            project::Treatment::Fit,
            project::StreamKind::Audio,
            "ukr",
        );
        a.studio = Some("StudioA".into());
        st.layout.push_back(a);
        st.layout.push_back(project::OutputTrack::new(
            "2:3".into(),
            project::Treatment::SubSync,
            project::StreamKind::Subtitles,
            "ukr",
        ));
        let finding = |id: u32, key: &str| project::SubAdFinding {
            id,
            key: key.into(),
            kind: "link".into(),
            start: 41.2,
            end: 45.2,
            events: vec![id as usize - 1],
            cues: vec![7],
            text: "Підписуйтесь на наш канал: t.me/example_studio".into(),
            matches: vec![],
            category: "telegram_promo".into(),
            confidence: "high".into(),
            by: "patterns".into(),
            reason: String::new(),
            suggested: "delete".into(),
            options: vec!["delete".into(), "keep".into()],
            review: false,
            credits: false,
            banner: false,
            qr: None,
            after: None,
            alt: None,
        };
        let mut sa = project::SubAds::default();
        sa.scan.findings = vec![finding(7, "link@6-6"), finding(9, "link@8-8")];
        st.sub_ads.insert("2:3".into(), sa.into());
        let before = decisions(&st);
        assert!(before.is_empty());
        let sa = std::sync::Arc::make_mut(st.sub_ads.get_mut("2:3").unwrap());
        sa.decisions.insert(
            "link@6-6".into(),
            project::SubAdDecision {
                action: "delete".into(),
                by: "user".into(),
                not_ad: false,
            },
        );
        sa.decisions.insert(
            "link@8-8".into(),
            project::SubAdDecision {
                action: "keep".into(),
                by: "user".into(),
                not_ad: true,
            },
        );
        let recs = changed(&before, &st, "user", Some("e01.dubfit"));
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0].media, "subtitles");
        assert_eq!(recs[0].fit, "sub:2:3");
        assert_eq!(recs[0].decision, "delete");
        assert_eq!(recs[0].studio.as_deref(), Some("StudioA"));
        assert_eq!(recs[0].detector, "subtitles:link");
        assert_eq!(recs[0].duration_secs, 4.0);
        assert_eq!(recs[1].decision, "not_an_ad");
        assert!(changed(&decisions(&st), &st, "user", None).is_empty());
    }
}
