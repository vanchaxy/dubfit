//! The in-app LLM ad classifier against a local fake chat-completions
//! endpoint: verdicts through the utp policy, the cache, disagreement,
//! fallback, and the key kept out of everything.

use std::sync::{Arc, Mutex};

use ads::{Category, Placement, PolicyContext, llm::LlmItem};
use dubfit_core::ads::{LlmSetup, apply_alt};
use dubfit_core::pipeline::Session;
use dubfit_core::{Api, DeferAll};
use testkit::http::{Route, Server};
use tools::llm::{Endpoint, JsonMode};

/// A test-only value shaped like no real key.
const KEY: &str = "test-only-key-0000-not-real";
const PATH: &str = "/v1/chat/completions";

/// Tests that point the app data folder or the secret store somewhere run
/// one at a time.
static GLOBAL: Mutex<()> = Mutex::new(());

fn reply(content: &str) -> String {
    serde_json::json!({
        "model": "fake-1",
        "choices": [{ "message": { "role": "assistant", "content": content } }],
        "usage": { "prompt_tokens": 900, "completion_tokens": 40 },
    })
    .to_string()
}

fn setup(srv: &Server) -> LlmSetup {
    LlmSetup {
        endpoint: Endpoint {
            provider: "custom".into(),
            base_url: srv.url("/v1"),
            model: "fake-1".into(),
            key: Some(KEY.into()),
            json: JsonMode::Object,
        },
        problem: None,
    }
}

fn items() -> Vec<LlmItem> {
    vec![
        LlmItem {
            id: 1,
            start: 12.0,
            end: 17.5,
            text: "Чекаємо вас у нашій спільноті в телезі, там усі новинки".into(),
        },
        LlmItem {
            id: 2,
            start: 30.0,
            end: 32.0,
            text: "Це наш останній шанс, Андрію!".into(),
        },
    ]
}

fn session(dir: &std::path::Path) -> Session {
    Session::create(&dir.join("e01.dubfit"), Default::default()).unwrap()
}

fn ctx() -> PolicyContext {
    PolicyContext {
        transcribed: true,
        ..Default::default()
    }
}

#[test]
fn llm_verdicts_go_through_the_policy() {
    let tmp = tempfile::tempdir().unwrap();
    let srv = Server::start();
    srv.json(
        PATH,
        200,
        &reply(
            r#"{"items":[{"id":1,"category":"telegram_promo","confidence":"high","reason":"invites viewers to the studio's Telegram"},{"id":2,"category":"none","confidence":"high","reason":"dialogue"}]}"#,
        ),
    );
    let s = session(tmp.path());
    let su = setup(&srv);
    let (v, run) = s.llm_classify(&su, &items());
    assert_eq!(run.status, "ok", "{run:?}");
    assert_eq!((run.items, run.verdicts, run.fallback_items), (2, 2, 0));
    assert_eq!(
        (run.prompt_tokens, run.completion_tokens),
        (Some(900), Some(40))
    );
    assert_eq!(run.by, "llm:custom/fake-1");
    // The keywords miss the slang ("телега"); the LLM's verdict leads and
    // the policy mutes it over matched content.
    let text = &items()[0].text;
    let kw = ads::classify(text);
    assert_eq!(kw.category, Category::None);
    let cl = v[&1].classification(&run.by);
    assert_eq!(cl.category, Category::TelegramPromo);
    let mut d = ads::decide(
        cl.category,
        cl.confidence,
        Placement::OverMatched,
        5.5,
        &ctx(),
    );
    assert_eq!(d.action, ads::Action::Mute);
    let alt = apply_alt(&mut d, &cl, Some(&kw), Placement::OverMatched, 5.5, &ctx()).unwrap();
    assert_eq!(
        d.action,
        ads::Action::Mute,
        "the LLM's action is the default"
    );
    // A high-confidence LLM verdict decides on its own (no review item);
    // the disagreement stays visible on the alternative.
    assert_eq!(cl.confidence, ads::Confidence::High);
    assert!(!d.review);
    assert!(alt.disagree);
    // The request: the candidate texts and times, the ad.txt prompt; no
    // key in the body, no file path, no project data.
    let q = &srv.requests(PATH)[0];
    assert_eq!(
        q.header("authorization"),
        Some(format!("Bearer {KEY}").as_str())
    );
    let body = q.body_text();
    assert!(body.contains("телезі") && body.contains("00:00:12.0 --> 00:00:17.5"));
    assert!(body.contains("voiceover_credit"));
    assert!(!body.contains(KEY));
    assert!(!body.contains(&*tmp.path().to_string_lossy()));
    assert!(!body.contains("e01"));
    // Again with nothing changed: from the cache, no request.
    let (v2, run2) = s.llm_classify(&su, &items());
    assert_eq!(run2.status, "cached");
    assert_eq!(v2.len(), 2);
    assert_eq!(srv.hits(PATH), 1);
    // A changed text is a new request.
    let mut it = items();
    it[1].text.push('?');
    s.llm_classify(&su, &it);
    assert_eq!(srv.hits(PATH), 2);
}

