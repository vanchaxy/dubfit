//! Workflow status: per step of the guided workflow, one state and one line
//! of text, computed from the project, the running jobs and the pending
//! approvals. Nothing here is stored.

use jobs::{JobRecord, JobState};
use project::{ProjectState, StreamKind, Treatment};
use serde::{Deserialize, Serialize};

use tools::ToolId;

use crate::approval::{ApprovalInfo, ApprovalState, GateKind};
use crate::roles::{track_name, track_roles};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    NotStarted,
    InProgress,
    NeedsYou,
    Blocked,
    Done,
    NeedsRerun,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
    /// `base`, `sources`, `roles`, `analyze`, `review`, `render`, `mux`.
    pub id: String,
    pub name: String,
    pub state: StepState,
    pub text: String,
    #[serde(default)]
    pub count: Option<usize>,
    /// 0–1 while a task of this step runs.
    #[serde(default)]
    pub progress: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowStatus {
    pub steps: Vec<Step>,
    /// The first step that is not done (1-based), else the last.
    pub current: usize,
}

/// What the status needs beyond the project state.
pub struct Facts<'a> {
    /// Fitted tracks that have a render output.
    pub rendered: &'a dyn Fn(&str) -> bool,
    /// The worst QC status of a fit's last render (`pass`, `info`,
    /// `warn`, `fail`), when it has one.
    pub qc: &'a dyn Fn(&str) -> Option<String>,
    /// Required tools that are missing.
    pub missing_tools: &'a [ToolId],
    pub muxed: bool,
    pub jobs: &'a [JobRecord],
    pub approvals: &'a [ApprovalInfo],
}

fn step(id: &str, name: &str, state: StepState, text: impl Into<String>) -> Step {
    Step {
        id: id.into(),
        name: name.into(),
        state,
        text: text.into(),
        count: None,
        progress: None,
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

fn running<'a>(jobs: &'a [JobRecord], kinds: &[&str]) -> Vec<&'a JobRecord> {
    jobs.iter()
        .filter(|j| matches!(j.state, JobState::Queued | JobState::Running))
        .filter(|j| kinds.contains(&j.kind.as_str()))
        .collect()
}

fn mean_progress(js: &[&JobRecord]) -> f32 {
    if js.is_empty() {
        return 0.0;
    }
    js.iter().map(|j| j.progress).sum::<f32>() / js.len() as f32
}

/// A fit whose render re-encodes AC-3 / E-AC-3 audio (the Dolby encoder).
fn needs_dolby(st: &ProjectState, fit: &str) -> bool {
    let dolby = st.pool_stream(fit).and_then(|(_, p)| p).is_some_and(|p| {
        let c = p.codec.to_lowercase();
        c.contains("ac3") || c.contains("ac-3")
    });
    let encodes = st
        .fits
        .get(fit)
        .and_then(|f| f.edl.as_ref())
        .is_some_and(|e| e.mode != edl::Mode::SameFps || e.items.iter().any(|i| i.needs_encode()));
    dolby && encodes
}

