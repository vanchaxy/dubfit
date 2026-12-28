//! The offline keyword classifier (ad detector 2, the fallback when no
//! language model is attached).
//!
//! Its categories are exactly those of `ad.txt` (the prompt Claude uses
//! through MCP), so both classifiers speak the same JSON schema. The
//! keyword lists come from the prompt's examples, plus their usual
//! Ukrainian, Russian and English spellings and inflections (matching is
//! on lower-cased, apostrophe-normalised word stems).

use serde::{Deserialize, Serialize};

/// `ad.txt` categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    VoiceoverCredit,
    SponsorAd,
    WebsiteVisit,
    SubscribeRequest,
    TelegramPromo,
    SocialMediaPromo,
    DonationRequest,
    MilitaryDonation,
    ChannelPromo,
    Other,
    /// Nothing promotional found (not an `ad.txt` category: the item is
    /// simply not listed there).
    None,
}

impl Category {
    pub const ALL: [Category; 11] = [
        Category::VoiceoverCredit,
        Category::SponsorAd,
        Category::WebsiteVisit,
        Category::SubscribeRequest,
        Category::TelegramPromo,
        Category::SocialMediaPromo,
        Category::DonationRequest,
        Category::MilitaryDonation,
        Category::ChannelPromo,
        Category::Other,
        Category::None,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Category::VoiceoverCredit => "voiceover_credit",
            Category::SponsorAd => "sponsor_ad",
            Category::WebsiteVisit => "website_visit",
            Category::SubscribeRequest => "subscribe_request",
            Category::TelegramPromo => "telegram_promo",
            Category::SocialMediaPromo => "social_media_promo",
            Category::DonationRequest => "donation_request",
            Category::MilitaryDonation => "military_donation",
            Category::ChannelPromo => "channel_promo",
            Category::Other => "other",
            Category::None => "none",
        }
    }

    pub fn parse(s: &str) -> Option<Category> {
        Category::ALL
            .into_iter()
            .find(|c| c.name() == s.trim().to_ascii_lowercase())
    }

    /// Commercial advertising (brands, services, calls to visit them).
    pub fn is_commercial(self) -> bool {
        matches!(self, Category::SponsorAd | Category::WebsiteVisit)
    }

    /// Studio / channel self-promotion (subscribe, Telegram, socials,
    /// donations to the studio, "our channel").
    pub fn is_self_promo(self) -> bool {
        matches!(
            self,
            Category::SubscribeRequest
                | Category::TelegramPromo
                | Category::SocialMediaPromo
                | Category::DonationRequest
                | Category::ChannelPromo
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Low,
    Medium,
    High,
}

/// The classifier's verdict on one text span.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Classification {
    pub category: Category,
    pub confidence: Confidence,
    /// The keywords that matched (category: keyword).
    pub matched: Vec<String>,
    pub reason: String,
    /// `offline` (this classifier), `claude` (MCP), `user`, `signature`.
    pub by: String,
}

impl Classification {
    pub fn none() -> Self {
        Self {
            category: Category::None,
            confidence: Confidence::Low,
            matched: vec![],
            reason: "no promotional keyword".into(),
            by: "offline".into(),
        }
    }
}

