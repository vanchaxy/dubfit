//! Subtitle ad detection over the Api: scan the release's subtitle tracks
//! (a job), list the findings, decide one.

use project::{Actor, Op};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Api, ApiError, ApiResult, Caller};
use crate::pipeline::Session;
use crate::roles::track_name;
use crate::types::JobStarted;

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SubAdsDetectReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// One subtitle track (`"<source>:<stream>"`); omit for every subtitle
    /// track of the release.
    #[serde(default)]
    pub track: Option<String>,
    /// The in-app LLM classifier: `false` skips it for this run;
    /// default: the app setting.
    #[serde(default)]
    pub llm: Option<bool>,
    /// Scan again even when the file was already scanned (default false).
    #[serde(default)]
    pub again: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SubAdsReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// One subtitle track; omit for all.
    #[serde(default)]
    pub track: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SubAdDecideReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// The subtitle track.
    pub track: String,
    /// The finding's key (`link@6-6`) or id.
    pub finding: String,
    /// `delete`, `trim` or `keep` (one of the finding's options); omit to
    /// return it to its suggestion.
    #[serde(default)]
    pub action: Option<String>,
    /// With `keep`: `true` — it is not an ad at all (the corpus says
    /// `not_an_ad`); `false` or omitted — an ad kept on purpose
    /// (`keep`).
    #[serde(default)]
    pub not_ad: Option<bool>,
}

/// One finding as Review and MCP show it (timeline seconds).
pub(crate) fn finding_json(
    s: &Session,
    track: &str,
    sa: &project::SubAds,
    f: &project::SubAdFinding,
) -> Value {
    let (a, b) = timeline_span(s, track, f);
    json!({
        "id": f.id, "key": f.key, "kind": f.kind, "state": sa.state(f), "action": sa.action(f),
        "decided_by": sa.decisions.get(&f.key).map(|d| d.by.clone()),
        "not_ad": sa.decisions.get(&f.key).is_some_and(|d| d.not_ad),
        "start_secs": a, "end_secs": b, "source_start_secs": f.start, "source_end_secs": f.end,
        "cues": f.cues, "events": f.events.len(), "text": f.text, "matches": f.matches,
        "category": f.category, "confidence": f.confidence, "by": f.by, "reason": f.reason,
        "suggested": f.suggested, "options": f.options, "review": f.review,
        "credits": f.credits, "banner": f.banner, "qr": f.qr, "after": f.after, "alt": f.alt,
    })
}

/// Where a finding is on the editor's timeline: its cues through the
/// track's map (sync and hand edits), minus the view delay.
pub(crate) fn timeline_span(s: &Session, track: &str, f: &project::SubAdFinding) -> (f64, f64) {
    let delay = s.sub_view_delay();
    let map = s.sub_time_map(track).ok().flatten();
    let span = match &map {
        Some(m) => m.map_span(f.start, f.end).map(|x| (x.0, x.1)),
        None => Some((f.start, f.end)),
    };
    let (a, b) = span.unwrap_or((f.start, f.end));
    (a - delay, b - delay)
}

impl Api {
    /// Scans the release's subtitle tracks for ads (a job, one history
    /// node).
    pub fn subtitle_ads_detect(&self, c: &Caller, r: &SubAdsDetectReq) -> ApiResult<JobStarted> {
        let path = self.ep_path(&r.ep)?;
        let s = Session::open(&path)?;
        let tracks = s.release_subtitle_tracks();
        if tracks.is_empty() {
            return Err(ApiError::Invalid(
                "the release has no subtitle tracks (Track roles)".into(),
            ));
        }
        if let Some(t) = &r.track
            && !tracks.iter().any(|x| &x.track == t)
        {
            return Err(ApiError::Invalid(format!(
                "{t} is not a subtitle track of the release"
            )));
        }
        drop(s);
        let llm = if r.llm != Some(false) {
            crate::classifier::setup()
        } else {
            None
        };
        let only = r.track.clone().map(|t| vec![t]);
        let again = r.again;
        self.submit_at(
            path,
            c,
            "subads",
            "subtitle ad scan".into(),
            Some("subads".into()),
            move |s| {
                let rep = s.sub_ads_detect(only.as_deref(), llm.as_ref(), !again, Actor::Auto)?;
                Ok(serde_json::to_value(&rep)?)
            },
        )
    }

