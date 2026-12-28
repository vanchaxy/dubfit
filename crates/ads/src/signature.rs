//! Season signatures (ad detector 3).
//!
//! A signature is the chromaprint fingerprint (sync's `preset_test2`,
//! about 8 items per second) of a confirmed ad, jingle or credit from an
//! earlier episode. New episodes are searched by sliding it over the
//! episode's own fingerprint and scoring the mean bit error; studio
//! inserts repeat bit-identically across a season, so a match is near
//! certain while unrelated audio scores about 16 of 32 bits.

use serde::{Deserialize, Serialize};
use sync::fingerprint::{Fingerprint, fingerprint};

use crate::classify::Category;

/// Items dropped at each edge of a signature: chromaprint items depend on
/// a few seconds of context, which differs at the cut points.
const EDGE_ITEMS: usize = 8;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Signature {
    pub label: String,
    pub category: Category,
    /// Episode it was taken from.
    pub source_episode: String,
    /// Length of the original span (seconds).
    pub secs: f64,
    pub item_secs: f64,
    pub items: Vec<u32>,
}

impl Signature {
    /// Fingerprints `x` (mono at `rate`, the whole span) as a signature.
    pub fn from_audio(
        label: &str,
        category: Category,
        source_episode: &str,
        x: &[f32],
        rate: u32,
    ) -> Option<Signature> {
        let fp = fingerprint(x, rate);
        if fp.items.len() < 2 * EDGE_ITEMS + 16 {
            return None;
        }
        let items = fp.items[EDGE_ITEMS..fp.items.len() - EDGE_ITEMS].to_vec();
        Some(Signature {
            label: label.into(),
            category,
            source_episode: source_episode.into(),
            secs: x.len() as f64 / rate as f64,
            item_secs: fp.item_secs,
            items,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignatureHit {
    pub label: String,
    pub category: Category,
    /// Matched span in the searched signal's timeline (seconds, the full
    /// signature length).
    pub start: f64,
    pub end: f64,
    /// Mean differing bits (0–32) at the match.
    pub bit_error: f64,
}

/// Mean differing bits of `sig` placed at item `at` of `fp`.
fn ber(fp: &[u32], sig: &[u32], at: usize) -> f64 {
    let n = sig.len();
    let bits: u32 = fp[at..at + n]
        .iter()
        .zip(sig)
        .map(|(a, b)| (a ^ b).count_ones())
        .sum();
    bits as f64 / n as f64
}

/// Finds every occurrence of `sig` in `fp` with a mean bit error at or
/// below `max_ber` (non-overlapping, best first).
pub fn find_signature(fp: &Fingerprint, sig: &Signature, max_ber: f64) -> Vec<SignatureHit> {
    let n = sig.items.len();
    if n == 0 || fp.items.len() < n {
        return vec![];
    }
    let scores: Vec<f64> = (0..=fp.items.len() - n)
        .map(|k| ber(&fp.items, &sig.items, k))
        .collect();
    let mut order: Vec<usize> = (0..scores.len())
        .filter(|&k| scores[k] <= max_ber)
        .collect();
    order.sort_by(|&a, &b| scores[a].total_cmp(&scores[b]));
    let mut taken: Vec<usize> = Vec::new();
    let mut hits = Vec::new();
    for k in order {
        if taken.iter().any(|&t| t.abs_diff(k) < n) {
            continue;
        }
        taken.push(k);
        // Item k of `fp` is item EDGE_ITEMS of the original span.
        let start = (k as f64 - EDGE_ITEMS as f64) * fp.item_secs;
        hits.push(SignatureHit {
            label: sig.label.clone(),
            category: sig.category,
            start: start.max(0.0),
            end: start + sig.secs,
            bit_error: scores[k],
        });
    }
    hits.sort_by(|a, b| a.start.total_cmp(&b.start));
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Noise plus a random "melody" (a new tone every 0.25 s), so the
    /// chroma features differ between seeds.
    fn noise(n: usize, seed: u64) -> Vec<f32> {
        let mut s = seed;
        let mut rnd = move || {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (s >> 33) as f32 / (1u64 << 31) as f32
        };
        let mut f = 440.0f32;
        let mut ph = 0.0f32;
        (0..n)
            .map(|i| {
                if i % 2000 == 0 {
                    f = 110.0 * 2f32.powf((rnd() * 36.0).floor() / 12.0);
                }
                ph += 2.0 * std::f32::consts::PI * f / 8000.0;
                0.1 * (rnd() - 0.5) + 0.3 * ph.sin()
            })
            .collect()
    }

    #[test]
    fn finds_an_inserted_jingle() {
        let rate = 8000;
        let jingle = noise(rate * 12, 7);
        let mut ep = noise(rate * 60, 1);
        let at = rate * 23;
        ep[at..at + jingle.len()].copy_from_slice(&jingle);
        let sig = Signature::from_audio(
            "jingle",
            Category::ChannelPromo,
            "e01",
            &jingle,
            rate as u32,
        )
        .unwrap();
        let fp = fingerprint(&ep, rate as u32);
        let hits = find_signature(&fp, &sig, 9.0);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert!((hits[0].start - 23.0).abs() < 0.3, "{:?}", hits[0]);
        assert!(hits[0].bit_error < 5.0);
        // Absent from unrelated audio.
        let other = fingerprint(&noise(rate * 60, 99), rate as u32);
        assert!(find_signature(&other, &sig, 9.0).is_empty());
    }
}
