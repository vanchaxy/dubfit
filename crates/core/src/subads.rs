//! Ad detection in subtitles: every text subtitle track that goes into the
//! release is scanned for promo text (the keyword classifier, and the
//! in-app LLM classifier when it is on), links and handles, payment
//! details, QR codes drawn with ASS vector drawings and banner-like cues.
//! Findings are review items (delete / trim / keep); the decisions become a
//! [`Removal`] the mux applies. Image subtitles (PGS, VobSub) are not read:
//! they get a "check by eye" note.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ::ads::subscan::{TextMatch, masked, scan_text};
use ::ads::{Category, Classification, Confidence};
use anyhow::{Result, anyhow};
use project::{
    Actor, AltVerdict, ClassifierRun, Op, StreamKind, SubAdFinding, SubAdMatch, SubAdQr,
    SubAdsScan, TrackId,
};
use serde::{Deserialize, Serialize};
use subs::draw::{self, MIN_GROUP};
use subs::events::{segments, trim_segments};
use subs::{Removal, ScriptInfo, SubEvent, SubFormat};

use crate::ads::LlmSetup;
use crate::pipeline::Session;

/// Cues starting in the last this many seconds of a track are its end
/// credits (allowed, still checked for links and payment).
pub const CREDITS_SECS: f64 = 150.0;
/// A banner stays at least this long.
pub const BANNER_SECS: f64 = 5.0;
/// Text lines a finding keeps (a credit block can hold hundreds).
const TEXT_LINES: usize = 40;

/// Image subtitles: PGS (SUP) and VobSub, not scanned.
pub fn is_image_codec(codec: &str) -> bool {
    let c = codec.to_lowercase();
    [
        "pgs", "hdmv", "sup", "vobsub", "dvd_sub", "dvdsub", "dvb", "bitmap",
    ]
    .iter()
    .any(|k| c.contains(k))
}

fn conf_name(c: Confidence) -> &'static str {
    match c {
        Confidence::High => "high",
        Confidence::Medium => "medium",
        Confidence::Low => "low",
    }
}

/// Song lyrics styles (opening / ending karaoke) are never part of a
/// credit block.
fn lyrics_style(name: &str) -> bool {
    let l = name.to_lowercase();
    if ["song", "lyric", "kara", "пісн", "romaji"]
        .iter()
        .any(|k| l.contains(k))
    {
        return true;
    }
    l.split(|c: char| !c.is_alphanumeric())
        .any(|t| matches!(t, "op" | "ed" | "opening" | "ending" | "oped"))
}

/// The style most text cues use (the dialogue); empty for SRT.
fn dialogue_style(ev: &[SubEvent]) -> String {
    let mut n: HashMap<&str, usize> = HashMap::new();
    for e in ev
        .iter()
        .filter(|e| e.drawing.is_none() && !e.text.is_empty())
    {
        *n.entry(e.style.as_str()).or_default() += 1;
    }
    n.into_iter()
        .max_by_key(|x| (x.1, std::cmp::Reverse(x.0.to_string())))
        .map(|x| x.0.to_string())
        .unwrap_or_default()
}

/// What the scan knows about one text cue.
#[derive(Debug, Clone)]
pub struct CueFacts {
    pub ordinal: usize,
    pub dialogue: bool,
    pub banner: bool,
    pub credits: bool,
    pub matches: Vec<TextMatch>,
    pub keywords: Classification,
}

impl CueFacts {
    fn forbidden(&self) -> bool {
        self.matches.iter().any(TextMatch::forbidden)
    }
    fn support(&self) -> bool {
        self.matches.iter().any(|m| m.kind == "support_call")
    }
    /// Anything the keywords, the patterns or the position point at (the
    /// lines the scan looks at without the LLM).
    pub fn candidate(&self) -> bool {
        !self.keywords.matched.is_empty() || !self.matches.is_empty() || self.banner
    }
}

/// The facts of every text cue (drawings and empty cues are left out).
pub fn cue_facts(info: &ScriptInfo, ev: &[SubEvent]) -> Vec<CueFacts> {
    let main = dialogue_style(ev);
    let last = ev.iter().map(|e| e.end).fold(0.0, f64::max);
    ev.iter()
        .filter(|e| e.drawing.is_none() && !e.text.trim().is_empty() && e.n > 0)
        .map(|e| {
            let dialogue = e.style == main;
            let top =
                (7..=9).contains(&e.align) || e.pos.is_some_and(|(_, y)| y < 0.2 * info.play_res_y);
            CueFacts {
                ordinal: e.ordinal,
                dialogue,
                banner: !dialogue && top && e.secs() >= BANNER_SECS,
                credits: e.start >= last - CREDITS_SECS,
                matches: scan_text(&e.text),
                keywords: ::ads::classify(&e.text),
            }
        })
        .collect()
}

/// The segments of `raw` holding a forbidden match or a call for support.
fn trim_parts(raw: &str) -> Vec<usize> {
    segments(raw)
        .into_iter()
        .enumerate()
        .filter(|(_, (_, t))| !scan_text(t).is_empty())
        .map(|(i, _)| i)
        .collect()
}

fn masked_lines(ev: &BTreeMap<usize, &SubEvent>, ords: &[usize]) -> String {
    let mut lines: Vec<String> = ords
        .iter()
        .filter_map(|o| ev.get(o))
        .filter(|e| !e.text.trim().is_empty())
        .map(|e| masked(&e.text).replace('\n', " / "))
        .collect();
    if lines.len() > TEXT_LINES {
        let more = lines.len() - TEXT_LINES;
        lines.truncate(TEXT_LINES);
        lines.push(format!("… and {more} more"));
    }
    lines.join("\n")
}

/// The removal one finding asks for with `action`.
pub fn finding_removal(ev: &[SubEvent], f: &SubAdFinding, action: &str, r: &mut Removal) {
    let by: BTreeMap<usize, &SubEvent> = ev.iter().map(|e| (e.ordinal, e)).collect();
    match action {
        "delete" => r.drop.extend(f.events.iter().copied()),
        "trim" => {
            for o in &f.events {
                let Some(e) = by.get(o) else { continue };
                if e.drawing.is_some() {
                    r.drop.insert(*o);
                    continue;
                }
                let parts = trim_parts(&e.raw);
                if parts.is_empty() {
                    continue;
                }
                if parts.len() == segments(&e.raw).len() {
                    r.drop.insert(*o);
                } else {
                    let t = r.trim.entry(*o).or_default();
                    t.extend(parts);
                    t.sort_unstable();
                    t.dedup();
                }
            }
        }
        _ => {}
    }
}

