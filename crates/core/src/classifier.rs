//! The in-app LLM ad classifier's settings, key and status: the app setting
//! (`AppSettings.ad_classifier`, no key) plus the key from the secret store
//! make one [`LlmSetup`] per run.
//!
//! Only the user changes the settings or the key (the GUI's `app_*` calls);
//! MCP gets [`Api::ad_classifier_status`], which never holds the key.

use applog::AdClassifierSettings;
use serde_json::{Value, json};
use tools::llm::{Endpoint, JsonMode};
use tools::secrets::{self, AD_CLASSIFIER};

use crate::ads::LlmSetup;
use crate::api::{Api, ApiError, ApiResult, Caller};
use project::Actor;

/// A made-up line for "Test connection" (no user data).
pub const TEST_LINE: &str = "Підписуйтесь на наш телеграм-канал, посилання в описі.";

fn key() -> Option<String> {
    secrets::store()
        .get(AD_CLASSIFIER)
        .ok()
        .flatten()
        .filter(|k| !k.trim().is_empty())
}

/// The endpoint `s` describes, with `key` (none: the saved one). `None`
/// when the classifier is off.
pub fn setup_with(s: &AdClassifierSettings, key_override: Option<&str>) -> Option<LlmSetup> {
    let key = key_override.map(str::to_string).or_else(key);
    let (provider, base_url, model, json, needs_key) = match s.mode.as_str() {
        "preset" => {
            let p = tools::llm::preset(&s.preset)?;
            (
                p.id.to_string(),
                p.base_url.to_string(),
                if s.model.trim().is_empty() {
                    p.default_model.to_string()
                } else {
                    s.model.trim().to_string()
                },
                p.json,
                p.needs_key,
            )
        }
        "custom" => (
            "custom".to_string(),
            s.base_url.trim().to_string(),
            s.model.trim().to_string(),
            JsonMode::Object,
            false,
        ),
        _ => return None,
    };
    let problem = if needs_key && key.is_none() {
        Some("no API key is saved for this provider (Settings → Defaults → Ad classifier)".into())
    } else if model.is_empty() {
        Some("no model name is set (Settings → Defaults → Ad classifier)".into())
    } else {
        check_url(&base_url).err()
    };
    Some(LlmSetup {
        endpoint: Endpoint {
            provider,
            base_url,
            model,
            key,
            json,
        },
        problem,
    })
}

/// The app setting's endpoint (`None` when off).
pub fn setup() -> Option<LlmSetup> {
    setup_with(&applog::AppSettings::load().ad_classifier, None)
}

/// A custom address: https, or http on this computer only (the key and the
/// text would otherwise cross the network unencrypted).
fn check_url(u: &str) -> Result<(), String> {
    if u.starts_with("https://") || (u.starts_with("http://") && tools::llm::is_local(u)) {
        Ok(())
    } else {
        Err("the address must start with https:// (http:// only for localhost)".into())
    }
}

fn validate(s: &AdClassifierSettings) -> ApiResult<()> {
    match s.mode.as_str() {
        "off" => Ok(()),
        "preset" => tools::llm::preset(&s.preset)
            .map(|_| ())
            .ok_or_else(|| ApiError::Invalid(format!("unknown provider preset '{}'", s.preset))),
        "custom" => check_url(s.base_url.trim()).map_err(ApiError::Invalid),
        m => Err(ApiError::Invalid(format!(
            "ad classifier mode '{m}': off, preset or custom"
        ))),
    }
}

fn user_only(c: &Caller) -> ApiResult<()> {
    if c.actor != Actor::User {
        return Err(ApiError::Approval(
            "the ad classifier's settings and key are changed only by the user (Settings → Defaults → Ad classifier)".into(),
        ));
    }
    Ok(())
}

impl Api {
    /// The classifier's mode, provider, model, address (no query
    /// string), whether a key is set and where, whether text leaves this
    /// computer, the prompt version. Never the key.
    pub fn ad_classifier_status(&self) -> ApiResult<Value> {
        let s = applog::AppSettings::load().ad_classifier;
        let store = secrets::store();
        let key_set = key().is_some();
        let su = setup_with(&s, None);
        let preset = tools::llm::preset(&s.preset);
        let (base, model, local, label, terms) = match &su {
            Some(x) => (
                Some(tools::llm::display_url(&x.endpoint.base_url)),
                Some(x.endpoint.model.clone()),
                x.endpoint.local(),
                if s.mode == "custom" {
                    "Custom".to_string()
                } else {
                    preset.map_or("", |p| p.label).to_string()
                },
                if s.mode == "preset" {
                    preset.map(|p| p.terms_url).filter(|u| !u.is_empty())
                } else {
                    None
                },
            ),
            None => (None, None, true, String::new(), None),
        };
        Ok(json!({
            "mode": s.mode,
            "enabled": su.is_some(),
            "provider": if s.mode == "custom" { "custom" } else { s.preset.as_str() },
            "provider_label": label,
            "base_url": base,
            "model": model,
            "by": su.as_ref().map(|x| x.endpoint.by()),
            "key_set": key_set,
            "key_store": store.place(AD_CLASSIFIER),
            "needs_key": s.mode == "preset" && preset.is_some_and(|p| p.needs_key),
            "local": local,
            "sends_text_off_this_computer": su.is_some() && !local,
            "terms_url": terms,
            "problem": su.as_ref().and_then(|x| x.problem.clone()),
            "prompt_version": ads::llm::PROMPT_VERSION,
            "presets": tools::llm::PRESETS,
        }))
    }

