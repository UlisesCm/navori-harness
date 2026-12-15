//! `String.prototype.localeCompare` under Node's default ICU collator, for the one shape the port
//! reproduces exactly: printable ASCII text under a default locale whose collation of ASCII is
//! CLDR root's (`und`, `en`, `es`, `C`, `POSIX`). Anything else is `None` and the caller stops
//! unmodeled.
//!
//! In CLDR root, printable ASCII has non-ignorable primary weights in the order of [`PRIMARY`]
//! (each letter shares one weight across cases), uniform secondary weights, and a tertiary weight
//! that puts lowercase before uppercase. A comparison is therefore the primary sequences first and,
//! when those tie, the case sequence.

use std::cmp::Ordering;

use crate::process::Env;

/// Printable ASCII in CLDR root order; a letter's lowercase and uppercase forms are adjacent and
/// share a primary weight. Generated from Node 24's ICU and checked by
/// `scripts/js/rust-oracle/tools-tables.mjs`.
const PRIMARY: &str = " _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$0123456789aAbBcCdDeEfFgGhHiIjJkKlLmMnNoOpPqQrRsStTuUvVwWxXyYzZ";

/// Whether Node's default collator orders ASCII like CLDR root. ICU takes the default locale from
/// the first of `LC_ALL`, `LC_MESSAGES` and `LANG` that is set (an empty one counts), and `es`
/// tailors only `ñ`.
#[must_use]
pub fn default_locale_modeled(env: &Env) -> bool {
    let value = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|name| {
        env.iter()
            .rev()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.to_str())
    });
    let Some(value) = value else {
        return true;
    };
    let Some(value) = value else {
        return false;
    };
    if matches!(value, "" | "C" | "POSIX" | "C.UTF-8" | "C.utf8") {
        return true;
    }
    ["en", "es"].iter().any(|language| {
        value
            .strip_prefix(language)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['_', '.', '@', '-']))
    })
}

/// `(primary, uppercase)` of a printable ASCII character.
fn weight(c: char) -> Option<(usize, bool)> {
    let index = PRIMARY.find(c)?;
    // Letters occupy pairs: `a` at an even offset from `a`'s index, `A` right after it.
    let letters = PRIMARY.find('a')?;
    if index >= letters {
        let offset = index - letters;
        return Some((letters + offset / 2, offset % 2 == 1));
    }
    Some((index, false))
}

/// `a.localeCompare(b)` for printable ASCII; `None` for any other character.
#[must_use]
pub fn compare_ascii(a: &str, b: &str) -> Option<Ordering> {
    let weights = |text: &str| text.chars().map(weight).collect::<Option<Vec<_>>>();
    let (left, right) = (weights(a)?, weights(b)?);
    let primary = left.iter().map(|w| w.0).cmp(right.iter().map(|w| w.0));
    Some(primary.then_with(|| left.iter().map(|w| w.1).cmp(right.iter().map(|w| w.1))))
}

