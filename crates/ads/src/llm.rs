//! The in-app LLM classifier's protocol: the system prompt (`ad.txt` plus
//! the app's input and output sections), the numbered item lines of the
//! candidate texts, and the validating parser of the reply.
//!
//! Only the transcript text of candidate spans and their times go into a
//! request; nothing here touches audio, files or keys. The HTTP call is
//! `tools::llm`; the orchestration (cache, fallback) is in the core.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{AdsError, Category, Classification, Confidence};

/// The `ad.txt` classifier prompt (also the MCP resource
/// `dubfit://prompts/ad`).
pub const AD_PROMPT: &str = include_str!("../assets/ad.txt");

/// Bumped whenever [`system_prompt`] or the reply schema changes (part of
/// the cache key).
pub const PROMPT_VERSION: u32 = 4;

/// The most items one request carries; more are split. A whole track
/// (every subtitle cue, or every transcript segment) fits one request of a
/// long-context model, so the model sees all its lines at once.
pub const MAX_ITEMS: usize = 5000;

const APP_SECTION: &str = r#"## Input

Each line below is one span of the episode, in time order: `[id] HH:MM:SS.s --> HH:MM:SS.s  text`. The lines are either a speech-recognition transcript of the dub (may contain recognition errors) or every cue of a subtitle track (exact text, `/` between its lines). Spans near the start and the end of the episode are where credits and sponsor reads usually sit; most lines are ordinary dialogue of the episode: judge each line in the context of its neighbours.

A list of people's names or nicknames shown with or right after a line that thanks supporters or asks for support (patrons, меценати, Patreon, buymeacoffee, донати) is part of that request: give those name lines the same category (donation_request). Names in the voice-over/translation credits are voiceover_credit.

## Output format

Return only one JSON object and no other text:

{"items":[{"id":1,"category":"telegram_promo","confidence":"high","reason":"one short sentence"}]}

- one item for every line that is NOT ordinary episode content (credits, promos, requests, donation lists, …); leave out every line that is episode content — a line you leave out counts as `none`; `{"items":[]}` when every line is episode content;
- `category`: one of voiceover_credit, sponsor_ad, website_visit, subscribe_request, telegram_promo, social_media_promo, donation_request, military_donation, channel_promo, other; or `recognition_noise` for a line that is not real Ukrainian speech — speech recognition writing the original-language voices under a voice-over (e.g. Japanese) or music and effects as nonsense, often English-looking words ("fertilizer", "Cut"); it is never an ad;
- `confidence`: high, medium or low; be inclusive on borderline cases: flag them with low rather than none;
- `reason`: one short sentence in English; do not quote the text back.
"#;

/// The system prompt: `ad.txt`'s detection guidance (up to its own output
/// section, which this replaces) and the app's input and output sections.
pub fn system_prompt() -> String {
    let guide = AD_PROMPT
        .split("## Output format")
        .next()
        .unwrap_or(AD_PROMPT)
        .trim_end();
    format!("{guide}\n\n{APP_SECTION}")
}

/// One candidate text sent to the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmItem {
    pub id: u32,
    /// Dub seconds.
    pub start: f64,
    pub end: f64,
    pub text: String,
}

fn hms(t: f64) -> String {
    let t = t.max(0.0);
    let h = (t / 3600.0).floor();
    let m = ((t - h * 3600.0) / 60.0).floor();
    let s = t - h * 3600.0 - m * 60.0;
    format!("{:02}:{:02}:{:04.1}", h as u32, m as u32, s)
}

/// The user message: one `[id] start --> end  text` line per item (text on
/// one line).
pub fn user_message(items: &[LlmItem]) -> String {
    let mut s = String::new();
    for it in items {
        let text = it.text.split_whitespace().collect::<Vec<_>>().join(" ");
        s.push_str(&format!(
            "[{}] {} --> {}  {}\n",
            it.id,
            hms(it.start),
            hms(it.end),
            text
        ));
    }
    s
}

