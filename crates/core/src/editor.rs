//! The timeline editor's model: regions on the lanes with their decision
//! states, edits by time, waveform peaks and spectrogram columns.
//! Everything here is pure; the [`Api`](crate::Api) side (`api/editor.rs`)
//! loads the PCM and the project.

use std::collections::BTreeMap;

use edl::{Edl, EdlItem, EdlOp, ReviewItem, ReviewKind, Samples};
use project::AdsState;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// One region on a lane: a decision, a label or a mark.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Region {
    /// Unique in the timeline.
    pub id: String,
    /// The lane it is drawn on (`src:<fit>`, `res:<fit>`, `enc:<fit>`,
    /// `subs:<track>`, `qc`, `ruler`).
    pub lane: String,
    /// `matched`, `boundary`, `cut`, `fill`, `mute`, `silence`, `speed`,
    /// `ad`, `review`, `qc`, `reencoded`, `join`, `subs_low`, `marker`.
    pub kind: String,
    /// Output seconds (lane time).
    pub start: f64,
    pub end: f64,
    /// Short label in words.
    pub label: String,
    /// Decision state: `suggested`, `needs`, `confirmed`, `changed`,
    /// `rejected`; `None` for marks and labels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// Decision key (`decision_set`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The fitted track it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<String>,
    /// Review item id, when one covers it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<u32>,
    /// Number in the "to check" order (set on the whole timeline).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<u32>,
    /// Edges can be dragged (boundary moves).
    #[serde(default)]
    pub editable: bool,
    /// Inspector content: found / why / options / numbers.
    #[serde(default)]
    pub detail: Value,
}

/// Decision states.
pub const SUGGESTED: &str = "suggested";
pub const NEEDS: &str = "needs";
pub const CONFIRMED: &str = "confirmed";
pub const CHANGED: &str = "changed";
pub const REJECTED: &str = "rejected";

/// Seconds as `h:mm:ss.mmm`.
pub fn tc(t: f64) -> String {
    let neg = t < 0.0;
    let ms = (t.abs() * 1000.0).round() as i64;
    let (h, m, s, f) = (
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1000) % 60,
        ms % 1000,
    );
    format!("{}{h}:{m:02}:{s:02}.{f:03}", if neg { "−" } else { "" })
}

/// Short time for labels: `10:01.2` / `1:02:03.4`.
pub fn short_tc(t: f64) -> String {
    let ds = (t.max(0.0) * 10.0).round() as i64;
    let (h, m, s, d) = (ds / 36_000, (ds / 600) % 60, (ds / 10) % 60, ds % 10);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{d}")
    } else {
        format!("{m}:{s:02}.{d}")
    }
}

/// A length in words: `30.0 s`, `0.25 s`, `230 ms`.
pub fn secs_words(s: f64) -> String {
    let a = s.abs();
    if a < 1.0 {
        if (a * 1000.0).round() % 10.0 == 0.0 && a >= 0.1 {
            format!("{a:.2} s")
        } else {
            format!("{:.0} ms", a * 1000.0)
        }
    } else if a < 10.0 {
        format!("{a:.2} s")
    } else {
        format!("{a:.1} s")
    }
}

fn db_words(db: f32) -> String {
    if db.abs() < 0.05 {
        "0 dB".into()
    } else {
        format!("{}{:.1} dB", if db < 0.0 { "−" } else { "+" }, db.abs())
    }
}

/// The ad category in words.
pub fn category_words(c: &str) -> &'static str {
    match c {
        "voiceover_credit" => "voice-over credits",
        "sponsor_ad" => "sponsor ad",
        "website_visit" => "website promo",
        "subscribe_request" => "subscribe request",
        "telegram_promo" => "Telegram promo",
        "social_media_promo" => "social media promo",
        "donation_request" => "donation request",
        "military_donation" => "fundraising appeal",
        "channel_promo" => "channel promo",
        "other" => "promo",
        _ => "not an ad",
    }
}

/// The offset of a Dub item in words: the dub's content comes later
/// ("late") or earlier ("early") than the reference.
pub fn offset_words(dub_minus_out_secs: f64) -> String {
    let d = dub_minus_out_secs;
    let w = if d.abs() < 1.0 {
        format!("{:.0} ms", d.abs() * 1000.0)
    } else {
        secs_words(d)
    };
    if d.abs() < 0.0005 {
        "in sync".into()
    } else if d > 0.0 {
        format!("late {w}")
    } else {
        format!("early {w}")
    }
}

/// Speed in words (`×1.0427 (25 → 23.976 fps)` for the standard ratios).
pub fn speed_words(num: i64, den: i64, tempo: bool) -> String {
    let r = num as f64 / den as f64;
    let fps = [
        (25.0, 24000.0 / 1001.0, "25 → 23.976 fps"),
        (24000.0 / 1001.0, 25.0, "23.976 → 25 fps"),
        (25.0, 24.0, "25 → 24 fps"),
        (24.0, 25.0, "24 → 25 fps"),
        (24.0, 24000.0 / 1001.0, "24 → 23.976 fps"),
        (24000.0 / 1001.0, 24.0, "23.976 → 24 fps"),
    ]
    .iter()
    .find(|(a, b, _)| (a / b - r).abs() < 2e-5)
    .map(|x| format!(" ({})", x.2))
    .unwrap_or_default();
    format!(
        "{} ×{r:.4}{fps}{}",
        if tempo { "tempo" } else { "speed" },
        if tempo { " (pitch kept)" } else { "" }
    )
}

/// `dub − out` of the first Dub item (the Source lane's placement).
pub fn first_offset(edl: &Edl) -> f64 {
    edl.items
        .iter()
        .find_map(|i| match i {
            EdlItem::Dub { .. } => i.dub_pos(i.out_start()).map(|d| d - i.out_start() as f64),
            _ => None,
        })
        .unwrap_or(0.0)
}

/// One Dub item of an edit list on the time axes the editor links: its
/// output seconds, the same stretch on the Source lane (dub time placed by
/// the first offset) and in the dub file.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct MapPiece {
    pub out_a: f64,
    pub out_b: f64,
    pub src_a: f64,
    pub src_b: f64,
    pub file_a: f64,
    pub file_b: f64,
}

/// The Dub items of `edl` as map pieces, in output order. Fills, mutes and
/// silence have no source and are left out.
pub fn source_map(edl: &Edl) -> Vec<MapPiece> {
    let rate = edl.rate as f64;
    let off0 = first_offset(edl);
    edl.items
        .iter()
        .filter(|i| matches!(i, EdlItem::Dub { .. }))
        .filter_map(|i| {
            let (a, b) = (i.out_start(), i.out_end());
            let (da, db) = (i.dub_pos(a)?, i.dub_pos(b)?);
            Some(MapPiece {
                out_a: a as f64 / rate,
                out_b: b as f64 / rate,
                src_a: (da - off0) / rate,
                src_b: (db - off0) / rate,
                file_a: da / rate,
                file_b: db / rate,
            })
        })
        .collect()
}

/// A stretch where dubs sound and every base track is silent.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SilentBase {
    pub start: f64,
    pub end: f64,
    /// The fits that sound there.
    pub fits: Vec<String>,
}

/// Columns (`col` seconds each, from `t0`) where every base is below −60
/// dBFS and at least two dubs are above −45 dBFS; runs of at least 40 ms
/// (gaps up to 2 columns bridged), snapped outward to whole `frame`s inside
/// the window. A dub belongs to a run when it sounds in at least a quarter
/// of its columns.
pub fn sound_where_base_silent(
    t0: f64,
    col: f64,
    bases: &[Vec<[f32; 2]>],
    dubs: &[(String, Vec<[f32; 2]>)],
    frame: f64,
) -> Vec<SilentBase> {
    silent_base_runs(t0, col, bases, dubs, frame, 2)
}

/// The start / end check (`ends`) of one dub in the analyse job, on the
/// intended output of `edl` and its reference over the first and last 3 s
/// (1 ms columns, runs of at least 40 ms snapped outward to whole frames).
pub fn ends_of_fit(
    edl: &Edl,
    dub: &dyn patch::PcmSource,
    reference: &dyn patch::PcmSource,
) -> anyhow::Result<Vec<[f64; 2]>> {
    let model = patch::OutputModel::new(edl, dub, reference)?;
    let rate = edl.rate as f64;
    let len = edl.out_len();
    let dur = len as f64 / rate;
    let frame = edl.frame_samples as f64 / rate;
    let mut wins = vec![(0.0, dur.min(3.0))];
    if dur > 6.0 {
        wins.push((dur - 3.0, dur));
    }
    let mut out = Vec::new();
    for (a, b) in wins {
        let (s, e) = ((a * rate).round() as Samples, (b * rate).round() as Samples);
        if e <= s {
            continue;
        }
        let n = (e - s) as usize;
        let res = model.render(s, n);
        let base = reference.read(s, n);
        let per = (rate / 1000.0).round().max(1.0) as usize;
        let cols = |v: &[f32], ch: usize| -> Vec<[f32; 2]> {
            v.chunks(per * ch.max(1))
                .map(|c| {
                    let m = c.iter().fold(0f32, |m, x| m.max(x.abs()));
                    [-m, m]
                })
                .collect()
        };
        let r = cols(&res, model.channels());
        let bs = cols(&base, reference.channels());
        let col = per as f64 / rate;
        out.extend(
            silent_base_runs(a, col, &[bs], &[(String::new(), r)], frame, 1)
                .into_iter()
                .map(|x| [x.start, x.end]),
        );
    }
    Ok(out)
}

/// The start / end moments of a fit: one `Sting` review item per stretch of
/// `ends` (output seconds, whole frames), with `silence` (whole frames,
/// copied: 0 s re-encoded), `base` (the base's sound, fading into the dub)
/// and `keep` (the default: what the derived list plays). Numbered from
/// `next_id`.
pub fn sting_items(edl: &Edl, ends: &[[f64; 2]], next_id: u32) -> Vec<edl::ReviewItem> {
    let rate = edl.rate as f64;
    let n = edl.frame_samples.max(1) as Samples;
    let len = edl.out_len();
    let snap_down = |t: f64| (((t * rate) / n as f64).floor() as Samples * n).clamp(0, len);
    let snap_up = |t: f64| (((t * rate) / n as f64).ceil() as Samples * n).clamp(0, len);
    let mut out = Vec::new();
    for (k, &[a, b]) in ends.iter().enumerate() {
        let (s, e) = (snap_down(a), snap_up(b));
        if e <= s {
            continue;
        }
        let start = s == 0;
        let frames = (e - s) / n;
        let edge = if start { "start" } else { "end" };
        let keep: Vec<EdlItem> = edl.items.iter().filter_map(|it| it.clipped(s, e)).collect();
        let fade = 30.0;
        let base = vec![EdlItem::Fill {
            out_start: s,
            ref_start: s,
            len: e - s,
            gain: edl::Gains::unity(edl.channels as usize),
            xfade_in_ms: if start { 0.0 } else { fade },
            xfade_out_ms: if start { fade } else { 0.0 },
        }];
        out.push(edl::ReviewItem {
            id: next_id + k as u32,
            kind: edl::ReviewKind::Sting,
            message: format!(
                "sting at the {edge}: sound in the dub where the base is silent {:.3}–{:.3} s, frames {frames}",
                s as f64 / rate,
                e as f64 / rate
            ),
            out_start: s,
            out_end: e,
            tail: false,
            options: vec![
                edl::ReviewOption {
                    name: "silence".into(),
                    description: format!(
                        "Silence the {} {} frame{} (0 s re-encoded)",
                        if start { "first" } else { "last" },
                        frames,
                        if frames == 1 { "" } else { "s" }
                    ),
                    items: vec![EdlItem::Silence {
                        out_start: s,
                        len: e - s,
                    }],
                },
                edl::ReviewOption {
                    name: "base".into(),
                    description: format!(
                        "The base's sound here, fading {} the dub",
                        if start { "into" } else { "out of" }
                    ),
                    items: base,
                },
                edl::ReviewOption {
                    name: "keep".into(),
                    description: "Keep the dub's sound".into(),
                    items: keep,
                },
            ],
            default_option: "keep".into(),
            resolved: None,
            reason: None,
        });
    }
    out
}

