//! Track roles, suggestions and the workflow status on the [`Api`].

use project::{Actor, Op};

use super::{Api, ApiError, ApiResult, Caller};
use crate::pipeline::Session;
use crate::roles::{Role, TrackRoles, role_change_label, role_ops, track_name, track_roles};
use crate::types::*;
use crate::workflow::{Facts, WorkflowStatus, workflow};

impl Api {
    /// Every pool track with its role, suggestions, title preview, the
    /// warnings with their actions and the order check.
    pub fn track_roles(&self) -> ApiResult<TrackRoles> {
        let s = Session::open(&self.path()?)?;
        Ok(crate::roles::with_follows(
            &s,
            track_roles(s.project.state()),
        ))
    }

    /// Gives a track a role (one history node).
    pub fn track_role_set(&self, c: &Caller, r: &TrackRoleReq) -> ApiResult<TrackRoles> {
        let role = Role::parse(&r.role).ok_or_else(|| {
            ApiError::Invalid(format!(
                "role '{}': reference_keep, reference, keep, fit, sync, compatibility or drop",
                r.role
            ))
        })?;
        let mut s = self.session(c)?;
        let st = s.project.state().clone();
        if st.pool_stream(&r.track).is_none() && st.output_track(&r.track).is_none() {
            return Err(ApiError::NotFound(format!("no track {}", r.track)));
        }
        let ops =
            role_ops(&st, &r.track, role, r.reference.as_deref()).map_err(ApiError::Invalid)?;
        if !ops.is_empty() {
            let label = role_change_label(&st, &r.track, role);
            let head = s.apply_labeled(Op::Batch { ops }, Actor::User, &label)?;
            self.emit_head(head);
        }
        Ok(crate::roles::with_follows(
            &s,
            track_roles(s.project.state()),
        ))
    }

    /// Confirms the suggestions of some tracks, or of all ("Confirm
    /// roles"), as one history node.
    pub fn suggestions_confirm(
        &self,
        c: &Caller,
        r: &SuggestionsConfirmReq,
    ) -> ApiResult<TrackRoles> {
        let mut s = self.session(c)?;
        let st = s.project.state().clone();
        if let Some(f) = &r.fields
            && let Some(bad) = f
                .iter()
                .find(|x| !project::suggest::FIELDS.contains(&x.as_str()))
        {
            return Err(ApiError::Invalid(format!(
                "unknown suggestion field '{bad}'"
            )));
        }
        let before = track_roles(&st);
        if before.counts.with_suggestions == 0 {
            return Ok(before);
        }
        let label = match &r.tracks {
            None => format!("Confirm roles ({} tracks)", before.counts.with_suggestions),
            Some(t) if t.len() == 1 => format!("Confirm {}", track_name(&st, &t[0])),
            Some(t) => format!("Confirm {} tracks", t.len()),
        };
        let head = s.apply_labeled(
            Op::ConfirmSuggestions {
                tracks: r.tracks.clone(),
                fields: r.fields.clone(),
            },
            Actor::User,
            &label,
        )?;
        self.emit_head(head);
        Ok(crate::roles::with_follows(
            &s,
            track_roles(s.project.state()),
        ))
    }

    /// Per workflow step: state, one line of text, count / progress.
    pub fn workflow_status(&self) -> ApiResult<WorkflowStatus> {
        let s = Session::open(&self.path()?)?;
        let jobs = self.jobs_list()?;
        let approvals = self.approvals_list()?;
        workflow_for(&s, &jobs, &approvals)
    }
}