/// The reply's JSON schema (for endpoints that take `json_schema`).
pub fn reply_schema() -> Value {
    let mut cats: Vec<&str> = Category::ALL.iter().map(|c| c.name()).collect();
    cats.push(NOISE);
    json!({
        "type": "object",
        "properties": {
            "items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "integer" },
                        "category": { "type": "string", "enum": cats },
                        "confidence": { "type": "string", "enum": ["high", "medium", "low"] },
                        "reason": { "type": "string" }
                    },
                    "required": ["id", "category", "confidence", "reason"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["items"],
        "additionalProperties": false
    })
}

/// The reply category for a line that isn't real Ukrainian speech: stored
/// as `none` with [`LlmVerdict::noise`].
pub const NOISE: &str = "recognition_noise";

/// One verdict of the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmVerdict {
    pub id: u32,
    pub category: Category,
    pub confidence: Confidence,
    pub reason: String,
    /// Speech-recognition noise (the category is `none`: never an ad).
    #[serde(default)]
    pub noise: bool,
}

impl LlmVerdict {
    /// As a classification by `by` (`llm:<provider>/<model>`).
    pub fn classification(&self, by: &str) -> Classification {
        Classification {
            category: self.category,
            confidence: self.confidence,
            matched: vec![],
            reason: self.reason.clone(),
            by: by.to_string(),
        }
    }
}

/// A checked reply.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ParsedReply {
    /// By item id; ids not asked for are dropped.
    pub verdicts: BTreeMap<u32, LlmVerdict>,
    /// Entries dropped: unknown id, category or confidence, or not an object.
    pub invalid: usize,
}

fn parse_confidence(s: &str) -> Option<Confidence> {
    match s.trim().to_ascii_lowercase().as_str() {
        "high" => Some(Confidence::High),
        "medium" => Some(Confidence::Medium),
        "low" => Some(Confidence::Low),
        _ => None,
    }
}

/// The first JSON value in `content` (code fences and text around it are
/// tolerated).
fn first_json(content: &str) -> Option<Value> {
    let start = content.find(['{', '['])?;
    let mut it = serde_json::Deserializer::from_str(&content[start..]).into_iter::<Value>();
    match it.next() {
        Some(Ok(v)) => Some(v),
        _ => {
            // A leading bracket that is not JSON (e.g. "[1]" in prose):
            // try the next one.
            let rest = &content[start + 1..];
            first_json(rest)
        }
    }
}