/// The status of every step.
pub fn workflow(st: &ProjectState, f: &Facts) -> WorkflowStatus {
    let mut steps = Vec::new();
    let base = st.base_source();
    let base_video = base.is_some_and(|b| {
        b.streams
            .iter()
            .flatten()
            .any(|s| s.kind == StreamKind::Video)
    });
    // 1 Base
    steps.push(match base {
        None => step(
            "base",
            "Base",
            StepState::NotStarted,
            "Choose the release whose video you'll keep",
        ),
        Some(_) if !base_video => step(
            "base",
            "Base",
            StepState::Blocked,
            "This file has no video. Pick a release with video.",
        ),
        Some(b) => {
            let n = |k: StreamKind| b.streams.iter().flatten().filter(|s| s.kind == k).count();
            let title = crate::roles::release_title_guess(&b.file_name());
            let what = title.split(" · ").nth(1).map(str::to_string);
            let counts = format!(
                "{}, {}",
                plural(n(StreamKind::Audio), "audio", "audio"),
                plural(n(StreamKind::Subtitles), "subtitle track", "subtitles")
            );
            step(
                "base",
                "Base",
                StepState::Done,
                match what {
                    Some(w) => format!("Done · {w}, {counts}"),
                    None => format!("Done · {counts}"),
                },
            )
        }
    });
    // 2 Sources
    let others = st.sources.len().saturating_sub(usize::from(base.is_some()));
    steps.push(if base.is_none() {
        step(
            "sources",
            "Sources",
            StepState::NotStarted,
            "Add the base first",
        )
    } else if others == 0 && st.settings.base_only == Some(true) {
        step(
            "sources",
            "Sources",
            StepState::Done,
            "Done · the base is enough",
        )
    } else if others == 0 {
        step(
            "sources",
            "Sources",
            StepState::NotStarted,
            "Add Ukrainian dubs and subtitles",
        )
    } else {
        step(
            "sources",
            "Sources",
            StepState::Done,
            format!("Done · {} added", plural(others, "file", "files")),
        )
    });
    // 3 Track roles
    let roles = track_roles(st);
    let blocked = roles.warnings.iter().find(|w| w.severity == "blocked");
    steps.push(if base.is_none() {
        step("roles", "Track roles", StepState::NotStarted, "—")
    } else if let Some(b) = blocked {
        step(
            "roles",
            "Track roles",
            StepState::Blocked,
            b.text
                .split(". ")
                .next()
                .unwrap_or(&b.text)
                .trim_end_matches('.'),
        )
    } else if roles.counts.with_suggestions > 0 {
        let mut s = step(
            "roles",
            "Track roles",
            StepState::NeedsYou,
            format!(
                "Needs you · {} to confirm",
                plural(roles.counts.with_suggestions, "suggestion", "suggestions")
            ),
        );
        s.count = Some(roles.counts.with_suggestions);
        s
    } else {
        step(
            "roles",
            "Track roles",
            StepState::Done,
            "Done · roles confirmed",
        )
    });
    let roles_done = steps[2].state == StepState::Done;
    // 4 Analyze
    let fits = st.active_fit_ids();
    let syncs: Vec<String> = st
        .layout
        .iter()
        .filter(|t| t.treatment == Treatment::SubSync)
        .map(|t| t.track.clone())
        .collect();
    let analysed = fits
        .iter()
        .filter(|t| st.fits.get(*t).is_some_and(|x| x.analysis.is_some()))
        .count();
    let synced = syncs
        .iter()
        .filter(|t| st.sub_syncs.get(*t).is_some_and(|x| x.result.is_some()))
        .count();
    let total = fits.len() + syncs.len();
    let done_n = analysed + synced;
    let a_jobs = running(f.jobs, &["analyze", "subsync", "ads", "speech", "edl"]);
    steps.push(if total == 0 {
        step(
            "analyze",
            "Analyze",
            StepState::NotStarted,
            "Nothing to analyze: give a track the role Fit or Sync",
        )
    } else if done_n < total && f.missing_tools.contains(&ToolId::Ffmpeg) {
        step(
            "analyze",
            "Analyze",
            StepState::Blocked,
            "Analysis needs ffmpeg — set it up in Settings",
        )
    } else if !a_jobs.is_empty() {
        let p = mean_progress(&a_jobs);
        let mut s = step(
            "analyze",
            "Analyze",
            StepState::InProgress,
            format!(
                "In progress · {} % · {done_n} of {total} done",
                (p * 100.0).round()
            ),
        );
        s.progress = Some(p);
        s
    } else if done_n == total {
        step(
            "analyze",
            "Analyze",
            StepState::Done,
            format!("Done · {} analyzed", plural(total, "track", "tracks")),
        )
    } else if analysed > 0 && analysed < fits.len() {
        let stale: Vec<String> = fits
            .iter()
            .filter(|t| st.fits.get(*t).is_some_and(|x| x.analysis.is_none()))
            .map(|t| track_name(st, t))
            .collect();
        step(
            "analyze",
            "Analyze",
            StepState::NeedsRerun,
            format!("Needs re-run · {}", stale.join(", ")),
        )
    } else {
        step(
            "analyze",
            "Analyze",
            StepState::NotStarted,
            format!(
                "Next: Analyze {}",
                plural(total - done_n, "track", "tracks")
            ),
        )
    });
    // 5 Review: open review items and unconfirmed suggestions.
    let (sug, needs) = fits
        .iter()
        .map(|t| crate::steps::open_decisions(st, t))
        .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    let to_check = sug + needs;
    steps.push(if analysed == 0 && synced == 0 {
        step(
            "review",
            "Review",
            StepState::NotStarted,
            "Waits for Analyze",
        )
    } else if to_check > 0 {
        let mut s = step(
            "review",
            "Review",
            StepState::NeedsYou,
            format!(
                "Needs you · {} to check",
                plural(to_check, "thing", "things")
            ),
        );
        s.count = Some(to_check);
        s
    } else {
        step(
            "review",
            "Review",
            StepState::Done,
            "Done · nothing to check",
        )
    });
    // 6 Render + QC
    let rendered = fits.iter().filter(|t| (f.rendered)(t)).count();
    let r_jobs = running(f.jobs, &["render", "retime", "qc"]);
    steps.push(if fits.is_empty() {
        step(
            "render",
            "Render + QC",
            StepState::NotStarted,
            if total == 0 {
                "—"
            } else {
                "Nothing to render"
            },
        )
    } else if !r_jobs.is_empty() {
        let p = mean_progress(&r_jobs);
        let mut s = step(
            "render",
            "Render + QC",
            StepState::InProgress,
            format!("In progress · {} %", (p * 100.0).round()),
        );
        s.progress = Some(p);
        s
    } else if rendered == fits.len() {
        let failed: Vec<String> = fits
            .iter()
            .filter(|t| (f.qc)(t).as_deref() == Some("fail"))
            .map(|t| track_name(st, t))
            .collect();
        let warned = fits
            .iter()
            .filter(|t| (f.qc)(t).as_deref() == Some("warn"))
            .count();
        if !failed.is_empty() {
            let mut s = step(
                "render",
                "Render + QC",
                StepState::NeedsYou,
                format!("Needs you · a check failed: {}", failed.join(", ")),
            );
            s.count = Some(failed.len());
            s
        } else if warned > 0 {
            step(
                "render",
                "Render + QC",
                StepState::Done,
                format!(
                    "Done · {} rendered · {} to look at",
                    plural(rendered, "track", "tracks"),
                    plural(warned, "check", "checks")
                ),
            )
        } else {
            step(
                "render",
                "Render + QC",
                StepState::Done,
                format!(
                    "Done · {} rendered, checks pass",
                    plural(rendered, "track", "tracks")
                ),
            )
        }
    } else if steps[4].state != StepState::Done {
        step(
            "render",
            "Render + QC",
            StepState::NotStarted,
            "Waits for Review",
        )
    } else if f.missing_tools.contains(&ToolId::Deew)
        && fits.iter().any(|t| !(f.rendered)(t) && needs_dolby(st, t))
    {
        step(
            "render",
            "Render + QC",
            StepState::Blocked,
            "Dolby encoder (DEE) not found — set it up in Settings",
        )
    } else {
        step(
            "render",
            "Render + QC",
            StepState::NotStarted,
            format!(
                "Next: Render {}",
                plural(fits.len() - rendered, "track", "tracks")
            ),
        )
    });
    // 7 Mux
    let mux_wait = f
        .approvals
        .iter()
        .any(|a| a.state == ApprovalState::Pending && a.kinds.contains(&GateKind::Mux));
    let m_jobs = running(f.jobs, &["mux"]);
    steps.push(if mux_wait {
        let mut s = step(
            "mux",
            "Mux",
            StepState::NeedsYou,
            "Waiting for your approval",
        );
        s.count = Some(1);
        s
    } else if !m_jobs.is_empty() {
        let p = mean_progress(&m_jobs);
        let mut s = step(
            "mux",
            "Mux",
            StepState::InProgress,
            format!("In progress · {} %", (p * 100.0).round()),
        );
        s.progress = Some(p);
        s
    } else if f.muxed {
        step("mux", "Mux", StepState::Done, "Done · release file ready")
    } else if steps[5].state == StepState::Done && f.missing_tools.contains(&ToolId::Mkvmerge) {
        step(
            "mux",
            "Mux",
            StepState::Blocked,
            "Muxing needs mkvtoolnix — set it up in Settings",
        )
    } else if steps[5].state == StepState::Done || (fits.is_empty() && roles_done) {
        step(
            "mux",
            "Mux",
            StepState::NotStarted,
            "Next: Mux the release file",
        )
    } else {
        step("mux", "Mux", StepState::NotStarted, "—")
    });
    let current = steps
        .iter()
        .position(|s| s.state != StepState::Done)
        .map_or(steps.len(), |i| i + 1);
    WorkflowStatus { steps, current }
}

