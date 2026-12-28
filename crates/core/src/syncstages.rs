//! Per-dub stages of the Sync screen: Match, Edits, Ads and Start / end,
//! each with its state, progress and words, mapped from the fit's jobs
//! (their kind and stage messages) and its stored results.

use jobs::{JobRecord, JobState};
use serde::Serialize;
use serde_json::Value;

/// The prefix of the analyse job's messages while it runs ad detection
/// after the match.
pub const ADS_STAGE: &str = "ads · ";

/// One stage of a fit's sync.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SyncStage {
    /// `match`, `edits`, `ads` or `ends`.
    pub name: &'static str,
    /// `waiting`, `running`, `done`, `failed`, `skipped` (not asked for in
    /// this run) or `stale` (an earlier stage ran again since).
    pub state: &'static str,
    /// 0–1 while running.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<f32>,
    /// The step or the result in a few words.
    pub words: String,
    /// The job it comes from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job: Option<i64>,
}

/// What the fit's stored state says, for the stages' words.
#[derive(Debug, Clone, Default)]
pub struct FitFacts {
    /// The analysis and the edit list exist.
    pub analysed: bool,
    /// Matched sections of the match map.
    pub sections: usize,
    /// The `edits` object of `analysis_summary` (cuts, fills, …).
    pub edits: Option<Value>,
    /// Ad candidates found (`None`: ad detection never ran on this fit).
    pub ads_found: Option<usize>,
    /// The start / end check (`None`: not checked).
    pub ends: Option<usize>,
    /// The predicted final sync: its words, whether a stretch is over the
    /// tolerance, whether the edit list changed since. `None`: not
    /// predicted.
    pub predicted: Option<(String, bool, bool)>,
}

/// The phases of the analyse job, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    Match,
    Edits,
    Ends,
    /// The predicted final sync.
    Check,
    /// After the fit's own stages (syncing the subtitles that follow it).
    After,
    /// Ad detection in the same job, after everything else.
    Ads,
}

/// The analyse job's message → its phase and the step's words.
fn phase_of(message: &str) -> (Phase, &str) {
    let m = message.trim();
    if let Some(rest) = m.strip_prefix(ADS_STAGE.trim_end()) {
        let r = rest.to_lowercase();
        let w = if r.contains("llm") {
            "LLM"
        } else if r.contains("whisper") || r.contains("speech") || r.contains("transcri") {
            "whisper"
        } else {
            "listening"
        };
        return (Phase::Ads, w);
    }
    if m.starts_with("decoding") {
        (Phase::Match, "decoding")
    } else if let Some(rest) = m.strip_prefix("sync analysis") {
        let step = rest.trim_start_matches([' ', '·']).trim();
        (
            Phase::Match,
            if step.is_empty() { "matching" } else { step },
        )
    } else if m.starts_with("deriving") {
        (Phase::Edits, "deriving")
    } else if m.starts_with("accepting") {
        (Phase::Edits, "accepting")
    } else if m.starts_with("checking the start") {
        (Phase::Ends, "checking")
    } else if m.starts_with("checking the predicted sync") {
        (Phase::Check, "measuring")
    } else if m.starts_with("syncing the subtitles") {
        (Phase::After, "subtitles")
    } else {
        (Phase::Match, "matching")
    }
}

/// The job fraction where each phase starts and ends (`analyze_full`'s
/// stage fractions).
fn band(p: Phase) -> (f32, f32) {
    match p {
        Phase::Match => (0.0, 0.7),
        Phase::Edits => (0.7, 0.9),
        Phase::Ends => (0.9, 0.92),
        Phase::Check => (0.92, 0.95),
        Phase::After => (0.95, 1.0),
        Phase::Ads => (0.0, 1.0),
    }
}

/// How far the job got: the latest phase any of its stages reached (a
/// later message for an earlier phase, "accepting" after the start / end
/// check, doesn't move it back), with the current step's words.
fn reached(j: &JobRecord) -> (Phase, String) {
    let mut ph = Phase::Match;
    let mut words = String::from("queued");
    for st in &j.stages {
        let (p, w) = phase_of(&st.name);
        if p >= ph {
            ph = p;
            words = w.to_string();
        }
    }
    if j.stages.is_empty() && !j.message.is_empty() {
        let (p, w) = phase_of(&j.message);
        ph = p;
        words = w.to_string();
    }
    (ph, words)
}