    /// The findings of the release's subtitle tracks, with their state and
    /// timeline times; image tracks say they are checked by eye.
    pub fn subtitle_ads(&self, r: &SubAdsReq) -> ApiResult<Value> {
        let s = Session::open(&self.ep_path(&r.ep)?)?;
        let st = s.project.state().clone();
        let mut out = Vec::new();
        for t in s.release_subtitle_tracks() {
            if r.track.as_ref().is_some_and(|x| x != &t.track) {
                continue;
            }
            let sa = st.sub_ads.get(&t.track);
            let stale = match (sa, t.image) {
                (_, true) => false,
                (None, _) => true,
                (Some(sa), _) => s
                    .sub_events(&t.track)
                    .map(|x| x.3 != sa.scan.hash)
                    .unwrap_or(false),
            };
            out.push(json!({
                "track": t.track, "track_name": track_name(&st, &t.track), "codec": t.codec,
                "image": t.image, "scanned": sa.is_some(), "stale": stale,
                "cues": sa.map(|x| x.scan.cues),
                "classifier": sa.and_then(|x| x.scan.classifier.clone()),
                "findings": sa.map(|x| x.scan.findings.iter().map(|f| finding_json(&s, &t.track, x, f)).collect::<Vec<_>>()).unwrap_or_default(),
                "note": if t.image { Some("image subtitles: ads can't be detected in them; check them by eye") } else { None },
            }));
        }
        Ok(json!({ "tracks": out }))
    }

    /// Decides one finding (one history node; saved to the ad corpus).
    pub fn subtitle_ad_decide(&self, c: &Caller, r: &SubAdDecideReq) -> ApiResult<Value> {
        self.with_corpus(c, &r.ep, || self.subtitle_ad_decide_inner(c, r))
    }

    fn subtitle_ad_decide_inner(&self, c: &Caller, r: &SubAdDecideReq) -> ApiResult<Value> {
        let mut s = Session::open(&self.ep_path(&r.ep)?)?;
        s.actor = c.actor;
        s.batch = c.batch.clone();
        let st = s.project.state().clone();
        let sa = st.sub_ads.get(&r.track).ok_or_else(|| {
            ApiError::Invalid(format!(
                "no subtitle ad scan of {}: subtitle_ads_detect",
                r.track
            ))
        })?;
        let f = sa
            .scan
            .findings
            .iter()
            .find(|f| f.key == r.finding || f.id.to_string() == r.finding)
            .ok_or_else(|| ApiError::Invalid(format!("no finding {} in {}", r.finding, r.track)))?;
        let by = if c.actor == Actor::Mcp {
            "claude"
        } else {
            "user"
        };
        let name = track_name(&st, &r.track);
        let what = match f.kind.as_str() {
            "qr" => "QR code",
            "credit_block" => "credit block",
            "payment" => "payment details",
            "link" => "link",
            "banner" => "banner",
            _ => "promo cue",
        };
        let label = match r.action.as_deref() {
            Some("delete") => format!("Subtitle {what} deleted — {name}"),
            Some("trim") => format!("Subtitle {what} trimmed — {name}"),
            Some("keep") if r.not_ad == Some(true) => {
                format!("Subtitle {what}: not an ad, kept — {name}")
            }
            Some("keep") => format!("Subtitle {what} kept — {name}"),
            _ => format!("Subtitle {what} back to suggested — {name}"),
        };
        // A keep is an ad kept on purpose unless "not an ad" is said.
        let not_ad = r.action.as_deref() == Some("keep") && r.not_ad == Some(true);
        let head = s.apply_labeled(
            Op::DecideSubAd {
                track: r.track.clone(),
                key: f.key.clone(),
                action: r.action.clone(),
                by: by.into(),
                not_ad,
            },
            Actor::User,
            &label,
        )?;
        self.emit_head(head);
        let st = s.project.state();
        let sa = &st.sub_ads[&r.track];
        let f = sa
            .scan
            .findings
            .iter()
            .find(|x| x.key == f.key)
            .expect("kept");
        Ok(json!({ "label": label, "finding": finding_json(&s, &r.track, sa, f) }))
    }
}