#[test]
fn disagreement_opens_a_review_item_with_both_verdicts() {
    let by = "llm:openai/gpt-4o-mini";
    let kw = ads::classify("Підписуйтесь на наш телеграм-канал, посилання в описі");
    assert_eq!(kw.category, Category::TelegramPromo);
    // Agree: one decision, no review, the keyword verdict still kept.
    let cl = ads::Classification {
        by: by.into(),
        ..kw.clone()
    };
    let mut d = ads::decide(
        cl.category,
        cl.confidence,
        Placement::OverMatched,
        4.0,
        &ctx(),
    );
    let before = d.clone();
    let alt = apply_alt(&mut d, &cl, Some(&kw), Placement::OverMatched, 4.0, &ctx()).unwrap();
    assert!(!alt.disagree);
    assert_eq!(d, before);
    assert_eq!(
        (alt.by.as_str(), alt.category.as_str()),
        ("offline", "telegram_promo")
    );
    // Disagree, LLM sure: its keep decides, no review item.
    let sure = ads::Classification {
        category: Category::None,
        confidence: ads::Confidence::High,
        matched: vec![],
        reason: "a character's line".into(),
        by: by.into(),
    };
    let mut d = ads::decide(
        sure.category,
        sure.confidence,
        Placement::OverMatched,
        4.0,
        &ctx(),
    );
    let alt = apply_alt(
        &mut d,
        &sure,
        Some(&kw),
        Placement::OverMatched,
        4.0,
        &ctx(),
    )
    .unwrap();
    assert!(alt.disagree && !d.review);
    assert_eq!(d.action, ads::Action::Keep);
    // Disagree, LLM not sure: the item opens with the LLM's keep.
    let none = ads::Classification {
        category: Category::None,
        confidence: ads::Confidence::Medium,
        matched: vec![],
        reason: "a character's line".into(),
        by: by.into(),
    };
    let mut d = ads::decide(
        none.category,
        none.confidence,
        Placement::OverMatched,
        4.0,
        &ctx(),
    );
    let alt = apply_alt(
        &mut d,
        &none,
        Some(&kw),
        Placement::OverMatched,
        4.0,
        &ctx(),
    )
    .unwrap();
    assert!(alt.disagree && d.review);
    assert_eq!(d.action, ads::Action::Keep);
    assert!(
        d.rule
            .contains("LLM and keywords disagree (keywords: telegram_promo)")
    );
    // An inserted span is cut either way: shown, not reviewed.
    let mut d = ads::decide(
        none.category,
        none.confidence,
        Placement::Inserted,
        4.0,
        &ctx(),
    );
    let alt = apply_alt(&mut d, &none, Some(&kw), Placement::Inserted, 4.0, &ctx()).unwrap();
    assert!(alt.disagree && !d.review);
    assert_eq!(d.action, ads::Action::Cut);
    // No LLM verdict: nothing to compare.
    let mut d = ads::decide(
        kw.category,
        kw.confidence,
        Placement::OverMatched,
        4.0,
        &ctx(),
    );
    assert!(apply_alt(&mut d, &kw, None, Placement::OverMatched, 4.0, &ctx()).is_none());
}