/// Parses and checks a reply for the ids in `asked`.
pub fn parse_reply(content: &str, asked: &[u32]) -> Result<ParsedReply, AdsError> {
    let v = first_json(content)
        .ok_or_else(|| AdsError::Invalid("the model's reply holds no JSON".into()))?;
    let arr = match v {
        Value::Array(a) => a,
        // `take` leaves the key in place, so the fallback scan sees the
        // remaining values in their original order.
        Value::Object(mut o) => match o.get_mut("items").map(Value::take) {
            Some(Value::Array(a)) => a,
            _ => o
                .into_values()
                .find_map(|x| match x {
                    Value::Array(a) => Some(a),
                    _ => None,
                })
                .ok_or_else(|| AdsError::Invalid("the model's reply has no item list".into()))?,
        },
        _ => return Err(AdsError::Invalid("the model's reply is not a list".into())),
    };
    let mut out = ParsedReply::default();
    for x in arr {
        let id = x.get("id").and_then(|i| {
            i.as_u64()
                .or_else(|| i.as_str().and_then(|s| s.trim().parse().ok()))
        });
        let raw = x.get("category").and_then(Value::as_str).unwrap_or("");
        let noise = raw.trim().eq_ignore_ascii_case(NOISE);
        let cat = if noise {
            Some(Category::None)
        } else {
            Category::parse(raw)
        };
        let conf = x
            .get("confidence")
            .and_then(Value::as_str)
            .and_then(parse_confidence);
        match (id, cat, conf) {
            (Some(id), Some(category), Some(confidence))
                if asked.contains(&(id as u32)) && !out.verdicts.contains_key(&(id as u32)) =>
            {
                let reason = x
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .chars()
                    .take(300)
                    .collect();
                out.verdicts.insert(
                    id as u32,
                    LlmVerdict {
                        id: id as u32,
                        category,
                        confidence,
                        reason,
                        noise,
                    },
                );
            }
            _ => out.invalid += 1,
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognition_noise_is_never_an_ad() {
        let r = parse_reply(
            r#"{"items":[{"id":1,"category":"recognition_noise","confidence":"high","reason":"Japanese voices"},
                         {"id":2,"category":"telegram_promo","confidence":"high","reason":"promo"}]}"#,
            &[1, 2],
        )
        .unwrap();
        assert_eq!(r.invalid, 0);
        assert_eq!(r.verdicts[&1].category, Category::None);
        assert!(r.verdicts[&1].noise);
        assert!(!r.verdicts[&2].noise);
        assert!(system_prompt().contains("recognition_noise"));
    }

    #[test]
    fn prompt_holds_only_the_candidate_text() {
        let sys = system_prompt();
        assert!(sys.contains("voiceover_credit"));
        // Only a neutral credit is one; a credit with a call to action takes
        // the call's category.
        assert!(sys.contains("Only a **neutral** credit is `voiceover_credit`"));
        assert!(sys.contains("підписуйтесь, підтримуйте"));
        assert!(sys.contains("\"items\""));
        // ad.txt's own output section (a bare array plus a summary) is
        // replaced.
        assert!(!sys.contains("After the JSON, add a brief plain-text summary"));
        assert!(!sys.contains("Transcription follows below"));
        let m = user_message(&[
            LlmItem {
                id: 1,
                start: 3.25,
                end: 7.0,
                text: "Підписуйтесь  на наш\nтелеграм".into(),
            },
            LlmItem {
                id: 2,
                start: 3725.5,
                end: 3730.0,
                text: "Це наш останній шанс".into(),
            },
        ]);
        assert_eq!(
            m,
            "[1] 00:00:03.2 --> 00:00:07.0  Підписуйтесь на наш телеграм\n\
             [2] 01:02:05.5 --> 01:02:10.0  Це наш останній шанс\n"
        );
        let sch = reply_schema();
        assert_eq!(
            sch["properties"]["items"]["items"]["properties"]["category"]["enum"]
                .as_array()
                .unwrap()
                .len(),
            12 // the 11 categories and recognition_noise
        );
    }

    #[test]
    fn parses_and_validates_replies() {
        let r = parse_reply(
            r#"{"items":[{"id":1,"category":"telegram_promo","confidence":"high","reason":"asks to join"},
                {"id":2,"category":"none","confidence":"Medium","reason":"dialogue"},
                {"id":9,"category":"none","confidence":"low","reason":"not asked"},
                {"id":3,"category":"spam","confidence":"low","reason":"bad"}]}"#,
            &[1, 2, 3],
        )
        .unwrap();
        assert_eq!(r.verdicts.len(), 2);
        assert_eq!(r.verdicts[&1].category, Category::TelegramPromo);
        assert_eq!(r.verdicts[&2].confidence, Confidence::Medium);
        assert_eq!(r.invalid, 2);
        // A fenced bare array with text around it, ids as strings.
        let r = parse_reply(
            "Here you go:\n```json\n[{\"id\":\"1\",\"category\":\"website_visit\",\"confidence\":\"low\"}]\n```\nDone.",
            &[1],
        )
        .unwrap();
        assert_eq!(r.verdicts[&1].category, Category::WebsiteVisit);
        assert_eq!(r.verdicts[&1].reason, "");
        // Another key name for the list.
        let r = parse_reply(
            r#"{"results":[{"id":1,"category":"none","confidence":"high","reason":""}]}"#,
            &[1],
        )
        .unwrap();
        assert_eq!(r.verdicts.len(), 1);
        assert!(parse_reply("I cannot help with that.", &[1]).is_err());
        assert!(parse_reply("{\"answer\": 3}", &[1]).is_err());
        let c = r.verdicts[&1].classification("llm:openai/gpt-4o-mini");
        assert_eq!(c.by, "llm:openai/gpt-4o-mini");
    }
}