    /// Saves the classifier's mode, preset, address and model (the user
    /// only; never the key).
    pub fn ad_classifier_set(&self, c: &Caller, s: &AdClassifierSettings) -> ApiResult<Value> {
        user_only(c)?;
        validate(s)?;
        let mut st = applog::AppSettings::load();
        st.ad_classifier = AdClassifierSettings {
            mode: s.mode.clone(),
            preset: s.preset.clone(),
            base_url: s.base_url.trim().to_string(),
            model: s.model.trim().to_string(),
        };
        st.save().map_err(|e| ApiError::Failed(e.to_string()))?;
        tracing::info!(
            target: "app",
            "ad classifier set: {} {}",
            st.ad_classifier.mode,
            if st.ad_classifier.mode == "custom" {
                tools::llm::host(&st.ad_classifier.base_url).to_string()
            } else {
                st.ad_classifier.preset.clone()
            }
        );
        self.ad_classifier_status()
    }

    /// Saves (or, with `None` or an empty key, removes) the API key in the
    /// secret store (the user only).
    pub fn ad_classifier_key_set(&self, c: &Caller, key: Option<&str>) -> ApiResult<Value> {
        user_only(c)?;
        let store = secrets::store();
        match key.map(str::trim).filter(|k| !k.is_empty()) {
            Some(k) => {
                if k.chars().any(char::is_control) || k.len() > 4096 {
                    return Err(ApiError::Invalid(
                        "that does not look like an API key".into(),
                    ));
                }
                store
                    .set(AD_CLASSIFIER, k)
                    .map_err(|e| ApiError::Failed(e.to_string()))?;
                tracing::info!(target: "app", "ad classifier key saved ({})", store.place(AD_CLASSIFIER));
            }
            None => {
                store
                    .delete(AD_CLASSIFIER)
                    .map_err(|e| ApiError::Failed(e.to_string()))?;
                tracing::info!(target: "app", "ad classifier key removed");
            }
        }
        self.ad_classifier_status()
    }

    /// "Test connection": one request with a made-up line through `s`
    /// (unsaved settings allowed) and the saved key, or `key` when given
    /// (not saved). The user only (it may spend tokens).
    pub fn ad_classifier_test(
        &self,
        c: &Caller,
        s: &AdClassifierSettings,
        key: Option<&str>,
    ) -> ApiResult<Value> {
        user_only(c)?;
        validate(s)?;
        let Some(su) = setup_with(s, key.filter(|k| !k.trim().is_empty())) else {
            return Ok(json!({ "ok": false, "error": "the classifier is off" }));
        };
        if let Some(p) = &su.problem {
            return Ok(json!({ "ok": false, "error": p, "by": su.endpoint.by() }));
        }
        let items = [ads::llm::LlmItem {
            id: 1,
            start: 1.0,
            end: 4.0,
            text: TEST_LINE.into(),
        }];
        let r = tools::llm::chat(
            &su.endpoint,
            &ads::llm::system_prompt(),
            &ads::llm::user_message(&items),
            Some(&ads::llm::reply_schema()),
        );
        Ok(match r {
            Ok(reply) => match ads::llm::parse_reply(&reply.content, &[1]) {
                Ok(p) if p.verdicts.contains_key(&1) => {
                    let v = &p.verdicts[&1];
                    json!({
                        "ok": true, "by": su.endpoint.by(), "model": reply.model,
                        "secs": reply.secs, "category": v.category.name(),
                        "confidence": v.confidence, "prompt_version": ads::llm::PROMPT_VERSION,
                        "prompt_tokens": reply.prompt_tokens, "completion_tokens": reply.completion_tokens,
                    })
                }
                Ok(_) => json!({ "ok": false, "by": su.endpoint.by(), "secs": reply.secs,
                    "error": "connected, but the reply had no verdict for the test line" }),
                Err(e) => json!({ "ok": false, "by": su.endpoint.by(), "secs": reply.secs,
                    "error": format!("connected, but {e}") }),
            },
            Err(e) => json!({ "ok": false, "by": su.endpoint.by(),
                "error": tools::llm::redact(&e.to_string(), su.endpoint.key.as_deref()) }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_from_settings() {
        let off = AdClassifierSettings::default();
        assert!(setup_with(&off, None).is_none());
        let s = AdClassifierSettings {
            mode: "preset".into(),
            preset: "ollama".into(),
            ..Default::default()
        };
        let su = setup_with(&s, None).unwrap();
        assert_eq!(su.endpoint.by(), "llm:ollama/qwen2.5:7b");
        assert!(su.problem.is_none());
        let s = AdClassifierSettings {
            mode: "preset".into(),
            preset: "openai".into(),
            ..Default::default()
        };
        let su = setup_with(&s, Some("k-123")).unwrap();
        assert_eq!(su.endpoint.by(), "llm:openai/gpt-4o-mini");
        assert!(su.problem.is_none());
        let s = AdClassifierSettings {
            mode: "custom".into(),
            base_url: "http://192.168.1.5:8080/v1".into(),
            model: "m".into(),
            ..Default::default()
        };
        assert!(setup_with(&s, None).unwrap().problem.is_some());
        assert!(validate(&s).is_err());
        assert!(
            validate(&AdClassifierSettings {
                mode: "sometimes".into(),
                ..Default::default()
            })
            .is_err()
        );
    }
}
