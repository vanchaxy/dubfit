//! Patterns in subtitle text that utp forbids anywhere in a release
//! (links, handles, e-mail addresses, payment details) and calls for
//! support, for subtitle ad detection. Card numbers must pass the Luhn
//! check and IBANs the mod-97 check; phone numbers count only next to
//! donation words. Matches are shown masked (card, IBAN and phone digits
//! except the last 4).

use std::ops::Range;

use serde::{Deserialize, Serialize};

/// One match in a text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextMatch {
    /// `link`, `handle`, `email`, `card`, `iban`, `crypto`, `donation_link`,
    /// `phone`, `support_call`.
    pub kind: String,
    /// In words: "link · Telegram", "bank card", "IBAN".
    pub label: String,
    /// Byte range in the scanned text.
    pub range: Range<usize>,
    /// The matched text as shown (masked for card, IBAN, phone).
    pub shown: String,
}

impl TextMatch {
    /// A link, handle, address or payment detail (forbidden everywhere,
    /// credits too); a call for support is not.
    pub fn forbidden(&self) -> bool {
        self.kind != "support_call"
    }

    /// A payment detail (card, IBAN, wallet, donation service, phone).
    pub fn payment(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "card" | "iban" | "crypto" | "donation_link" | "phone"
        )
    }

    /// The `ad.txt` category this match points to.
    pub fn category(&self) -> &'static str {
        match self.kind.as_str() {
            "link" if self.label.contains("Telegram") => "telegram_promo",
            "link" if self.label.contains("·") => "social_media_promo",
            "handle" => "social_media_promo",
            "link" | "email" => "website_visit",
            _ => "donation_request",
        }
    }
}

const TLDS: &[&str] = &[
    "ua", "com", "net", "org", "io", "me", "tv", "space", "site", "online", "info", "club", "pro",
    "xyz", "ru", "cc", "gg", "to", "app", "fm", "link", "top", "biz", "store", "shop", "su", "eu",
    "co", "uk", "de", "pl", "us", "live", "fun", "media", "studio", "team", "art", "today",
    "watch", "tk", "ly", "be", "dev", "world", "cloud", "ink", "укр",
];

/// Services: (domain suffix, label, is a payment service).
const SERVICES: &[(&str, &str, bool)] = &[
    ("t.me", "Telegram", false),
    ("telegram.me", "Telegram", false),
    ("telegram.org", "Telegram", false),
    ("instagram.com", "Instagram", false),
    ("youtube.com", "YouTube", false),
    ("youtu.be", "YouTube", false),
    ("tiktok.com", "TikTok", false),
    ("discord.gg", "Discord", false),
    ("discord.com", "Discord", false),
    ("twitch.tv", "Twitch", false),
    ("facebook.com", "Facebook", false),
    ("x.com", "X", false),
    ("twitter.com", "X", false),
    ("send.monobank.ua", "Monobank jar", true),
    ("base.monobank.ua", "Monobank", true),
    ("monobank.ua", "Monobank", true),
    ("paypal.me", "PayPal", true),
    ("paypal.com", "PayPal", true),
    ("patreon.com", "Patreon", true),
    ("buymeacoffee.com", "Buy Me a Coffee", true),
    ("ko-fi.com", "Ko-fi", true),
    ("donatello.to", "Donatello", true),
    ("diaka.ua", "Diaka", true),
    ("boosty.to", "Boosty", true),
    ("privat24.ua", "Privat24", true),
];

/// Words that make a phone number a payment detail.
const DONATION_WORDS: &[&str] = &[
    "донат",
    "підтрим",
    "переказ",
    "картк",
    "карта",
    "моно",
    "банк",
    "рахун",
    "збір",
    "збор",
    "задонат",
    "donat",
    "support",
    "paypal",
    "privat",
    "приват",
];

/// Calls for support (normalised, lower case).
const SUPPORT: &[&str] = &[
    "підтримайте",
    "підтримай нас",
    "підтримати нас",
    "підтримати команду",
    "підтримати проєкт",
    "підтримати проект",
    "підтримати студію",
    "підтримати переклад",
    "задонат",
    "донат",
    "монобаз",
    "на банку",
    "в банку",
    "у банку",
    "support us",
    "donate",
    "поддержите",
];

fn digits(s: &str) -> String {
    s.chars().filter(char::is_ascii_digit).collect()
}

