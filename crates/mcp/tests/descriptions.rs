//! Tool descriptions use the app's own words: no internal names (the
//! analysis' match map, the edit list's short name in the code, the
//! treatment value for "keep as is"), no requirement IDs, and no wording
//! that no longer holds.

/// Phrases a description must not contain, each with why.
const BANNED: &[(&str, &str)] = &[
    (
        "never time-stretched",
        "tempo is used where the source itself was tempo-changed",
    ),
    ("MatchMap", "say \"matched sections\""),
    ("EDL", "say \"edit list\""),
    (
        "pass_through",
        "say \"keep as is\"; the value is in the schema",
    ),
    ("pass-through", "say \"keep as is\""),
    ("Fill item", "say \"fill\""),
    ("residual dub", "describe it in words"),
];

#[test]
fn descriptions_use_the_apps_words_and_current_behaviour() {
    let mut bad = Vec::new();
    for t in mcp::tools() {
        let d = t.description.as_deref().unwrap_or_default();
        for (phrase, why) in BANNED {
            if d.contains(phrase) {
                bad.push(format!("{}: \"{phrase}\" ({why})", t.name));
            }
        }
        // Requirement IDs (`ABC-123`) mean nothing to the reader.
        let words: Vec<&str> = d
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .collect();
        for w in words {
            if let Some((head, num)) = w.split_once('-')
                && (2..=4).contains(&head.len())
                && head.chars().all(|c| c.is_ascii_uppercase())
                && num.len() == 3
                && num.chars().all(|c| c.is_ascii_digit())
            {
                bad.push(format!("{}: requirement ID {w}", t.name));
            }
        }
        assert!(!d.trim().is_empty(), "{} has no description", t.name);
    }
    assert!(bad.is_empty(), "descriptions to fix:\n{}", bad.join("\n"));
}

#[test]
fn speed_segments_says_tempo_is_used_for_tempo_changed_sources() {
    let t = mcp::tools()
        .into_iter()
        .find(|t| t.name == "speed_segments")
        .expect("speed_segments is a tool");
    let d = t.description.as_deref().unwrap_or_default();
    assert!(d.contains("tempo part"), "{d}");
    assert!(
        d.contains("tempo-changed (pitch preserved) gets tempo"),
        "{d}"
    );
}