/// Latin-1 and Latin Extended-A letters that decompose (NFD) to an ASCII letter and one combining
/// mark: `(char, base letter, mark rank)`, ascending by char. The rank is the mark's secondary
/// weight in ICU root (acute 1, grave 2, breve 3, circumflex 4, caron 5, ring 6, diaeresis 7, double
/// acute 8, tilde 9, dot above 10, cedilla 11, ogonek 12, macron 13). Generated from Node's NFD and
/// its collator.
const DECOMPOSED: &[(char, char, u8)] = &[
    ('\u{c0}', 'A', 2),
    ('\u{c1}', 'A', 1),
    ('\u{c2}', 'A', 4),
    ('\u{c3}', 'A', 9),
    ('\u{c4}', 'A', 7),
    ('\u{c5}', 'A', 6),
    ('\u{c7}', 'C', 11),
    ('\u{c8}', 'E', 2),
    ('\u{c9}', 'E', 1),
    ('\u{ca}', 'E', 4),
    ('\u{cb}', 'E', 7),
    ('\u{cc}', 'I', 2),
    ('\u{cd}', 'I', 1),
    ('\u{ce}', 'I', 4),
    ('\u{cf}', 'I', 7),
    ('\u{d1}', 'N', 9),
    ('\u{d2}', 'O', 2),
    ('\u{d3}', 'O', 1),
    ('\u{d4}', 'O', 4),
    ('\u{d5}', 'O', 9),
    ('\u{d6}', 'O', 7),
    ('\u{d9}', 'U', 2),
    ('\u{da}', 'U', 1),
    ('\u{db}', 'U', 4),
    ('\u{dc}', 'U', 7),
    ('\u{dd}', 'Y', 1),
    ('\u{e0}', 'a', 2),
    ('\u{e1}', 'a', 1),
    ('\u{e2}', 'a', 4),
    ('\u{e3}', 'a', 9),
    ('\u{e4}', 'a', 7),
    ('\u{e5}', 'a', 6),
    ('\u{e7}', 'c', 11),
    ('\u{e8}', 'e', 2),
    ('\u{e9}', 'e', 1),
    ('\u{ea}', 'e', 4),
    ('\u{eb}', 'e', 7),
    ('\u{ec}', 'i', 2),
    ('\u{ed}', 'i', 1),
    ('\u{ee}', 'i', 4),
    ('\u{ef}', 'i', 7),
    ('\u{f1}', 'n', 9),
    ('\u{f2}', 'o', 2),
    ('\u{f3}', 'o', 1),
    ('\u{f4}', 'o', 4),
    ('\u{f5}', 'o', 9),
    ('\u{f6}', 'o', 7),
    ('\u{f9}', 'u', 2),
    ('\u{fa}', 'u', 1),
    ('\u{fb}', 'u', 4),
    ('\u{fc}', 'u', 7),
    ('\u{fd}', 'y', 1),
    ('\u{ff}', 'y', 7),
    ('\u{100}', 'A', 13),
    ('\u{101}', 'a', 13),
    ('\u{102}', 'A', 3),
    ('\u{103}', 'a', 3),
    ('\u{104}', 'A', 12),
    ('\u{105}', 'a', 12),
    ('\u{106}', 'C', 1),
    ('\u{107}', 'c', 1),
    ('\u{108}', 'C', 4),
    ('\u{109}', 'c', 4),
    ('\u{10a}', 'C', 10),
    ('\u{10b}', 'c', 10),
    ('\u{10c}', 'C', 5),
    ('\u{10d}', 'c', 5),
    ('\u{10e}', 'D', 5),
    ('\u{10f}', 'd', 5),
    ('\u{112}', 'E', 13),
    ('\u{113}', 'e', 13),
    ('\u{114}', 'E', 3),
    ('\u{115}', 'e', 3),
    ('\u{116}', 'E', 10),
    ('\u{117}', 'e', 10),
    ('\u{118}', 'E', 12),
    ('\u{119}', 'e', 12),
    ('\u{11a}', 'E', 5),
    ('\u{11b}', 'e', 5),
    ('\u{11c}', 'G', 4),
    ('\u{11d}', 'g', 4),
    ('\u{11e}', 'G', 3),
    ('\u{11f}', 'g', 3),
    ('\u{120}', 'G', 10),
    ('\u{121}', 'g', 10),
    ('\u{122}', 'G', 11),
    ('\u{123}', 'g', 11),
    ('\u{124}', 'H', 4),
    ('\u{125}', 'h', 4),
    ('\u{128}', 'I', 9),
    ('\u{129}', 'i', 9),
    ('\u{12a}', 'I', 13),
    ('\u{12b}', 'i', 13),
    ('\u{12c}', 'I', 3),
    ('\u{12d}', 'i', 3),
    ('\u{12e}', 'I', 12),
    ('\u{12f}', 'i', 12),
    ('\u{130}', 'I', 10),
    ('\u{134}', 'J', 4),
    ('\u{135}', 'j', 4),
    ('\u{136}', 'K', 11),
    ('\u{137}', 'k', 11),
    ('\u{139}', 'L', 1),
    ('\u{13a}', 'l', 1),
    ('\u{13b}', 'L', 11),
    ('\u{13c}', 'l', 11),
    ('\u{13d}', 'L', 5),
    ('\u{13e}', 'l', 5),
    ('\u{143}', 'N', 1),
    ('\u{144}', 'n', 1),
    ('\u{145}', 'N', 11),
    ('\u{146}', 'n', 11),
    ('\u{147}', 'N', 5),
    ('\u{148}', 'n', 5),
    ('\u{14c}', 'O', 13),
    ('\u{14d}', 'o', 13),
    ('\u{14e}', 'O', 3),
    ('\u{14f}', 'o', 3),
    ('\u{150}', 'O', 8),
    ('\u{151}', 'o', 8),
    ('\u{154}', 'R', 1),
    ('\u{155}', 'r', 1),
    ('\u{156}', 'R', 11),
    ('\u{157}', 'r', 11),
    ('\u{158}', 'R', 5),
    ('\u{159}', 'r', 5),
    ('\u{15a}', 'S', 1),
    ('\u{15b}', 's', 1),
    ('\u{15c}', 'S', 4),
    ('\u{15d}', 's', 4),
    ('\u{15e}', 'S', 11),
    ('\u{15f}', 's', 11),
    ('\u{160}', 'S', 5),
    ('\u{161}', 's', 5),
    ('\u{162}', 'T', 11),
    ('\u{163}', 't', 11),
    ('\u{164}', 'T', 5),
    ('\u{165}', 't', 5),
    ('\u{168}', 'U', 9),
    ('\u{169}', 'u', 9),
    ('\u{16a}', 'U', 13),
    ('\u{16b}', 'u', 13),
    ('\u{16c}', 'U', 3),
    ('\u{16d}', 'u', 3),
    ('\u{16e}', 'U', 6),
    ('\u{16f}', 'u', 6),
    ('\u{170}', 'U', 8),
    ('\u{171}', 'u', 8),
    ('\u{172}', 'U', 12),
    ('\u{173}', 'u', 12),
    ('\u{174}', 'W', 4),
    ('\u{175}', 'w', 4),
    ('\u{176}', 'Y', 4),
    ('\u{177}', 'y', 4),
    ('\u{178}', 'Y', 7),
    ('\u{179}', 'Z', 1),
    ('\u{17a}', 'z', 1),
    ('\u{17b}', 'Z', 10),
    ('\u{17c}', 'z', 10),
    ('\u{17d}', 'Z', 5),
    ('\u{17e}', 'z', 5),
];