/// [`sound_where_base_silent`] with the number of dubs that must sound.
fn silent_base_runs(
    t0: f64,
    col: f64,
    bases: &[Vec<[f32; 2]>],
    dubs: &[(String, Vec<[f32; 2]>)],
    frame: f64,
    min_dubs: usize,
) -> Vec<SilentBase> {
    const QUIET: f32 = 0.001; // −60 dBFS
    const LOUD: f32 = 0.005_623; // −45 dBFS
    let amp = |p: &[f32; 2]| p[0].abs().max(p[1].abs());
    let n = dubs
        .iter()
        .map(|d| d.1.len())
        .chain(bases.iter().map(Vec::len))
        .min()
        .unwrap_or(0);
    let loud: Vec<Vec<bool>> = dubs
        .iter()
        .map(|(_, v)| v[..n].iter().map(|p| amp(p) > LOUD).collect())
        .collect();
    let flag: Vec<bool> = (0..n)
        .map(|c| {
            bases.iter().all(|b| amp(&b[c]) < QUIET)
                && loud.iter().filter(|l| l[c]).count() >= min_dubs
        })
        .collect();
    let mut out = Vec::new();
    let mut c = 0;
    while c < n {
        if !flag[c] {
            c += 1;
            continue;
        }
        let a = c;
        let mut b = c;
        let mut k = c + 1;
        while k < n && (flag[k] || (k + 2 < n && (flag[k + 1] || flag[k + 2]))) {
            if flag[k] {
                b = k;
            }
            k += 1;
        }
        c = b + 1;
        let len = (b + 1 - a) as f64 * col;
        if len < 0.040 {
            continue;
        }
        let fits: Vec<String> = dubs
            .iter()
            .zip(&loud)
            .filter(|(_, l)| l[a..=b].iter().filter(|x| **x).count() * 4 >= b + 1 - a)
            .map(|(d, _)| d.0.clone())
            .collect();
        let (mut s, mut e) = (t0 + a as f64 * col, t0 + (b + 1) as f64 * col);
        if frame > 0.0 {
            s = (s / frame + 1e-9).floor() * frame;
            e = (e / frame - 1e-9).ceil() * frame;
        }
        out.push(SilentBase {
            start: s.max(t0),
            end: e.min(t0 + n as f64 * col),
            fits,
        });
    }
    out
}

/// A decision region read from an edit list, before states.
#[derive(Debug, Clone, PartialEq)]
struct Raw {
    key: String,
    kind: &'static str,
    lane: &'static str,
    start: f64,
    end: f64,
    label: String,
    detail: Value,
}

/// The decision regions of an edit list (cuts, fills, mutes, silences,
/// speed sections) with their keys. Cut and speed regions sit on the
/// Source lane (dub time placed by the first offset); the others on the
/// Result lane.
fn raw_decisions(edl: &Edl) -> Vec<Raw> {
    let rate = edl.rate as f64;
    let off0 = first_offset(edl);
    let src_t = |dub: f64| (dub - off0) / rate;
    let mut out = Vec::new();
    let mut last_dub: Option<(f64, Samples)> = None; // (dub end, out end)
    let last = edl.items.last().map(|x| x.out_end());
    for it in edl.items.iter() {
        let (a, b) = (it.out_start(), it.out_end());
        let (sa, sb) = (a as f64 / rate, b as f64 / rate);
        match it {
            EdlItem::Dub { .. } => {
                let da = it.dub_pos(a).unwrap_or(0.0);
                let db = it.dub_pos(b).unwrap_or(0.0);
                if let Some((prev_end, prev_out)) = last_dub {
                    // Dub material skipped beyond what the items between
                    // (fills, mutes, silence) stand in for: a cut.
                    let jump = (da - prev_end) - (a - prev_out) as f64;
                    if jump >= 1.0 {
                        let len = jump / rate;
                        let to = prev_end + jump;
                        out.push(Raw {
                            key: format!("cut@{}-{}", prev_end.round() as i64, to.round() as i64),
                            kind: "cut",
                            lane: "src",
                            start: src_t(prev_end),
                            end: src_t(to),
                            label: format!("cut {}", secs_words(len)),
                            detail: json!({
                                "found": format!("{} of the dub with no counterpart in the base, cut at {}.", secs_words(len), short_tc(prev_out as f64 / rate)),
                                "why": "The release follows the base video: material the base doesn't have is removed and the following dub moves up.",
                                "length_secs": len,
                                "at_secs": prev_out as f64 / rate,
                                // `dub − out` before and after the cut, in
                                // samples: which cut it is after an edit
                                // changed its length.
                                "before_offset": prev_end - prev_out as f64,
                                "after_offset": da - a as f64,
                            }),
                        });
                    }
                }
                if let Some(sp) = it.speed() {
                    let tempo = sp.tempo.is_some();
                    out.push(Raw {
                        key: format!("speed@{a}-{b}"),
                        kind: "speed",
                        lane: "src",
                        start: src_t(da),
                        end: src_t(db),
                        label: format!(
                            "{} · {}–{}",
                            speed_words(sp.num, sp.den, tempo),
                            short_tc(sa),
                            short_tc(sb)
                        ),
                        detail: json!({
                            "found": format!("Between {} and {} the dub plays at ×{:.4} of the base.", short_tc(sa), short_tc(sb), sp.value()),
                            "why": if tempo { "A tempo change keeps the pitch; a speed change (resample) moves it." } else { "A speed change moves the pitch slightly; a tempo change keeps it." },
                            "ratio": sp.value(), "num": sp.num, "den": sp.den, "tempo": tempo,
                            "out_start_secs": sa, "out_end_secs": sb,
                        }),
                    });
                }
                last_dub = Some((db, b));
            }
            EdlItem::Fill { gain, .. } => {
                let g = gain.start_db.first().copied().unwrap_or(0.0);
                out.push(Raw {
                    key: format!("fill@{a}-{b}"),
                    kind: "fill",
                    lane: "res",
                    start: sa,
                    end: sb,
                    label: format!("fill {} from original {}", secs_words(sb - sa), db_words(g)),
                    detail: json!({
                        "found": format!("The dub has nothing for {} at {}; the original's audio fills it.", secs_words(sb - sa), short_tc(sa)),
                        "why": "The release must cover the whole video.",
                        "gain_db": gain.start_db, "end_db": gain.end_db,
                        "xfade_ms": it.xfades_ms().map(|x| [x.0, x.1]),
                    }),
                });
            }
            EdlItem::Mute { gain, reason, .. } => {
                let g = gain.start_db.first().copied().unwrap_or(0.0);
                out.push(Raw {
                    key: format!("mute@{a}-{b}"),
                    kind: "mute",
                    lane: "res",
                    start: sa,
                    end: sb,
                    label: format!("original bed {} · {}", secs_words(sb - sa), db_words(g)),
                    detail: json!({
                        "found": format!("The dub's voice at {} is replaced by the original bed ({}).", short_tc(sa), reason),
                        "why": "utp forbids ads and studio promos over the programme.",
                        "gain_db": gain.start_db, "end_db": gain.end_db,
                        "xfade_ms": it.xfades_ms().map(|x| [x.0, x.1]),
                        "reason": reason,
                    }),
                });
            }
            // The padded end: its own region, named for what it is.
            EdlItem::Silence { .. } if last == Some(b) => out.push(Raw {
                key: format!("silence@{a}-{b}"),
                kind: "silence",
                lane: "res",
                start: sa,
                end: sb,
                label: format!("silence {} to the video's end", secs_words(sb - sa)),
                detail: json!({
                    "found": format!("{} of silence from {} to the video's end.", secs_words(sb - sa), short_tc(sa)),
                    "why": "The track then matches the video's length; silence frames are copied, not re-encoded.",
                    "tail": true,
                }),
            }),
            EdlItem::Silence { .. } => out.push(Raw {
                key: format!("silence@{a}-{b}"),
                kind: "silence",
                lane: "res",
                start: sa,
                end: sb,
                label: format!("silence {}", secs_words(sb - sa)),
                detail: json!({
                    "found": format!("{} of silence at {}.", secs_words(sb - sa), short_tc(sa)),
                    "why": "Nothing to play here (copied silence frames, not re-encoded).",
                }),
            }),
        }
    }
    out
}

/// The state of a review item.
pub fn review_state(r: &ReviewItem) -> &'static str {
    match r.resolved.as_deref() {
        // A frame correction is already in the edit list at its quietest
        // point: a suggestion to confirm.
        None if r.kind == ReviewKind::FrameFix => SUGGESTED,
        // A sync step: a jump's whole-frame fix is a suggestion; a wander
        // or an unsure stretch needs a look. Its fix confirms it, Keep as
        // is rejects the suggestion.
        None if r.kind == ReviewKind::SyncStep => {
            if r.option("shift").is_some() {
                SUGGESTED
            } else {
                NEEDS
            }
        }
        Some("keep") if r.kind == ReviewKind::SyncStep => REJECTED,
        Some(_) if r.kind == ReviewKind::SyncStep => CONFIRMED,
        None => NEEDS,
        Some(o) if o == r.default_option => CONFIRMED,
        Some("keep") => REJECTED,
        Some(_) => CHANGED,
    }
}

/// A sync step's label and its words (the part of its message after
/// "; "): "sync step +1 frame · 22:19", "drifting sync · 10:28",
/// "unsure sync · 0:58 — listen".
pub fn sync_step_words(r: &ReviewItem, rate: f64) -> (String, String) {
    let words = r
        .message
        .split_once("; ")
        .map_or(r.message.clone(), |x| x.1.to_string());
    let at = short_tc(r.out_start as f64 / rate);
    let frames = r
        .message
        .split("frames ")
        .nth(1)
        .and_then(|x| x.split(';').next())
        .and_then(|x| x.trim().parse::<i64>().ok())
        .unwrap_or(0);
    let label = if r.message.starts_with("sync jump") {
        if frames > 0 {
            let d = r
                .option("shift")
                .and_then(|o| o.description.contains("later").then_some("+"))
                .unwrap_or("\u{2212}");
            format!(
                "sync step {d}{frames} frame{} · {at}",
                if frames == 1 { "" } else { "s" }
            )
        } else {
            format!("sync step · {at}")
        }
    } else if r.message.starts_with("sync improve") {
        format!("free sync improvement · {at}")
    } else if r.message.starts_with("sync wander") {
        format!("drifting sync · {at}")
    } else {
        format!("unsure sync · {at} — listen")
    };
    (label, words)
}

/// Review kind and message in words, with its options.
fn review_detail(r: &ReviewItem, rate: f64) -> Value {
    let (title, why) = match r.kind {
        ReviewKind::Gap => ("Gap in the match", "The dub and the base differ here."),
        ReviewKind::Boundary => (
            "Unclear boundary",
            "The switch may be off by a few frames of lip-sync.",
        ),
        ReviewKind::Speed => (
            "Speed or tempo?",
            "A wrong choice shifts the pitch or the timing.",
        ),
        ReviewKind::FrameFix => (
            "Frame correction",
            "Whole frames keep the dub within the sync limit without re-encoding.",
        ),
        ReviewKind::Ad => (
            "Possible promo",
            "utp forbids ads and studio promos over the programme.",
        ),
        ReviewKind::SyncStep => (
            "Sync step",
            "The predicted final sync is over the sync tolerance here.",
        ),
        ReviewKind::Sting => (
            "Sound where the base is silent",
            "Often a channel sting or click of a WEB source; the base has nothing here.",
        ),
    };
    json!({
        "title": title,
        "found": r.message,
        "why": why,
        "options": r.options.iter().map(|o| json!({
            "name": o.name,
            "text": o.description,
            "recommended": o.name == r.default_option,
            "chosen": r.resolved.as_deref().unwrap_or(&r.default_option) == o.name,
        })).collect::<Vec<_>>(),
        "default": r.default_option,
        "resolved": r.resolved,
        "start_secs": r.out_start as f64 / rate,
        "end_secs": r.out_end as f64 / rate,
    })
}

/// Everything the lanes of one fit show: decisions with their states,
/// matched sections, boundaries, review items and ad candidates.
pub struct FitInput<'a> {
    pub track: &'a str,
    pub name: &'a str,
    pub edl: &'a Edl,
    pub suggested: Option<&'a Edl>,
    pub states: &'a im::OrdMap<String, String>,
    pub review: &'a [ReviewItem],
    pub ads: Option<&'a AdsState>,
    /// Act-break pauses of the analysis: their fills are labelled.
    pub pauses: &'a [project::ActBreakPause],
}

fn overlap(a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.1.min(b.1) - a.0.max(b.0)).max(0.0)
}

/// What Confirm of option `option` on review item `item` of `fit` would
/// make: the edit list and the review items, from the same
/// `ResolveReview` op applied to a copy of `st`. Nothing is written.
pub fn option_preview(
    st: &project::ProjectState,
    fit: &str,
    item: u32,
    option: &str,
) -> Result<(Edl, Vec<ReviewItem>), String> {
    let next = project::Op::ResolveReview {
        item,
        option: option.to_string(),
        track: Some(fit.to_string()),
    }
    .apply(st)
    .map_err(|e| e.to_string())?;
    let f = next
        .fits
        .get(fit)
        .ok_or_else(|| format!("no fitted track {fit}"))?;
    let e = f
        .edl
        .clone()
        .ok_or_else(|| format!("{fit} is not analyzed yet"))?;
    Ok((e, f.review.iter().cloned().collect()))
}