/// The workflow of a session with the given jobs and approvals: the open
/// project's status, or another project's (the season's episodes, Home's
/// recent list) with none.
pub(crate) fn workflow_for(
    s: &Session,
    jobs: &[jobs::JobRecord],
    approvals: &[crate::approval::ApprovalInfo],
) -> ApiResult<WorkflowStatus> {
    let muxed = s.project.meta("muxed")?.is_some();
    let rendered = |t: &str| s.rendered_for(t).is_ok();
    let qc = |t: &str| -> Option<String> {
        let out = s.rendered_for(t).ok()?;
        let b = std::fs::read(crate::pipeline::sidecar(&out.output, "qc.json")).ok()?;
        let q: qc::QcReport = serde_json::from_slice(&b).ok()?;
        // Judged as Render judges it: accepted stretches, stored keeps.
        let f = s.project.state().fits.get(t).map(|f| &**f);
        let review: Vec<edl::ReviewItem> = f
            .map(|f| f.review.iter().cloned().collect())
            .unwrap_or_default();
        let lines = crate::steps::qc_lines_in(&q, &crate::steps::QcContext::of(&review, f));
        Some(crate::steps::worst(&lines).to_string())
    };
    let missing: Vec<tools::ToolId> = [
        tools::ToolId::Ffmpeg,
        tools::ToolId::Mkvmerge,
        tools::ToolId::Deew,
    ]
    .into_iter()
    .filter(|t| !s.tools.is_available(*t))
    .collect();
    Ok(workflow(
        s.project.state(),
        &Facts {
            rendered: &rendered,
            qc: &qc,
            missing_tools: &missing,
            muxed,
            jobs,
            approvals,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use project::{PoolStream, SourceEntry, SourceKind, StreamKind};

    fn stream(index: u32, kind: StreamKind, lang: &str, guess: Option<&str>) -> PoolStream {
        PoolStream {
            index,
            kind,
            codec: if kind == StreamKind::Video {
                "hevc"
            } else {
                "aac"
            }
            .into(),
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
            lang_guess: guess.map(str::to_string),
        }
    }

    /// A project with a base (video, ukr, eng, jpn) and `jap.aac`, built
    /// from ops (no probing), opened in a headless Api.
    fn api_with_fixture(dir: &std::path::Path) -> Api {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let api = Api::headless(rt.handle());
        std::mem::forget(rt);
        let path = dir.join("t.dubfit");
        api.project_create(
            &Caller::user(),
            &ProjectCreateReq {
                path: path.clone(),
                settings: Default::default(),
            },
        )
        .unwrap();
        let mut s = Session::open(&path).unwrap();
        let base = SourceEntry {
            id: 0,
            path: dir.join("Show.S01E01.mkv"),
            kind: SourceKind::Container,
            streams: Some(vec![
                stream(0, StreamKind::Video, "und", None),
                stream(1, StreamKind::Audio, "ukr", None),
                stream(2, StreamKind::Audio, "eng", None),
                stream(3, StreamKind::Audio, "jpn", None),
            ]),
            attachments: vec![],
            chapters: 0,
            duration_secs: None,
        };
        let jap = SourceEntry {
            id: 1,
            path: dir.join("jap.aac"),
            kind: SourceKind::Audio,
            streams: Some(vec![stream(0, StreamKind::Audio, "und", Some("jpn"))]),
            attachments: vec![],
            chapters: 0,
            duration_secs: None,
        };
        let mut st = s.project.state().clone();
        let mut ops = Vec::new();
        for (src, is_base) in [(base, true), (jap, false)] {
            let op = Op::AddSource {
                source: src.clone(),
            };
            st = op.apply(&st).unwrap();
            ops.push(op);
            for e in crate::pool::default_includes(&st, &src, is_base, Some("jpn")) {
                let op = Op::IncludeTrack {
                    entry: e,
                    at: None,
                    reference: (!is_base).then(|| "0:3".to_string()),
                };
                st = op.apply(&st).unwrap();
                ops.push(op);
            }
        }
        let op = Op::SetLayout {
            layout: crate::pool::arrange(&st, Some("jpn")),
        };
        st = op.apply(&st).unwrap();
        ops.push(op);
        let sug = ["0:1", "0:2", "0:3", "1:0"]
            .iter()
            .flat_map(|t| crate::pool::suggestions_for(&st, t))
            .collect();
        ops.push(Op::SetSuggestions { suggestions: sug });
        s.apply(Op::Batch { ops }, Actor::User).unwrap();
        api
    }

    #[test]
    fn confirm_all_is_one_undoable_node_and_roles_set_through_the_api() {
        let dir = tempfile::tempdir().unwrap();
        let api = api_with_fixture(dir.path());
        let c = Caller::user();
        let r = api.track_roles().unwrap();
        assert!(!r.confirmed);
        let n = r.counts.with_suggestions;
        assert_eq!(n, 4, "{:?}", r.counts);
        let w = api.workflow_status().unwrap();
        assert_eq!(w.steps[2].count, Some(4));
        let head = api.head().unwrap();
        let r = api
            .suggestions_confirm(&c, &SuggestionsConfirmReq::default())
            .unwrap();
        assert!(r.confirmed);
        assert_eq!(api.head().unwrap(), head + 1, "one history node");
        let nodes = api.history_list().unwrap();
        assert!(
            nodes
                .iter()
                .any(|x| x.label.as_deref() == Some("Confirm roles (4 tracks)"))
        );
        api.undo().unwrap();
        assert_eq!(api.track_roles().unwrap().counts.with_suggestions, 4);
        // A role change through the Api, with its label.
        let r = api
            .track_role_set(
                &c,
                &TrackRoleReq {
                    track: "1:0".into(),
                    role: "drop".into(),
                    reference: None,
                },
            )
            .unwrap();
        let x = r.groups[1].rows[0].clone();
        assert_eq!(x.role, Role::Drop);
        let nodes = api.history_list().unwrap();
        assert!(
            nodes
                .iter()
                .any(|x| x.label.as_deref() == Some("Role of Japanese audio (jap.aac): Drop")),
            "{nodes:?}"
        );
        // Japanese audio is no longer anyone's reference.
        assert_eq!(r.groups[0].rows[3].role, Role::Keep);
        assert!(
            api.track_role_set(
                &c,
                &TrackRoleReq {
                    track: "0:3".into(),
                    role: "reference".into(),
                    reference: None,
                },
            )
            .is_err()
        );
        assert!(
            api.track_role_set(
                &c,
                &TrackRoleReq {
                    track: "0:1".into(),
                    role: "boss".into(),
                    reference: None,
                },
            )
            .is_err()
        );
    }
}