/// Letters with a stroke or bar: the base letter and a mark rank after the combining marks.
const STROKED: &[(char, char, u8)] = &[
    ('\u{d8}', 'O', 14),
    ('\u{f8}', 'o', 14),
    ('\u{110}', 'D', 15),
    ('\u{111}', 'd', 15),
    ('\u{d0}', 'D', 16),
    ('\u{f0}', 'd', 16),
    ('\u{141}', 'L', 17),
    ('\u{142}', 'l', 17),
    ('\u{126}', 'H', 18),
    ('\u{127}', 'h', 18),
    ('\u{17f}', 's', 19),
    ('\u{13f}', 'L', 20),
    ('\u{140}', 'l', 20),
];

/// Letters with a primary weight of their own, right after another letter's: `(char, letter, upper)`.
const AFTER: &[(char, char, bool)] = &[
    ('\u{14b}', 'n', false),
    ('\u{14a}', 'n', true),
    ('\u{167}', 't', false),
    ('\u{166}', 't', true),
    ('\u{131}', 'i', false),
    ('\u{138}', 'q', false),
    ('\u{fe}', 'z', false),
    ('\u{de}', 'z', true),
];

/// Ligatures that expand to two letters.
const EXPANDED: &[(char, &str)] = &[
    ('\u{c6}', "AE"),
    ('\u{e6}', "ae"),
    ('\u{152}', "OE"),
    ('\u{153}', "oe"),
    ('\u{df}', "ss"),
    ('\u{132}', "IJ"),
    ('\u{133}', "ij"),
];

/// One collation element: primary (base letter), secondary (accent), tertiary (upper case).
type Element = (u32, u8, bool);

/// The elements of `c`: ASCII by [`weight`], the table letters by base letter and accent, every
/// other character by case-folded code point after all of them.
fn elements(c: char, out: &mut Vec<Element>) {
    if c.is_ascii() {
        // Control characters (no weight) are ignorable.
        if let Some((primary, upper)) = weight(c) {
            out.push((0x100 + 2 * primary as u32, 0, upper));
        }
        return;
    }
    if let Ok(at) = DECOMPOSED.binary_search_by_key(&c, |row| row.0) {
        let (_, base, mark) = DECOMPOSED[at];
        push_letter(base, mark, out);
        return;
    }
    if let Some((_, base, mark)) = STROKED.iter().find(|row| row.0 == c) {
        push_letter(*base, *mark, out);
        return;
    }
    if let Some((_, letter, upper)) = AFTER.iter().find(|row| row.0 == c)
        && let Some((primary, _)) = weight(*letter)
    {
        out.push((0x100 + 2 * primary as u32 + 1, 0, *upper));
        return;
    }
    if let Some((_, letters)) = EXPANDED.iter().find(|row| row.0 == c) {
        letters
            .chars()
            .for_each(|letter| push_letter(letter, 0, out));
        return;
    }
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(folded), None) if folded != c => out.push((0x10000 + folded as u32, 0, true)),
        _ => out.push((0x10000 + c as u32, 0, false)),
    }
}