fn after_trim(ev: &BTreeMap<usize, &SubEvent>, ords: &[usize]) -> Option<String> {
    let mut lines = Vec::new();
    let mut changed = false;
    for o in ords {
        let Some(e) = ev.get(o) else { continue };
        if e.drawing.is_some() {
            changed = true;
            continue;
        }
        let parts = trim_parts(&e.raw);
        if parts.is_empty() {
            lines.push(masked(&e.text));
            continue;
        }
        changed = true;
        if let Some(t) = trim_segments(&e.raw, &parts) {
            lines.push(subs::events::srt_display_text(&t).replace("\\N", "\n"));
        }
    }
    let kept: Vec<String> = lines.into_iter().filter(|l| !l.trim().is_empty()).collect();
    (changed && !kept.is_empty()).then(|| {
        let mut k = kept;
        k.truncate(TEXT_LINES);
        k.join("\n").replace('\n', " / ")
    })
}

fn match_of(m: &TextMatch, cue: usize) -> SubAdMatch {
    SubAdMatch {
        kind: m.kind.clone(),
        label: m.label.clone(),
        shown: m.shown.clone(),
        cue,
    }
}

/// Builds the findings of one track from its events, the cue facts and
/// the LLM verdicts (by event ordinal; `llm_by` names the classifier).
pub fn findings(
    ev: &[SubEvent],
    facts: &[CueFacts],
    llm: &HashMap<u32, ::ads::llm::LlmVerdict>,
    llm_by: Option<&str>,
) -> Vec<SubAdFinding> {
    let by: BTreeMap<usize, &SubEvent> = ev.iter().map(|e| (e.ordinal, e)).collect();
    let main = dialogue_style(ev);
    let mut out: Vec<SubAdFinding> = Vec::new();
    let mk = |kind: &str, ords: Vec<usize>| -> SubAdFinding {
        let es: Vec<&SubEvent> = ords.iter().filter_map(|o| by.get(o).copied()).collect();
        let start = es.iter().map(|e| e.start).fold(f64::MAX, f64::min);
        let end = es.iter().map(|e| e.end).fold(0.0, f64::max);
        let mut cues: Vec<usize> = es.iter().map(|e| e.n).filter(|&n| n > 0).collect();
        cues.sort_unstable();
        SubAdFinding {
            id: 0,
            key: String::new(),
            kind: kind.into(),
            start,
            end,
            text: masked_lines(&by, &ords),
            events: ords,
            cues,
            matches: vec![],
            category: "none".into(),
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
        }
    };
    // Text cues.
    for c in facts {
        let e = by[&c.ordinal];
        let kw = &c.keywords;
        let verdict = llm.get(&(c.ordinal as u32)).zip(llm_by);
        let (cat, conf, who, reason) = match verdict {
            Some((v, b)) => (v.category, v.confidence, b.to_string(), v.reason.clone()),
            None => (
                kw.category,
                kw.confidence,
                "offline".to_string(),
                kw.reason.clone(),
            ),
        };
        let promo_cat = |c: Category| c != Category::None;
        let strong = |c: Category, k: Confidence, by_llm: bool| -> bool {
            if !promo_cat(c) {
                return false;
            }
            if c == Category::VoiceoverCredit {
                // A credit line, not a word in dialogue ("переклад").
                return !c_dialogue(e, &main) || e.text.contains(':');
            }
            by_llm
                || k == Confidence::High
                || (k == Confidence::Medium && (!c_dialogue(e, &main) || c.banner_ok()))
        };
        let kw_promo =
            strong(kw.category, kw.confidence, false) || (c.banner && promo_cat(kw.category));
        let promo = match verdict {
            Some(_) => strong(cat, conf, true),
            None => kw_promo,
        };
        // A high-confidence LLM verdict decides on its own; the keyword
        // verdict stays as the alternative.
        let differs = verdict.is_some() && promo != kw_promo;
        let llm_sure = verdict.is_some_and(|(v, _)| v.confidence == Confidence::High);
        let disagree = differs && !llm_sure;
        let forbidden = c.forbidden();
        let support = c.support();
        // Credits at the end are allowed unless they carry a link, payment
        // details or a call for support.
        let allowed_credit = c.credits && cat == Category::VoiceoverCredit;
        if !(forbidden || support || ((promo || disagree) && !allowed_credit)) {
            continue;
        }
        let payment = c.matches.iter().any(TextMatch::payment);
        let kind = if payment {
            "payment"
        } else if c.banner {
            "banner"
        } else if forbidden {
            "link"
        } else {
            "promo"
        };
        let mut f = mk(kind, vec![c.ordinal]);
        f.matches = c.matches.iter().map(|m| match_of(m, e.n)).collect();
        if f.matches.is_empty() && !kw.matched.is_empty() {
            f.matches.push(SubAdMatch {
                kind: "keywords".into(),
                label: kw.category.name().replace('_', " "),
                shown: kw
                    .matched
                    .iter()
                    .map(|h| h.split_once(": ").map_or(h.as_str(), |x| x.1))
                    .collect::<Vec<_>>()
                    .join(", "),
                cue: e.n,
            });
        }
        let generic = matches!(
            cat,
            Category::SubscribeRequest | Category::WebsiteVisit | Category::ChannelPromo
        );
        let link_cat = c
            .matches
            .iter()
            .find(|m| m.forbidden())
            .map(|m| m.category());
        f.category = if generic && link_cat.is_some_and(|l| l != "website_visit") {
            // The link names the platform ("t.me/…" → Telegram).
            link_cat.unwrap_or_default().into()
        } else if promo_cat(cat) {
            cat.name().into()
        } else {
            c.matches
                .iter()
                .find(|m| m.forbidden())
                .map_or("donation_request", |m| m.category())
                .into()
        };
        f.confidence = conf_name(conf).into();
        f.by = if forbidden && !promo_cat(cat) {
            "patterns".into()
        } else {
            who.clone()
        };
        f.reason = reason;
        f.credits = c.credits;
        f.banner = c.banner;
        if let (Some(_), true) = (verdict, kw.category != Category::None || differs) {
            f.alt = Some(AltVerdict {
                by: "offline".into(),
                category: kw.category.name().into(),
                confidence: conf_name(kw.confidence).into(),
                reason: kw.reason.clone(),
                disagree: differs,
            });
        }
        // Delete a whole promo cue; trim a link or card number out of a
        // real line (dialogue, credits).
        let parts = trim_parts(&e.raw);
        let all = segments(&e.raw).len();
        let trimmable = forbidden && !parts.is_empty() && parts.len() < all;
        let whole_promo = promo && !c.credits && cat != Category::VoiceoverCredit;
        if trimmable {
            f.after = after_trim(&by, &f.events);
            f.options = if whole_promo {
                vec!["delete".into(), "trim".into(), "keep".into()]
            } else {
                vec!["trim".into(), "delete".into(), "keep".into()]
            };
            f.suggested = f.options[0].clone();
        }
        if cat == Category::MilitaryDonation && !forbidden {
            // Military fundraising is always the user's call.
            f.review = true;
            f.suggested = "keep".into();
        }
        if disagree && !forbidden {
            f.review = true;
            f.suggested = if promo {
                "delete".into()
            } else {
                "keep".into()
            };
            f.reason = format!("LLM and keywords disagree: {}", f.reason);
        }
        out.push(f);
    }
    // QR codes drawn with vector drawings: one finding per QR-like group,
    // flagged by its geometry and never decoded; the scan removes it by
    // default (`sub_ads_auto_remove_qr`).
    for g in draw::drawing_groups(ev, MIN_GROUP) {
        if !g.looks_qr {
            continue;
        }
        let n = g.ordinals.len();
        let mut f = mk("qr", g.ordinals.clone());
        f.matches = vec![SubAdMatch {
            kind: "qr".into(),
            label: "QR code".into(),
            shown: format!("{n} drawing events"),
            cue: 0,
        }];
        f.category = "donation_request".into();
        f.reason = format!(
            "{n} drawing events form a QR code ({} squares on a common grid): junk, removed",
            g.squares
        );
        f.confidence = "high".into();
        f.qr = Some(SubAdQr {
            payload: None,
            modules: draw::picture(ev, &g),
            events: n,
        });
        out.push(f);
    }
    let out = credit_blocks(ev, &by, &main, out);
    finish(out)
}

