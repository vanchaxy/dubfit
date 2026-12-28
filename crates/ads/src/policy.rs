//! The utp pages/4 §3.3 policy.
//!
//! | Kind | Default |
//! |---|---|
//! | Commercial ads (brands, services, calls to visit them) | removed, always |
//! | Studio self-promotion (Telegram, Patreon, donations, "subscribe") | removed for films and series; review for anime with a MAL id ("not recommended") |
//! | Neutral attribution / moderate thanks | kept (≤ 2 inserts, ≈ 15 s, 30 s max; longer → review) |
//! | Military fundraising | always review, never auto-removed |
//!
//! Anything in the dub with no counterpart in the base must go whatever it
//! is ([`Placement::Inserted`] → cut). Classification then only labels it.
//! Spoken promos *over matched content* are muted (the original bed
//! replaces the span), unless they overlap translated dialogue: muting
//! would also remove a Ukrainian line, so those are review-only.

use serde::{Deserialize, Serialize};

use crate::classify::{Category, Confidence};

/// Where the candidate sits relative to the base.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    /// Dub-only material (no counterpart in the base): an alignment cut.
    Inserted,
    /// Voice over matched content where the reference has no speech.
    OverMatched,
    /// Voice over matched content that overlaps reference speech
    /// (translated dialogue).
    OverDialogue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Removed with the dub-only span (the EDL skips it).
    Cut,
    /// Replaced by the level-matched original bed (a `Mute` item).
    Mute,
    /// Left as is.
    Keep,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PolicyContext {
    /// The release is anime with a MAL id (self-promo only "not
    /// recommended" there, so a review item instead of a removal).
    pub anime_mal: bool,
    /// The candidate was transcribed (a `none` category then means "no
    /// promotional words": kept; without a transcript it is reviewed).
    pub transcribed: bool,
    /// Seconds of kept neutral credits so far in this episode (limit 30 s,
    /// recommended ≈ 15 s, at most 2 inserts).
    pub credits_kept_secs: f64,
    pub credits_kept_count: usize,
}

impl Default for PolicyContext {
    fn default() -> Self {
        Self {
            anime_mal: false,
            transcribed: true,
            credits_kept_secs: 0.0,
            credits_kept_count: 0,
        }
    }
}

/// What the policy proposes for one candidate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub action: Action,
    /// A human must confirm (the item stays open in the review list).
    pub review: bool,
    /// The rule applied, with its reference.
    pub rule: String,
}

const RULE: &str = "utp pages/4 §3.3";

