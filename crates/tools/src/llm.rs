//! OpenAI-compatible chat completions for the in-app ad classifier: the
//! provider presets and one POST to `<base>/chat/completions`.
//!
//! The key travels only in the `Authorization` header; [`Endpoint`]'s
//! `Debug` hides it and every error text is scrubbed by [`redact`].

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// How a provider is asked for JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JsonMode {
    /// `response_format: {"type": "json_object"}`.
    Object,
    /// `response_format: {"type": "json_schema", …}`.
    Schema,
    /// No `response_format` (a strict prompt and the validating parser).
    None,
}

/// A provider preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub base_url: &'static str,
    pub default_model: &'static str,
    pub needs_key: bool,
    /// Runs on this computer (nothing leaves the PC).
    pub local: bool,
    pub json: JsonMode,
    /// The provider's terms / data-retention page.
    pub terms_url: &'static str,
}

/// Every preset, in the order Settings lists them.
pub const PRESETS: &[Preset] = &[
    Preset {
        id: "openai",
        label: "OpenAI",
        base_url: "https://api.openai.com/v1",
        default_model: "gpt-4o-mini",
        needs_key: true,
        local: false,
        // Structured outputs: the reply must match the verdict schema.
        json: JsonMode::Schema,
        terms_url: "https://platform.openai.com/docs/guides/your-data",
    },
    Preset {
        id: "gemini",
        label: "Google Gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        default_model: "gemini-2.5-flash",
        needs_key: true,
        local: false,
        json: JsonMode::Object,
        terms_url: "https://ai.google.dev/gemini-api/terms",
    },
    Preset {
        id: "openrouter",
        label: "OpenRouter",
        base_url: "https://openrouter.ai/api/v1",
        default_model: "openai/gpt-4o-mini",
        needs_key: true,
        local: false,
        json: JsonMode::Object,
        terms_url: "https://openrouter.ai/privacy",
    },
    Preset {
        id: "anthropic",
        label: "Anthropic",
        base_url: "https://api.anthropic.com/v1",
        default_model: "claude-haiku-4-5",
        needs_key: true,
        local: false,
        json: JsonMode::None,
        terms_url: "https://www.anthropic.com/legal/privacy",
    },
    Preset {
        id: "ollama",
        label: "Ollama (local)",
        base_url: "http://localhost:11434/v1",
        default_model: "qwen2.5:7b",
        needs_key: false,
        local: true,
        json: JsonMode::Object,
        terms_url: "",
    },
    Preset {
        id: "lmstudio",
        label: "LM Studio (local)",
        base_url: "http://localhost:1234/v1",
        default_model: "qwen2.5-7b-instruct",
        needs_key: false,
        local: true,
        json: JsonMode::Schema,
        terms_url: "",
    },
];

pub fn preset(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

/// The host of `url` (no scheme, port, path or query).
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |x| x.1);
    let hp = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let hp = hp.rsplit_once('@').map_or(hp, |x| x.1);
    if hp.starts_with('[') {
        return hp.split(']').next().map_or(hp, |h| &h[1..]);
    }
    hp.split(':').next().unwrap_or(hp)
}

/// Whether `url` points at this computer.
pub fn is_local(url: &str) -> bool {
    matches!(host(url), "localhost" | "127.0.0.1" | "::1")
}

/// `url` without its query string, fragment or user info (for status
/// output).
pub fn display_url(url: &str) -> String {
    let u = url.split(['?', '#']).next().unwrap_or(url);
    let Some((scheme, rest)) = u.split_once("://") else {
        return u.to_string();
    };
    let (auth, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let auth = auth.rsplit_once('@').map_or(auth, |x| x.1);
    format!("{scheme}://{auth}{path}")
}

/// One configured endpoint.
#[derive(Clone)]
pub struct Endpoint {
    /// Preset id, or `custom`.
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub key: Option<String>,
    pub json: JsonMode,
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint")
            .field("provider", &self.provider)
            .field("base_url", &display_url(&self.base_url))
            .field("model", &self.model)
            .field("key", &self.key.as_ref().map(|_| "[set]"))
            .field("json", &self.json)
            .finish()
    }
}