trait BannerOk {
    fn banner_ok(&self) -> bool;
}
impl BannerOk for Category {
    /// Categories that are promos even at medium confidence in dialogue.
    fn banner_ok(&self) -> bool {
        matches!(
            self,
            Category::TelegramPromo | Category::DonationRequest | Category::SponsorAd
        )
    }
}

fn c_dialogue(e: &SubEvent, main: &str) -> bool {
    e.style == main
}

/// A studio credit block that carries a QR code, payment details or a call
/// for support is removed whole (studio name, site, credits, patrons list,
/// the QR) as one finding; a QR code in it also stays its own finding
/// (removed by default). The block is the trigger with every non-dialogue,
/// non-lyrics cue shown at least half inside its time (±1 s) and the
/// findings overlapping it.
fn credit_blocks(
    ev: &[SubEvent],
    by: &BTreeMap<usize, &SubEvent>,
    main: &str,
    mut fs: Vec<SubAdFinding>,
) -> Vec<SubAdFinding> {
    let trigger = |f: &SubAdFinding| {
        f.kind == "qr" || f.kind == "payment" || f.matches.iter().any(|m| m.kind == "support_call")
    };
    // Blocks as (events, absorbed finding indices).
    let mut blocks: Vec<(BTreeSet<usize>, BTreeSet<usize>)> = Vec::new();
    for (i, f) in fs.iter().enumerate().filter(|(_, f)| trigger(f)) {
        let (a, b) = (f.start - 1.0, f.end + 1.0);
        let mut evs: BTreeSet<usize> = f.events.iter().copied().collect();
        for e in ev {
            let inside = (e.end.min(b) - e.start.max(a)).max(0.0);
            if e.drawing.is_none()
                && !e.text.trim().is_empty()
                && e.style != main
                && !lyrics_style(&e.style)
                && e.end > e.start
                && inside >= 0.5 * e.secs()
            {
                evs.insert(e.ordinal);
            }
        }
        let mut abs: BTreeSet<usize> = [i].into();
        for (j, g) in fs.iter().enumerate() {
            if j != i && g.start < f.end && f.start < g.end {
                abs.insert(j);
                evs.extend(g.events.iter().copied());
            }
        }
        blocks.push((evs, abs));
    }
    // Merge blocks that share events or findings.
    let mut merged: Vec<(BTreeSet<usize>, BTreeSet<usize>)> = Vec::new();
    for (e, a) in blocks {
        let mut e = e;
        let mut a = a;
        let mut k = 0;
        while k < merged.len() {
            if !merged[k].0.is_disjoint(&e) || !merged[k].1.is_disjoint(&a) {
                let (me, ma) = merged.remove(k);
                e.extend(me);
                a.extend(ma);
                k = 0;
            } else {
                k += 1;
            }
        }
        merged.push((e, a));
    }
    let mut gone: BTreeSet<usize> = BTreeSet::new();
    let mut add = Vec::new();
    for (evs, abs) in merged {
        // A block is more than its trigger: other cues or findings.
        let own: usize = abs.iter().map(|&j| fs[j].events.len()).sum();
        if evs.len() <= own && abs.len() < 2 {
            continue;
        }
        let ords: Vec<usize> = evs.into_iter().collect();
        let parts: Vec<&SubAdFinding> = abs.iter().map(|&j| &fs[j]).collect();
        let es: Vec<&SubEvent> = ords.iter().filter_map(|o| by.get(o).copied()).collect();
        let mut cues: Vec<usize> = es.iter().map(|e| e.n).filter(|&n| n > 0).collect();
        cues.sort_unstable();
        let qr = parts.iter().find_map(|p| p.qr.clone());
        let f = SubAdFinding {
            id: 0,
            key: String::new(),
            kind: "credit_block".into(),
            start: es.iter().map(|e| e.start).fold(f64::MAX, f64::min),
            end: es.iter().map(|e| e.end).fold(0.0, f64::max),
            text: masked_lines(by, &ords),
            after: after_trim(by, &ords),
            cues,
            matches: parts.iter().flat_map(|p| p.matches.clone()).collect(),
            category: parts
                .iter()
                .find(|p| p.category == "donation_request")
                .or(parts.first())
                .map_or("donation_request".into(), |p| p.category.clone()),
            confidence: "high".into(),
            by: "patterns".into(),
            reason: format!(
                "a studio credit block with {}: removed whole ({} cues{})",
                {
                    let mut w: Vec<&str> = Vec::new();
                    if qr.is_some() {
                        w.push("a QR code");
                    }
                    if parts.iter().any(|p| p.kind == "payment") {
                        w.push("payment details");
                    }
                    if parts
                        .iter()
                        .any(|p| p.matches.iter().any(|m| m.kind == "support_call"))
                    {
                        w.push("a call for support");
                    }
                    if parts.iter().any(|p| p.kind == "link") {
                        w.push("a link");
                    }
                    w.join(", ")
                },
                es.iter().filter(|e| e.drawing.is_none()).count(),
                qr.as_ref()
                    .map(|q| format!(", {} drawing events", q.events))
                    .unwrap_or_default()
            ),
            suggested: "delete".into(),
            options: vec!["delete".into(), "trim".into(), "keep".into()],
            review: false,
            credits: parts.iter().any(|p| p.credits),
            banner: false,
            qr,
            alt: None,
            events: ords,
        };
        // A QR code stays its own finding too: it is removed by default
        // whatever is decided on the block.
        gone.extend(abs.into_iter().filter(|&j| fs[j].kind != "qr"));
        add.push(f);
    }
    let mut k = 0;
    fs.retain(|_| {
        k += 1;
        !gone.contains(&(k - 1))
    });
    fs.extend(add);
    fs
}