/// The regions of one fit.
pub fn fit_regions(f: &FitInput) -> Vec<Region> {
    let rate = f.edl.rate as f64;
    let lane = |l: &str| format!("{l}:{}", f.track);
    let mut out = Vec::new();
    let now = raw_decisions(f.edl);
    let base: Vec<Raw> = f.suggested.map(raw_decisions).unwrap_or_default();
    let is_base = |k: &str| f.suggested.is_none() || base.iter().any(|b| b.key == k);
    // Review items first: a decision they cover takes their key and state.
    let mut used_review = Vec::new();
    for r in &now {
        // A Result-lane decision is covered by a review item on the same
        // output range; a cut (Source lane) by one at its output point.
        let span = if r.lane == "res" {
            (r.start, r.end)
        } else {
            let at = r.detail["at_secs"].as_f64().unwrap_or(r.start);
            let l = r.detail["out_end_secs"]
                .as_f64()
                .map(|e| e - at)
                .unwrap_or(0.0);
            (at - 0.05, at + l.max(0.1))
        };
        let rv = f
            .review
            .iter()
            .filter(|x| x.kind != ReviewKind::SyncStep)
            .find(|x| {
                let rs = (x.out_start as f64 / rate, x.out_end as f64 / rate);
                overlap(rs, span) > 0.0 || (rs.0 - span.0).abs() < 0.05
            });
        let (key, state, review) = match rv {
            Some(x) => {
                used_review.push(x.id);
                (format!("review:{}", x.id), review_state(x), Some(x.id))
            }
            None => {
                let st = match f.states.get(&r.key).map(String::as_str) {
                    Some(s) if s == CONFIRMED => CONFIRMED,
                    Some(s) if s == REJECTED => REJECTED,
                    _ if is_base(&r.key) => SUGGESTED,
                    _ => CHANGED,
                };
                (r.key.clone(), st, None)
            }
        };
        let mut detail = r.detail.clone();
        if let Some(x) = rv {
            detail["review"] = review_detail(x, rate);
        }
        let mut label = r.label.clone();
        // A whole-frame correction: "−1 frame · 7:41.3".
        if let Some(x) = rv.filter(|x| x.kind == ReviewKind::FrameFix) {
            let at = if r.lane == "res" {
                r.start
            } else {
                r.detail["at_secs"].as_f64().unwrap_or(r.start)
            };
            let drop = x.message.contains(": drop ");
            label = format!(
                "{}1 frame · {}",
                if drop { "\u{2212}" } else { "+" },
                short_tc(at)
            );
        }
        // A cut found by the analysis (its review item, or in the
        // suggested edit list) or one made by hand ("your cut").
        if r.kind == "cut" {
            let num = |x: &Raw, k: &str| x.detail[k].as_f64().unwrap_or(f64::NAN);
            let found = rv.is_some()
                || f.suggested.is_none()
                || base.iter().any(|b| {
                    b.kind == "cut"
                        && ((num(b, "after_offset") - num(r, "after_offset")).abs() < 0.5
                            || ((num(b, "before_offset") - num(r, "before_offset")).abs() < 0.5
                                && (num(b, "at_secs") - num(r, "at_secs")).abs() < 0.5))
                });
            detail["origin"] = json!(if found { "found" } else { "yours" });
            if !found {
                let len = r.detail["length_secs"].as_f64().unwrap_or(0.0);
                let at = r.detail["at_secs"].as_f64().unwrap_or(r.start);
                label = format!("your cut {}", secs_words(len));
                if let Some(o) = detail.as_object_mut() {
                    o.remove("found");
                    o.remove("why");
                }
                detail["yours"] = json!(format!(
                    "Your cut: {} of the dub at {} is skipped; the dub after it moves up {}.",
                    secs_words(len),
                    short_tc(at),
                    secs_words(len)
                ));
            }
        }
        if r.kind == "fill"
            && let Some(p) = f
                .pauses
                .iter()
                .find(|p| overlap((p.start_secs, p.end_secs), (r.start, r.end)) > 0.0)
        {
            label = format!(
                "act-break pause (black frames) · from original {}{}",
                secs_words(r.end - r.start),
                if state == CONFIRMED { " · auto" } else { "" }
            );
            detail["pause"] = json!(true);
            detail["black_secs"] = json!(p.black_secs);
            detail["found"] = json!(format!(
                "Black frames on the base ({}) where the dub has nothing; filled from the original.",
                secs_words(p.black_secs)
            ));
            detail["why"] =
                json!("An act-break pause: the base keeps black frames the dub's master trimmed.");
        }
        out.push(Region {
            id: format!("{}:{}", f.track, r.key),
            lane: lane(r.lane),
            kind: r.kind.into(),
            start: r.start,
            end: r.end,
            label,
            state: Some(state.into()),
            key: Some(key),
            fit: Some(f.track.into()),
            review,
            badge: None,
            editable: r.lane == "res",
            detail,
        });
    }
    // Rejected regions of the analysis that are gone now: ghosts.
    for b in &base {
        if f.states.get(&b.key).map(String::as_str) == Some(REJECTED)
            && !now.iter().any(|n| n.key == b.key)
        {
            out.push(Region {
                id: format!("{}:{}:ghost", f.track, b.key),
                lane: lane(b.lane),
                kind: b.kind.into(),
                start: b.start,
                end: b.end,
                label: b.label.clone(),
                state: Some(REJECTED.into()),
                key: Some(b.key.clone()),
                fit: Some(f.track.into()),
                review: None,
                badge: None,
                editable: false,
                detail: b.detail.clone(),
            });
        }
    }
    // Review items not covered by a region: their own region on Result.
    for x in f.review.iter().filter(|x| !used_review.contains(&x.id)) {
        let mut d = review_detail(x, rate);
        if x.kind == ReviewKind::SyncStep {
            // Its own moment: "sync step +1 frame · 22:19".
            let (label, words) = sync_step_words(x, rate);
            d["reason"] = json!(x.reason);
            out.push(Region {
                id: format!("{}:review:{}", f.track, x.id),
                lane: lane("res"),
                kind: "sync".into(),
                start: x.out_start as f64 / rate,
                end: x.out_end as f64 / rate,
                label,
                state: Some(review_state(x).into()),
                key: Some(format!("review:{}", x.id)),
                fit: Some(f.track.into()),
                review: Some(x.id),
                badge: None,
                editable: false,
                detail: json!({ "review": d, "found": words, "reason": x.reason }),
            });
            continue;
        }
        out.push(Region {
            id: format!("{}:review:{}", f.track, x.id),
            lane: lane("res"),
            kind: "review".into(),
            start: x.out_start as f64 / rate,
            end: (x.out_end as f64 / rate).max(x.out_start as f64 / rate + 0.05),
            label: d["title"].as_str().unwrap_or("Check").to_lowercase(),
            state: Some(review_state(x).into()),
            key: Some(format!("review:{}", x.id)),
            fit: Some(f.track.into()),
            review: Some(x.id),
            badge: None,
            editable: false,
            detail: json!({ "review": d, "found": x.message }),
        });
    }
    // Ad candidates: their words on the region they overlap, or their own
    // mark when nothing else is there (kept candidates).
    if let Some(ads) = f.ads {
        for c in &ads.candidates {
            let span = (c.out_start, c.out_end.max(c.out_start + 0.05));
            let info = json!({
                "category": category_words(&c.category),
                "text": c.text,
                "confidence": c.confidence,
                "detector": c.detector,
                "placement": c.placement,
                "action": c.action,
                "reason": c.reason,
            });
            let hit = out.iter_mut().find(|r| {
                r.state.is_some() && r.lane == lane("res") && overlap((r.start, r.end), span) > 0.0
                    || (r.kind == "cut"
                        && r.detail["at_secs"]
                            .as_f64()
                            .is_some_and(|a| (a - c.out_start).abs() < 0.5))
            });
            match hit {
                Some(r) => {
                    if !r.label.contains('—') && c.category != "none" {
                        r.label = format!("{} — {}", r.label, category_words(&c.category));
                    }
                    r.detail["ad"] = info;
                }
                None => out.push(Region {
                    id: format!("{}:ad:{}", f.track, c.id),
                    lane: lane(if c.placement == "inserted" {
                        "src"
                    } else {
                        "res"
                    }),
                    kind: "ad".into(),
                    start: span.0,
                    end: span.1,
                    label: format!("{} — {}", category_words(&c.category), c.action),
                    state: None,
                    key: None,
                    fit: Some(f.track.into()),
                    review: c.review_item,
                    badge: None,
                    editable: false,
                    detail: json!({ "ad": info }),
                }),
            }
        }
    }
    // Matched sections (Source lane) and boundaries (Result lane).
    let off0 = first_offset(f.edl);
    let mut i = 0;
    let items: Vec<&EdlItem> = f.edl.items.iter().collect();
    while i < items.len() {
        let it = items[i];
        if !matches!(it, EdlItem::Dub { .. }) {
            i += 1;
            continue;
        }
        let off = it.dub_pos(it.out_start()).unwrap_or(0.0) - it.out_start() as f64;
        let mut j = i;
        while j + 1 < items.len()
            && matches!(items[j + 1], EdlItem::Dub { .. })
            && items[j + 1].speed().is_none()
            && it.speed().is_none()
            && items[j + 1].dub_offset() == it.dub_offset()
        {
            j += 1;
        }
        let a = it.dub_pos(it.out_start()).unwrap_or(0.0);
        let b = items[j].dub_pos(items[j].out_end()).unwrap_or(0.0);
        let label = match it.speed() {
            Some(sp) => format!("matched · ×{:.4}", sp.value()),
            None => format!("matched · {}", offset_words(off / rate)),
        };
        out.push(Region {
            id: format!("{}:matched:{}", f.track, it.out_start()),
            lane: lane("src"),
            kind: "matched".into(),
            start: (a - off0) / rate,
            end: (b - off0) / rate,
            label,
            state: None,
            key: None,
            fit: Some(f.track.into()),
            review: None,
            badge: None,
            editable: false,
            detail: json!({
                "offset_secs": -off / rate,
                "out_start_secs": it.out_start() as f64 / rate,
                "out_end_secs": items[j].out_end() as f64 / rate,
            }),
        });
        i = j + 1;
    }
    for (k, it) in items.iter().enumerate().skip(1) {
        let t = it.out_start() as f64 / rate;
        out.push(Region {
            id: format!("{}:boundary:{k}", f.track),
            lane: lane("res"),
            kind: "boundary".into(),
            start: t,
            end: t,
            label: format!("{} | {}", items[k - 1].kind(), it.kind()),
            state: None,
            key: None,
            fit: Some(f.track.into()),
            review: None,
            badge: None,
            editable: true,
            detail: json!({ "index": k }),
        });
    }
    out
}