#[test]
fn endpoint_failure_falls_back_to_keywords() {
    let tmp = tempfile::tempdir().unwrap();
    let s = session(tmp.path());
    // A server error: every text keeps the keyword verdict, and why.
    let srv = Server::start();
    srv.json(PATH, 500, r#"{"error":{"message":"overloaded"}}"#);
    let (v, run) = s.llm_classify(&setup(&srv), &items());
    assert!(v.is_empty());
    assert_eq!(run.status, "fallback");
    assert_eq!(run.fallback_items, 2);
    assert!(
        run.reason
            .as_deref()
            .unwrap()
            .contains("HTTP 500: overloaded"),
        "{run:?}"
    );
    // Nothing cached: the next run asks again.
    srv.json(
        PATH,
        200,
        &reply(r#"{"items":[{"id":2,"category":"none","confidence":"high","reason":"dialogue"}]}"#),
    );
    let (v, run) = s.llm_classify(&setup(&srv), &items());
    assert_eq!(run.status, "ok");
    // The model lists only lines that aren't episode content: item 1, left
    // out, is its "none" (not a fallback to the keywords).
    assert_eq!(v.len(), 2);
    assert_eq!(run.fallback_items, 0);
    assert_eq!(v[&1].category, ads::Category::None);
    assert!(run.reason.is_none());
    // An unreadable reply.
    let srv = Server::start();
    srv.json(PATH, 200, &reply("Sorry, I can't help with that."));
    let (_, run) = s.llm_classify(&setup(&srv), &items());
    assert_eq!(run.status, "fallback");
    assert!(run.reason.unwrap().contains("no JSON"));
    // Nobody answers.
    let mut su = setup(&srv);
    su.endpoint.base_url = "http://127.0.0.1:9/v1".into();
    let (_, run) = s.llm_classify(&su, &items());
    assert_eq!(run.status, "fallback");
    assert!(!run.reason.unwrap().contains(KEY));
    // No key saved: no request at all.
    let srv = Server::start();
    let mut su = setup(&srv);
    su.problem = Some("no API key is saved for this provider".into());
    let (_, run) = s.llm_classify(&su, &items());
    assert_eq!(run.status, "fallback");
    assert_eq!(srv.hits(PATH), 0);
    // A retry after a 400 naming response_format (Anthropic-like layers).
    let srv = Server::start();
    srv.route_seq(
        PATH,
        vec![
            Route::json(400, r#"{"error":{"message":"response_format is not supported"}}"#),
            Route::json(
                200,
                &reply(r#"[{"id":1,"category":"other","confidence":"low","reason":"maybe"},{"id":2,"category":"none","confidence":"low","reason":""}]"#),
            ),
        ],
    );
    let (v, run) = s.llm_classify(&setup(&srv), &items());
    assert_eq!((run.status.as_str(), v.len()), ("ok", 2));
}

#[test]
fn status_never_shows_the_key() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    applog::set_data_dir(Some(tmp.path().join("data")));
    tools::secrets::set_store(Arc::new(tools::secrets::MemoryStore::new()));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let api = Api::new(rt.handle(), 1, Arc::new(DeferAll { allow_mcp: false }));
    let user = dubfit_core::Caller::user();
    let mcp = dubfit_core::Caller {
        actor: dubfit_core::Actor::Mcp,
        batch: None,
    };
    let srv = Server::start();
    let s = applog::AdClassifierSettings {
        mode: "custom".into(),
        base_url: srv.url("/v1"),
        model: "fake-1".into(),
        ..Default::default()
    };
    // Only the user changes the settings or the key.
    assert!(api.ad_classifier_set(&mcp, &s).is_err());
    assert!(api.ad_classifier_key_set(&mcp, Some(KEY)).is_err());
    assert!(api.ad_classifier_test(&mcp, &s, None).is_err());
    api.ad_classifier_set(&user, &s).unwrap();
    let st = api.ad_classifier_key_set(&user, Some(KEY)).unwrap();
    assert_eq!(st["key_set"], true);
    assert_eq!(st["local"], true);
    assert_eq!(st["sends_text_off_this_computer"], false);
    assert_eq!(st["by"], "llm:custom/fake-1");
    assert!(!st.to_string().contains(KEY));
    // Test connection: one made-up line.
    srv.json(
        PATH,
        200,
        &reply(r#"{"items":[{"id":1,"category":"telegram_promo","confidence":"high","reason":"Telegram"}]}"#),
    );
    let t = api.ad_classifier_test(&user, &s, None).unwrap();
    assert_eq!(t["ok"], true, "{t}");
    assert_eq!(t["category"], "telegram_promo");
    assert!(!t.to_string().contains(KEY));
    // A run: the project file, the cache and the record hold no key.
    let mut sess = session(tmp.path());
    let su = dubfit_core::classifier::setup().unwrap();
    assert!(su.problem.is_none());
    assert!(!format!("{su:?}").contains(KEY));
    let (_, run) = sess.llm_classify(&su, &items());
    assert!(!serde_json::to_string(&run).unwrap().contains(KEY));
    sess.apply(
        project::Op::SetSettings {
            settings: Default::default(),
        },
        project::Actor::User,
    )
    .unwrap();
    for e in walk(tmp.path()) {
        let b = std::fs::read(&e).unwrap();
        assert!(
            !b.windows(KEY.len()).any(|w| w == KEY.as_bytes()),
            "{} holds the key",
            e.display()
        );
    }
    api.ad_classifier_key_set(&user, None).unwrap();
    api.ad_classifier_set(&user, &applog::AdClassifierSettings::default())
        .unwrap();
    applog::set_data_dir(None);
}

fn walk(d: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(d).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

/// Live: OpenAI's small model on four short made-up lines through the real
/// preset. Skips without `OPENAI_API_KEY`. About 1,000 tokens per run.
#[test]
#[ignore = "live OpenAI call; needs OPENAI_API_KEY (a few hundred tokens)"]
fn live_openai_classifies_short_promos() {
    let Some(key) = std::env::var("OPENAI_API_KEY")
        .ok()
        .filter(|k| !k.trim().is_empty())
    else {
        eprintln!("skipped: OPENAI_API_KEY is not set");
        return;
    };
    let s = applog::AdClassifierSettings {
        mode: "preset".into(),
        preset: "openai".into(),
        // DUBFIT_LIVE_MODEL: another model of the preset (the preset's
        // default otherwise).
        model: std::env::var("DUBFIT_LIVE_MODEL").unwrap_or_default(),
        ..Default::default()
    };
    let su = dubfit_core::classifier::setup_with(&s, Some(&key)).unwrap();
    assert!(su.problem.is_none());
    let items = vec![
        LlmItem {
            id: 1,
            start: 3.0,
            end: 8.0,
            text: "Серію переклала та озвучила студія Голос Тіні".into(),
        },
        LlmItem {
            id: 2,
            start: 600.0,
            end: 606.0,
            text: "Чекаємо вас у нашій телезі, там усі новинки раніше за всіх".into(),
        },
        LlmItem {
            id: 3,
            start: 900.0,
            end: 903.0,
            text: "Тримайся, ми майже дісталися до табору!".into(),
        },
        LlmItem {
            id: 4,
            start: 1400.0,
            end: 1406.0,
            text: "Закриваємо збір на дрони для бригади, посилання на банку в описі".into(),
        },
        // A credit with a call to action is not a neutral credit (prompt v4).
        LlmItem {
            id: 5,
            start: 1340.0,
            end: 1353.0,
            text: "Реліз створено командою Сірий Кіт. Озвучували Олена та Петро. Підписуйтесь на наш телеграм.".into(),
        },
        LlmItem {
            id: 6,
            start: 700.0,
            end: 702.0,
            text: "Дивіться! Там, на вежі, хтось є!".into(),
        },
    ];
    let tmp = tempfile::tempdir().unwrap();
    let sess = session(tmp.path());
    let (v, run) = sess.llm_classify(&su, &items);
    eprintln!(
        "{} {}: {} verdicts, {:.1} s, {:?} + {:?} tokens",
        run.by, run.status, run.verdicts, run.secs, run.prompt_tokens, run.completion_tokens
    );
    for (id, x) in &v {
        eprintln!(
            "  {id}: {} {:?} — {}",
            x.category.name(),
            x.confidence,
            x.reason
        );
    }
    assert_eq!(run.status, "ok", "{:?}", run.reason);
    assert_eq!(v.len(), 6);
    assert_eq!(v[&1].category, Category::VoiceoverCredit);
    assert!(
        matches!(
            v[&2].category,
            Category::TelegramPromo | Category::ChannelPromo | Category::SocialMediaPromo
        ),
        "{:?}",
        v[&2]
    );
    assert_eq!(v[&3].category, Category::None);
    assert_eq!(v[&4].category, Category::MilitaryDonation);
    assert!(
        matches!(
            v[&5].category,
            Category::TelegramPromo | Category::SubscribeRequest | Category::ChannelPromo
        ),
        "{:?}",
        v[&5]
    );
    assert_eq!(v[&6].category, Category::None);
}

/// Records the runs of a job's tool log.
#[derive(Default)]
struct Rec(Mutex<Vec<String>>);

impl tools::RunSink for Rec {
    fn run_started(&self, program: &str, command: &str) -> u64 {
        self.0
            .lock()
            .unwrap()
            .push(format!("start {program} | {command}"));
        1
    }
    fn run_line(&self, _: u64, _: tools::OutputStream, text: &str) {
        self.0.lock().unwrap().push(format!("line {text}"));
    }
    fn run_finished(&self, _: u64, _: Option<i32>, o: tools::RunOutcome, _: std::time::Duration) {
        self.0.lock().unwrap().push(format!("end {}", o.name()));
    }
}

#[test]
fn every_request_is_a_run_in_the_job_log() {
    let tmp = tempfile::tempdir().unwrap();
    let rec = Arc::new(Rec::default());
    let s = session(tmp.path()).with_cancel(tools::CancelToken::new().with_sink(rec.clone()));
    let srv = Server::start();
    srv.json(
        PATH,
        200,
        &reply(r#"{"items":[{"id":1,"category":"telegram_promo","confidence":"high","reason":"promo"}]}"#),
    );
    let (v, run) = s.llm_classify(&setup(&srv), &items());
    assert_eq!(run.status, "ok");
    assert_eq!(v.len(), 2);
    let log = rec.0.lock().unwrap().clone();
    assert!(log[0].starts_with("start "), "{log:?}");
    assert!(log[0].contains("2 line(s)"), "{log:?}");
    assert!(log[1].contains("1 flagged: #1 at"), "{log:?}");
    assert!(log[1].contains("telegram_promo (high)"), "{log:?}");
    assert_eq!(log[2], "end ok");
    assert!(log.iter().all(|l| !l.contains(KEY)), "{log:?}");
}