/// The Luhn check of a card number.
pub fn luhn(d: &str) -> bool {
    let v: Vec<u32> = d.chars().filter_map(|c| c.to_digit(10)).collect();
    if v.len() < 13 {
        return false;
    }
    let sum: u32 = v
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &x)| {
            if i % 2 == 1 {
                let y = x * 2;
                if y > 9 { y - 9 } else { y }
            } else {
                x
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

/// The ISO 13616 mod-97 check of an IBAN (`UA` + 27 digits).
pub fn iban_ok(iban: &str) -> bool {
    let s: String = iban.chars().filter(|c| !c.is_whitespace()).collect();
    if s.len() < 15 {
        return false;
    }
    let (head, rest) = s.split_at(4);
    let mut r: u64 = 0;
    for c in rest.chars().chain(head.chars()) {
        let v = match c {
            '0'..='9' => c as u64 - '0' as u64,
            'A'..='Z' => c as u64 - 'A' as u64 + 10,
            'a'..='z' => c as u64 - 'a' as u64 + 10,
            _ => return false,
        };
        r = if v >= 10 {
            (r * 100 + v) % 97
        } else {
            (r * 10 + v) % 97
        };
    }
    r == 1
}

/// `•` for every digit but the last 4 (separators kept).
pub fn mask_digits(s: &str) -> String {
    let n = s.chars().filter(char::is_ascii_digit).count();
    let mut k = 0;
    s.chars()
        .map(|c| {
            if c.is_ascii_digit() {
                k += 1;
                if k + 4 <= n { '•' } else { c }
            } else {
                c
            }
        })
        .collect()
}

fn is_base58(c: char) -> bool {
    c.is_ascii_alphanumeric() && !matches!(c, '0' | 'O' | 'I' | 'l')
}

/// Whitespace-separated tokens with surrounding punctuation trimmed.
fn tokens(text: &str) -> Vec<(Range<usize>, &str)> {
    let mut out = Vec::new();
    let mut start = None;
    let trim = |a: usize, b: usize| -> Option<(Range<usize>, &str)> {
        let t = &text[a..b];
        let lead = t.len()
            - t.trim_start_matches(['(', '«', '"', '\'', '[', '“', '<'])
                .len();
        let tt = t
            .trim_start_matches(['(', '«', '"', '\'', '[', '“', '<'])
            .trim_end_matches([
                ')', '»', '"', '\'', ']', '”', ',', ';', '!', '?', '.', ':', '>', '…',
            ]);
        (!tt.is_empty()).then(|| (a + lead..a + lead + tt.len(), tt))
    };
    for (i, c) in text.char_indices() {
        if c.is_whitespace() {
            if let Some(a) = start.take()
                && let Some(t) = trim(a, i)
            {
                out.push(t);
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(a) = start
        && let Some(t) = trim(a, text.len())
    {
        out.push(t);
    }
    out
}

/// The domain of a URL-ish token, if it is one: `https://x.ua/…`,
/// `www.x.ua`, `t.me/name`, `site.ua`.
fn domain_of(tok: &str) -> Option<String> {
    let lower = tok.to_lowercase();
    let body = lower
        .split_once("://")
        .map(|(s, r)| {
            if s.chars().all(|c| c.is_ascii_alphabetic()) {
                r
            } else {
                ""
            }
        })
        .unwrap_or(&lower);
    let host = body.split(['/', '?', '#']).next()?;
    let host = host.split(':').next()?;
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 || labels.iter().any(|l| l.is_empty()) {
        return None;
    }
    let tld = *labels.last()?;
    if !TLDS.contains(&tld) {
        return None;
    }
    let latin = labels[..labels.len() - 1].iter().all(|l| {
        l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            || (tld == "укр" && l.chars().all(|c| c.is_alphanumeric() || c == '-'))
    });
    let has_letter = host.chars().any(|c| c.is_alphabetic());
    (latin && has_letter).then(|| host.trim_start_matches("www.").to_string())
}

fn service(domain: &str) -> Option<(&'static str, bool)> {
    SERVICES
        .iter()
        .find(|(d, _, _)| domain == *d || domain.strip_suffix(d).is_some_and(|p| p.ends_with('.')))
        .map(|&(_, l, p)| (l, p))
}

/// Every forbidden pattern and call for support in `text`, in text order.
pub fn scan_text(text: &str) -> Vec<TextMatch> {
    let mut out: Vec<TextMatch> = Vec::new();
    let push = |out: &mut Vec<TextMatch>, kind: &str, label: String, r: Range<usize>| {
        if out
            .iter()
            .any(|m| m.range.start < r.end && r.start < m.range.end)
        {
            return;
        }
        let raw = &text[r.clone()];
        let shown = if matches!(kind, "card" | "iban" | "phone") {
            mask_digits(raw)
        } else {
            raw.to_string()
        };
        out.push(TextMatch {
            kind: kind.into(),
            label,
            range: r,
            shown,
        });
    };
    // Card numbers and IBANs span several tokens: scan digit runs.
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        // IBAN: UA + 27 digits (spaces allowed).
        if i + 2 < b.len()
            && b[i..i + 2].eq_ignore_ascii_case(b"UA")
            && (i == 0 || !b[i - 1].is_ascii_alphanumeric())
        {
            let mut j = i + 2;
            let mut n = 0;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == b' ') && n < 27 {
                n += b[j].is_ascii_digit() as usize;
                j += 1;
            }
            if n == 27 && iban_ok(&text[i..j]) {
                push(&mut out, "iban", "IBAN".into(), i..j);
                i = j;
                continue;
            }
        }
        if b[i].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) {
            // Groups of digits joined by single spaces or dashes.
            let mut j = i;
            let mut end = i;
            let mut n = 0;
            while j < b.len() {
                if b[j].is_ascii_digit() {
                    n += 1;
                    j += 1;
                    end = j;
                } else if (b[j] == b' ' || b[j] == b'-')
                    && j + 1 < b.len()
                    && b[j + 1].is_ascii_digit()
                {
                    j += 1;
                } else {
                    break;
                }
            }
            let run = &text[i..end];
            if (13..=19).contains(&n) && luhn(&digits(run)) {
                push(&mut out, "card", "bank card".into(), i..end);
            }
            i = end.max(i + 1);
            continue;
        }
        i += 1;
    }
    let lower = crate::classify::normalize(text);
    let donation_context = DONATION_WORDS.iter().any(|w| lower.contains(w));
    for (r, tok) in tokens(text) {
        // E-mail before handles and domains.
        if let Some((user, dom)) = tok.split_once('@')
            && !user.is_empty()
            && domain_of(dom).is_some()
        {
            push(&mut out, "email", "e-mail address".into(), r);
            continue;
        }
        if let Some(h) = tok.strip_prefix('@')
            && h.len() >= 3
            && h.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        {
            push(&mut out, "handle", "handle".into(), r);
            continue;
        }
        if let Some(d) = domain_of(tok) {
            match service(&d) {
                Some((l, true)) => push(&mut out, "donation_link", l.into(), r),
                Some((l, false)) => push(&mut out, "link", format!("link · {l}"), r),
                None => push(&mut out, "link", "link".into(), r),
            }
            continue;
        }
        // Crypto wallets.
        let hex40 = tok.len() == 42
            && tok.starts_with("0x")
            && tok[2..].chars().all(|c| c.is_ascii_hexdigit());
        let bech = tok.len() >= 26
            && tok.len() <= 62
            && tok.starts_with("bc1")
            && tok[3..]
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        let b58 = |len: Range<usize>, first: &[char]| {
            len.contains(&tok.len())
                && tok.chars().next().is_some_and(|c| first.contains(&c))
                && tok.chars().all(is_base58)
                && tok.chars().any(|c| c.is_ascii_digit())
                && tok.chars().any(|c| c.is_ascii_uppercase())
                && tok.chars().any(|c| c.is_ascii_lowercase())
        };
        if hex40 || bech || b58(26..36, &['1', '3']) || b58(34..35, &['T']) {
            push(&mut out, "crypto", "crypto wallet".into(), r);
            continue;
        }
    }
    // Phones in donation context: +380 and 9 digits, or 0 and 9 digits.
    if donation_context {
        let mut i = 0;
        while i < b.len() {
            let plus = b[i] == b'+';
            if (plus || b[i] == b'0' || b[i] == b'3')
                && (i == 0 || !b[i - 1].is_ascii_alphanumeric())
            {
                let mut j = i + plus as usize;
                let mut n = 0;
                let mut end = j;
                while j < b.len() {
                    if b[j].is_ascii_digit() {
                        n += 1;
                        j += 1;
                        end = j;
                    } else if matches!(b[j], b' ' | b'-' | b'(' | b')')
                        && j + 1 < b.len()
                        && (b[j + 1].is_ascii_digit() || b[j + 1] == b'(')
                    {
                        j += 1;
                    } else {
                        break;
                    }
                }
                let d = digits(&text[i..end]);
                if (n == 12 && d.starts_with("380")) || (n == 10 && d.starts_with('0')) {
                    push(&mut out, "phone", "phone number".into(), i..end);
                }
                i = end.max(i + 1);
                continue;
            }
            i += 1;
        }
    }
    // Calls for support: the first stem found.
    let low = text.to_lowercase();
    if let Some((at, stem)) = SUPPORT
        .iter()
        .filter_map(|s| low.find(s).map(|k| (k, *s)))
        .min_by_key(|x| x.0)
    {
        // `low` and `text` differ in byte length only for a few letters;
        // map back by characters.
        let ci = low[..at].chars().count();
        let start = text.char_indices().nth(ci).map_or(0, |x| x.0);
        let len = stem.chars().count();
        let end = text
            .char_indices()
            .nth(ci + len)
            .map_or(text.len(), |x| x.0);
        push(
            &mut out,
            "support_call",
            "call for support".into(),
            start..end,
        );
    }
    out.sort_by_key(|m| m.range.start);
    out
}

/// `text` with card, IBAN and phone digits masked (except the last 4).
pub fn masked(text: &str) -> String {
    let ms = scan_text(text);
    let mut out = String::new();
    let mut a = 0;
    for m in ms
        .iter()
        .filter(|m| matches!(m.kind.as_str(), "card" | "iban" | "phone"))
    {
        out.push_str(&text[a..m.range.start]);
        out.push_str(&m.shown);
        a = m.range.end;
    }
    out.push_str(&text[a..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(t: &str) -> Vec<(String, String)> {
        scan_text(t)
            .into_iter()
            .map(|m| (m.kind, m.shown))
            .collect()
    }

    #[test]
    fn links_handles_and_addresses() {
        let k = kinds("Підписуйтесь на наш канал: t.me/example_studio — нові серії щотижня!");
        assert_eq!(k, [("link".to_string(), "t.me/example_studio".to_string())]);
        assert_eq!(scan_text("t.me/example_studio")[0].label, "link · Telegram");
        let k =
            kinds("Переходьте на наш сайт: example.space (www.example.com, https://x.ua/a?b=1)");
        assert_eq!(
            k.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(),
            ["example.space", "www.example.com", "https://x.ua/a?b=1"]
        );
        let k = kinds("Пишіть: team@example.ua або @example_ua, discord.gg/abc");
        assert_eq!(
            k.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
            ["email", "handle", "link"]
        );
        // Not links: abbreviations, times, plain words.
        for t in [
            "і т.д. та ін.",
            "О 10.30 буде",
            "Він сказав: «Ні.»",
            "Mr.Smith прийшов",
            "Е-е... так.",
        ] {
            assert!(scan_text(t).is_empty(), "{t}: {:?}", scan_text(t));
        }
    }

    #[test]
    fn payment_details_are_checked_and_masked() {
        // A Luhn-valid test card, spaced and dashed.
        let k = kinds("Підтримати команду: 4111 1111 1111 1112");
        assert!(!luhn("4111111111111112"));
        let valid = "4111 1111 1111 1111";
        assert!(luhn(&digits(valid)));
        let k2 = kinds(&format!("Картка: {valid}"));
        assert_eq!(
            k2,
            [("card".to_string(), "•••• •••• •••• 1111".to_string())]
        );
        // An invalid number is only the call for support.
        assert_eq!(
            k.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
            ["support_call"]
        );
        assert!(kinds("4111-1111-1111-1111")[0].0 == "card");
        // IBAN with its mod-97 check.
        let iban = "UA213223130000026007233566001";
        assert!(iban_ok(iban));
        assert!(!iban_ok("UA213223130000026007233566002"));
        assert_eq!(kinds(&format!("IBAN {iban}"))[0].0, "iban");
        assert!(masked(&format!("IBAN {iban}")).ends_with("6001"));
        assert!(!masked(&format!("IBAN {iban}")).contains("3223"));
        // Wallets and services.
        assert_eq!(
            kinds("ETH 0x52908400098527886E0F7030069857D2E4169EE7")[0].0,
            "crypto"
        );
        assert_eq!(
            kinds("BTC bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq")[0].0,
            "crypto"
        );
        let m = scan_text("send.monobank.ua/jar/abc");
        assert_eq!(
            (m[0].kind.as_str(), m[0].label.as_str()),
            ("donation_link", "Monobank jar")
        );
        assert_eq!(scan_text("patreon.com/example")[0].label, "Patreon");
        assert_eq!(
            scan_text("buymeacoffee.com/x")[0].category(),
            "donation_request"
        );
        // Phones only next to donation words.
        assert!(kinds("Подзвони мені: 067 123 45 67").is_empty());
        let k = kinds("Донат на номер +380 67 123 45 67");
        assert!(
            k.iter()
                .any(|x| x.0 == "phone" && x.1.ends_with("45 67") && !x.1.contains("123"))
        );
    }

    #[test]
    fn calls_for_support() {
        let m = scan_text("Підтримайте нас на Скарбничці");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].kind, "support_call");
        assert!(!m[0].forbidden());
        assert_eq!(
            &"Підтримайте нас на Скарбничці"[m[0].range.clone()],
            "Підтримайте"
        );
        assert!(scan_text("Ми підтримуємо одне одного").is_empty());
    }
}