/// Numbers the open decisions (suggested / needs) across all fits in
/// time order; returns how many there are.
pub fn number_open(regions: &mut [Region]) -> u32 {
    let mut idx: Vec<usize> = (0..regions.len())
        .filter(|&i| is_open(&regions[i]))
        .collect();
    idx.sort_by(|&a, &b| {
        regions[a]
            .start
            .partial_cmp(&regions[b].start)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for (n, &i) in idx.iter().enumerate() {
        regions[i].badge = Some(n as u32 + 1);
    }
    idx.len() as u32
}

pub fn is_open(r: &Region) -> bool {
    matches!(r.state.as_deref(), Some(SUGGESTED) | Some(NEEDS))
}

/// The next (or previous) open decision after (before) `t`, wrapping.
pub fn next_open(regions: &[Region], t: f64, back: bool) -> Option<&Region> {
    let mut open: Vec<&Region> = regions.iter().filter(|r| is_open(r)).collect();
    open.sort_by(|a, b| {
        a.start
            .partial_cmp(&b.start)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    if back {
        open.iter()
            .rev()
            .find(|r| r.start < t - 1e-6)
            .or(open.last())
            .copied()
    } else {
        open.iter()
            .find(|r| r.start > t + 1e-6)
            .or(open.first())
            .copied()
    }
}

// ------------------------------------------------------------------ edits

/// An edit by time on a selection (`edit_range`, `edit_preview`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct EditReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (`"<source>:<stream>"`); omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
    /// Several fitted tracks instead of `track`: the same edit in each, as
    /// one history node; a fit whose edit is refused is named in `skipped`.
    #[serde(default)]
    pub tracks: Option<Vec<String>>,
    /// `delete` (cut the dub material), `silence`, `fill` (replace from
    /// original, level-matched), `mute` (replace with the original bed),
    /// `restore` ("as delivered": fills, mutes, silences and speed changes
    /// in the range go back to the dub's own audio; cuts stay),
    /// `split` (at `start`), `slip` (the section at `start` by `delta`),
    /// `speed` (ratio or from/to fps; `tempo` keeps the pitch), `gain`
    /// and `fades` (the fill/mute at `start`), `nudge` (the boundary
    /// nearest `start` by `delta`), `uncut` (removes the cut nearest
    /// `start`, within 0.5 s: the skipped dub comes back and the dub after
    /// it moves back), `cut_length` (that cut skips `length` seconds of the
    /// dub instead, in whole frames; 0 removes it).
    pub action: String,
    /// Selection start, output seconds.
    pub start: f64,
    /// Selection end (range actions).
    #[serde(default)]
    pub end: Option<f64>,
    /// Seconds for `slip` and `nudge`.
    #[serde(default)]
    pub delta: Option<f64>,
    /// Gain in dB (fill / mute / gain); fill and mute estimate it when
    /// omitted.
    #[serde(default)]
    pub gain_db: Option<f32>,
    /// End gain for a ramp (`gain`).
    #[serde(default)]
    pub end_db: Option<f32>,
    /// Crossfade ms (fill / mute / fades in).
    #[serde(default)]
    pub xfade_ms: Option<f32>,
    /// Fade-out ms (`fades`).
    #[serde(default)]
    pub xfade_out_ms: Option<f32>,
    /// Speed ratio = output / dub duration (e.g. 1.0427 to slow a 25 fps dub
    /// to 23.976), or give `from_fps` and `to_fps`.
    #[serde(default)]
    pub ratio: Option<f64>,
    #[serde(default)]
    pub from_fps: Option<f64>,
    #[serde(default)]
    pub to_fps: Option<f64>,
    /// Speed mode: tempo (pitch kept) instead of a resample.
    #[serde(default)]
    pub tempo: bool,
    /// Snap times to the edit grid (default on).
    #[serde(default)]
    pub snap: Option<bool>,
    /// Why (a mute's reason).
    #[serde(default)]
    pub note: Option<String>,
    /// The new length of a cut in seconds (`cut_length`).
    #[serde(default)]
    pub length: Option<f64>,
}

/// The item a bed level or fades edit acts on: the fill or mute
/// overlapping `[a, b)` most (or within half a second of `a`), so the
/// edit is addressed by time in each dub and never lands on the Dub item
/// next to it; else the item at `a`.
pub fn bed_item(edl: &Edl, a: Samples, b: Option<Samples>, rate: f64) -> Option<usize> {
    let b = b.filter(|b| *b > a).unwrap_or(a + 1);
    let near = (0.5 * rate) as Samples;
    edl.items
        .iter()
        .enumerate()
        .filter(|(_, it)| it.is_ref())
        .map(|(i, it)| {
            let ov = it.out_end().min(b) - it.out_start().max(a);
            let gap = (it.out_start() - a).abs().min((it.out_end() - a).abs());
            (i, ov, gap)
        })
        .filter(|(_, ov, gap)| *ov > 0 || *gap <= near)
        .max_by_key(|(_, ov, gap)| (*ov, -*gap))
        .map(|(i, _, _)| i)
        .or_else(|| edl.item_at(a))
}

/// Exact `num/den` of a ratio: the standard fps pairs exactly, others to
/// 1/100000.
pub fn ratio_frac(r: f64) -> (i64, i64) {
    for (n, d) in [
        (25_025i64, 24_000i64),
        (24_000, 25_025),
        (25, 24),
        (24, 25),
        (1001, 1000),
        (1000, 1001),
    ] {
        if (n as f64 / d as f64 - r).abs() < 2e-5 {
            return (n, d);
        }
    }
    ((r * 100_000.0).round() as i64, 100_000)
}

/// The ops of an edit (checked on a copy) and a label in words.
pub fn compose(
    edl: &Edl,
    r: &EditReq,
    gain_db: Option<f32>,
) -> Result<(Vec<EdlOp>, String), String> {
    let rate = edl.rate as f64;
    let n = edl.frame_samples.max(1) as Samples;
    let grid = if edl.mode == edl::Mode::SameFps { n } else { 1 };
    let snap = r.snap.unwrap_or(true);
    let at = |t: f64| -> Samples {
        let s = (t * rate).round() as Samples;
        if snap {
            ((s as f64 / grid as f64).round() as Samples) * grid
        } else {
            s
        }
    };
    let a = at(r.start);
    let range = || -> Result<(Samples, Samples), String> {
        let e = r.end.ok_or("select a range first")?;
        let b = at(e);
        if b <= a {
            return Err("the selection is empty after snapping to audio frames".into());
        }
        Ok((a, b))
    };
    let ch = edl.channels.max(1) as usize;
    let xf = r.xfade_ms.unwrap_or(20.0);
    let when = short_tc(a as f64 / rate);
    let (ops, label) = match r.action.as_str() {
        "restore" => {
            // "As delivered" over the range; checked step by step.
            let (a, b) = range()?;
            let (ops, cut) = restore_ops(edl, a, b).map_err(|x| plain_refusal(&x, grid))?;
            let label = format!(
                "As delivered {} at {when}{}",
                secs_words((b - a) as f64 / rate),
                if cut { CUT_STAYS } else { "" }
            );
            return Ok((ops, label));
        }
        "delete" => {
            let (a, b) = range()?;
            (
                vec![EdlOp::DeleteRange {
                    out_start: a,
                    len: b - a,
                }],
                format!("Cut {} at {when}", secs_words((b - a) as f64 / rate)),
            )
        }
        "silence" => {
            let (a, b) = range()?;
            (
                vec![EdlOp::InsertSilence {
                    out_start: a,
                    len: b - a,
                }],
                format!("Silence {} at {when}", secs_words((b - a) as f64 / rate)),
            )
        }
        "fill" => {
            let (a, b) = range()?;
            let g = r.gain_db.or(gain_db);
            (
                vec![EdlOp::InsertFill {
                    out_start: a,
                    len: b - a,
                    xfade_ms: xf,
                    gain_db: g.map(|g| vec![g]),
                }],
                format!(
                    "Fill {} from original at {when}{}",
                    secs_words((b - a) as f64 / rate),
                    g.map(|g| format!(" ({})", db_words(g))).unwrap_or_default()
                ),
            )
        }
        "mute" => {
            let (a, b) = range()?;
            let g = r.gain_db.or(gain_db);
            (
                vec![EdlOp::InsertMute {
                    out_start: a,
                    len: b - a,
                    xfade_ms: xf,
                    gain_db: g.map(|g| vec![g]),
                    reason: r.note.clone().unwrap_or_default(),
                }],
                format!(
                    "Original bed {} at {when}{}",
                    secs_words((b - a) as f64 / rate),
                    g.map(|g| format!(" ({})", db_words(g))).unwrap_or_default()
                ),
            )
        }
        "split" => (vec![EdlOp::Split { at: a }], format!("Split at {when}")),
        "slip" => {
            let d = at(r.delta.ok_or("slip needs a delta in seconds")?);
            let item = edl.item_at(a).ok_or("nothing at the selection")?;
            (
                vec![EdlOp::Slip { item, delta: d }],
                format!("Slip the dub at {when} by {}", secs_words(d as f64 / rate)),
            )
        }
        "speed" => {
            let (a, b) = range()?;
            let ratio = match (r.ratio, r.from_fps, r.to_fps) {
                (Some(x), _, _) => x,
                (None, Some(f), Some(t)) if t > 0.0 => f / t,
                _ => return Err("give a ratio, or the from and to fps".into()),
            };
            let (num, den) = ratio_frac(ratio);
            (
                vec![EdlOp::SetSpeed {
                    out_start: a,
                    len: b - a,
                    num,
                    den,
                    tempo: r.tempo,
                }],
                format!("{} at {when}", speed_words(num, den, r.tempo).trim()),
            )
        }
        "gain" => {
            let item = bed_item(edl, a, r.end.map(at), rate).ok_or("nothing at the selection")?;
            let g = r.gain_db.ok_or("give a gain in dB")?;
            (
                vec![EdlOp::SetGain {
                    item,
                    start_db: vec![g; ch],
                    end_db: r.end_db.map(|e| vec![e; ch]),
                }],
                format!("Gain {} at {when}", db_words(g)),
            )
        }
        "fades" => {
            let item = bed_item(edl, a, r.end.map(at), rate).ok_or("nothing at the selection")?;
            let cur = edl.items[item].xfades_ms().unwrap_or((20.0, 20.0));
            (
                vec![EdlOp::SetCrossfade {
                    item,
                    in_ms: r.xfade_ms.unwrap_or(cur.0),
                    out_ms: r.xfade_out_ms.unwrap_or(cur.1),
                }],
                format!("Fades at {when}"),
            )
        }
        "nudge" => {
            let d = (r.delta.ok_or("nudge needs a delta in seconds")? * rate).round() as Samples;
            let d = if snap && grid > 1 {
                let k = (d as f64 / grid as f64).round() as Samples;
                if k == 0 { d.signum() * grid } else { k * grid }
            } else {
                d
            };
            let t = (r.start * rate).round() as Samples;
            let (b, _) = edl
                .items
                .iter()
                .enumerate()
                .skip(1)
                .map(|(i, it)| (i, (it.out_start() - t).abs()))
                .min_by_key(|x| x.1)
                .ok_or("no boundary to move")?;
            (
                vec![EdlOp::MoveBoundary {
                    boundary: b,
                    delta: d,
                }],
                format!(
                    "Move the boundary at {} by {}",
                    short_tc(edl.items[b].out_start() as f64 / rate),
                    secs_words(d as f64 / rate)
                ),
            )
        }
        "uncut" | "cut_length" => {
            // The cut nearest `start` skips a new length of the dub.
            let c = cut_near(
                edl,
                (r.start * rate).round() as Samples,
                (0.5 * rate) as Samples,
            )
            .ok_or("there is no cut here (within 0.5 s)")?;
            let new_len = if r.action == "uncut" {
                0
            } else {
                let l = r.length.ok_or("cut_length needs a length in seconds")?;
                if l < 0.0 {
                    return Err("a cut can't be shorter than nothing; 0 removes it".into());
                }
                let s = (l * rate).round() as Samples;
                if snap {
                    ((s as f64 / grid as f64).round() as Samples) * grid
                } else {
                    s
                }
            };
            let ops = cut_length_ops(edl, &c, new_len).map_err(|x| plain_refusal(&x, grid))?;
            return Ok((ops, cut_length_words(&c, new_len, rate)));
        }
        other => {
            return Err(format!(
                "unknown edit '{other}': delete, silence, fill, mute, restore, split, slip, speed, gain, fades, nudge, uncut or cut_length"
            ));
        }
    };
    let mut e = edl.clone();
    for op in &ops {
        op.apply(&mut e)
            .map_err(|x| plain_refusal(&x.to_string(), grid))?;
    }
    Ok((ops, label))
}

/// The words a restore adds when its range holds a cut.
pub const CUT_STAYS: &str =
    " — the cut stays: the release follows the base video, so cut dub material has no place";

/// "As delivered" over `[a, b)`: every fill, mute and silence in it becomes
/// dub material continuing the neighbouring section's mapping (the previous
/// section first, else the next), and every speed section returns to unit
/// speed. Cuts stay. Each op is checked on a copy before the next is
/// composed. Returns the ops and whether the range holds a cut.
pub fn restore_ops(edl: &Edl, a: Samples, b: Samples) -> Result<(Vec<EdlOp>, bool), String> {
    // A cut: two unit-speed Dub items meeting at a boundary in the range
    // with different mappings.
    let cut = (1..edl.items.len()).any(|i| {
        let (p, q) = (&edl.items[i - 1], &edl.items[i]);
        let at = q.out_start();
        at >= a
            && at <= b
            && matches!((p.dub_offset(), q.dub_offset()), (Some(x), Some(y)) if x != y)
    });
    let mut e = edl.clone();
    let mut ops = Vec::new();
    // Each op turns one item into plain dub material, so this ends.
    for _ in 0..=edl.items.len() * 2 + 2 {
        let Some(i) = (0..e.items.len()).find(|&i| {
            let it = &e.items[i];
            it.out_end() > a && it.out_start() < b && it.dub_offset().is_none()
        }) else {
            break;
        };
        let it = &e.items[i];
        let (x, y) = (it.out_start().max(a), it.out_end().min(b));
        let op = if matches!(it, EdlItem::Dub { .. }) {
            EdlOp::SetSpeed {
                out_start: x,
                len: y - x,
                num: 1,
                den: 1,
                tempo: false,
            }
        } else {
            let prev = e.items.iter().take(i).rev().find_map(|x| x.dub_offset());
            let next = e.items.iter().skip(i + 1).find_map(|x| x.dub_offset());
            let off = prev
                .or(next)
                .ok_or("there is no dub material to restore here")?;
            if x + off < 0 {
                return Err("the dub starts later than this range; nothing to restore".into());
            }
            EdlOp::RestoreDub {
                out_start: x,
                len: y - x,
                dub_start: x + off,
            }
        };
        op.apply(&mut e).map_err(|x| x.to_string())?;
        ops.push(op);
    }
    if ops.is_empty() {
        return Err(if cut {
            "Only a cut here: the release follows the base video, so the cut dub material has no place to go. To hide what plays instead, use Base bed.".into()
        } else {
            "Nothing to restore here: the dub already plays as delivered.".into()
        });
    }
    Ok((ops, cut))
}

/// A cut in an edit list: dub material skipped between two Dub items beyond
/// what the items between them stand in for. The skipped material comes
/// back by moving the mapping of the Dub item after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CutAt {
    /// The Dub item before the cut and the one after it.
    pub before: usize,
    pub after: usize,
    /// Output sample of the cut: the end of `before`.
    pub at: Samples,
    /// Dub samples skipped (rounded).
    pub len: Samples,
    /// Dub sample where the skipped material starts (rounded; the first
    /// number of the decision key `cut@<from>-<to>`).
    pub dub_from: Samples,
}

/// Every cut of an edit list, in time order (the same rule as the cut
/// regions on the Source lane).
pub fn cuts(edl: &Edl) -> Vec<CutAt> {
    let mut out = Vec::new();
    let mut last: Option<(usize, f64, Samples)> = None; // (item, dub end, out end)
    for (i, it) in edl.items.iter().enumerate() {
        if !matches!(it, EdlItem::Dub { .. }) {
            continue;
        }
        let (a, b) = (it.out_start(), it.out_end());
        let da = it.dub_pos(a).unwrap_or(0.0);
        if let Some((p, prev_end, prev_out)) = last {
            let jump = (da - prev_end) - (a - prev_out) as f64;
            if jump >= 1.0 {
                out.push(CutAt {
                    before: p,
                    after: i,
                    at: prev_out,
                    len: jump.round() as Samples,
                    dub_from: prev_end.round() as Samples,
                });
            }
        }
        last = Some((i, it.dub_pos(b).unwrap_or(0.0), b));
    }
    out
}

/// The cut nearest output sample `t`, within `tol` samples.
pub fn cut_near(edl: &Edl, t: Samples, tol: Samples) -> Option<CutAt> {
    cuts(edl)
        .into_iter()
        .filter(|c| (c.at - t).abs() <= tol)
        .min_by_key(|c| (c.at - t).abs())
}

/// The cut of a decision key `cut@<from>-<to>`.
pub fn cut_by_key(edl: &Edl, key: &str) -> Option<CutAt> {
    let from = key
        .strip_prefix("cut@")?
        .split_once('-')?
        .0
        .parse::<Samples>()
        .ok()?;
    cuts(edl).into_iter().find(|c| c.dub_from == from)
}

/// The ops that make cut `c` skip `new_len` dub samples (0 removes it). The
/// Dub item after the cut takes the mapping that skips that much
/// (`RestoreDub` over it, which merges it into the section before when the
/// cut is gone), and the item after that section moves its start by the
/// change, so it keeps its own sync (as a delete pulls it back). When that
/// item is too short to give way to a shorter cut, it stays and the
/// section's last bit is not heard; a longer cut than the section after it
/// is refused. Checked step by step on a copy.
pub fn cut_length_ops(edl: &Edl, c: &CutAt, new_len: Samples) -> Result<Vec<EdlOp>, String> {
    let rate = edl.rate as f64;
    let q = edl.items.get(c.after).ok_or("the cut is gone")?;
    let EdlItem::Dub { dub_start, .. } = q else {
        return Err("the cut is gone".into());
    };
    if q.speed().is_some() {
        return Err("The dub after this cut plays at another speed: set it back to normal speed (As delivered) first.".into());
    }
    if new_len < 0 {
        return Err("a cut can't be shorter than nothing; 0 removes it".into());
    }
    let delta = new_len - c.len;
    if delta == 0 {
        return Err(format!(
            "The cut is already {} long.",
            secs_words(c.len as f64 / rate)
        ));
    }
    let (start, end) = (q.out_start(), q.out_end());
    if dub_start + delta < 0 {
        return Err("the dub starts later than that; nothing more to bring back".into());
    }
    if delta > 0 && delta >= q.len() {
        return Err(format!(
            "The cut can't be {} long: the dub after it runs only {} before the next piece.",
            secs_words(new_len as f64 / rate),
            secs_words(q.len() as f64 / rate)
        ));
    }
    let mut e = edl.clone();
    let first = EdlOp::RestoreDub {
        out_start: start,
        len: q.len(),
        dub_start: dub_start + delta,
    };
    first.apply(&mut e).map_err(|x| {
        let x = x.to_string();
        if x.contains("frame phase") {
            format!(
                "a cut must be whole audio frames long ({} samples each): not on the grid",
                edl.frame_samples
            )
        } else {
            x
        }
    })?;
    let mut ops = vec![first];
    if let Some(b) = (1..e.items.len()).find(|&i| e.items[i].out_start() == end) {
        let mv = EdlOp::MoveBoundary {
            boundary: b,
            delta: -delta,
        };
        let mut t = e.clone();
        match mv.apply(&mut t) {
            Ok(()) => ops.push(mv),
            // A shorter cut: the next piece is too short to give way.
            Err(_) if delta < 0 => {}
            Err(_) => {
                return Err(format!(
                    "The cut can't be {} long: the dub after it runs only {} before the next piece.",
                    secs_words(new_len as f64 / rate),
                    secs_words(q.len() as f64 / rate)
                ));
            }
        }
    }
    Ok(ops)
}

/// The label of a cut's new length: "Removed the cut at 1:02.3: the 0.16 s
/// comes back; the dub after it moves back 0.16 s".
pub fn cut_length_words(c: &CutAt, new_len: Samples, rate: f64) -> String {
    let when = short_tc(c.at as f64 / rate);
    let old = secs_words(c.len as f64 / rate);
    let d = (new_len - c.len) as f64 / rate;
    if new_len == 0 {
        format!(
            "Removed the cut at {when}: the {old} comes back; the dub after it moves back {old}"
        )
    } else {
        format!(
            "Cut at {when}: {old} → {}; the dub after it moves {} {}",
            secs_words(new_len as f64 / rate),
            if d > 0.0 { "up" } else { "back" },
            secs_words(d)
        )
    }
}

/// Refusals in the releaser's words.
fn plain_refusal(e: &str, grid: Samples) -> String {
    if e.contains("grid") || e.contains("whole frames") {
        format!(
            "This cut or slip isn't whole audio frames long ({grid} samples each): the rest of the dub would move off its frames and be re-encoded. Turn snapping on for it."
        )
    } else {
        e.trim_start_matches("edit op failed: ").to_string()
    }
}

/// "Back to automatic" for one decision: the analysis' edit list
/// (`suggested`) over the current items that overlap `[start, end]` (output
/// seconds) and the analysis' own fills, mutes, silences and speed sections
/// there, so a widened, narrowed or retimed change goes back whole. Refused
/// when nothing differs there.
pub fn auto_ops(edl: &Edl, suggested: &Edl, start: f64, end: f64) -> Result<Vec<EdlOp>, String> {
    if edl.rate != suggested.rate || edl.frame_samples != suggested.frame_samples {
        return Err("the analysis' edit list is on another grid: run Sync again".into());
    }
    let r = edl.rate as f64;
    let (a0, b0) = ((start * r).round() as Samples, (end * r).round() as Samples);
    let b0 = b0.max(a0 + 1);
    let (mut a, mut b) = (a0, b0);
    // The current items there (the change itself, whole), and what the
    // analysis had there other than plain dub (a fill or mute narrowed).
    for (list, all) in [(edl, true), (suggested, false)] {
        for it in list.items.iter() {
            if it.out_start() < b0
                && it.out_end() > a0
                && (all || !matches!(it, EdlItem::Dub { speed: None, .. }))
            {
                a = a.min(it.out_start());
                b = b.max(it.out_end());
            }
        }
    }
    let b = b.min(edl.out_len()).min(suggested.out_len());
    if b <= a {
        return Err("nothing there".into());
    }
    let items: Vec<EdlItem> = suggested
        .items
        .iter()
        .filter_map(|i| i.clipped(a, b))
        .collect();
    let cur: Vec<EdlItem> = edl.items.iter().filter_map(|i| i.clipped(a, b)).collect();
    if items == cur {
        return Err("it is already as the analysis made it".into());
    }
    let op = EdlOp::ReplaceRange {
        out_start: a,
        out_end: b,
        items,
    };
    let mut e = edl.clone();
    op.apply(&mut e).map_err(|x| x.to_string())?;
    Ok(vec![op])
}

/// The ops that undo a fill, mute or silence region (reject): the dub
/// material continuing the previous section's mapping, or the next one's
/// when there is no previous; unit speed for a speed section.
pub fn reject_ops(edl: &Edl, key: &str) -> Result<Vec<EdlOp>, String> {
    let (kind, rest) = key.split_once('@').ok_or("not an edit-list decision")?;
    let (a, b) = rest
        .split_once('-')
        .and_then(|(a, b)| Some((a.parse::<Samples>().ok()?, b.parse::<Samples>().ok()?)))
        .ok_or("bad decision key")?;
    match kind {
        // "Remove this cut" brings the skipped dub back.
        "cut" => {
            let c = cut_by_key(edl, key).ok_or("the cut is gone")?;
            cut_length_ops(edl, &c, 0)
        }
        "speed" => Ok(vec![EdlOp::SetSpeed {
            out_start: a,
            len: b - a,
            num: 1,
            den: 1,
            tempo: false,
        }]),
        "fill" | "mute" | "silence" => {
            let i = edl.item_at(a).ok_or("the region is gone")?;
            let prev = edl.items.iter().take(i).rev().find_map(|x| x.dub_offset());
            let next = edl.items.iter().skip(i + 1).find_map(|x| x.dub_offset());
            let off = prev
                .or(next)
                .ok_or("there is no dub material to restore here")?;
            if a + off < 0 {
                return Err("the dub starts later than this region; nothing to restore".into());
            }
            // Splice a Dub item over the range through a set-speed of 1,
            // which needs a dub item at the start: express it directly.
            Ok(vec![EdlOp::RestoreDub {
                out_start: a,
                len: b - a,
                dub_start: a + off,
            }])
        }
        _ => Err(format!("'{kind}' decisions can't be rejected")),
    }
}

// ------------------------------------------------------------------ peaks

/// Min/max per column from a peak pyramid (or the PCM itself below one
/// block per column), all channels merged. `start` is a decoded frame
/// index (may be negative or past the end: zeros), `fpc` frames per
/// column.
pub fn column_peaks(
    pyr: &pcm::PeakPyramid,
    file: &pcm::PcmFile,
    start: f64,
    fpc: f64,
    cols: usize,
    gain: f32,
) -> Vec<[f32; 2]> {
    let ch = file.channels().max(1);
    let total = file.frames() as f64;
    let mut out = vec![[0f32; 2]; cols];
    if fpc < pcm::peaks::BASE_BLOCK as f64 {
        // Raw samples: read the whole span once.
        let a = start.floor().max(0.0);
        let b = (start + fpc * cols as f64).ceil().min(total);
        if b <= a {
            return out;
        }
        let v = file.read_interleaved(a as u64, (b - a) as u64);
        let frames = v.len() / ch;
        for (c, o) in out.iter_mut().enumerate() {
            let s = start + c as f64 * fpc;
            let e = s + fpc;
            let i0 = (s.floor() - a).max(0.0) as usize;
            let i1 = ((e.ceil() - a).max(0.0) as usize).max(i0 + 1).min(frames);
            if i0 >= frames || s >= total || e < 0.0 {
                continue;
            }
            let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
            for &x in &v[i0 * ch..i1 * ch] {
                lo = lo.min(x);
                hi = hi.max(x);
            }
            if lo <= hi {
                *o = [lo * gain, hi * gain];
            }
        }
        return out;
    }
    let level = pyr.level_for(fpc);
    for (c, o) in out.iter_mut().enumerate() {
        let s = start + c as f64 * fpc;
        let e = s + fpc;
        if e <= 0.0 || s >= total {
            continue;
        }
        let (s, e) = (s.max(0.0) as u64, e.min(total) as u64);
        let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for k in 0..ch {
            if let Some([a, b]) = pyr.min_max(level, k, s, e.max(s + 1)) {
                lo = lo.min(a);
                hi = hi.max(b);
            }
        }
        if lo <= hi {
            *o = [lo * gain, hi * gain];
        }
    }
    out
}

/// Columns as bytes: `min, max` per column, each −127…127.
pub fn quantize(cols: &[[f32; 2]]) -> Vec<u8> {
    quantize_view(cols, 1.0, PeakScale::Lin).0
}

/// How a lane's waveform is drawn: linear amplitude, or the level on a
/// −60…0 dBFS scale (the lane's dB view).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PeakScale {
    #[default]
    Lin,
    Db,
}

/// The dB view's floor: levels at or below it draw as zero height.
pub const DB_FLOOR: f32 = -60.0;

/// Columns as bytes for a lane's view (vertical zoom, dB view): the gain
/// is applied before the 8-bit quantisation, so a quiet bed zoomed ×32
/// keeps its detail. True when a zoomed column runs past full scale
/// (view only; the audio is unchanged). The dB view ignores the gain.
pub fn quantize_view(cols: &[[f32; 2]], gain: f32, scale: PeakScale) -> (Vec<u8>, bool) {
    let mut clipped = false;
    let mut q = |x: f32| {
        let y = match scale {
            PeakScale::Lin => x * gain,
            PeakScale::Db => {
                let a = x.abs();
                let db = if a > 0.0 {
                    20.0 * a.log10()
                } else {
                    f32::NEG_INFINITY
                };
                x.signum() * ((db - DB_FLOOR) / -DB_FLOOR).clamp(0.0, 1.0)
            }
        };
        if y.abs() > 1.0 {
            clipped = true;
        }
        ((y.clamp(-1.0, 1.0) * 127.0).round() as i8) as u8
    };
    let out = cols.iter().flat_map(|[a, b]| [q(*a), q(*b)]).collect();
    (out, clipped)
}

/// Standard base64 (RFC 4648, with padding).
pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        s.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    s
}