fn push_letter(base: char, mark: u8, out: &mut Vec<Element>) {
    let upper = base.is_ascii_uppercase();
    let lower = base.to_ascii_lowercase();
    if let Some((primary, _)) = weight(lower) {
        out.push((0x100 + 2 * primary as u32, mark, upper));
    }
}

/// An approximation of `a.localeCompare(b)` under ICU root for any text, with no locale tailoring:
/// the base letters first (NFD without combining marks, case folded), then the accents, then case
/// with lower case first, and finally the UTF-16 code units. Exact for printable ASCII (it is
/// [`compare_ascii`]'s order) and for the Latin-1 and Latin Extended-A letters in the tables above;
/// any other non-ASCII character is placed by code point after the letters, and the locale
/// tailorings (Danish `aa`, Swedish `å`, Spanish `ñ`...) are not reproduced.
#[must_use]
pub fn compare_approximate(a: &str, b: &str) -> Ordering {
    let keys = |text: &str| {
        let mut out = Vec::new();
        text.chars().for_each(|c| elements(c, &mut out));
        out
    };
    let (left, right) = (keys(a), keys(b));
    left.iter()
        .map(|e| e.0)
        .cmp(right.iter().map(|e| e.0))
        .then_with(|| left.iter().map(|e| e.1).cmp(right.iter().map(|e| e.1)))
        .then_with(|| left.iter().map(|e| e.2).cmp(right.iter().map(|e| e.2)))
        .then_with(|| a.encode_utf16().cmp(b.encode_utf16()))
}

/// `a.localeCompare(b)` for any text: exact [`compare_ascii`] when the default locale is modeled
/// (`modeled`, from [`default_locale_modeled`]) and both texts are printable ASCII, otherwise
/// [`compare_approximate`] (no locale tailoring; deterministic and total).
#[must_use]
pub fn compare_for_locale(modeled: bool, a: &str, b: &str) -> Ordering {
    if modeled && let Some(order) = compare_ascii(a, b) {
        return order;
    }
    compare_approximate(a, b)
}

/// `items.sort((a, b) => key(a).localeCompare(key(b)))` with [`compare_for_locale`]; stable like
/// `Array.prototype.sort`.
pub fn sort_by_locale<T>(items: &mut [T], key: impl Fn(&T) -> &str, env: &Env) {
    let modeled = default_locale_modeled(env);
    items.sort_by(|a, b| compare_for_locale(modeled, key(a), key(b)));
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::{compare_for_locale, default_locale_modeled, sort_by_locale};

    // Divergence: scan-locale-collation
    #[test]
    fn locale_sort_is_exact_for_ascii_and_total_otherwise() {
        let danish = vec![("LANG".into(), "da_DK.UTF-8".into())];
        let mut items = vec!["b", "ñ", "A", "a"];
        sort_by_locale(&mut items, |s| s, &[]);
        assert_eq!(items, ["a", "A", "b", "ñ"]);
        let mut items = vec!["b", "ñ", "a"];
        sort_by_locale(&mut items, |s| s, &danish);
        assert_eq!(items, ["a", "b", "ñ"]);
        assert!(compare_for_locale(false, "a", "B").is_lt());
    }

    // Covers: R56
    #[test]
    fn the_default_locale_follows_lc_all_lc_messages_and_lang() {
        let env = |pairs: &[(&str, &str)]| -> Vec<(OsString, OsString)> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect()
        };
        for (pairs, modeled) in [
            (&[][..], true),
            (&[("LANG", "es_MX.UTF-8")][..], true),
            (&[("LANG", "en")][..], true),
            (&[("LANG", "da_DK.UTF-8")][..], false),
            (&[("LC_ALL", "C"), ("LANG", "da_DK.UTF-8")][..], true),
            (&[("LC_ALL", ""), ("LANG", "da_DK.UTF-8")][..], true),
            (&[("LC_MESSAGES", "sv_SE"), ("LANG", "en_US")][..], false),
            (&[("LC_COLLATE", "da_DK"), ("LANG", "en_US")][..], true),
            (&[("LANG", "eng")][..], false),
        ] {
            assert_eq!(default_locale_modeled(&env(pairs)), modeled, "{pairs:?}");
        }
    }
}