/// Stable ids and keys, in time order.
fn finish(mut fs: Vec<SubAdFinding>) -> Vec<SubAdFinding> {
    fs.sort_by(|a, b| {
        a.start
            .total_cmp(&b.start)
            .then(a.events[0].cmp(&b.events[0]))
    });
    let mut used = BTreeSet::new();
    for f in &mut fs {
        let first = f.events.iter().min().copied().unwrap_or(0);
        let last = f.events.iter().max().copied().unwrap_or(0);
        f.key = format!("{}@{first}-{last}", f.kind);
        let mut id = first as u32 + 1;
        while !used.insert(id) {
            id += 1;
        }
        f.id = id;
        if f.start == f64::MAX {
            f.start = 0.0;
        }
    }
    fs
}

/// The removal the decisions (else the suggestions) of a track's
/// findings ask for.
pub fn removal_of(ev: &[SubEvent], sa: &project::SubAds) -> Removal {
    let mut r = Removal::default();
    for f in &sa.scan.findings {
        finding_removal(ev, f, sa.action(f), &mut r);
    }
    // A dropped event needs no trim.
    r.trim.retain(|o, _| !r.drop.contains(o));
    r
}

/// The QR findings of a scan the app removes by itself (no decision yet).
pub fn auto_removed(sa: &project::SubAds) -> impl Iterator<Item = &SubAdFinding> {
    sa.scan
        .findings
        .iter()
        .filter(|f| f.kind == "qr" && !sa.decisions.contains_key(&f.key))
}

/// Links, handles, addresses, payment details and QR-like drawings left in a text subtitle file (the rule check).
pub fn forbidden_left(text: &str, fmt: SubFormat) -> (usize, usize) {
    let (_, ev) = subs::parse_events(text, fmt);
    let links = ev
        .iter()
        .filter(|e| e.drawing.is_none())
        .map(|e| scan_text(&e.text).iter().filter(|m| m.forbidden()).count())
        .sum();
    let qr = draw::drawing_groups(&ev, MIN_GROUP)
        .into_iter()
        .filter(|g| g.looks_qr)
        .count();
    (links, qr)
}

fn file_hash(b: &[u8]) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// A subtitle track of the release and what kind it is.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubTrackKind {
    pub track: TrackId,
    pub codec: String,
    pub image: bool,
}

/// What a subtitle scan run did per track.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SubAdsReport {
    pub tracks: Vec<SubAdsTrackReport>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SubAdsTrackReport {
    pub track: TrackId,
    pub image: bool,
    pub cues: usize,
    pub findings: usize,
    pub by_kind: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classifier: Option<ClassifierRun>,
    /// Already scanned with this file (nothing recorded).
    #[serde(default)]
    pub unchanged: bool,
}

impl Session {
    /// Subtitle tracks of the output layout (kept, synced or linked).
    pub fn release_subtitle_tracks(&self) -> Vec<SubTrackKind> {
        let st = self.project.state();
        st.layout
            .iter()
            .filter(|t| t.kind == StreamKind::Subtitles)
            .filter_map(|t| {
                let (_, ps) = st.pool_stream(&t.track)?;
                let codec = ps.map(|p| p.codec.clone()).unwrap_or_default();
                Some(SubTrackKind {
                    track: t.track.clone(),
                    image: is_image_codec(&codec),
                    codec,
                })
            })
            .collect()
    }

    /// Events of a text subtitle track (source times) and its format.
    pub fn sub_events(
        &self,
        track: &str,
    ) -> Result<(SubFormat, ScriptInfo, Vec<SubEvent>, String)> {
        let p = self.subtitle_file(track)?;
        let b = std::fs::read(&p)?;
        let fmt =
            SubFormat::detect(&b, &p).ok_or_else(|| anyhow!("{track}: unknown subtitle format"))?;
        let text = String::from_utf8_lossy(&b);
        let (info, ev) = subs::parse_events(&text, fmt);
        Ok((fmt, info, ev, file_hash(&b)))
    }

    /// Scans one subtitle track (nothing is recorded).
    pub fn sub_ads_scan(&self, track: &str, llm: Option<&LlmSetup>) -> Result<SubAdsScan> {
        let kind = self
            .release_subtitle_tracks()
            .into_iter()
            .find(|t| t.track == track);
        if kind.as_ref().is_some_and(|k| k.image) {
            return Ok(SubAdsScan {
                hash: "image".into(),
                image: true,
                ..Default::default()
            });
        }
        let (_, info, ev, hash) = self.sub_events(track)?;
        let facts = cue_facts(&info, &ev);
        let (verdicts, run) = match llm {
            Some(setup) => {
                // Every text cue, dialogue too: the LLM reads the whole
                // track in order, so a promo with no keyword and the names
                // under a "thank our patrons" line are judged in context.
                // Requests hold `MAX_ITEMS` lines each.
                let items: Vec<::ads::llm::LlmItem> = facts
                    .iter()
                    .filter_map(|c| {
                        let e = ev.iter().find(|e| e.ordinal == c.ordinal)?;
                        // Card, IBAN and phone digits never leave the
                        // computer.
                        Some(::ads::llm::LlmItem {
                            id: c.ordinal as u32,
                            start: e.start,
                            end: e.end,
                            text: masked(&e.text).replace('\n', " "),
                        })
                    })
                    .collect();
                let (m, run) = self.llm_classify(setup, &items);
                (m, Some(run))
            }
            None => (HashMap::new(), None),
        };
        let by = run.as_ref().map(|r| r.by.clone());
        let found = findings(&ev, &facts, &verdicts, by.as_deref());
        Ok(SubAdsScan {
            hash,
            image: false,
            cues: ev.iter().filter(|e| e.n > 0).count(),
            findings: found,
            classifier: run,
        })
    }