/// Applies the utp §3.3 policy.
pub fn decide(
    category: Category,
    confidence: Confidence,
    placement: Placement,
    duration_secs: f64,
    ctx: &PolicyContext,
) -> Decision {
    let d = |action, review, why: &str| Decision {
        action,
        review,
        rule: format!("{RULE}: {why}"),
    };
    if placement == Placement::Inserted {
        // No counterpart in the base: it cannot stay, whatever it is.
        return d(
            Action::Cut,
            false,
            &format!(
                "{} with no counterpart in the base video: removed (the output follows the base)",
                category.name()
            ),
        );
    }
    let over_dialogue = placement == Placement::OverDialogue;
    let removal = |why: &str| {
        if over_dialogue {
            d(
                Action::Keep,
                true,
                &format!(
                    "{why}; it overlaps translated dialogue, so muting would remove a Ukrainian line: review"
                ),
            )
        } else {
            d(Action::Mute, confidence == Confidence::Low, why)
        }
    };
    match category {
        Category::SponsorAd | Category::WebsiteVisit => {
            removal("commercial advertising is forbidden in every release")
        }
        Category::SubscribeRequest
        | Category::TelegramPromo
        | Category::SocialMediaPromo
        | Category::DonationRequest
        | Category::ChannelPromo => {
            if ctx.anime_mal {
                d(
                    Action::Mute,
                    true,
                    "studio self-promotion is only \"not recommended\" for anime with a MAL id: review",
                )
            } else {
                removal("studio self-promotion is forbidden for films and series")
            }
        }
        Category::VoiceoverCredit => {
            let total = ctx.credits_kept_secs + duration_secs;
            if ctx.credits_kept_count >= 2 || total > 30.0 {
                d(
                    Action::Keep,
                    true,
                    &format!(
                        "neutral credits are allowed up to 2 inserts and 30 s (this one would make {} insert(s), {total:.0} s): review",
                        ctx.credits_kept_count + 1
                    ),
                )
            } else if total > 15.0 {
                d(
                    Action::Keep,
                    false,
                    &format!(
                        "neutral credits allowed ({total:.0} s, above the recommended ≈ 15 s)"
                    ),
                )
            } else {
                d(Action::Keep, false, "neutral attribution is allowed")
            }
        }
        Category::MilitaryDonation => d(
            Action::Keep,
            true,
            "military fundraising is not covered by the rules: always a review item, never auto-removed",
        ),
        Category::Other => removal("promotional insert (other)"),
        Category::None if ctx.transcribed => d(
            Action::Keep,
            false,
            "Ukrainian voice where the original has no speech, but its transcript has no promotional words: kept (listed)",
        ),
        Category::None => d(
            Action::Keep,
            true,
            "Ukrainian voice where the original has no speech, not transcribed: review",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> PolicyContext {
        PolicyContext::default()
    }

    #[test]
    fn table() {
        let c = Confidence::High;
        let x = decide(Category::SponsorAd, c, Placement::OverMatched, 10.0, &ctx());
        assert_eq!((x.action, x.review), (Action::Mute, false));
        let x = decide(
            Category::SponsorAd,
            c,
            Placement::OverDialogue,
            10.0,
            &ctx(),
        );
        assert_eq!((x.action, x.review), (Action::Keep, true));
        let x = decide(
            Category::VoiceoverCredit,
            c,
            Placement::Inserted,
            8.0,
            &ctx(),
        );
        assert_eq!(x.action, Action::Cut);
        let x = decide(
            Category::VoiceoverCredit,
            c,
            Placement::OverMatched,
            8.0,
            &ctx(),
        );
        assert_eq!((x.action, x.review), (Action::Keep, false));
        let x = decide(
            Category::VoiceoverCredit,
            c,
            Placement::OverMatched,
            35.0,
            &ctx(),
        );
        assert!(x.review);
        let x = decide(
            Category::MilitaryDonation,
            c,
            Placement::OverMatched,
            5.0,
            &ctx(),
        );
        assert_eq!((x.action, x.review), (Action::Keep, true));
        let x = decide(
            Category::TelegramPromo,
            c,
            Placement::OverMatched,
            5.0,
            &ctx(),
        );
        assert_eq!((x.action, x.review), (Action::Mute, false));
        let anime = PolicyContext {
            anime_mal: true,
            ..ctx()
        };
        let x = decide(
            Category::TelegramPromo,
            c,
            Placement::OverMatched,
            5.0,
            &anime,
        );
        assert_eq!((x.action, x.review), (Action::Mute, true));
        let x = decide(
            Category::None,
            Confidence::Low,
            Placement::OverMatched,
            5.0,
            &ctx(),
        );
        assert_eq!((x.action, x.review), (Action::Keep, false));
        let blind = PolicyContext {
            transcribed: false,
            ..ctx()
        };
        let x = decide(
            Category::None,
            Confidence::Low,
            Placement::OverMatched,
            5.0,
            &blind,
        );
        assert_eq!((x.action, x.review), (Action::Keep, true));
        let x = decide(
            Category::SponsorAd,
            Confidence::Low,
            Placement::OverMatched,
            5.0,
            &ctx(),
        );
        assert_eq!((x.action, x.review), (Action::Mute, true));
    }
}