/// One spectrogram column: `bins` log-spaced bands from 60 Hz to
/// min(16 kHz, Nyquist) of a mono window, as 0…255 (−90…0 dBFS).
pub struct Spectro {
    fft: std::sync::Arc<dyn realfft::RealToComplex<f32>>,
    window: Vec<f32>,
    edges: Vec<(usize, usize)>,
}

impl Spectro {
    pub const SIZE: usize = 2048;

    pub fn new(rate: u32, bins: usize) -> Self {
        let n = Self::SIZE;
        let fft = realfft::RealFftPlanner::<f32>::new().plan_fft_forward(n);
        let window: Vec<f32> = (0..n)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos())
            .collect();
        let hz = rate as f64 / n as f64;
        let (lo, hi) = (60.0f64, (rate as f64 / 2.0).min(16_000.0));
        let edges = (0..bins)
            .map(|b| {
                let f0 = lo * (hi / lo).powf(b as f64 / bins as f64);
                let f1 = lo * (hi / lo).powf((b + 1) as f64 / bins as f64);
                let i0 = (f0 / hz).floor() as usize;
                let i1 = ((f1 / hz).ceil() as usize).max(i0 + 1);
                (i0.min(n / 2), i1.min(n / 2 + 1))
            })
            .collect();
        Self { fft, window, edges }
    }

    /// `mono` holds [`Self::SIZE`] samples (zero-padded by the caller).
    pub fn column(&self, mono: &[f32]) -> Vec<u8> {
        let n = Self::SIZE;
        let mut buf: Vec<f32> = (0..n)
            .map(|i| mono.get(i).copied().unwrap_or(0.0) * self.window[i])
            .collect();
        let mut spec = self.fft.make_output_vec();
        if self.fft.process(&mut buf, &mut spec).is_err() {
            return vec![0; self.edges.len()];
        }
        let norm = 2.0 / (n as f32 * 0.5);
        self.edges
            .iter()
            .map(|&(a, b)| {
                let p = spec[a..b.max(a + 1).min(spec.len())]
                    .iter()
                    .map(|c| (c.norm() * norm).powi(2))
                    .fold(0f32, f32::max);
                let db = 10.0 * p.max(1e-12).log10();
                (((db + 90.0) / 90.0).clamp(0.0, 1.0) * 255.0) as u8
            })
            .collect()
    }
}