#[cfg(test)]
mod tests {
    use super::*;
    use project::{Op, PoolStream, SourceEntry, SourceKind};

    fn facts<'a>(rendered: &'a dyn Fn(&str) -> bool, jobs: &'a [JobRecord]) -> Facts<'a> {
        Facts {
            rendered,
            qc: &|_| None,
            missing_tools: &[],
            muxed: false,
            jobs,
            approvals: &[],
        }
    }

    fn stream(index: u32, kind: StreamKind, lang: &str) -> PoolStream {
        PoolStream {
            index,
            kind,
            codec: "aac".into(),
            lang: lang.into(),
            title: None,
            default: false,
            forced: false,
            commentary: false,
            channels: Some(2),
            sample_rate: None,
            bitrate_kbps: Some(128),
            delay_ms: 0.0,
            width_height: None,
            fps: None,
            mkv_id: None,
            profile: None,
            lang_guess: None,
        }
    }

    #[test]
    fn fresh_then_first_use_then_confirmed() {
        let no = |_: &str| false;
        let st = ProjectState::default();
        let w = workflow(&st, &facts(&no, &[]));
        assert_eq!(w.steps.len(), 7);
        assert_eq!(w.steps[0].state, StepState::NotStarted);
        assert_eq!(
            w.steps[0].text,
            "Choose the release whose video you'll keep"
        );
        assert_eq!(w.current, 1);

        let base = SourceEntry {
            id: 0,
            path: "/m/Show.S01E01.2012.BDRip.1080p.mkv".into(),
            kind: SourceKind::Container,
            streams: Some(vec![
                stream(0, StreamKind::Video, "und"),
                stream(1, StreamKind::Audio, "jpn"),
            ]),
            attachments: vec![],
            chapters: 0,
            duration_secs: None,
        };
        let mut dub_s = stream(0, StreamKind::Audio, "und");
        dub_s.lang_guess = Some("ukr".into());
        let dub = SourceEntry {
            id: 1,
            path: "/m/ukr.aac".into(),
            kind: SourceKind::Audio,
            streams: Some(vec![dub_s]),
            attachments: vec![],
            chapters: 0,
            duration_secs: None,
        };
        let mut st = Op::AddSource {
            source: base.clone(),
        }
        .apply(&st)
        .unwrap();
        for e in crate::pool::default_includes(&st, &base, true, None) {
            st = Op::IncludeTrack {
                entry: e,
                at: None,
                reference: None,
            }
            .apply(&st)
            .unwrap();
        }
        let w = workflow(&st, &facts(&no, &[]));
        assert_eq!(w.steps[0].state, StepState::Done);
        assert_eq!(w.steps[0].text, "Done · BDRip 1080p, 1 audio, 0 subtitles");
        assert_eq!(w.steps[2].state, StepState::Blocked, "{:?}", w.steps[2]);
        assert_eq!(w.steps[2].text, "No Ukrainian audio in the output");
        assert_eq!(w.steps[1].state, StepState::NotStarted);
        // "The base is enough": Sources is done without other files.
        let mut only = st.clone();
        only.settings.base_only = Some(true);
        let w = workflow(&only, &facts(&no, &[]));
        assert_eq!(w.steps[1].state, StepState::Done);
        assert_eq!(w.steps[1].text, "Done · the base is enough");

        st = Op::AddSource {
            source: dub.clone(),
        }
        .apply(&st)
        .unwrap();
        for e in crate::pool::default_includes(&st, &dub, false, Some("jpn")) {
            st = Op::IncludeTrack {
                entry: e,
                at: None,
                reference: Some("0:1".into()),
            }
            .apply(&st)
            .unwrap();
        }
        let sug: Vec<_> = ["0:1", "1:0"]
            .iter()
            .flat_map(|t| crate::pool::suggestions_for(&st, t))
            .collect();
        st = Op::SetSuggestions { suggestions: sug }.apply(&st).unwrap();
        let w = workflow(&st, &facts(&no, &[]));
        assert_eq!(w.steps[1].text, "Done · 1 file added");
        assert_eq!(w.steps[2].state, StepState::NeedsYou);
        assert_eq!(w.steps[2].count, Some(2));
        assert_eq!(w.steps[2].text, "Needs you · 2 suggestions to confirm");
        assert_eq!(w.current, 3);
        assert_eq!(w.steps[3].text, "Next: Analyze 1 track");

        st = Op::ConfirmSuggestions {
            tracks: None,
            fields: None,
        }
        .apply(&st)
        .unwrap();
        let w = workflow(&st, &facts(&no, &[]));
        assert_eq!(w.steps[2].state, StepState::Done);
        assert_eq!(w.current, 4);
        // A running analysis.
        let job = JobRecord {
            id: 1,
            kind: "analyze".into(),
            label: "analyze 1:0".into(),
            priority: jobs::Priority::Normal,
            state: JobState::Running,
            progress: 0.5,
            message: String::new(),
            created_ts: 0,
            started_ts: None,
            finished_ts: None,
            result: None,
            error: None,
            actor: "user".into(),
            history_node_id: None,
            owner_pid: 0,
            track: None,
            stages: vec![],
            detail: None,
            updated_ms: None,
        };
        let jobs = [job];
        let w = workflow(&st, &facts(&no, &jobs));
        assert_eq!(w.steps[3].state, StepState::InProgress);
        assert_eq!(w.steps[3].progress, Some(0.5));
        assert_eq!(w.steps[3].text, "In progress · 50 % · 0 of 1 done");
    }
}
