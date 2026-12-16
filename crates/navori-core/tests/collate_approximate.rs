//! `compare_approximate` against ICU root's answers, recorded from Node's `Intl.Collator("en")` over
//! random words of ASCII, punctuation and the Latin-1 / Latin Extended-A letters.

#![allow(clippy::expect_used, reason = "test assertions")]

use std::cmp::Ordering;

use navori_core::collate::compare_approximate;

/// `[left, right, sign]`, recorded by `Math.sign(collator.compare(left, right))`.
const PAIRS: &str = include_str!("fixtures/collate_pairs.json");

fn sign(order: Ordering) -> i32 {
    match order {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    }
}

#[test]
fn the_recorded_pairs_order_like_icu_root() {
    let pairs: Vec<(String, String, i32)> = serde_json::from_str(PAIRS).expect("fixture");
    assert!(pairs.len() >= 1000);
    for (a, b, expected) in &pairs {
        assert_eq!(sign(compare_approximate(a, b)), *expected, "{a:?} vs {b:?}");
    }
}

#[test]
fn base_letters_come_first_then_accents_then_case_then_code_units() {
    // Base letters decide before accents: `ñandú` sits between `nz` and `o`-words by `n`.
    assert_eq!(compare_approximate("ñandú", "zeta"), Ordering::Less);
    assert_eq!(compare_approximate("nz", "ñ"), Ordering::Greater);
    // Same base letters: the accent, then lower case first.
    assert_eq!(compare_approximate("e", "é"), Ordering::Less);
    assert_eq!(compare_approximate("é", "è"), Ordering::Less);
    assert_eq!(compare_approximate("a", "A"), Ordering::Less);
    // Every key equal: the UTF-16 code units.
    assert_eq!(compare_approximate("ae", "æ"), Ordering::Less);
    assert_eq!(compare_approximate("x", "x"), Ordering::Equal);
}

// Divergence: scan-locale-collation
#[test]
fn the_locale_tailoring_is_not_reproduced() {
    // ICU root puts `aa` before `z`; a Danish default locale tailors `aa` after `z`. The
    // approximation ignores the locale, so `scan` under `LANG=da_DK` orders differently from the TS.
    assert_eq!(compare_approximate("apps/aa", "apps/z"), Ordering::Less);
}