/// The base's stream second under output second `t` of a Result lane:
/// through its edit list as `patch::OutputModel` places the fills: the
/// reference offset of the fill or mute at `t`, else of the nearest one,
/// else none (the output runs on the base's timeline).
pub fn guide_secs(edl: &Edl, t: f64) -> f64 {
    let rate = edl.rate as f64;
    let s = (t * rate).floor() as Samples;
    let off = edl
        .items
        .iter()
        .filter_map(|i| i.ref_offset().map(|o| (i, o)))
        .min_by_key(|(i, _)| {
            if s < i.out_start() {
                i.out_start() - s
            } else if s >= i.out_end() {
                s - i.out_end() + 1
            } else {
                0
            }
        })
        .map_or(0, |(_, o)| o);
    t + off as f64 / rate
}

/// A spectrogram byte as a match-colour level 0…1: the spectrogram view's
/// own brightness (nothing below −67.5 dBFS, full at −3 dBFS).
pub fn match_level(byte: u8) -> f32 {
    ((byte as f32 / 255.0 - 0.25) * 1.4).clamp(0.0, 1.0)
}

/// A cell is lit when its brighter side reaches this level.
pub const MATCH_LIT: f32 = 0.1;

/// Two levels within this (3 dB on the view's scale) are drawn mostly in
/// the match colour.
pub const MATCH_TOL: f32 = 3.0 * 1.4 / 90.0;

/// The share of lit cells drawn mostly in the match colour (the two
/// sides within 3 dB) of two grids of the same shape (mostly grey = in
/// sync). `None` without a lit cell.
pub fn match_share(base: &[u8], dub: &[u8]) -> Option<f64> {
    let (mut lit, mut grey) = (0usize, 0usize);
    for (&b, &d) in base.iter().zip(dub) {
        let (b, d) = (match_level(b), match_level(d));
        if b.max(d) < MATCH_LIT {
            continue;
        }
        lit += 1;
        if (b - d).abs() <= MATCH_TOL {
            grey += 1;
        }
    }
    (lit > 0).then(|| grey as f64 / lit as f64)
}

/// Two spectrograms on one grid: `cols` columns of `w` seconds from
/// `start`, the same FFT, window, bands and brightness for the dub
/// (`dub_at(t)`) and the base (`base_at(t)`), each a mono window of
/// [`Spectro::SIZE`] samples centred on `t`. Returns (dub, base).
pub fn pair_columns(
    sp: &Spectro,
    start: f64,
    w: f64,
    cols: usize,
    mut dub_at: impl FnMut(f64) -> Vec<f32>,
    mut base_at: impl FnMut(f64) -> Vec<f32>,
) -> (Vec<u8>, Vec<u8>) {
    let mut dub = Vec::new();
    let mut base = Vec::new();
    for k in 0..cols {
        let t = start + (k as f64 + 0.5) * w;
        dub.extend(sp.column(&dub_at(t)));
        base.extend(sp.column(&base_at(t)));
    }
    (dub, base)
}

/// Interleaved → mono (mean).
pub fn mono(v: &[f32], ch: usize) -> Vec<f32> {
    let ch = ch.max(1);
    v.chunks(ch)
        .map(|f| f.iter().sum::<f32>() / ch as f32)
        .collect()
}

/// A Result lane source position for output second `t`: which source
/// and where (stream seconds), with the item's gain (fills/mutes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ResultSrc {
    Dub { secs: f64, per_out: f64 },
    Ref { secs: f64, gain: f32 },
    Silence,
}

/// Where the Result lane's audio comes from at output second `t`.
pub fn result_src(edl: &Edl, t: f64) -> Option<(ResultSrc, f64)> {
    let rate = edl.rate as f64;
    let s = (t * rate).floor() as Samples;
    let i = edl.item_at(s)?;
    let it = &edl.items[i];
    let end = it.out_end() as f64 / rate;
    Some((
        match it {
            EdlItem::Dub { .. } => ResultSrc::Dub {
                secs: it.dub_pos(s).unwrap_or(0.0) / rate + (t * rate - s as f64) / rate,
                per_out: it.speed().map_or(1.0, |sp| sp.dub_per_out()),
            },
            EdlItem::Fill { gain, .. } | EdlItem::Mute { gain, .. } => ResultSrc::Ref {
                secs: (s + it.ref_offset().unwrap_or(0)) as f64 / rate,
                gain: gain.linear(0, 0.5),
            },
            EdlItem::Silence { .. } => ResultSrc::Silence,
        },
        end,
    ))
}

