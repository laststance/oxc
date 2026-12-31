//! `check` of `language-tags`, which `jsx_a11y/lang` calls.

use cow_utils::CowUtils;

use super::language_tags_data::{LISTED_TAGS, SUBTAGS, SUPPRESSED_SCRIPTS};
use crate::eslint_parity::source_code::is_whitespace;

const LANGUAGE: u16 = 1;
const EXTLANG: u16 = 2;
const SCRIPT: u16 = 4;
const REGION: u16 = 8;
const VARIANT: u16 = 16;
/// `index.json` numbers one of the kinds 0, which `if (types.language)` reads as missing.
const NUMBERED_ZERO: u16 = 1024;

/// What a code is, or `None` for a code that the registry lacks.
fn kinds(code: &str) -> Option<u16> {
    // The original looks codes up in a plain object, which has these two keys as well
    if code == "constructor" || code == "__proto__" {
        return Some(0);
    }
    SUBTAGS.binary_search_by_key(&code, |&(code, _)| code).ok().map(|at| SUBTAGS[at].1)
}

/// `tags(tag).valid()`.
pub fn is_valid_language_tag(tag: &str) -> bool {
    let tag = tag.trim_matches(is_whitespace).cow_to_lowercase();
    if let Ok(at) = LISTED_TAGS.binary_search_by_key(&tag.as_ref(), |&(tag, _)| tag) {
        return !LISTED_TAGS[at].1;
    }
    let codes: Vec<&str> = tag.split('-').collect();
    // A code of one character starts an extension, whose parts only have a length limit
    let length = |code: &str| code.encode_utf16().count();
    let end = codes.iter().position(|code| length(code) < 2).unwrap_or(codes.len());
    if codes[end..].iter().any(|code| length(code) > 8)
        || codes[..end].iter().any(|code| kinds(code).is_none())
    {
        return false;
    }
    // `subtags()`: which kind each code is taken as
    let mut subtags: Vec<(u16, &str)> = vec![];
    for (i, code) in codes[..end].iter().enumerate() {
        let Some(found) = kinds(code) else { continue };
        let is = |kind: u16| found & kind != 0;
        let truthy = |kind: u16| is(kind) && !(kind == LANGUAGE && is(NUMBERED_ZERO));
        let kind = if i == 0 && is(LANGUAGE) {
            Some(LANGUAGE)
        } else {
            let choices: &[u16] = match length(code) {
                2 => &[REGION, LANGUAGE],
                3 => &[REGION, EXTLANG, LANGUAGE],
                4 => &[VARIANT, SCRIPT],
                _ => &[VARIANT],
            };
            choices.iter().copied().find(|&kind| truthy(kind))
        };
        if let Some(kind) = kind {
            subtags.push((kind, code));
        }
    }
    let Some(&(LANGUAGE, language)) = subtags.first() else { return false };
    let mut seen = 0;
    for &(kind, code) in &subtags {
        // Bit 5 to 9 say which kind is deprecated
        if kinds(code).is_some_and(|found| found & (kind << 5) != 0) {
            return false;
        }
        // A second subtag of a kind is wrong, and the original calls every second variant a
        // duplicate
        if seen & kind != 0 {
            return false;
        }
        seen |= kind;
        if kind == SCRIPT
            && SUPPRESSED_SCRIPTS
                .binary_search_by_key(&language, |&(language, _)| language)
                .is_ok_and(|at| SUPPRESSED_SCRIPTS[at].1 == code)
        {
            return false;
        }
    }
    subtags.is_sorted_by_key(|&(kind, _)| match kind {
        LANGUAGE => 0,
        EXTLANG => 1,
        SCRIPT => 2,
        REGION => 3,
        _ => 4,
    })
}