fn of_fit<'a>(jobs: &'a [JobRecord], kind: &str, fit: &str) -> Option<&'a JobRecord> {
    jobs.iter()
        .filter(|j| {
            j.kind == kind
                && (j.track.as_deref() == Some(fit) || j.label.split_whitespace().any(|w| w == fit))
        })
        .max_by_key(|j| j.id)
}

fn live(j: &JobRecord) -> bool {
    matches!(j.state, JobState::Queued | JobState::Running)
}

fn bad(j: &JobRecord) -> bool {
    matches!(
        j.state,
        JobState::Failed | JobState::Cancelled | JobState::Interrupted
    )
}

/// A failed or stopped job in a few words.
fn failed_words(j: &JobRecord) -> String {
    match j.state {
        JobState::Cancelled => "stopped".into(),
        JobState::Interrupted => "interrupted".into(),
        _ => {
            let e = j.error.as_deref().unwrap_or("").to_lowercase();
            if e.contains("no match") || e.contains("no matching") || e.contains("no segment") {
                "no match".into()
            } else if e.contains("cancel") {
                "stopped".into()
            } else {
                "error".into()
            }
        }
    }
}

fn stage(name: &'static str, state: &'static str, words: impl Into<String>) -> SyncStage {
    SyncStage {
        name,
        state,
        progress: None,
        words: words.into(),
        job: None,
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// The edits in a few words: "1 cut", "cut, end fill", "no changes".
pub fn edits_words(e: &Value) -> String {
    let n = |k: &str| e[k].as_array().map_or(0, Vec::len);
    let fills = e["fills"].as_array().cloned().unwrap_or_default();
    let place = |p: &str| fills.iter().filter(|f| f["place"] == p).count();
    let mut parts: Vec<(usize, String, String)> = Vec::new();
    let mut add = |c: usize, one: &str, many: &str| {
        if c > 0 {
            parts.push((c, one.to_string(), many.to_string()));
        }
    };
    add(n("cuts"), "cut", "cuts");
    add(place("intro"), "start fill", "start fills");
    add(place("inside"), "fill", "fills");
    add(place("tail"), "end fill", "end fills");
    add(n("mutes"), "mute", "mutes");
    add(n("silences"), "silence", "silences");
    add(n("speed"), "speed change", "speed changes");
    let end = match e["end"]["kind"].as_str() {
        Some("cut") => Some("end cut"),
        Some("open") => Some("end to decide"),
        _ => None,
    };
    let mut words: Vec<String> = if parts.len() == 1 && end.is_none() {
        vec![plural(parts[0].0, &parts[0].1, &parts[0].2)]
    } else {
        parts
            .iter()
            .map(|(c, one, many)| {
                if *c == 1 {
                    one.clone()
                } else {
                    format!("{c} {many}")
                }
            })
            .collect()
    };
    words.extend(end.map(str::to_string));
    if words.is_empty() {
        "no changes".into()
    } else {
        words.join(", ")
    }
}

/// The five stages of `fit` from its jobs and stored state (`check`, the
/// predicted sync, comes last in the list; it runs after `ends`).
pub fn fit_stages(fit: &str, jobs: &[JobRecord], facts: &FitFacts) -> Vec<SyncStage> {
    let an = of_fit(jobs, "analyze", fit);
    let ads = of_fit(jobs, "ads", fit);
    let edits_done = || {
        facts
            .edits
            .as_ref()
            .map_or_else(|| "done".to_string(), edits_words)
    };
    let match_done = || plural(facts.sections, "section", "sections");
    let ends_done = || match facts.ends {
        Some(0) => stage("ends", "done", "clean"),
        Some(_) => stage("ends", "done", "sting"),
        None => stage("ends", "skipped", "not checked"),
    };
    let check_done = || match &facts.predicted {
        Some((w, _, true)) => stage("check", "stale", format!("{w} · edited since")),
        Some((w, _, false)) => stage("check", "done", w.clone()),
        None => stage("check", "skipped", "not predicted"),
    };
    let (mut m, mut e, mut x, mut c) = if facts.analysed {
        (
            stage("match", "done", match_done()),
            stage("edits", "done", edits_done()),
            ends_done(),
            check_done(),
        )
    } else {
        (
            stage("match", "waiting", "not started"),
            stage("edits", "waiting", ""),
            stage("ends", "waiting", ""),
            stage("check", "waiting", ""),
        )
    };
    // The analyse job: running, or failed after the last good analysis.
    if let Some(j) = an {
        let (ph, words) = reached(j);
        if live(j) {
            let queued = j.state == JobState::Queued;
            let frac = |p: Phase| {
                let (a, b) = band(p);
                ((j.progress - a) / (b - a)).clamp(0.0, 1.0)
            };
            let run = |name: &'static str, p: Phase| SyncStage {
                name,
                state: "running",
                progress: Some(frac(p)),
                words: words.clone(),
                job: Some(j.id),
            };
            let wait = |name: &'static str| SyncStage {
                job: Some(j.id),
                ..stage(name, "waiting", if queued { "queued" } else { "" })
            };
            let done = |s: SyncStage| SyncStage {
                job: Some(j.id),
                ..s
            };
            m = if queued {
                wait("match")
            } else if ph == Phase::Match {
                run("match", Phase::Match)
            } else {
                done(stage("match", "done", match_done()))
            };
            e = match ph {
                _ if queued => wait("edits"),
                Phase::Match => wait("edits"),
                Phase::Edits => run("edits", Phase::Edits),
                _ => done(stage("edits", "done", edits_done())),
            };
            x = match ph {
                Phase::Ends => run("ends", Phase::Ends),
                Phase::Check | Phase::After | Phase::Ads => done(ends_done()),
                _ => wait("ends"),
            };
            c = match ph {
                Phase::Check => run("check", Phase::Check),
                Phase::After | Phase::Ads => done(check_done()),
                _ => wait("check"),
            };
        } else if bad(j) && !(facts.analysed && j.state != JobState::Failed) {
            let w = failed_words(j);
            let fail = |name: &'static str| SyncStage {
                job: Some(j.id),
                ..stage(name, "failed", w.clone())
            };
            match ph {
                Phase::Match => m = fail("match"),
                Phase::Edits => e = fail("edits"),
                Phase::Ends => x = fail("ends"),
                Phase::Check => c = fail("check"),
                Phase::After | Phase::Ads => {}
            }
            if !facts.analysed {
                if ph > Phase::Match {
                    m = stage("match", "done", match_done());
                }
                if ph != Phase::Edits {
                    e = stage("edits", "waiting", "");
                }
                if ph != Phase::Ends {
                    x = stage("ends", "waiting", "");
                }
                if ph != Phase::Check {
                    c = stage("check", "waiting", "");
                }
            }
        }
    }
    // Ads: in the analyse job after the match, or their own job.
    let an_live = an.is_some_and(live);
    let an_ads = an
        .map(|j| (j, reached(j)))
        .filter(|(_, (p, _))| *p == Phase::Ads);
    let newer_ads = |d: &JobRecord| an.is_none_or(|a| d.id > a.id);
    let a = match (ads, &an_ads) {
        (_, Some((j, (_, words)))) if an_live => SyncStage {
            name: "ads",
            state: "running",
            progress: Some(j.progress.clamp(0.0, 1.0)),
            words: words.clone(),
            job: Some(j.id),
        },
        (_, Some((j, _))) if bad(j) => SyncStage {
            job: Some(j.id),
            ..stage("ads", "failed", failed_words(j))
        },
        (Some(j), _) if live(j) && newer_ads(j) => {
            let msg = j.message.to_lowercase();
            let words = if j.state == JobState::Queued {
                "queued"
            } else if msg.contains("llm") {
                "LLM"
            } else if msg.contains("whisper") || msg.contains("speech") {
                "whisper"
            } else {
                "listening"
            };
            SyncStage {
                name: "ads",
                state: if j.state == JobState::Queued {
                    "waiting"
                } else {
                    "running"
                },
                progress: (j.state == JobState::Running).then_some(j.progress.clamp(0.0, 1.0)),
                words: words.into(),
                job: Some(j.id),
            }
        }
        _ if an_live => stage("ads", "waiting", ""),
        (Some(j), _) if bad(j) && an.is_none_or(|a| a.id < j.id) => SyncStage {
            job: Some(j.id),
            ..stage("ads", "failed", failed_words(j))
        },
        _ => match facts.ads_found {
            // An analysis that finished after the ads drops their results.
            Some(_)
                if an_ads.is_none()
                    && an.is_some_and(|a| {
                        a.state == JobState::Succeeded
                            && ads.is_some_and(|d| d.state == JobState::Succeeded && d.id < a.id)
                    }) =>
            {
                stage("ads", "stale", "analysed again since")
            }
            Some(0) => stage("ads", "done", "none found"),
            Some(n) => stage("ads", "done", plural(n, "found", "found")),
            None if facts.analysed => stage("ads", "skipped", "not asked for"),
            None => stage("ads", "waiting", ""),
        },
    };
    // A prediction of its own (`sync_predict`) after the analysis.
    if let Some(j) = of_fit(jobs, "predict", fit).filter(|j| an.is_none_or(|a| j.id > a.id)) {
        if live(j) {
            c = SyncStage {
                name: "check",
                state: "running",
                progress: Some(j.progress.clamp(0.0, 1.0)),
                words: "measuring".into(),
                job: Some(j.id),
            };
        } else if bad(j) {
            c = SyncStage {
                job: Some(j.id),
                ..stage("check", "failed", failed_words(j))
            };
        }
    }
    let mut out = vec![m, e, a, x, c];
    // The job each stage comes from, when it wasn't set above.
    for s in out
        .iter_mut()
        .filter(|s| s.job.is_none() && s.state != "waiting")
    {
        let j = if s.name == "ads" && an_ads.is_none() {
            ads
        } else {
            an
        };
        s.job = j.map(|j| j.id);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use jobs::{Stage, StageState};
    use serde_json::json;

    fn job(id: i64, kind: &str, state: JobState, progress: f32, stages: &[&str]) -> JobRecord {
        let mut j: JobRecord = serde_json::from_value(json!({
            "id": id, "kind": kind, "label": format!("{kind} 1:1"), "priority": "normal",
            "state": "queued", "progress": progress, "message": stages.last().copied().unwrap_or(""),
            "created_ts": 0, "actor": "user", "track": "1:1",
        }))
        .unwrap();
        j.state = state;
        j.stages = stages
            .iter()
            .map(|s| Stage {
                name: s.to_string(),
                state: StageState::Running,
                started_ms: 0,
                ended_ms: None,
                fraction: progress,
            })
            .collect();
        j
    }

    fn states(v: &[SyncStage]) -> Vec<(&str, &str, &str)> {
        v.iter()
            .map(|s| (s.name, s.state, s.words.as_str()))
            .collect()
    }

    fn analysed() -> FitFacts {
        FitFacts {
            analysed: true,
            sections: 2,
            edits: Some(
                json!({ "cuts": [{}], "fills": [{ "place": "tail" }], "mutes": [], "silences": [], "speed": [] }),
            ),
            ads_found: None,
            ends: Some(1),
            predicted: Some(("within 9 ms".into(), false, false)),
        }
    }

    /// The fifth stage, `check`: running on its job message, its words when
    /// done, out of date after an edit, its own job.
    #[test]
    fn the_predicted_sync_is_the_fifth_stage() {
        let j = job(
            1,
            "analyze",
            JobState::Running,
            0.93,
            &[
                "decoding reference and dub",
                "sync analysis",
                "deriving the EDL, placing fills, estimating gains",
                "checking the start and end",
                "checking the predicted sync",
            ],
        );
        let v = fit_stages("1:1", &[j], &FitFacts::default());
        assert_eq!(v.len(), 5);
        assert_eq!(states(&v)[3], ("ends", "skipped", "not checked"));
        assert_eq!(states(&v)[4], ("check", "running", "measuring"));
        let mut done = job(
            1,
            "analyze",
            JobState::Succeeded,
            1.0,
            &["accepting the derived EDL"],
        );
        done.stages.insert(0, done.stages[0].clone());
        done.stages[0].name = "checking the predicted sync".into();
        let v = fit_stages("1:1", &[done.clone()], &analysed());
        assert_eq!(states(&v)[4], ("check", "done", "within 9 ms"));
        let mut f = analysed();
        f.predicted = Some(("up to 31 ms · 1 stretch".into(), true, true));
        let v = fit_stages("1:1", &[done.clone()], &f);
        assert_eq!(v[4].state, "stale");
        assert!(v[4].words.contains("edited since"));
        f.predicted = None;
        assert_eq!(
            states(&fit_stages("1:1", &[done.clone()], &f))[4],
            ("check", "skipped", "not predicted")
        );
        let p = job(
            2,
            "predict",
            JobState::Running,
            0.5,
            &["checking the predicted sync"],
        );
        let v = fit_stages("1:1", &[done, p], &analysed());
        assert_eq!((v[4].state, v[4].job), ("running", Some(2)));
    }

    /// The analyse job's messages map to Match and Edits; the matcher's
    /// steps are the words; progress is rescaled into the stage.
    #[test]
    fn analyse_job_messages_map_to_match_and_edits() {
        let none = FitFacts::default();
        let j = job(
            1,
            "analyze",
            JobState::Running,
            0.0,
            &["decoding reference and dub"],
        );
        let v = fit_stages("1:1", &[j], &none);
        assert_eq!(states(&v)[0], ("match", "running", "decoding"));
        assert_eq!(states(&v)[1].1, "waiting");
        let j = job(
            1,
            "analyze",
            JobState::Running,
            0.45,
            &[
                "decoding reference and dub",
                "sync analysis",
                "sync analysis · anchors",
            ],
        );
        let v = fit_stages("1:1", &[j], &none);
        assert_eq!(states(&v)[0], ("match", "running", "anchors"));
        assert!((v[0].progress.unwrap() - 0.45 / 0.7).abs() < 1e-4);
        assert_eq!(v[0].job, Some(1));
        let j = job(
            1,
            "analyze",
            JobState::Running,
            0.7,
            &[
                "sync analysis",
                "deriving the EDL, placing fills, estimating gains",
            ],
        );
        let v = fit_stages("1:1", &[j], &none);
        assert_eq!(states(&v)[0].1, "done");
        assert_eq!(states(&v)[1], ("edits", "running", "deriving"));
        assert_eq!(states(&v)[3].1, "waiting");
        // "accepting" after the start / end check doesn't move it back.
        let j = job(
            1,
            "analyze",
            JobState::Running,
            0.95,
            &[
                "deriving the EDL",
                "checking the start and end",
                "accepting the derived EDL",
            ],
        );
        let v = fit_stages("1:1", &[j], &none);
        assert_eq!(states(&v)[1].1, "done");
        assert_eq!(states(&v)[3], ("ends", "running", "checking"));
        // A queued job: every stage waits.
        let j = job(1, "analyze", JobState::Queued, 0.0, &[]);
        let v = fit_stages("1:1", &[j], &none);
        assert_eq!(states(&v)[0], ("match", "waiting", "queued"));
    }

    /// Ad detection inside the analyse job, after the match: its "ads · …"
    /// messages run the Ads stage with the job's progress while Match,
    /// Edits and Start / end are done; when the job is done the ads are
    /// done (an older `ads` job doesn't make them stale); a stop during the
    /// ads marks the Ads stage stopped.
    #[test]
    fn ads_inside_the_analyse_job() {
        let msgs = [
            "sync analysis",
            "deriving the EDL",
            "checking the start and end",
            "syncing the subtitles that follow this track",
            "ads · starting",
            "ads · whisper on the candidate spans",
        ];
        let j = job(5, "analyze", JobState::Running, 0.4, &msgs);
        let v = fit_stages("1:1", &[j], &analysed());
        assert_eq!(states(&v)[0].1, "done");
        assert_eq!(states(&v)[1].1, "done");
        assert_eq!(states(&v)[2], ("ads", "running", "whisper"));
        assert_eq!(v[2].progress, Some(0.4));
        assert_eq!(v[2].job, Some(5));
        assert_eq!(states(&v)[3].1, "done");
        // Done, with an older ads job: not stale.
        let old = job(2, "ads", JobState::Succeeded, 1.0, &["done"]);
        let fin = job(5, "analyze", JobState::Succeeded, 1.0, &msgs);
        let facts = FitFacts {
            ads_found: Some(3),
            ..analysed()
        };
        let v = fit_stages("1:1", &[old, fin], &facts);
        assert_eq!(states(&v)[2], ("ads", "done", "3 found"));
        assert_eq!(v[2].job, Some(5));
        // Stopped during the ads.
        let stop = job(6, "analyze", JobState::Cancelled, 0.2, &msgs);
        let v = fit_stages("1:1", &[stop], &analysed());
        assert_eq!(states(&v)[2], ("ads", "failed", "stopped"));
        assert_eq!(states(&v)[0].1, "done");
    }

    /// A finished fit without ad detection: ads skipped; the results'
    /// words; an `ads` job maps to Ads; an analysis after the ads makes
    /// them stale.
    #[test]
    fn finished_fit_ads_job_and_stale_ads() {
        let an = job(
            1,
            "analyze",
            JobState::Succeeded,
            1.0,
            &["accepting the derived EDL"],
        );
        let v = fit_stages("1:1", std::slice::from_ref(&an), &analysed());
        assert_eq!(
            states(&v),
            vec![
                ("match", "done", "2 sections"),
                ("edits", "done", "cut, end fill"),
                ("ads", "skipped", "not asked for"),
                ("ends", "done", "sting"),
                ("check", "done", "within 9 ms"),
            ]
        );
        let ad = job(
            2,
            "ads",
            JobState::Running,
            0.4,
            &["whisper on the candidate spans"],
        );
        let v = fit_stages("1:1", &[an.clone(), ad], &analysed());
        assert_eq!(states(&v)[2], ("ads", "running", "whisper"));
        assert_eq!(v[2].progress, Some(0.4));
        let ad = job(2, "ads", JobState::Succeeded, 1.0, &["recording"]);
        let f = FitFacts {
            ads_found: Some(0),
            ..analysed()
        };
        let v = fit_stages("1:1", &[an.clone(), ad.clone()], &f);
        assert_eq!(states(&v)[2], ("ads", "done", "none found"));
        let again = job(
            3,
            "analyze",
            JobState::Succeeded,
            1.0,
            &["accepting the derived EDL"],
        );
        let v = fit_stages("1:1", &[an, ad, again], &f);
        assert_eq!(states(&v)[2], ("ads", "stale", "analysed again since"));
    }

    /// A failed match: Match failed in words, the later stages wait; a
    /// failed re-analysis keeps the earlier result's stages.
    #[test]
    fn failed_match_and_failed_rerun() {
        let mut j = job(
            1,
            "analyze",
            JobState::Failed,
            0.3,
            &["decoding reference and dub", "sync analysis"],
        );
        j.error = Some("no matching content found".into());
        let v = fit_stages("1:1", std::slice::from_ref(&j), &FitFacts::default());
        assert_eq!(states(&v)[0], ("match", "failed", "no match"));
        assert_eq!(states(&v)[1].1, "waiting");
        assert_eq!(states(&v)[2].1, "waiting");
        let v = fit_stages("1:1", &[j], &analysed());
        assert_eq!(states(&v)[0], ("match", "failed", "no match"));
        assert_eq!(states(&v)[1].1, "done");
        // A stopped re-run leaves the earlier result as it was.
        let j = job(2, "analyze", JobState::Cancelled, 0.3, &["sync analysis"]);
        let v = fit_stages("1:1", &[j], &analysed());
        assert_eq!(states(&v)[0], ("match", "done", "2 sections"));
        // Another fit's job is not this fit's.
        let mut o = job(
            3,
            "analyze",
            JobState::Running,
            0.1,
            &["decoding reference and dub"],
        );
        o.track = Some("2:1".into());
        o.label = "sync analysis 2:1".into();
        let v = fit_stages("1:1", &[o], &analysed());
        assert_eq!(states(&v)[0].1, "done");
    }

    #[test]
    fn edits_in_words() {
        assert_eq!(edits_words(&json!({})), "no changes");
        assert_eq!(edits_words(&json!({ "cuts": [{}] })), "1 cut");
        assert_eq!(edits_words(&json!({ "cuts": [{}, {}] })), "2 cuts");
        assert_eq!(
            edits_words(
                &json!({ "cuts": [{}], "fills": [{ "place": "intro" }, { "place": "inside" }, { "place": "inside" }] })
            ),
            "cut, start fill, 2 fills"
        );
        assert_eq!(
            edits_words(&json!({ "end": { "kind": "open" } })),
            "end to decide"
        );
        assert_eq!(
            edits_words(&json!({ "cuts": [{}], "end": { "kind": "cut" } })),
            "cut, end cut"
        );
    }
}