    /// Scans the release's subtitle tracks (`only`: these) and records
    /// the scans as one history node. `stale_only` skips tracks already
    /// scanned with the same file.
    pub fn sub_ads_detect(
        &mut self,
        only: Option<&[TrackId]>,
        llm: Option<&LlmSetup>,
        stale_only: bool,
        actor: Actor,
    ) -> Result<SubAdsReport> {
        let mut rep = SubAdsReport::default();
        let mut ops = Vec::new();
        // The classifier this run would use: a scan by another one (or by
        // keywords only before the LLM was turned on, or one whose LLM step
        // fell back to keywords) is stale even for the same file.
        let want_by = llm.filter(|l| l.problem.is_none()).map(|l| l.endpoint.by());
        let same_classifier = |o: &project::SubAds| same_classifier(&o.scan, want_by.as_deref());
        for t in self.release_subtitle_tracks() {
            if only.is_some_and(|o| !o.contains(&t.track)) {
                continue;
            }
            let old = self.project.state().sub_ads.get(&t.track).cloned();
            if stale_only
                && let Some(o) = &old
                && (o.scan.image || same_classifier(o))
                && (o.scan.image
                    || self
                        .sub_events(&t.track)
                        .is_ok_and(|(_, _, _, h)| h == o.scan.hash))
            {
                rep.tracks.push(SubAdsTrackReport {
                    track: t.track.clone(),
                    image: o.scan.image,
                    cues: o.scan.cues,
                    findings: o.scan.findings.len(),
                    unchanged: true,
                    ..Default::default()
                });
                continue;
            }
            let scan = self.sub_ads_scan(&t.track, llm)?;
            let mut by_kind = BTreeMap::new();
            for f in &scan.findings {
                *by_kind.entry(f.kind.clone()).or_insert(0) += 1;
            }
            rep.tracks.push(SubAdsTrackReport {
                track: t.track.clone(),
                image: scan.image,
                cues: scan.cues,
                findings: scan.findings.len(),
                by_kind,
                classifier: scan.classifier.clone(),
                unchanged: false,
            });
            if old.as_ref().map(|o| &o.scan) != Some(&scan) {
                ops.push(Op::SetSubAds {
                    track: t.track.clone(),
                    scan,
                });
            }
        }
        if !ops.is_empty() {
            let n: usize = rep
                .tracks
                .iter()
                .filter(|t| !t.unchanged)
                .map(|t| t.findings)
                .sum();
            let label = format!(
                "Subtitle ad scan: {n} finding{}",
                if n == 1 { "" } else { "s" }
            );
            let op = if ops.len() == 1 {
                ops.pop().expect("one")
            } else {
                Op::Batch { ops }
            };
            self.apply_labeled(op, actor, &label)?;
        }
        self.sub_ads_auto_remove_qr()?;
        Ok(rep)
    }