impl Endpoint {
    /// `llm:<provider>/<model>` (no URL, no key).
    pub fn by(&self) -> String {
        format!("llm:{}/{}", self.provider, self.model)
    }

    pub fn local(&self) -> bool {
        is_local(&self.base_url)
    }

    /// 300 s for a model on this computer, else 120 s.
    pub fn timeout(&self) -> Duration {
        Duration::from_secs(if self.local() { 300 } else { 120 })
    }

    fn url(&self) -> String {
        format!("{}/chat/completions", self.base_url.trim_end_matches('/'))
    }
}

/// A reply.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ChatReply {
    pub content: String,
    /// The model the provider says answered.
    pub model: String,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub secs: f64,
}

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("no API key is saved for this provider")]
    NoKey,
    #[error("{0}")]
    Config(String),
    #[error("HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("no answer: {0}")]
    Transport(String),
    #[error("unreadable reply: {0}")]
    Reply(String),
}

/// `text` with `key` and key-like tokens (`sk-…`, `AIza…`, 16+ characters)
/// replaced by `[redacted]`.
pub fn redact(text: &str, key: Option<&str>) -> String {
    let mut s = text.to_string();
    if let Some(k) = key.filter(|k| k.len() >= 4) {
        s = s.replace(k, "[redacted]");
    }
    let mut out = String::with_capacity(s.len());
    let mut tok = String::new();
    let flush = |tok: &mut String, out: &mut String| {
        let keyish = (tok.starts_with("sk-") || tok.starts_with("sk_") || tok.starts_with("AIza"))
            && tok.len() >= 16;
        out.push_str(if keyish { "[redacted]" } else { tok });
        tok.clear();
    };
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '*' || c == '.' {
            tok.push(c);
        } else {
            flush(&mut tok, &mut out);
            out.push(c);
        }
    }
    flush(&mut tok, &mut out);
    out
}

/// A stable cache key over `parts` (SHA-256, hex).
pub fn cache_key(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p.as_bytes());
    }
    hex::encode(h.finalize())
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .user_agent(format!("DubFitter/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

fn body(
    model: &str,
    system: &str,
    user: &str,
    json: JsonMode,
    schema: Option<&Value>,
    temp: bool,
) -> Value {
    let mut b = json!({
        "model": model,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user },
        ],
    });
    if temp {
        b["temperature"] = json!(0);
    }
    match (json, schema) {
        (JsonMode::Object, _) | (JsonMode::Schema, None) => {
            b["response_format"] = json!({ "type": "json_object" });
        }
        (JsonMode::Schema, Some(s)) => {
            b["response_format"] = json!({
                "type": "json_schema",
                "json_schema": { "name": "ad_verdicts", "strict": true, "schema": s },
            });
        }
        (JsonMode::None, _) => {}
    }
    b
}

