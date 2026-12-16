use super::*;

#[test]
fn literal_result_only_highlights_the_original_match_after_compaction() {
    let text = "alpha beta / alpha  beta";
    for (phrase, expected) in [("alpha  beta", 13..23), ("alpha beta", 0..10)] {
        let mut matches = excerpt_query(&[phrase.to_owned()], false).ranges(text, 512);
        assert_eq!(
            compact_excerpt(text, &mut matches),
            "alpha beta / alpha beta"
        );
        assert_eq!(matches, [expected]);
    }
}

#[test]
fn compact_excerpt_keeps_overlapping_unicode_matches_and_the_next_hit() {
    // Lowercasing İ yields i + combining dot. The first two matches share the middle İ.
    for (text, phrase, expected) in [
        ("  İ İ İ / İ İ", "\u{0307} i", "İ İ İ / İ İ"),
        ("İxİxİ  /  İxİ", "\u{0307}xi", "İxİxİ / İxİ"),
    ] {
        let mut matches = excerpt_query(&[phrase.to_owned()], false).ranges(text, 512);
        assert_eq!(compact_excerpt(text, &mut matches), expected);
        assert_eq!(matches, [0..5, 3..8, 11..16]);
    }
}

#[test]
fn compact_excerpt_preserves_unicode_matches_in_both_modes() {
    let text = "  İci\n  Été\tTerminal et ÉTÉ  Terminal  ";
    for (ranked, terms, expected) in [
        (false, vec!["été  terminal".into()], vec!["ÉTÉ Terminal"]),
        (
            true,
            terms("été terminal"),
            vec!["Été", "Terminal", "ÉTÉ", "Terminal"],
        ),
    ] {
        let mut matches = excerpt_query(&terms, ranked).ranges(text, 8);
        let normalized = compact_excerpt(text, &mut matches);
        assert_eq!(normalized, "İci Été Terminal et ÉTÉ Terminal");
        let found: Vec<_> = matches.into_iter().map(|r| &normalized[r]).collect();
        assert_eq!(found, expected);
    }
}