    /// A QR code drawn in the subtitles is junk. Every undecided `qr`
    /// finding of the release's tracks is decided `delete` by `auto` in one
    /// history node (actor Auto), still shown on Review and revertible
    /// there.
    pub fn sub_ads_auto_remove_qr(&mut self) -> Result<()> {
        let st = self.project.state();
        let mut ops = Vec::new();
        let mut events = 0;
        let mut names = Vec::new();
        for t in self.release_subtitle_tracks() {
            let Some(sa) = st.sub_ads.get(&t.track) else {
                continue;
            };
            for f in auto_removed(sa) {
                events += f.events.len();
                ops.push(Op::DecideSubAd {
                    track: t.track.clone(),
                    key: f.key.clone(),
                    action: Some("delete".into()),
                    by: "auto".into(),
                    not_ad: false,
                });
                let name = crate::roles::track_name(st, &t.track);
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        if ops.is_empty() {
            return Ok(());
        }
        let label = format!(
            "{} removed ({events} drawing events) — {}",
            if ops.len() == 1 {
                "QR code".to_string()
            } else {
                format!("{} QR codes", ops.len())
            },
            names.join(", ")
        );
        let op = if ops.len() == 1 {
            ops.pop().expect("one")
        } else {
            Op::Batch { ops }
        };
        self.apply_labeled(op, Actor::Auto, &label)?;
        Ok(())
    }

    /// The removal a track's ad decisions ask for (empty when not scanned
    /// or scanned with another file).
    pub fn sub_ads_removal(&self, track: &str) -> Result<Removal> {
        let st = self.project.state();
        let Some(sa) = st.sub_ads.get(track) else {
            return Ok(Removal::default());
        };
        if sa.scan.image || sa.scan.findings.is_empty() {
            return Ok(Removal::default());
        }
        let (_, _, ev, hash) = self.sub_events(track)?;
        if hash != sa.scan.hash {
            return Ok(Removal::default());
        }
        Ok(removal_of(&ev, sa))
    }

    /// Links, payment details and QR codes left in a text track after its
    /// removal (the rule check).
    pub fn sub_ads_left(&self, track: &str) -> Result<(usize, usize)> {
        let p = self.subtitle_file(track)?;
        let b = std::fs::read(&p)?;
        let fmt =
            SubFormat::detect(&b, &p).ok_or_else(|| anyhow!("{track}: unknown subtitle format"))?;
        let text = String::from_utf8_lossy(&b);
        // What is written: the removal and the texts edited by hand.
        let r = self.sub_rewrite(track)?;
        let (clean, _) = subs::apply_removal(&text, fmt, &r);
        Ok(forbidden_left(&clean, fmt))
    }

    /// The rule check of the release's subtitles: per text track an error
    /// for every link, payment detail or QR code left after the removal;
    /// per image track a warning to check it by eye.
    pub fn sub_ads_rule_check(&self) -> Vec<mux::Finding> {
        let st = self.project.state();
        let mut v = Vec::new();
        for t in self.release_subtitle_tracks() {
            let name = crate::roles::track_name(st, &t.track);
            if t.image {
                v.push(mux::Finding {
                    severity: mux::Severity::Warn,
                    rule: "pages/4 §3.3".into(),
                    track: None,
                    message: format!(
                        "{name}: image subtitles — ads (promo text, links, QR codes) can't be detected in them; check them by eye."
                    ),
                });
                continue;
            }
            match self.sub_ads_left(&t.track) {
                Ok((0, 0)) => {}
                Ok((links, qr)) => {
                    let mut w = Vec::new();
                    if links > 0 {
                        w.push(format!(
                            "{links} {} or payment {}",
                            if links == 1 { "link" } else { "links" },
                            if links == 1 { "detail" } else { "details" }
                        ));
                    }
                    if qr > 0 {
                        w.push(format!(
                            "{qr} QR {}",
                            if qr == 1 { "code" } else { "codes" }
                        ));
                    }
                    v.push(mux::Finding {
                        severity: mux::Severity::Error,
                        rule: "pages/4 §3.3".into(),
                        track: None,
                        message: format!(
                            "{name}: {} left — no links, payment details or QR codes in subtitles (Review)",
                            w.join(" and ")
                        ),
                    });
                }
                Err(e) => {
                    tracing::warn!(target: "project", "subtitle ad check of {}: {e:#}", t.track)
                }
            }
        }
        v
    }

    /// Open subtitle ad findings per release track (name, count).
    pub fn sub_ads_open(&self) -> Vec<(String, usize)> {
        let st = self.project.state();
        self.release_subtitle_tracks()
            .into_iter()
            .filter_map(|t| {
                let sa = st.sub_ads.get(&t.track)?;
                let n = sa
                    .scan
                    .findings
                    .iter()
                    .filter(|f| !sa.decisions.contains_key(&f.key))
                    .count();
                (n > 0).then(|| (crate::roles::track_name(st, &t.track), n))
            })
            .collect()
    }

    /// Source spans of the events a track's removal drops whole.
    pub fn sub_ads_dropped_spans(&self, track: &str) -> Vec<(f64, f64)> {
        let Ok(r) = self.sub_ads_removal(track) else {
            return vec![];
        };
        if r.drop.is_empty() {
            return vec![];
        }
        self.sub_events(track)
            .map(|(_, _, ev, _)| {
                ev.iter()
                    .filter(|e| r.drop.contains(&e.ordinal) && e.n > 0)
                    .map(|e| (e.start, e.end))
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// Whether a stored scan was made by the classifier a scan would use now
/// (`want`: the LLM's `by`, None for keywords only); a scan whose LLM step
/// fell back to keywords counts as keywords only.
fn same_classifier(scan: &project::SubAdsScan, want: Option<&str>) -> bool {
    // A run with an older prompt (before every line was sent) is stale.
    let had = scan
        .classifier
        .as_ref()
        .filter(|c| c.status != "fallback" && c.prompt_version == ::ads::llm::PROMPT_VERSION)
        .map(|c| c.by.as_str());
    had == want
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_scan_by_another_classifier_is_stale() {
        let run = |by: &str, status: &str| project::ClassifierRun {
            by: by.into(),
            status: status.into(),
            prompt_version: ::ads::llm::PROMPT_VERSION,
            ..Default::default()
        };
        let mut scan = project::SubAdsScan::default();
        // Keywords only, then the LLM turned on: scan again.
        assert!(super::same_classifier(&scan, None));
        assert!(!super::same_classifier(
            &scan,
            Some("llm:openai/gpt-6-luna")
        ));
        scan.classifier = Some(run("llm:openai/gpt-6-luna", "ok"));
        assert!(super::same_classifier(&scan, Some("llm:openai/gpt-6-luna")));
        assert!(!super::same_classifier(
            &scan,
            Some("llm:gemini/gemini-2.5-flash")
        ));
        assert!(!super::same_classifier(&scan, None));
        // A run with an older prompt is stale.
        scan.classifier = Some(project::ClassifierRun {
            prompt_version: 1,
            ..run("llm:openai/gpt-6-luna", "ok")
        });
        assert!(!super::same_classifier(
            &scan,
            Some("llm:openai/gpt-6-luna")
        ));
        // An LLM step that fell back to keywords is tried again.
        scan.classifier = Some(run("llm:openai/gpt-6-luna", "fallback"));
        assert!(!super::same_classifier(
            &scan,
            Some("llm:openai/gpt-6-luna")
        ));
    }

    use super::*;

    fn scan(text: &str, fmt: SubFormat) -> (Vec<SubEvent>, Vec<SubAdFinding>) {
        let (info, ev) = subs::parse_events(text, fmt);
        let facts = cue_facts(&info, &ev);
        let f = findings(&ev, &facts, &HashMap::new(), None);
        (ev, f)
    }

    const HEAD: &str = "[Script Info]\nPlayResX: 1920\nPlayResY: 1080\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, Alignment\nStyle: Default,Arial,20,&H00FFFFFF,2\nStyle: Sign,Arial,20,&H00FFFFFF,8\nStyle: Credits,Arial,20,&H00FFFFFF,2\nStyle: ED,Arial,20,&H00FFFFFF,2\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n";

    fn ass(lines: &[(&str, &str, &str, &str)]) -> String {
        let mut s = HEAD.to_string();
        for (a, b, st, t) in lines {
            s.push_str(&format!("Dialogue: 0,{a},{b},{st},,0,0,0,,{t}\n"));
        }
        s
    }

    fn dialogue(n: usize) -> Vec<(String, String, String, String)> {
        (0..n)
            .map(|i| {
                let t = 60 + i * 5;
                (
                    format!("0:{:02}:{:02}.00", t / 60, t % 60),
                    format!("0:{:02}:{:02}.00", t / 60, t % 60 + 2),
                    "Default".into(),
                    format!("Звичайна репліка номер {i}, нічого особливого"),
                )
            })
            .collect()
    }

    fn with_dialogue(extra: &[(&str, &str, &str, &str)]) -> String {
        let d = dialogue(30);
        let mut v: Vec<(&str, &str, &str, &str)> = d
            .iter()
            .map(|x| (x.0.as_str(), x.1.as_str(), x.2.as_str(), x.3.as_str()))
            .collect();
        v.extend_from_slice(extra);
        // Something at 0:30:00 so the end credits window is later.
        v.push(("0:30:00.00", "0:30:02.00", "Default", "Кінець."));
        ass(&v)
    }

    #[test]
    fn a_sure_llm_verdict_needs_no_review() {
        let text = with_dialogue(&[
            (
                "0:05:00.00",
                "0:05:03.00",
                "Default",
                "Підписуйтесь на наш телеграм, кричить диктор у фільмі",
            ),
            (
                "0:29:50.00",
                "0:29:55.00",
                "Credits",
                "Ivan Example, Olha Sample, NickName7",
            ),
            (
                "0:29:56.00",
                "0:29:58.00",
                "Default",
                "Підписуйтесь на телеграм-канал героя",
            ),
        ]);
        let (info, ev) = subs::parse_events(&text, SubFormat::Ass);
        let facts = cue_facts(&info, &ev);
        let ord = |t: &str| ev.iter().find(|e| e.text.contains(t)).unwrap().ordinal as u32;
        let v = |id: u32, cat: Category, conf: Confidence| ::ads::llm::LlmVerdict {
            id,
            category: cat,
            confidence: conf,
            reason: "r".into(),
            noise: false,
        };
        let (a, names, b) = (ord("диктор"), ord("Ivan Example"), ord("героя"));
        let llm: HashMap<u32, ::ads::llm::LlmVerdict> = [
            (a, v(a, Category::None, Confidence::High)),
            (names, v(names, Category::DonationRequest, Confidence::High)),
            (b, v(b, Category::None, Confidence::Medium)),
        ]
        .into_iter()
        .collect();
        let f = findings(&ev, &facts, &llm, Some("llm:openai/x"));
        let of = |t: &str| f.iter().find(|x| x.text.contains(t));
        // Keywords say "Telegram promo", the LLM is sure it's dialogue: no
        // finding at all.
        assert!(of("диктор").is_none(), "{f:#?}");
        // A sure donation verdict on a name list: a delete suggestion, no
        // review item.
        let n = of("Ivan Example").expect("names flagged");
        assert_eq!(n.suggested, "delete");
        assert!(!n.review);
        // Not sure: the disagreement still goes to review.
        assert!(of("героя").is_some_and(|x| x.review), "{f:#?}");
    }

    #[test]
    fn text_promos_links_and_payment_details() {
        let text = with_dialogue(&[
            (
                "0:00:41.20",
                "0:00:45.20",
                "Default",
                "Підписуйтесь на наш канал: t.me/example_studio — нові серії щотижня!",
            ),
            (
                "0:12:03.00",
                "0:12:11.00",
                "Sign",
                "Дивіться всі серії українською на example.com",
            ),
            (
                "0:29:30.10",
                "0:29:34.00",
                "Credits",
                "Переклад: StudioA · Підтримати команду: 4000 1234 5678 9017",
            ),
            (
                "0:29:40.00",
                "0:29:44.00",
                "Credits",
                "Переклад та озвучення: StudioA",
            ),
            (
                "0:05:00.00",
                "0:05:02.00",
                "Default",
                "Мені потрібен переклад цього листа",
            ),
        ]);
        let (ev, f) = scan(&text, SubFormat::Ass);
        let kinds: Vec<(&str, &str)> = f
            .iter()
            .map(|x| (x.kind.as_str(), x.suggested.as_str()))
            .collect();
        assert_eq!(
            kinds,
            [
                ("link", "delete"),
                ("banner", "delete"),
                ("payment", "trim")
            ],
            "{f:#?}"
        );
        // The Telegram cue: a whole promo, delete; the link is the match.
        assert_eq!(f[0].matches[0].label, "link · Telegram");
        assert_eq!(f[0].category, "telegram_promo");
        assert_eq!(f[0].options, ["delete", "trim", "keep"]);
        // The banner (top style, 8 s, a site).
        assert!(f[1].banner);
        // The card in the end credits: trimmed, masked everywhere.
        assert!(f[2].credits);
        assert_eq!(f[2].after.as_deref(), Some("Переклад: StudioA"));
        assert!(f[2].text.contains("•••• •••• •••• 9017"));
        assert!(!f[2].text.contains("1234"));
        assert!(!serde_json::to_string(&f).unwrap().contains("1234"));
        // Plain credits at the end and "переклад" in dialogue: nothing.
        // Removal: delete #1 and #2, trim the card out of the credits.
        let sa = project::SubAds {
            scan: SubAdsScan {
                findings: f.clone(),
                ..Default::default()
            },
            ..Default::default()
        };
        let r = removal_of(&ev, &sa);
        assert_eq!(r.drop.len(), 2);
        assert_eq!(r.trim.len(), 1);
        let (clean, n) = subs::apply_removal(&text, SubFormat::Ass, &r);
        assert_eq!(n, 2);
        assert_eq!(forbidden_left(&clean, SubFormat::Ass), (0, 0));
        assert_eq!(forbidden_left(&text, SubFormat::Ass), (3, 0));
        assert!(clean.contains(",Credits,,0,0,0,,Переклад: StudioA\n"));
        // Keeping the card is an error left for the rule check.
        let mut sa2 = sa.clone();
        sa2.decisions.insert(
            f[2].key.clone(),
            project::SubAdDecision {
                action: "keep".into(),
                by: "user".into(),
                not_ad: false,
            },
        );
        let (clean, _) = subs::apply_removal(&text, SubFormat::Ass, &removal_of(&ev, &sa2));
        assert_eq!(forbidden_left(&clean, SubFormat::Ass), (1, 0));
        // Keys are stable over a second scan.
        let (_, again) = scan(&text, SubFormat::Ass);
        assert_eq!(
            again.iter().map(|x| &x.key).collect::<Vec<_>>(),
            f.iter().map(|x| &x.key).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_qr_code_is_removed_and_its_credit_block_is_one_finding() {
        // The opening: a call for support in dialogue style, the site and
        // the credits in their own style, and a QR code of ~200 drawing
        // events, all at 0:00–0:10; ED lyrics at the same time stay.
        let mut text = with_dialogue(&[
            (
                "0:00:00.00",
                "0:00:10.00",
                "Default",
                "Підтримайте нас на Скарбничці",
            ),
            (
                "0:00:00.00",
                "0:00:10.00",
                "Credits",
                "Переходьте на наш сайт: example.org",
            ),
            (
                "0:00:00.00",
                "0:00:10.00",
                "Credits",
                "Переклад: StudioB · Озвучення: StudioB",
            ),
            ("0:00:01.00", "0:00:09.00", "ED", "Пісня про весну"),
        ]);
        text.push_str(&subs_qr_events("0:00:00.00", "0:00:10.00"));
        let (ev, f) = scan(&text, SubFormat::Ass);
        assert_eq!(f.len(), 2, "{f:#?}");
        let b = &f[0];
        assert_eq!(b.kind, "credit_block");
        assert_eq!(b.suggested, "delete");
        let qr = b.qr.as_ref().unwrap();
        // Flagged by its shape, never decoded.
        assert_eq!(qr.payload, None);
        assert!(!qr.modules.is_empty() && qr.modules.len() <= 64);
        assert!(qr.events > 150);
        // Text cues: support, site, credits (not the lyrics); the drawing
        // events are in the block too.
        assert_eq!(b.events.len(), 3 + qr.events);
        assert!(b.text.contains("example.org"));
        assert!(!b.text.contains("Пісня"));
        // The QR code stays its own finding, removed by the scan itself.
        let q = &f[1];
        assert_eq!(q.kind, "qr");
        assert_eq!(q.suggested, "delete");
        assert_eq!(q.events.len(), qr.events);
        assert_eq!(q.qr.as_ref().unwrap().payload, None);
        let mut sa = project::SubAds {
            scan: SubAdsScan {
                findings: f.clone(),
                ..Default::default()
            },
            ..Default::default()
        };
        let auto: Vec<&str> = auto_removed(&sa).map(|x| x.key.as_str()).collect();
        assert_eq!(auto, [q.key.as_str()]);
        sa.decisions.insert(
            q.key.clone(),
            project::SubAdDecision {
                action: "delete".into(),
                by: "auto".into(),
                not_ad: false,
            },
        );
        assert_eq!(sa.state(q), "confirmed");
        assert_eq!(auto_removed(&sa).count(), 0);
        // Deleting the block removes every event of it in one decision.
        let r = removal_of(&ev, &sa);
        assert_eq!(r.drop.len(), b.events.len());
        let (clean, _) = subs::apply_removal(&text, SubFormat::Ass, &r);
        assert_eq!(forbidden_left(&clean, SubFormat::Ass), (0, 0));
        assert!(clean.contains("Пісня про весну"));
        // Keeping the block still drops the QR code; the site is left for
        // the rule check.
        let mut keep = sa.clone();
        keep.decisions.insert(
            b.key.clone(),
            project::SubAdDecision {
                action: "keep".into(),
                by: "user".into(),
                not_ad: false,
            },
        );
        let (clean, _) = subs::apply_removal(&text, SubFormat::Ass, &removal_of(&ev, &keep));
        assert_eq!(forbidden_left(&clean, SubFormat::Ass), (1, 0));
        assert!(clean.contains("Скарбничці"));
        assert!(!clean.contains("\\p1"));
        // Trimming instead keeps the credits but drops the QR, the site
        // and the call for support.
        let mut sa2 = sa.clone();
        sa2.decisions.insert(
            b.key.clone(),
            project::SubAdDecision {
                action: "trim".into(),
                by: "user".into(),
                not_ad: false,
            },
        );
        let (clean, _) = subs::apply_removal(&text, SubFormat::Ass, &removal_of(&ev, &sa2));
        assert_eq!(forbidden_left(&clean, SubFormat::Ass), (0, 0));
        assert!(clean.contains("Переклад: StudioB"));
        assert!(!clean.contains("Скарбничці"));
        // Reverting the QR code (Keep) with the block kept leaves it for
        // the rule check.
        keep.decisions.insert(
            q.key.clone(),
            project::SubAdDecision {
                action: "keep".into(),
                by: "user".into(),
                not_ad: false,
            },
        );
        let (clean, _) = subs::apply_removal(&text, SubFormat::Ass, &removal_of(&ev, &keep));
        assert_eq!(forbidden_left(&clean, SubFormat::Ass), (1, 1));
    }

    #[test]
    fn srt_military_and_image_tracks() {
        let srt = "1\n00:00:01,000 --> 00:00:03,000\nПривіт\n\n2\n00:10:00,000 --> 00:10:04,000\nЗбір на дрони для ЗСУ, задонатьте на банку\n\n3\n00:20:00,000 --> 00:20:02,000\nПока\n";
        let (_, f) = scan(srt, SubFormat::Srt);
        assert_eq!(f.len(), 1, "{f:#?}");
        assert!(f[0].category == "military_donation" || f[0].category == "donation_request");
        assert!(is_image_codec("hdmv_pgs_subtitle"));
        assert!(is_image_codec("S_VOBSUB"));
        assert!(!is_image_codec("ass"));
    }

    fn subs_qr_events(a: &str, b: &str) -> String {
        // The same QR matrix as `subs` draws in its own tests.
        let qr = subs_test_qr();
        let m = 8i64;
        let n = qr.len() as i64;
        let sq = |x: i64, y: i64, s: i64| {
            format!(
                "m {x} {y} l {} {y} {} {} {x} {}",
                x + s,
                x + s,
                y + s,
                y + s
            )
        };
        let ev = |layer: u8, colour: &str, d: String| {
            format!(
                "Dialogue: {layer},{a},{b},Logo,,0,0,0,,{{\\an7\\pos(1500,700)\\1c&H{colour}&\\p1}}{d}{{\\p0}}\n"
            )
        };
        let mut s = ev(0, "FFFFFF", sq(-2 * m, -2 * m, (n + 4) * m));
        for (r, row) in qr.iter().enumerate() {
            for (c, ch) in row.chars().enumerate() {
                if ch == '#' {
                    s.push_str(&ev(1, "000000", sq(c as i64 * m, r as i64 * m, m)));
                }
            }
        }
        s
    }

    pub(crate) fn subs_test_qr() -> [&'static str; 25] {
        [
            "#######...##..##..#######",
            "#.....#..#.##..##.#.....#",
            "#.###.#.#..#..##..#.###.#",
            "#.###.#...#...#...#.###.#",
            "#.###.#...###.##..#.###.#",
            "#.....#....#.#.#..#.....#",
            "#######.#.#.#.#.#.#######",
            "........##...##.#........",
            "###.######...#.####...#..",
            "###.#..###..#...###.....#",
            "####..#####..#...###..###",
            "###.#...####.#..#..#...#.",
            "#####.#.#.#.##.#####.#.##",
            "..#.#..###..#...###..#..#",
            "#.#.#####.#.###..#.#..###",
            ".#...#...##..######.#..#.",
            "#..#.##.##############...",
            "........#...#..##...##.##",
            "#######.###..#.##.#.##.##",
            "#.....#.#...##..#...##.#.",
            "#.###.#.##.###..######..#",
            "#.###.#...#..####..######",
            "#.###.#.##.....#....#...#",
            "#.....#.#..#.####...##.#.",
            "#######.#.#.##..#.##...##",
        ]
    }
}