/// (stem, strong). A strong keyword is enough on its own for `high`.
type Kw = (&'static str, bool);

const VOICEOVER: &[Kw] = &[
    ("озвуч", true),
    ("переклад", true),
    ("перекла", false),
    ("дубляж", true),
    ("дубльов", true),
    ("закадров", true),
    ("голоси", false),
    ("ролі", false),
    ("студі", false),
    ("на замовлення", true),
    ("локалізац", true),
    ("перевод", true),
    ("переведен", true),
    ("озвучк", true),
    ("voiced by", true),
    ("voice over", true),
    ("voiceover", true),
    ("translated by", true),
    ("translation", false),
    ("dubbed by", true),
    ("dubbing", true),
    ("субтитр", false),
];

const SPONSOR: &[Kw] = &[
    ("pin-up", true),
    ("pinup", true),
    ("пін-ап", true),
    ("пін ап", true),
    ("пінап", true),
    ("пин ап", true),
    ("пинап", true),
    ("1xbet", true),
    ("1хбет", true),
    ("ікс бет", true),
    ("vavada", true),
    ("вавада", true),
    ("cosmolot", true),
    ("космолот", true),
    ("ggbet", true),
    ("джіджібет", true),
    ("slots city", true),
    ("слотс сіті", true),
    ("слотссіті", true),
    ("favbet", true),
    ("фавбет", true),
    ("pari-match", true),
    ("parimatch", true),
    ("парі-матч", true),
    ("парі матч", true),
    ("паріматч", true),
    ("пари матч", true),
    ("казино", true),
    ("casino", true),
    ("букмекер", true),
    ("ставки на спорт", true),
    ("ставок", false),
    ("vpn", true),
    ("впн", true),
    ("криптобірж", true),
    ("криптовалют", false),
    ("промокод", true),
    ("промо-код", true),
    ("promo code", true),
    ("promocode", true),
    ("знижк", false),
    ("скидк", false),
    ("discount", false),
    ("реклам", true),
    ("спонсор", true),
    ("sponsor", true),
    ("партнер епізоду", true),
    ("партнер випуску", true),
    ("сьогоднішній випуск підтримує", true),
    ("випуск підтримує", true),
    ("підтримує", false),
    ("наш партнер", true),
    ("магазин", false),
    ("онлайн-курс", false),
    ("застосунок", false),
    ("додаток", false),
];

const WEBSITE: &[Kw] = &[
    ("http", true),
    ("www", true),
    (".com", true),
    (".ua", true),
    (".net", true),
    (".org", true),
    (".io", true),
    ("крапка ком", true),
    ("крапка юа", true),
    ("посиланн", true),
    ("посилання в описі", true),
    ("в описі", false),
    ("переходьте", true),
    ("переходите", true),
    ("перейдіть", true),
    ("тиць", true),
    ("відвідайте", true),
    ("на сайт", true),
    ("на нашому сайті", true),
    ("сайті", false),
    ("дивіться", false),
    ("смотрите", false),
    ("новинки кіно", true),
    ("сайт ", false),
    ("ссылк", true),
];

const SUBSCRIBE: &[Kw] = &[
    ("підписуйт", true),
    ("підпишіт", true),
    ("підписатис", true),
    ("підписуйся", true),
    ("підписк", false),
    ("подписывайт", true),
    ("подпишит", true),
    ("подписк", false),
    ("subscribe", true),
    ("ставте лайк", true),
    ("ставь лайк", true),
    ("лайк", false),
    ("дзвіночок", true),
    ("колокольчик", true),
    ("коментар", false),
    ("поширюйте", true),
    ("репост", false),
];

const TELEGRAM: &[Kw] = &[
    ("телеграм", true),
    ("телеґрам", true),
    ("телеграмм", true),
    ("telegram", true),
    ("тг-канал", true),
    ("тг канал", true),
];

const SOCIAL: &[Kw] = &[
    ("інстаграм", true),
    ("инстаграм", true),
    ("instagram", true),
    ("тікток", true),
    ("тикток", true),
    ("tiktok", true),
    ("ютуб", true),
    ("youtube", true),
    ("twitch", true),
    ("твіч", true),
    ("discord", true),
    ("діскорд", true),
    ("дискорд", true),
    ("твіттер", true),
    ("твиттер", true),
    ("twitter", true),
    ("фейсбук", true),
    ("facebook", true),
];

const DONATION: &[Kw] = &[
    ("донат", true),
    ("задонат", true),
    ("патреон", true),
    ("patreon", true),
    ("buy me a coffee", true),
    ("бусті", true),
    ("boosty", true),
    ("монобанк", true),
    ("monobank", true),
    ("моно банк", true),
    ("банку", false),
    ("банка", false),
    ("paypal", true),
    ("пейпал", true),
    ("номер картки", true),
    ("картку", false),
    ("картка", false),
    ("підтримайте нас", true),
    ("підтримати нас", true),
    ("підтримати студію", true),
    ("підтримайте студію", true),
    ("підтримайте", false),
    ("поддержите", false),
];

const MILITARY: &[Kw] = &[
    ("зсу", true),
    ("всу", true),
    ("на армію", true),
    ("для армії", true),
    ("на дрон", true),
    ("дронів", false),
    ("на фронт", true),
    ("для фронту", true),
    ("бригад", true),
    ("захисник", false),
    ("військов", false),
    ("повернись живим", true),
    ("притул", true),
    ("збір на", true),
    ("збираємо на", true),
    ("закриємо збір", true),
    ("збір", false),
    ("for the army", true),
];

const CHANNEL: &[Kw] = &[
    ("наш канал", true),
    ("нашому каналі", true),
    ("нашого каналу", true),
    ("на каналі", false),
    ("наш сайт", true),
    ("нашій групі", true),
    ("нашу групу", true),
    ("не забудьте", false),
    ("приєднуйтес", true),
    ("обов'язково", false),
    // Streaming services' own promos ("Дивіться … на сайті Megogo").
    ("uaflix", true),
    ("youaflix", true),
    ("юафлікс", true),
    ("uakino", true),
    ("юакіно", true),
    ("megogo", true),
    ("мегого", true),
    ("hdrezka", true),
    ("резка", false),
    ("sweet.tv", true),
    ("світ тв", false),
    ("kyivstar", true),
    ("київстар", true),
];

/// Phrases whisper hallucinates on music and silence (it learnt them from
/// subtitle credits); a segment that is only one of these is dropped.
const HALLUCINATIONS: &[&str] = &[
    "субтитрувальниця оля шор",
    "субтитрувальник",
    "дякую за перегляд",
    "дякуємо за перегляд",
    "редактор субтитрів",
    "субтитри створено",
    "субтитры сделал",
    "продолжение следует",
    "thanks for watching",
    "звучить музика",
    "музика",
    "грає музика",
    "невелика пауза",
];

/// Whether `text` is a known whisper hallucination (not real speech).
pub fn is_hallucination(text: &str) -> bool {
    let t = normalize(text);
    let t = t.trim().trim_end_matches('.').trim();
    !t.is_empty()
        && HALLUCINATIONS
            .iter()
            .any(|h| t.starts_with(h) && t.chars().count() <= h.chars().count() + 30)
}

fn lists() -> [(Category, &'static [Kw]); 9] {
    [
        (Category::VoiceoverCredit, VOICEOVER),
        (Category::SponsorAd, SPONSOR),
        (Category::WebsiteVisit, WEBSITE),
        (Category::SubscribeRequest, SUBSCRIBE),
        (Category::TelegramPromo, TELEGRAM),
        (Category::SocialMediaPromo, SOCIAL),
        (Category::DonationRequest, DONATION),
        (Category::MilitaryDonation, MILITARY),
        (Category::ChannelPromo, CHANNEL),
    ]
}

/// Lower-case, normalised apostrophes and spaces, punctuation (except the
/// dot, hyphen and apostrophe, which are part of keywords) turned into
/// spaces; padded with spaces so " word" boundaries work.
pub fn normalize(text: &str) -> String {
    let mut s = String::with_capacity(text.len() + 2);
    s.push(' ');
    let mut last_space = true;
    for c in text.chars().flat_map(char::to_lowercase) {
        let c = match c {
            '’' | 'ʼ' | '`' | '´' | '‘' => '\'',
            'ґ' => 'г',
            c if c.is_alphanumeric() || c == '.' || c == '-' || c == '\'' || c == '/' => c,
            _ => ' ',
        };
        if c == ' ' {
            if !last_space {
                s.push(' ');
            }
            last_space = true;
        } else {
            s.push(c);
            last_space = false;
        }
    }
    if !last_space {
        s.push(' ');
    }
    s
}

/// Classifies one text span with the offline keyword rules.
///
/// Every category scores its keyword hits (a strong keyword counts 2, a
/// weak one 1, each keyword once). The best score wins; ties go to the
/// more specific category in `ad.txt` order, except that any military
/// keyword turns a donation into `military_donation` (the prompt tags army
/// collections separately). `high` needs a strong hit plus a second hit,
/// or two strong hits; one strong hit is `medium`, weak hits only `low`.
pub fn classify(text: &str) -> Classification {
    let t = normalize(text);
    if t.trim().is_empty() {
        return Classification::none();
    }
    if is_hallucination(text) {
        return Classification {
            reason: "a known whisper hallucination (music/silence), not speech".into(),
            ..Classification::none()
        };
    }
    let mut scores: Vec<(Category, u32, bool, Vec<String>)> = Vec::new();
    for (cat, kws) in lists() {
        let mut score = 0;
        let mut strong = 0;
        let mut hits: Vec<String> = Vec::new();
        for &(k, s) in kws {
            let kk = normalize(k);
            let kk = kk.trim();
            // Stems match at a word start; dotted domains anywhere.
            let found = if kk.starts_with('.') {
                t.contains(kk)
            } else {
                t.match_indices(' ')
                    .any(|(i, _)| t[i + 1..].starts_with(kk))
            };
            let seen = hits
                .iter()
                .any(|h| h.strip_suffix(k).is_some_and(|p| p.ends_with(": ")));
            if found && !seen {
                score += if s { 2 } else { 1 };
                strong += u32::from(s);
                hits.push(format!("{}: {k}", cat.name()));
            }
        }
        if score > 0 {
            scores.push((cat, score, strong > 0, hits));
        }
    }
    if scores.is_empty() {
        return Classification::none();
    }
    // Specific targets beat generic calls to action: a brand, a donation
    // or a platform named next to "follow the link" / "subscribe" is that
    // brand, donation or platform (as `ad.txt` would tag it).
    let specificity = |c: Category| match c {
        Category::SponsorAd => 0,
        Category::MilitaryDonation => 1,
        Category::DonationRequest => 2,
        Category::TelegramPromo => 3,
        Category::SocialMediaPromo => 4,
        Category::VoiceoverCredit => 5,
        Category::WebsiteVisit => 6,
        Category::SubscribeRequest => 7,
        Category::ChannelPromo => 8,
        _ => 9,
    };
    let any_strong = scores.iter().any(|s| s.2);
    scores.sort_by(|a, b| {
        if any_strong {
            b.2.cmp(&a.2)
                .then(specificity(a.0).cmp(&specificity(b.0)))
                .then(b.1.cmp(&a.1))
        } else {
            b.1.cmp(&a.1).then(specificity(a.0).cmp(&specificity(b.0)))
        }
    });
    let best = &scores[0];
    // Weak military words alone ("захисник", "військов", "збір") are
    // ordinary dialogue in war films and anime alike: without a strong
    // military hit or any donation keyword they are not a fundraiser.
    if best.0 == Category::MilitaryDonation
        && !best.2
        && !scores.iter().any(|s| s.0 == Category::DonationRequest)
    {
        return Classification {
            reason: format!(
                "only weak military word(s) without a collection or donation: {}",
                best.3
                    .iter()
                    .map(|h| h.split_once(": ").map_or(h.as_str(), |x| x.1))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            ..Classification::none()
        };
    }
    let total: u32 = scores.iter().map(|s| s.1).sum();
    let strong_hits: u32 = best.3.len() as u32;
    let confidence = if best.2 && (best.1 >= 3 || (total >= 4 && strong_hits >= 1)) {
        Confidence::High
    } else if best.2 {
        Confidence::Medium
    } else {
        Confidence::Low
    };
    let matched: Vec<String> = scores.iter().flat_map(|s| s.3.clone()).collect();
    Classification {
        category: best.0,
        confidence,
        reason: format!(
            "{} keyword(s) for {}: {}",
            best.3.len(),
            best.0.name(),
            best.3
                .iter()
                .map(|h| h.split_once(": ").map_or(h.as_str(), |x| x.1))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        matched,
        by: "offline".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cat(t: &str) -> (Category, Confidence) {
        let c = classify(t);
        (c.category, c.confidence)
    }

    #[test]
    fn weak_military_words_in_dialogue_are_not_a_fundraiser() {
        // Plain dialogue with a weak military word.
        let c =
            classify("Навіть із двома захисниками поруч вона не зупиняється ні на мить. Ну й ну");
        assert_eq!(c.category, Category::None, "{c:?}");
        assert_eq!(
            cat("Військовий збір на дрони для ЗСУ").0,
            Category::MilitaryDonation
        );
    }

    #[test]
    fn categories_of_typical_inserts() {
        assert_eq!(
            cat("Серію переклала та озвучила студія StudioA на замовлення StudioB"),
            (Category::VoiceoverCredit, Confidence::High)
        );
        assert_eq!(
            cat("Підписуйтесь на наш телеграм-канал, посилання в описі").0,
            Category::TelegramPromo
        );
        assert_eq!(
            cat("Грай у казино Пін-Ап, промокод ЛЕТО").0,
            Category::SponsorAd
        );
        assert_eq!(
            cat("Підтримайте нас на Патреон або донатом на монобанк").0,
            Category::DonationRequest
        );
        assert_eq!(
            cat("Закриємо збір на дрони для 93 бригади, банка в описі").0,
            Category::MilitaryDonation
        );
        assert_eq!(
            cat("Ставте лайк і тисніть дзвіночок").0,
            Category::SubscribeRequest
        );
        assert_eq!(
            cat("Переходьте на сайт www.example.com").0,
            Category::WebsiteVisit
        );
        assert_eq!(
            cat("Слідкуйте за нами в Instagram і TikTok").0,
            Category::SocialMediaPromo
        );
        assert_eq!(cat("Це наш останній шанс, Степане!").0, Category::None);
        // A streaming service's own promo, and whisper hallucinations on
        // music.
        assert_eq!(
            cat("Усі новинки кіно вже на сайті Megogo!"),
            (Category::WebsiteVisit, Confidence::High)
        );
        assert_eq!(cat("Субтитрувальниця Оля Шор").0, Category::None);
        assert!(is_hallucination(" Звучить музика"));
        assert!(is_hallucination("Невелика пауза... і ми повернулися."));
        assert_eq!(cat("").0, Category::None);
    }

    #[test]
    fn normalizes_apostrophes_and_case() {
        assert_eq!(
            normalize("Обов’язково!  ПІДПИСУЙТЕСЬ"),
            " обов'язково підписуйтесь "
        );
        assert_eq!(
            Category::parse("telegram_promo"),
            Some(Category::TelegramPromo)
        );
        assert!(Category::SponsorAd.is_commercial());
        assert!(Category::TelegramPromo.is_self_promo());
        assert!(!Category::VoiceoverCredit.is_self_promo());
    }

    #[test]
    fn stems_match_at_word_start_only() {
        // "переклад" inside another word does not count.
        assert_eq!(cat("неперекладний каламбур").0, Category::None);
    }
}