/// Counts of decision states.
pub fn state_counts(regions: &[Region]) -> BTreeMap<String, usize> {
    let mut m = BTreeMap::new();
    for r in regions {
        if let Some(s) = &r.state
            && !r.id.ends_with(":ghost")
        {
            *m.entry(s.clone()).or_insert(0) += 1;
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use edl::{Gains, ReviewOption};

    /// The temporary edit list of an option preview is the one Confirm
    /// makes, and building it changes nothing.
    #[test]
    fn option_preview_is_what_confirm_makes_without_writing() {
        use project::{Analysis, Op, ProjectState, Sources, StreamRef};
        let sr = |p: &str| StreamRef {
            path: p.into(),
            stream: String::new(),
        };
        let st = Op::SetSources {
            sources: Sources {
                base: "/m/base.mkv".into(),
                reference: sr("/m/base.mkv"),
                dub: sr("/m/dub.mka"),
            },
        }
        .apply(&ProjectState::default())
        .unwrap();
        let mut e = Edl::new(48_000, N as u32, 2);
        e.items.push_back(EdlItem::Dub {
            out_start: 0,
            dub_start: 0,
            len: 900 * N,
            speed: None,
        });
        let keep = vec![];
        let item = ReviewItem {
            id: 1,
            kind: ReviewKind::Gap,
            message: "outro: reference runs 2.133 s past the last match (dub has 0.000 s more)"
                .into(),
            out_start: 900 * N,
            out_end: 1000 * N,
            tail: true,
            options: vec![
                ReviewOption {
                    name: "keep".into(),
                    description: String::new(),
                    items: keep,
                },
                ReviewOption {
                    name: "silence".into(),
                    description: String::new(),
                    items: vec![EdlItem::Silence {
                        out_start: 900 * N,
                        len: 100 * N,
                    }],
                },
            ],
            default_option: "keep".into(),
            resolved: None,
            reason: None,
        };
        let st = Op::AcceptAnalysis {
            analysis: Analysis {
                matchmap_key: "mm".into(),
                summary: String::new(),
                residuals: vec![],
                notes: vec![],
                ref_container_delay_secs: 0.0,
                drift: None,
                pauses: vec![],
                ends: None,
                predicted: None,
            },
            edl: e.clone(),
            review: vec![item],
            track: None,
        }
        .apply(&st)
        .unwrap();
        let fit = st.fit_ids()[0].clone();
        let (pe, rv) = option_preview(&st, &fit, 1, "silence").unwrap();
        assert_eq!(pe.out_len(), 1000 * N);
        assert_eq!(pe.items.back().unwrap().kind(), "silence");
        assert_eq!(rv[0].resolved.as_deref(), Some("silence"));
        // The same as Confirm.
        let confirmed = Op::ResolveReview {
            item: 1,
            option: "silence".into(),
            track: Some(fit.clone()),
        }
        .apply(&st)
        .unwrap();
        assert_eq!(confirmed.fits[&fit].edl.as_ref(), Some(&pe));
        // Nothing written: the state still has the applied option.
        assert_eq!(st.fits[&fit].edl.as_ref().unwrap().out_len(), 900 * N);
        assert!(st.fits[&fit].review[0].resolved.is_none());
        // The migrated "dub's end, then silence" can be previewed too.
        let (ks, _) = option_preview(&st, &fit, 1, "keep_silence").unwrap();
        assert_eq!(ks.out_len(), 1000 * N);
        assert!(option_preview(&st, &fit, 1, "bogus").is_err());
        assert!(option_preview(&st, &fit, 9, "keep").is_err());
        assert!(option_preview(&st, "7:7", 1, "keep").is_err());
    }

    const N: Samples = 1024;

    fn edl() -> Edl {
        let mut e = Edl::new(48_000, N as u32, 2);
        e.items.push_back(EdlItem::Fill {
            out_start: 0,
            ref_start: 0,
            len: 12 * N,
            gain: Gains::constant(vec![-1.2, -1.2]),
            xfade_in_ms: 0.0,
            xfade_out_ms: 20.0,
        });
        e.items.push_back(EdlItem::Dub {
            out_start: 12 * N,
            dub_start: 12 * N,
            len: 488 * N,
            speed: None,
        });
        // A 1406-frame (30 s) cut, then the rest.
        e.items.push_back(EdlItem::Dub {
            out_start: 500 * N,
            dub_start: (500 + 1406) * N,
            len: 500 * N,
            speed: None,
        });
        e.validate().unwrap();
        e
    }

    fn input<'a>(
        e: &'a Edl,
        sug: Option<&'a Edl>,
        st: &'a im::OrdMap<String, String>,
        rv: &'a [ReviewItem],
    ) -> FitInput<'a> {
        FitInput {
            track: "2:1",
            name: "Ukrainian MVO",
            edl: e,
            suggested: sug,
            states: st,
            review: rv,
            ads: None,
            pauses: &[],
        }
    }

    /// The Dub items on the output, Source-lane and file axes; a cut shifts
    /// the Source lane by its length, the fill has no source.
    #[test]
    fn source_maps_cover_dub_items() {
        let e = edl();
        let m = source_map(&e);
        let s = |x: Samples| x as f64 / 48_000.0;
        assert_eq!(m.len(), 2);
        assert_eq!((m[0].out_a, m[0].out_b), (s(12 * N), s(500 * N)));
        // The first Dub item sets the placement: Source lane = output there.
        assert_eq!((m[0].src_a, m[0].src_b), (s(12 * N), s(500 * N)));
        // After the 30 s cut the Source lane runs 1406 frames ahead.
        assert!((m[1].src_a - s((500 + 1406) * N)).abs() < 1e-9);
        assert!((m[1].file_b - s((1000 + 1406) * N)).abs() < 1e-9);
    }

    /// A 120 ms burst at the start of three dubs over silent bases is one
    /// stretch, 0–128 ms on a 32 ms grid; one dub alone is none.
    #[test]
    fn sound_where_every_base_is_silent() {
        let col = 0.001;
        let silent = vec![[0.0f32, 0.0]; 3000];
        let mut burst = silent.clone();
        for p in burst.iter_mut().take(120) {
            *p = [-0.3, 0.3];
        }
        let dubs = vec![
            ("6:1".to_string(), burst.clone()),
            ("2:0".to_string(), burst.clone()),
            ("3:1".to_string(), burst.clone()),
            ("4:1".to_string(), silent.clone()),
        ];
        let r = sound_where_base_silent(0.0, col, &[silent.clone(), silent.clone()], &dubs, 0.032);
        assert_eq!(r.len(), 1, "{r:?}");
        assert!(
            r[0].start.abs() < 1e-9 && (r[0].end - 0.128).abs() < 1e-9,
            "{r:?}"
        );
        assert_eq!(r[0].fits, ["6:1", "2:0", "3:1"]);
        // One dub alone, or a base that sounds there: nothing.
        assert!(
            sound_where_base_silent(0.0, col, std::slice::from_ref(&silent), &dubs[..1], 0.032)
                .is_empty()
        );
        assert!(
            sound_where_base_silent(0.0, col, std::slice::from_ref(&burst), &dubs, 0.032)
                .is_empty()
        );
        // Shorter than 40 ms: nothing.
        let mut short = silent.clone();
        for p in short.iter_mut().take(30) {
            *p = [-0.3, 0.3];
        }
        let two = vec![("a".to_string(), short.clone()), ("b".to_string(), short)];
        assert!(sound_where_base_silent(0.0, col, &[silent], &two, 0.032).is_empty());
    }

    #[test]
    fn bed_level_finds_the_mute_by_time_not_by_index() {
        // A mute from 22:20 to 22:38 and a gain asked over 22:19.3–22:37.9
        // (a range that starts on the Dub item before it) acts on the mute.
        let r = 48_000i64;
        let mut e = Edl::new(48_000, N as u32, 2);
        let m0 = 1340 * r;
        let m1 = 1358 * r;
        e.items.push_back(EdlItem::Dub {
            out_start: 0,
            dub_start: 0,
            len: m0,
            speed: None,
        });
        e.items.push_back(EdlItem::Mute {
            out_start: m0,
            ref_start: m0,
            len: m1 - m0,
            gain: edl::Gains::unity(2),
            xfade_in_ms: 20.0,
            xfade_out_ms: 20.0,
            reason: String::new(),
        });
        e.items.push_back(EdlItem::Dub {
            out_start: m1,
            dub_start: m1,
            len: 60 * r,
            speed: None,
        });
        assert_eq!(bed_item(&e, 1339 * r, Some(m1), 48_000.0), Some(1));
        assert_eq!(bed_item(&e, m0 + r / 4, None, 48_000.0), Some(1));
        assert_eq!(bed_item(&e, 100 * r, None, 48_000.0), Some(0));
        let req = EditReq {
            action: "gain".into(),
            start: 1339.3,
            end: Some(1357.9),
            gain_db: Some(-3.0),
            ..Default::default()
        };
        let (ops, _) = compose(&e, &req, None).unwrap();
        assert!(matches!(ops[0], EdlOp::SetGain { item: 1, .. }), "{ops:?}");
    }

    /// One dub's result with 100 ms of sound at the start over a silent
    /// reference is one stretch on its frame grid; a reference that sounds
    /// there, or a silent dub, gives none.
    #[test]
    fn ends_of_one_dub() {
        let mut e = Edl::new(48_000, N as u32, 2);
        let len = 500 * N; // ~10.7 s: both windows
        e.items.push_back(EdlItem::Dub {
            out_start: 0,
            dub_start: 0,
            len,
            speed: None,
        });
        e.validate().unwrap();
        let n = len as usize;
        let pcm = |head: usize, v: f32| patch::VecPcm {
            channels: 2,
            rate: 48_000,
            lead: 0,
            data: (0..n * 2)
                .map(|i| if i / 2 < head { v } else { 0.0 })
                .collect(),
        };
        let dub = pcm(4800, 0.2);
        let r = ends_of_fit(&e, &dub, &pcm(0, 0.0)).unwrap();
        assert_eq!(r.len(), 1, "{r:?}");
        let frame = N as f64 / 48_000.0;
        assert!(r[0][0].abs() < 1e-9, "{r:?}");
        assert!((r[0][1] - 5.0 * frame).abs() < 1e-9, "{r:?}");
        assert!(ends_of_fit(&e, &dub, &pcm(4800, 0.2)).unwrap().is_empty());
        assert!(
            ends_of_fit(&e, &pcm(0, 0.0), &pcm(0, 0.0))
                .unwrap()
                .is_empty()
        );
        // The finding is a moment with Silence / the base's sound / Keep;
        // silence covers whole frames from the start.
        let items = sting_items(&e, &r, 7);
        assert_eq!(items.len(), 1);
        let it = &items[0];
        assert_eq!(
            (it.id, it.kind, it.out_start, it.out_end),
            (7, ReviewKind::Sting, 0, 5 * N)
        );
        assert_eq!(it.option_names(), vec!["silence", "base", "keep"]);
        assert_eq!(it.default_option, "keep");
        assert!(
            it.message.starts_with("sting at the start"),
            "{}",
            it.message
        );
        assert_eq!(
            it.option("silence").unwrap().description,
            "Silence the first 5 frames (0 s re-encoded)"
        );
        assert!(
            matches!(it.option("silence").unwrap().items[0], EdlItem::Silence { out_start: 0, len } if len == 5 * N)
        );
        let mut f = e.clone();
        f.replace_range(0, Some(5 * N), &it.option("silence").unwrap().items)
            .unwrap();
        f.validate().unwrap();
        assert_eq!(review_state(it), NEEDS);
    }

    #[test]
    fn act_break_fill_is_labelled() {
        let e = edl();
        let mut st = im::OrdMap::new();
        let pauses = vec![project::ActBreakPause {
            start_secs: 0.0,
            end_secs: 12.0 * N as f64 / 48_000.0,
            black_secs: 0.25,
            key: format!("fill@0-{}", 12 * N),
        }];
        let mut inp = input(&e, Some(&e), &st, &[]);
        inp.pauses = &pauses;
        let fill = fit_regions(&inp)
            .into_iter()
            .find(|x| x.kind == "fill")
            .unwrap();
        assert!(
            fill.label
                .starts_with("act-break pause (black frames) · from original"),
            "{}",
            fill.label
        );
        assert!(!fill.label.ends_with("auto"));
        assert_eq!(fill.detail["pause"], true);
        st.insert(pauses[0].key.clone(), CONFIRMED.into());
        let mut inp = input(&e, Some(&e), &st, &[]);
        inp.pauses = &pauses;
        let fill = fit_regions(&inp)
            .into_iter()
            .find(|x| x.kind == "fill")
            .unwrap();
        assert!(fill.label.ends_with(" · auto"), "{}", fill.label);
        assert_eq!(fill.state.as_deref(), Some(CONFIRMED));
    }

    #[test]
    fn regions_states_follow_the_suggested_edl_and_explicit_states() {
        let e = edl();
        let mut st = im::OrdMap::new();
        let r = fit_regions(&input(&e, Some(&e), &st, &[]));
        let fill = r.iter().find(|x| x.kind == "fill").unwrap();
        assert_eq!(fill.state.as_deref(), Some(SUGGESTED));
        assert!(
            fill.label.contains("from original −1.2 dB"),
            "{}",
            fill.label
        );
        let cut = r.iter().find(|x| x.kind == "cut").unwrap();
        assert!(cut.label.starts_with("cut 30.0 s"), "{}", cut.label);
        assert_eq!(cut.lane, "src:2:1");
        // Placed by the first offset (in sync here).
        assert!((cut.start - 500.0 * N as f64 / 48_000.0).abs() < 1e-9);
        let matched: Vec<_> = r.iter().filter(|x| x.kind == "matched").collect();
        assert_eq!(matched.len(), 2);
        assert_eq!(matched[0].label, "matched · in sync");
        assert_eq!(matched[1].label, "matched · late 30.0 s");
        // Confirm the fill; the cut is still open.
        st.insert(fill.key.clone().unwrap(), CONFIRMED.into());
        let mut r = fit_regions(&input(&e, Some(&e), &st, &[]));
        assert_eq!(
            r.iter()
                .find(|x| x.kind == "fill")
                .unwrap()
                .state
                .as_deref(),
            Some(CONFIRMED)
        );
        assert_eq!(number_open(&mut r), 1);
        assert_eq!(next_open(&r, 0.0, false).unwrap().kind, "cut");
        // A user's edit is "changed"; a rejected suggestion is a ghost.
        let mut e2 = e.clone();
        EdlOp::InsertMute {
            out_start: 100 * N,
            len: 10 * N,
            xfade_ms: 20.0,
            gain_db: None,
            reason: String::new(),
        }
        .apply(&mut e2)
        .unwrap();
        assert_eq!(
            fit_regions(&input(&e2, Some(&e), &st, &[]))
                .iter()
                .filter(|x| x.kind == "cut")
                .count(),
            1,
            "the dub under a mute is replaced, not cut"
        );
        let ops = reject_ops(&e2, &format!("fill@0-{}", 12 * N)).unwrap();
        for o in &ops {
            o.apply(&mut e2).unwrap();
        }
        st.insert(format!("fill@0-{}", 12 * N), REJECTED.into());
        let r = fit_regions(&input(&e2, Some(&e), &st, &[]));
        assert_eq!(
            r.iter()
                .find(|x| x.kind == "mute")
                .unwrap()
                .state
                .as_deref(),
            Some(CHANGED)
        );
        let ghost = r.iter().find(|x| x.kind == "fill").unwrap();
        assert_eq!(ghost.state.as_deref(), Some(REJECTED));
        assert!(ghost.id.ends_with(":ghost"));
        // Rejecting a cut removes it (the skipped dub comes back).
        let len = e2.out_len();
        for o in reject_ops(&e2, cut.key.as_deref().unwrap()).unwrap() {
            o.apply(&mut e2).unwrap();
        }
        assert_eq!(e2.out_len(), len);
        assert!(cuts(&e2).is_empty());
    }

    /// Two sections with a hand cut in the first: the cut by key, by time,
    /// its origin and words.
    #[test]
    fn back_to_automatic_restores_the_analysis_over_the_change() {
        let sug = edl();
        let t = |f: i64| f as f64 * N as f64 / 48_000.0;
        // A hand silence over 100–110 frames, and the fill widened.
        let mut e = sug.clone();
        EdlOp::InsertSilence {
            out_start: 100 * N,
            len: 10 * N,
        }
        .apply(&mut e)
        .unwrap();
        EdlOp::MoveBoundary {
            boundary: 1,
            delta: 4 * N,
        }
        .apply(&mut e)
        .unwrap();
        let ops = auto_ops(&e, &sug, t(101), t(105)).unwrap();
        let mut back = e.clone();
        for o in &ops {
            o.apply(&mut back).unwrap();
        }
        // The silence is gone; the widened fill elsewhere stays.
        assert!(
            !back
                .items
                .iter()
                .any(|i| matches!(i, EdlItem::Silence { .. })),
            "{}",
            back.describe()
        );
        assert_eq!(back.items[0].out_end(), 16 * N);
        let ops = auto_ops(&back, &sug, t(0), t(2)).unwrap();
        for o in &ops {
            o.apply(&mut back).unwrap();
        }
        assert_eq!(back, sug);
        assert!(
            auto_ops(&back, &sug, t(0), t(2)).is_err(),
            "nothing left to take back"
        );
        // A retimed cut goes back whole.
        let mut c = sug.clone();
        EdlOp::Slip {
            item: 2,
            delta: 6 * N,
        }
        .apply(&mut c)
        .unwrap();
        let ops = auto_ops(&c, &sug, t(499), t(501)).unwrap();
        for o in &ops {
            o.apply(&mut c).unwrap();
        }
        assert_eq!(c, sug);
    }

    #[test]
    fn a_hand_cut_is_yours_and_comes_back_exactly() {
        let e = edl();
        let mut cut = e.clone();
        EdlOp::DeleteRange {
            out_start: 100 * N,
            len: 5 * N,
        }
        .apply(&mut cut)
        .unwrap();
        let st = im::OrdMap::new();
        let r = fit_regions(&input(&cut, Some(&e), &st, &[]));
        let mine: Vec<_> = r.iter().filter(|x| x.kind == "cut").collect();
        assert_eq!(mine.len(), 2);
        let hand = mine.iter().find(|x| x.detail["origin"] == "yours").unwrap();
        assert!(hand.label.starts_with("your cut 107 ms"), "{}", hand.label);
        assert!(hand.detail.get("found").is_none());
        assert_eq!(hand.state.as_deref(), Some(CHANGED));
        let found = mine.iter().find(|x| x.detail["origin"] == "found").unwrap();
        assert!(
            found.detail["found"]
                .as_str()
                .unwrap()
                .contains("no counterpart")
        );
        // Removed by time: one RestoreDub and the next section's start back
        // where it was: exactly the edit list before the cut.
        let req = EditReq {
            action: "uncut".into(),
            start: 100.0 * N as f64 / 48_000.0 + 0.01,
            ..Default::default()
        };
        let (ops, label) = compose(&cut, &req, None).unwrap();
        assert_eq!(
            label,
            "Removed the cut at 0:02.1: the 107 ms comes back; the dub after it moves back 107 ms"
        );
        let mut back = cut.clone();
        for o in &ops {
            o.apply(&mut back).unwrap();
        }
        assert_eq!(back, e);
        // By key, the same ops.
        assert_eq!(reject_ops(&cut, hand.key.as_deref().unwrap()).unwrap(), ops);
    }

    #[test]
    fn a_cut_gets_longer_or_shorter_in_whole_frames() {
        let e = edl();
        let at = 500.0 * N as f64 / 48_000.0;
        let req = |l: f64, snap: bool| EditReq {
            action: "cut_length".into(),
            start: at,
            length: Some(l),
            snap: Some(snap),
            ..Default::default()
        };
        // 1406 frames → 1400 (snapped from 1400.3 frames).
        let (ops, label) = compose(&e, &req(1400.3 * N as f64 / 48_000.0, true), None).unwrap();
        assert!(
            label.starts_with("Cut at 0:10.7: 30.0 s → 29.9 s; the dub after it moves back 128 ms"),
            "{label}"
        );
        let mut x = e.clone();
        for o in &ops {
            o.apply(&mut x).unwrap();
        }
        let c = cuts(&x);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].len, 1400 * N);
        assert_eq!(x.out_len(), e.out_len());
        // Longer: 1410 frames.
        let (ops, _) = compose(&e, &req(1410.0 * N as f64 / 48_000.0, true), None).unwrap();
        let mut y = e.clone();
        for o in &ops {
            o.apply(&mut y).unwrap();
        }
        assert_eq!(cuts(&y)[0].len, 1410 * N);
        // 0 removes it.
        let (ops, _) = compose(&e, &req(0.0, true), None).unwrap();
        let mut z = e.clone();
        for o in &ops {
            o.apply(&mut z).unwrap();
        }
        assert!(cuts(&z).is_empty());
        // Refused in words: off the grid, longer than the dub after it,
        // the same length, no cut there.
        assert!(
            compose(&e, &req(1400.3 * N as f64 / 48_000.0, false), None)
                .unwrap_err()
                .contains("whole audio frames")
        );
        assert!(
            compose(&e, &req(2000.0 * N as f64 / 48_000.0, true), None)
                .unwrap_err()
                .contains("the dub after it runs only")
        );
        assert!(
            compose(&e, &req(1406.0 * N as f64 / 48_000.0, true), None)
                .unwrap_err()
                .contains("already")
        );
        assert!(
            compose(
                &e,
                &EditReq {
                    start: 1.0,
                    ..req(0.0, true)
                },
                None
            )
            .unwrap_err()
            .contains("no cut here")
        );
    }

    #[test]
    fn review_items_carry_their_state_and_options() {
        let e = edl();
        let st = im::OrdMap::new();
        let mut rv = vec![ReviewItem {
            id: 3,
            kind: ReviewKind::Gap,
            message: "The original runs 7.1 s past the dub's end".into(),
            out_start: 0,
            out_end: 12 * N,
            tail: false,
            options: vec![
                ReviewOption {
                    name: "fill".into(),
                    description: "Fill from the original".into(),
                    items: vec![],
                },
                ReviewOption {
                    name: "keep".into(),
                    description: "Keep".into(),
                    items: vec![],
                },
            ],
            default_option: "fill".into(),
            resolved: None,
            reason: None,
        }];
        let r = fit_regions(&input(&e, Some(&e), &st, &rv));
        let f = r.iter().find(|x| x.kind == "fill").unwrap();
        assert_eq!(f.key.as_deref(), Some("review:3"));
        assert_eq!(f.state.as_deref(), Some(NEEDS));
        assert_eq!(f.detail["review"]["options"][0]["recommended"], true);
        rv[0].resolved = Some("keep".into());
        let r = fit_regions(&input(&e, Some(&e), &st, &rv));
        assert_eq!(
            r.iter()
                .find(|x| x.kind == "fill")
                .unwrap()
                .state
                .as_deref(),
            Some(REJECTED)
        );
    }

    #[test]
    fn compose_edits_by_time_with_snapping_and_plain_refusals() {
        let e = edl();
        let t = |f: i64| f as f64 * N as f64 / 48_000.0;
        let (ops, label) = compose(
            &e,
            &EditReq {
                action: "delete".into(),
                start: t(100) + 0.004,
                end: Some(t(110)),
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert_eq!(
            ops,
            vec![EdlOp::DeleteRange {
                out_start: 100 * N,
                len: 10 * N
            }]
        );
        assert!(label.starts_with("Cut 213 ms at"), "{label}");
        let (ops, label) = compose(
            &e,
            &EditReq {
                action: "mute".into(),
                start: t(20),
                end: Some(t(30)),
                ..Default::default()
            },
            Some(-0.6),
        )
        .unwrap();
        assert!(matches!(&ops[0], EdlOp::InsertMute { gain_db: Some(g), .. } if g == &vec![-0.6]));
        assert!(label.contains("−0.6 dB"), "{label}");
        let (ops, _) = compose(
            &e,
            &EditReq {
                action: "speed".into(),
                start: t(20),
                end: Some(t(30)),
                from_fps: Some(25.0),
                to_fps: Some(24000.0 / 1001.0),
                tempo: true,
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert!(matches!(
            ops[0],
            EdlOp::SetSpeed {
                num: 25_025,
                den: 24_000,
                tempo: true,
                ..
            }
        ));
        // Snapping off: an off-grid silence is accepted (its edge frames
        // are re-encoded); an off-grid cut length is refused.
        let (ops, _) = compose(
            &e,
            &EditReq {
                action: "silence".into(),
                start: t(20) + 0.001,
                end: Some(t(30)),
                snap: Some(false),
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert!(matches!(ops[0], EdlOp::InsertSilence { out_start, .. } if out_start % N != 0));
        let err = compose(
            &e,
            &EditReq {
                action: "delete".into(),
                start: t(20),
                end: Some(t(30) + 0.001),
                snap: Some(false),
                ..Default::default()
            },
            None,
        )
        .unwrap_err();
        assert!(err.contains("whole audio frames"), "{err}");
        let (ops, _) = compose(
            &e,
            &EditReq {
                action: "nudge".into(),
                start: t(500) + 0.01,
                delta: Some(0.001),
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert_eq!(
            ops,
            vec![EdlOp::MoveBoundary {
                boundary: 2,
                delta: N
            }],
            "at least one frame"
        );
        assert!(
            compose(
                &e,
                &EditReq {
                    action: "zap".into(),
                    ..Default::default()
                },
                None
            )
            .is_err()
        );
    }

    /// "As delivered" over a fill and a mute restores the dub with the
    /// previous section's mapping; over a speed section it returns to unit
    /// speed; a range holding only a cut is refused in words; a range over
    /// a fill and a cut keeps the cut and says so.
    #[test]
    fn restore_brings_back_the_dub_as_delivered() {
        let t = |f: i64| f as f64 * N as f64 / 48_000.0;
        let mut e = edl();
        for op in [
            EdlOp::InsertFill {
                out_start: 20 * N,
                len: 10 * N,
                xfade_ms: 20.0,
                gain_db: None,
            },
            EdlOp::InsertMute {
                out_start: 40 * N,
                len: 10 * N,
                xfade_ms: 20.0,
                gain_db: None,
                reason: "promo".into(),
            },
        ] {
            op.apply(&mut e).unwrap();
        }
        let req = |a: i64, b: i64| EditReq {
            action: "restore".into(),
            start: t(a),
            end: Some(t(b)),
            ..Default::default()
        };
        let (ops, label) = compose(&e, &req(15, 60), None).unwrap();
        assert_eq!(
            ops,
            vec![
                EdlOp::RestoreDub {
                    out_start: 20 * N,
                    len: 10 * N,
                    dub_start: 20 * N
                },
                EdlOp::RestoreDub {
                    out_start: 40 * N,
                    len: 10 * N,
                    dub_start: 40 * N
                },
            ]
        );
        assert!(label.starts_with("As delivered"), "{label}");
        assert!(!label.contains("cut stays"), "{label}");
        // Speed back to 1.
        let mut s = edl();
        EdlOp::SetSpeed {
            out_start: 20 * N,
            len: 10 * N,
            num: 25_025,
            den: 24_000,
            tempo: false,
        }
        .apply(&mut s)
        .unwrap();
        let (ops, _) = compose(&s, &req(20, 30), None).unwrap();
        assert!(
            matches!(ops[..], [EdlOp::SetSpeed { num: 1, den: 1, .. }]),
            "{ops:?}"
        );
        // Only the cut at 500 frames: refused with the sentence.
        let err = compose(&edl(), &req(495, 505), None).unwrap_err();
        assert!(err.contains("release follows the base video"), "{err}");
        // A fill before the cut: restored, the cut stays and the label says so.
        let mut c = edl();
        EdlOp::InsertSilence {
            out_start: 490 * N,
            len: 5 * N,
        }
        .apply(&mut c)
        .unwrap();
        let (ops, label) = compose(&c, &req(480, 505), None).unwrap();
        assert_eq!(ops.len(), 1);
        assert!(label.contains("the cut stays"), "{label}");
        // Nothing changed here.
        assert!(
            compose(&edl(), &req(100, 110), None)
                .unwrap_err()
                .contains("as delivered")
        );
    }

    /// Vertical zoom and the dB view: the gain is applied before the 8-bit
    /// quantisation, so a −40 dBFS bed at ×32 keeps 1/127 steps; peaks past
    /// full scale are flagged, not wrapped; the dB view maps −6 / −20 / −40
    /// / −60 dBFS to 0.9 / 0.667 / 0.333 / 0.
    #[test]
    fn peaks_view_gain_and_db() {
        let bed = 0.01f32; // −40 dBFS
        let (q1, c1) = quantize_view(&[[-bed, bed]], 1.0, PeakScale::Lin);
        assert_eq!((q1[1] as i8, c1), (1, false));
        let (q32, c32) = quantize_view(&[[-bed, bed]], 32.0, PeakScale::Lin);
        assert_eq!((q32[0] as i8, q32[1] as i8, c32), (-41, 41, false));
        let (q, c) = quantize_view(&[[-0.5, 0.2]], 8.0, PeakScale::Lin);
        assert_eq!((q[0] as i8, q[1] as i8, c), (-127, 127, true));
        let lv = |db: f32| 10f32.powf(db / 20.0);
        let cols: Vec<[f32; 2]> = [-6.0, -20.0, -40.0, -60.0, -80.0]
            .iter()
            .map(|&d| [-lv(d), lv(d)])
            .collect();
        let (q, c) = quantize_view(&cols, 32.0, PeakScale::Db);
        let hi: Vec<i8> = q.chunks(2).map(|x| x[1] as i8).collect();
        assert_eq!(hi, [114, 85, 42, 0, 0]);
        assert_eq!(q[0] as i8, -114);
        assert!(!c, "the dB view ignores the gain");
        assert_eq!(quantize_view(&[[0.0, 0.0]], 1.0, PeakScale::Db).0, [0, 0]);
    }

    #[test]
    fn words_and_encoding() {
        assert_eq!(tc(601.2), "0:10:01.200");
        assert_eq!(short_tc(601.2), "10:01.2");
        assert_eq!(offset_words(1.65), "late 1.65 s");
        assert_eq!(offset_words(-0.23), "early 230 ms");
        assert_eq!(
            speed_words(25_025, 24_000, false),
            "speed ×1.0427 (25 → 23.976 fps)"
        );
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(quantize(&[[-1.0, 0.5]]), vec![(-127i8) as u8, 64]);
        assert_eq!(ratio_frac(25.0 / (24000.0 / 1001.0)), (25_025, 24_000));
        let sp = Spectro::new(48_000, 32);
        let sine: Vec<f32> = (0..Spectro::SIZE)
            .map(|i| (i as f32 * 2.0 * std::f32::consts::PI * 1000.0 / 48_000.0).sin())
            .collect();
        let col = sp.column(&sine);
        let peak = col.iter().enumerate().max_by_key(|x| x.1).unwrap().0;
        let f0 = 60.0 * (16_000.0f64 / 60.0).powf(peak as f64 / 32.0);
        assert!(
            (600.0..1300.0).contains(&f0),
            "1 kHz lands near its band ({f0} Hz)"
        );
    }

    /// The base under a Result lane is read through its edit list (a fill's
    /// reference offset, the nearest one between fills), and both
    /// spectrograms come from the same grid: the same signal gives equal
    /// columns, all grey; silence on one side leaves no grey.
    #[test]
    fn paired_spectrogram_on_one_grid_through_the_guide() {
        let mut e = Edl::new(48_000, 1024, 2);
        e.items.push_back(EdlItem::Dub {
            out_start: 0,
            dub_start: 0,
            len: 48_000,
            speed: None,
        });
        e.items.push_back(EdlItem::Fill {
            out_start: 48_000,
            ref_start: 48_000 + 4_800,
            len: 48_000,
            gain: edl::Gains::unity(2),
            xfade_in_ms: 0.0,
            xfade_out_ms: 0.0,
        });
        assert!((guide_secs(&e, 1.5) - 1.6).abs() < 1e-9, "inside the fill");
        assert!((guide_secs(&e, 0.5) - 0.6).abs() < 1e-9, "the nearest fill");
        assert!((guide_secs(&Edl::new(48_000, 1024, 2), 3.0) - 3.0).abs() < 1e-9);
        let sp = Spectro::new(48_000, 32);
        let tone = |t: f64| -> Vec<f32> {
            let c = (t * 48_000.0) as i64 - Spectro::SIZE as i64 / 2;
            (0..Spectro::SIZE as i64)
                .map(|i| 0.3 * ((c + i) as f32 * std::f32::consts::TAU * 440.0 / 48_000.0).sin())
                .collect()
        };
        let mut asked = Vec::new();
        let (d, b) = pair_columns(&sp, 10.0, 0.1, 8, tone, |t| {
            asked.push(t);
            tone(t)
        });
        assert_eq!(d.len(), 8 * 32);
        assert_eq!(d, b, "the same audio gives the same columns");
        assert!((asked[0] - 10.05).abs() < 1e-9 && (asked[7] - 10.75).abs() < 1e-9);
        assert_eq!(match_share(&b, &d), Some(1.0));
        let (d, b) = pair_columns(&sp, 10.0, 0.1, 8, tone, |_| vec![0.0; Spectro::SIZE]);
        assert_eq!(match_share(&b, &d), Some(0.0), "dub only: no grey");
        assert_eq!(match_share(&[0; 8], &[0; 8]), None, "silence: nothing lit");
    }
}