fn error_message(v: &Value, raw: &str) -> String {
    let m = v["error"]["message"]
        .as_str()
        .or_else(|| v["error"].as_str())
        .or_else(|| v["message"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| raw.chars().take(300).collect());
    m.chars().take(500).collect()
}

/// One chat completion: `system` + `user`, JSON requested per the
/// endpoint's mode (`schema` for [`JsonMode::Schema`]). An HTTP 400 that
/// names `response_format` or `temperature` is retried once without it.
pub fn chat(
    ep: &Endpoint,
    system: &str,
    user: &str,
    schema: Option<&Value>,
) -> Result<ChatReply, LlmError> {
    if ep.model.trim().is_empty() {
        return Err(LlmError::Config("no model name".into()));
    }
    if !(ep.base_url.starts_with("https://") || ep.base_url.starts_with("http://")) {
        return Err(LlmError::Config(
            "the address must start with https:// (or http:// for a local server)".into(),
        ));
    }
    let key = ep.key.as_deref().filter(|k| !k.trim().is_empty());
    let a = agent(ep.timeout());
    let t0 = Instant::now();
    let (mut json, mut temp) = (ep.json, true);
    let mut retried = false;
    loop {
        let b = body(&ep.model, system, user, json, schema, temp);
        tracing::info!(
            target: "llm",
            "chat completion: {} ({}), model {}, {} bytes",
            ep.provider,
            host(&ep.base_url),
            ep.model,
            b.to_string().len()
        );
        let mut req = a.post(ep.url()).header("Content-Type", "application/json");
        if let Some(k) = key {
            req = req.header("Authorization", format!("Bearer {k}"));
        }
        let mut resp = req
            .send(b.to_string())
            .map_err(|e| LlmError::Transport(redact(&e.to_string(), key)))?;
        let status = resp.status().as_u16();
        let raw = resp
            .body_mut()
            .with_config()
            .limit(16 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| LlmError::Transport(redact(&e.to_string(), key)))?;
        let v: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        if !(200..300).contains(&status) {
            let msg = redact(&error_message(&v, &raw), key);
            let lower = msg.to_ascii_lowercase();
            if status == 400 && !retried {
                if json != JsonMode::None
                    && (lower.contains("response_format")
                        || lower.contains("json_object")
                        || lower.contains("json_schema"))
                {
                    json = JsonMode::None;
                    retried = true;
                    continue;
                }
                if temp && lower.contains("temperature") {
                    temp = false;
                    retried = true;
                    continue;
                }
            }
            tracing::warn!(target: "llm", "chat completion failed: HTTP {status}: {msg}");
            return Err(LlmError::Http {
                status,
                message: msg,
            });
        }
        let content = v["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| LlmError::Reply("no choices[0].message.content".into()))?
            .to_string();
        let reply = ChatReply {
            content,
            model: v["model"].as_str().unwrap_or(&ep.model).to_string(),
            prompt_tokens: v["usage"]["prompt_tokens"].as_u64(),
            completion_tokens: v["usage"]["completion_tokens"].as_u64(),
            secs: t0.elapsed().as_secs_f64(),
        };
        tracing::info!(
            target: "llm",
            "chat completion answered in {:.1} s ({} + {} tokens)",
            reply.secs,
            reply.prompt_tokens.unwrap_or(0),
            reply.completion_tokens.unwrap_or(0)
        );
        return Ok(reply);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use testkit::http::{Route, Server};

    const OK: &str = r#"{"model":"fake-1","choices":[{"message":{"role":"assistant","content":"{\"items\":[]}"}}],"usage":{"prompt_tokens":120,"completion_tokens":8}}"#;

    fn ep(srv: &Server, key: Option<&str>, json: JsonMode) -> Endpoint {
        Endpoint {
            provider: "custom".into(),
            base_url: srv.url("/v1/"),
            model: "fake-1".into(),
            key: key.map(str::to_string),
            json,
        }
    }

    #[test]
    fn posts_chat_completions_with_json_mode() {
        let srv = Server::start();
        srv.json("/v1/chat/completions", 200, OK);
        let e = ep(&srv, Some("test-token-abc"), JsonMode::Object);
        assert!(!format!("{e:?}").contains("test-token-abc"));
        assert_eq!(e.by(), "llm:custom/fake-1");
        let r = chat(&e, "SYS", "[1] 00:00:01.0 --> 00:00:02.0  текст", None).unwrap();
        assert_eq!(r.content, "{\"items\":[]}");
        assert_eq!((r.prompt_tokens, r.completion_tokens), (Some(120), Some(8)));
        let q = &srv.requests("/v1/chat/completions")[0];
        assert_eq!(q.method, "POST");
        assert_eq!(q.header("authorization"), Some("Bearer test-token-abc"));
        let b: Value = serde_json::from_slice(&q.body).unwrap();
        assert_eq!(b["model"], "fake-1");
        assert_eq!(b["response_format"]["type"], "json_object");
        assert_eq!(b["messages"][0]["content"], "SYS");
        assert!(
            b["messages"][1]["content"]
                .as_str()
                .unwrap()
                .contains("текст")
        );
        // No key: no Authorization header; a schema when asked.
        let e = ep(&srv, None, JsonMode::Schema);
        chat(&e, "S", "U", Some(&json!({"type": "object"}))).unwrap();
        let q = &srv.requests("/v1/chat/completions")[1];
        assert_eq!(q.header("authorization"), None);
        let b: Value = serde_json::from_slice(&q.body).unwrap();
        assert_eq!(b["response_format"]["type"], "json_schema");
    }

    #[test]
    fn retries_once_without_response_format() {
        let srv = Server::start();
        srv.route_seq(
            "/v1/chat/completions",
            vec![
                Route::json(400, r#"{"error":{"message":"'response_format.type' must be 'json_schema' or 'text'"}}"#),
                Route::json(200, OK),
            ],
        );
        chat(&ep(&srv, None, JsonMode::Object), "S", "U", None).unwrap();
        let qs = srv.requests("/v1/chat/completions");
        assert_eq!(qs.len(), 2);
        let b: Value = serde_json::from_slice(&qs[1].body).unwrap();
        assert!(b.get("response_format").is_none());
        // Any other 400 is not retried.
        let srv = Server::start();
        srv.json(
            "/v1/chat/completions",
            400,
            r#"{"error":{"message":"model not found"}}"#,
        );
        let e = chat(&ep(&srv, None, JsonMode::Object), "S", "U", None).unwrap_err();
        assert_eq!(e.to_string(), "HTTP 400: model not found");
        assert_eq!(srv.hits("/v1/chat/completions"), 1);
    }

    #[test]
    fn errors_never_carry_the_key() {
        let srv = Server::start();
        // Built at run time so no key-shaped literal sits in the source.
        let k: &str = &format!("sk-{}", "proj-ZZtestonlyNOTAREALKEY0123456789");
        srv.json(
            "/v1/chat/completions",
            401,
            &format!(r#"{{"error":{{"message":"Incorrect API key provided: {k}. Also sk-abcd****************wxyz."}}}}"#),
        );
        let e = chat(&ep(&srv, Some(k), JsonMode::Object), "S", "U", None).unwrap_err();
        let m = e.to_string();
        assert!(
            m.starts_with("HTTP 401: Incorrect API key provided: [redacted]"),
            "{m}"
        );
        assert!(!m.contains("ZZtestonly") && !m.contains("sk-abcd"), "{m}");
        assert_eq!(
            redact("key AIzaSyTESTONLY_0123456789abc here", None),
            "key [redacted] here"
        );
        assert_eq!(redact("sk-short ok", None), "sk-short ok");
        // Unreachable: a transport error, no key either.
        let e = Endpoint {
            base_url: "http://127.0.0.1:9/v1".into(),
            ..ep(&srv, Some(k), JsonMode::Object)
        };
        let m = chat(&e, "S", "U", None).unwrap_err().to_string();
        assert!(m.starts_with("no answer"), "{m}");
        assert!(!m.contains("ZZtestonly"));
        let e = Endpoint {
            base_url: "ftp://x".into(),
            ..ep(&srv, None, JsonMode::Object)
        };
        assert!(matches!(chat(&e, "S", "U", None), Err(LlmError::Config(_))));
    }

    #[test]
    fn presets_are_https_or_local() {
        for p in PRESETS {
            assert!(
                (p.base_url.starts_with("https://")
                    && !p.local
                    && p.needs_key
                    && p.terms_url.starts_with("https://"))
                    || (is_local(p.base_url) && p.local && !p.needs_key),
                "{p:?}"
            );
            assert!(!p.default_model.is_empty());
        }
        assert_eq!(preset("openai").unwrap().default_model, "gpt-4o-mini");
        assert_eq!(
            host("https://user:pw@api.example.com:8443/v1?k=1"),
            "api.example.com"
        );
        assert_eq!(
            display_url("https://api.example.com/v1?key=abc"),
            "https://api.example.com/v1"
        );
        assert_eq!(
            display_url("https://u:p@h.example/v1"),
            "https://h.example/v1"
        );
        assert!(is_local("http://127.0.0.1:1234/v1"));
        assert!(!is_local("https://localhost.example.com/v1"));
        assert_eq!(cache_key(&["a", "bc"]).len(), 64);
        assert_ne!(cache_key(&["ab", "c"]), cache_key(&["a", "bc"]));
    }
}
