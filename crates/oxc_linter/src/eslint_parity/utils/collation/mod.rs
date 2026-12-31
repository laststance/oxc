//! `localeCompare` and `Intl.Collator` of JavaScript, for rules that sort names with them.
//!
//! `order.txt` holds the characters in the order that Node 24 (ICU 78) gives them.
//! `tasks/eslint_parity/record-collation.mjs` writes it from `Intl.Collator`, so nobody has to keep a
//! table of accents. A line break divides letters, U+F8FE divides accents of one letter, and U+F8FF
//! divides cases of it. The first line holds the accents that stand alone.
//!
//! The lines behind U+F8FC hold characters that sort like other text, such as `æ` like `ae`, or like
//! none. The signs behind such a character say whether it differs from that text in its accent or its
//! case. Of two characters with the same text, the later one has more signs.
//!
//! Characters that sort by their numbers follow behind a second U+F8FC, as pairs of the first and the
//! last of a run. Most of them are Chinese. The ones outside of the basic plane are missing, so they
//! come behind all others here. ICU sorts them between the rest by radical and stroke.

use std::{borrow::Cow, cmp::Ordering, iter::Peekable, str::Chars, sync::LazyLock};

use icu_normalizer::ComposingNormalizerBorrowed;
use rustc_hash::FxHashMap;

use super::{ecma_regex::EcmaRegex, js_text::half_of};

/// What the collator compares: the letter first, then the accent, then the case.
#[derive(Debug, Clone, Copy)]
struct Weight {
    /// Zero for an accent that stands alone, which decides nothing on this level.
    letter: (u32, u32),
    accent: u32,
    case: u32,
}

struct Order {
    weights: FxHashMap<char, Weight>,
    /// Characters that sort like other text, or like none, with the sign and that text.
    wide: FxHashMap<char, &'static str>,
    /// Characters that sort by their numbers: first, last, and how many come before.
    runs: Vec<(char, char, u32)>,
}

const ACCENT: char = '\u{f8fe}';
const CASE: char = '\u{f8ff}';
const SECTION: &str = "\n\u{f8fc}\n";
/// Tabs and line breaks come before everything else. The file does not have them.
const LINE_BREAKS: u32 = 1;

static ORDER: LazyLock<Order> = LazyLock::new(|| {
    let mut sections = include_str!("order.txt").split(SECTION);
    let mut section = || sections.next().unwrap_or_default();
    let (letters, wide, runs) = (section(), section(), section());
    let mut weights = FxHashMap::default();
    for (line_number, line) in (0..).zip(letters.split('\n')) {
        // The first line holds the accents that stand alone. Each of them counts more than no accent
        let (letter, first) =
            if line_number == 0 { (0, 1) } else { (line_number + LINE_BREAKS, 0) };
        for (accent, group) in (first..).zip(line.split(ACCENT)) {
            for (case, chars) in (0..).zip(group.split(CASE)) {
                let weight = Weight { letter: (letter, 0), accent, case };
                weights.extend(chars.chars().map(|char| (char, weight)));
            }
        }
    }
    let wide = wide.lines().filter_map(|line| {
        let first = line.chars().next()?;
        Some((first, &line[first.len_utf8()..]))
    });
    let mut ends = runs.trim_end().chars();
    let mut runs = vec![];
    let mut count = 0;
    while let (Some(first), Some(last)) = (ends.next(), ends.next()) {
        runs.push((first, last, count));
        count += u32::from(last) - u32::from(first) + 1;
    }
    // Sorted by character, to search in it
    runs.sort_unstable();
    Order { weights, wide: wide.collect(), runs }
});

/// What a language sorts in another way than English does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Language {
    Czech,
    Slovak,
    Other,
}

/// The text with one character for each letter and the combining marks behind it, where there is one.
///
/// Both comparisons read names through it, because `c\u{30c}` sorts like `č`.
fn compose(text: &str) -> Cow<'_, str> {
    ComposingNormalizerBorrowed::new_nfc().normalize(text)
}

/// `one.localeCompare(other, locale)`. Czech and Slovak have letters of their own, such as `ch` and
/// `č`. All other languages are read as English, which is also what `"auto"` gets.
///
/// A letter with a combining mark behind it is the same as the one character for both. Only a sign that
/// nobody sees, such as U+00AD, keeps the two apart here if it stands in between.
///
/// Every rule that sorts names like `localeCompare` calls it, with `"en"` where the original gives
/// no locale.
pub fn locale_compare(one: &str, other: &str, locale: &str) -> Ordering {
    let language = match locale.split(['-', '_']).next().unwrap_or_default() {
        language if language.eq_ignore_ascii_case("cs") => Language::Czech,
        language if language.eq_ignore_ascii_case("sk") => Language::Slovak,
        _ => Language::Other,
    };
    let (one, other) = (weights(&compose(one), language), weights(&compose(other), language));
    let letters = |weights: &[Weight]| -> Vec<(u32, u32)> {
        weights.iter().map(|weight| weight.letter).filter(|letter| letter.0 > 0).collect()
    };
    let level = |weights: &[Weight], pick: fn(&Weight) -> u32| -> Vec<u32> {
        weights.iter().map(pick).collect()
    };
    letters(&one)
        .cmp(&letters(&other))
        .then_with(|| level(&one, |it| it.accent).cmp(&level(&other, |it| it.accent)))
        .then_with(|| level(&one, |it| it.case).cmp(&level(&other, |it| it.case)))
}

/// The digits that a number consists of. `²`, `①` and `〇` are none, although they sort like digits.
static DECIMAL_DIGIT: LazyLock<Option<EcmaRegex>> =
    LazyLock::new(|| EcmaRegex::new(r"\p{Nd}", "u").ok());

fn is_decimal_digit(char: char) -> bool {
    char.is_ascii_digit()
        || DECIMAL_DIGIT.as_ref().is_some_and(|digit| digit.is_match(char.encode_utf8(&mut [0; 4])))
}

/// `new Intl.Collator('en', { numeric: true, sensitivity: 'base' }).compare(one, other)`.
///
/// Accents and cases do not count, and a run of digits counts as one number, so `a10` comes behind
/// `A9`. `typescript/sort-type-constituents` calls it.
pub fn compare_base_numeric(one: &str, other: &str) -> Ordering {
    // Each letter with the digits of the number that stands there. The longer number is larger
    type Key = ((u32, u32), usize, Vec<u32>);
    let keys = |text: &str| -> Vec<Key> {
        let line_of = |digit: char| ORDER.weights[&digit].letter.0;
        let digits = line_of('0')..=line_of('9');
        let mut keys: Vec<Key> = vec![];
        let mut is_in_number = false;
        let text = compose(text);
        let mut rest = &*text;
        while let Some(char) = rest.chars().next() {
            let next = rest[char.len_utf8()..].chars().next();
            let consonant = next.filter(|next| is_in_front_of_consonant(char, *next));
            let length = char.len_utf8() + consonant.map_or(0, char::len_utf8);
            let weights = weights(&rest[..length], Language::Other);
            rest = &rest[length..];
            let mut letters =
                weights.iter().map(|weight| weight.letter).filter(|letter| letter.0 > 0).peekable();
            // An accent that stands alone, or a sign that nobody sees, ends a number too
            is_in_number &= letters.peek().is_some();
            for mut letter in letters {
                let is_digit = digits.contains(&letter.0);
                // `²` and `①` are no part of a number, and come behind all numbers
                if !is_digit || !is_decimal_digit(char) {
                    letter.1 = letter.1.max(u32::from(is_digit));
                    is_in_number = false;
                    keys.push((letter, 0, vec![]));
                    continue;
                }
                if !is_in_number {
                    is_in_number = true;
                    keys.push(((*digits.start(), 0), 0, vec![]));
                }
                if let Some((_, length, number)) = keys.last_mut()
                    // Zeros in front do not count
                    && (letter.0 > *digits.start() || !number.is_empty())
                {
                    *length += 1;
                    number.push(letter.0);
                }
            }
        }
        keys
    };
    keys(one).cmp(&keys(other))
}

/// The weight of a letter that Czech or Slovak has of its own, if one starts here: `ch` behind `h`,
/// and an accented letter behind its base letter.
fn own_letter(char: char, rest: &mut Peekable<Chars>, language: Language) -> Option<Weight> {
    if language == Language::Other {
        return None;
    }
    let is_slovak = language == Language::Slovak;
    let mut case = u32::from(char.is_uppercase());
    // The base letter, and the character that has one more accent than the letter of the language
    let (base, accented) = match char.to_lowercase().next()? {
        'c' => {
            let h = rest.next_if(|next| {
                "hĥȟḣḥḧḩḫẖ".contains(next.to_lowercase().next().unwrap_or_default())
            })?;
            // The cases go `ch`, `cH`, `Ch`, `CH`
            case = 2 * case + u32::from(h.is_uppercase());
            ('h', Some(h))
        }
        'č' => ('c', None),
        'ř' => ('r', None),
        'š' => ('s', None),
        'ṧ' => ('s', Some(char)),
        'ž' => ('z', None),
        'ä' if is_slovak => ('a', None),
        'ǟ' if is_slovak => ('a', Some(char)),
        'ô' if is_slovak => ('o', None),
        'ố' | 'ồ' | 'ổ' | 'ỗ' | 'ộ' if is_slovak => ('o', Some(char)),
        _ => return None,
    };
    // Behind the base letter, and in front of the next one
    let letter = (ORDER.weights.get(&base)?.letter.0, 1);
    let accent = accented.and_then(|char| ORDER.weights.get(&char)).map_or(0, |it| it.accent);
    Some(Weight { letter, accent, case })
}

/// The two or three letters that a Korean syllable consists of, which it sorts like.
fn letters_of_syllable(syllable: char) -> impl Iterator<Item = char> {
    let index = u32::from(syllable) - 0xac00;
    let last = Some(index % 28).filter(|last| *last > 0).map(|last| 0x11a7 + last);
    [0x1100 + index / 588, 0x1161 + index / 28 % 21]
        .into_iter()
        .chain(last)
        .filter_map(char::from_u32)
}

/// Whether two characters are a vowel and its consonant that change places before they get sorted.
///
/// Thai and Lao write these vowels in front of a consonant, and sort them behind it.
fn is_in_front_of_consonant(char: char, next: char) -> bool {
    matches!(
        (char, next),
        ('\u{e40}'..='\u{e44}', '\u{e01}'..='\u{e2e}')
            | ('\u{ec0}'..='\u{ec4}', '\u{e81}'..='\u{eae}')
    )
}

fn weights(text: &str, language: Language) -> Vec<Weight> {
    let order = &*ORDER;
    let mut weights = vec![];
    let mut chars = text.chars().peekable();
    while let Some(char) = chars.next() {
        if let Some(weight) = own_letter(char, &mut chars, language) {
            weights.push(weight);
            continue;
        }
        if let Some(consonant) = chars.next_if(|next| is_in_front_of_consonant(char, *next)) {
            weights.extend([consonant, char].iter().filter_map(|char| order.weights.get(char)));
            continue;
        }
        if let Some(like) = order.wide.get(&char) {
            let text = like.trim_start_matches([ACCENT, CASE]);
            let count = |sign: char| -> u32 { like.matches(sign).map(|_| 1).sum() };
            let mut parts = self::weights(text, Language::Other);
            if let Some(weight) = parts.first_mut() {
                if like.starts_with(ACCENT) {
                    // `æ` comes behind `ae` with any accent, and no letter has a thousand of them
                    weight.accent = count(ACCENT) << 10;
                }
                weight.case += count(CASE);
            }
            weights.extend(parts);
            continue;
        }
        if let Some(weight) = order.weights.get(&char) {
            weights.push(*weight);
            continue;
        }
        // Chinese characters and the like come last
        let run = order.runs.partition_point(|(first, ..)| *first <= char).checked_sub(1);
        if let Some((first, last, before)) = run.map(|run| order.runs[run])
            && char <= last
        {
            let rank = before + u32::from(char) - u32::from(first);
            // All of the others at the end have a higher number
            weights.push(Weight { letter: (u32::MAX, rank), accent: 0, case: 0 });
            continue;
        }
        if matches!(char, '\u{ac00}'..='\u{d7a3}') {
            weights
                .extend(letters_of_syllable(char).filter_map(|letter| order.weights.get(&letter)));
            continue;
        }
        let block = if matches!(char, '\t'..='\r') { LINE_BREAKS } else { u32::MAX };
        let number = half_of(char).map_or(u32::from(char), u32::from);
        weights.push(Weight { letter: (block, number), accent: 0, case: 0 });
    }
    weights
}

#[cfg(test)]
mod test {
    use std::cmp::Ordering;

    use super::{compare_base_numeric, locale_compare};

    #[test]
    fn names_sort_like_locale_compare_sorts_them() {
        // Arrange
        // Node prints this order for `names.sort((a, b) => a.localeCompare(b))`
        let sorted = [
            "_a",
            "《a",
            "→",
            "😀",
            "$a",
            "1",
            "½",
            "⓴",
            "2a",
            "a",
            "A",
            "á",
            "ab",
            "aB",
            "æ",
            "e2",
            "eá",
            "éa",
            "onB",
            "ß",
            "ʦ",
            "z",
            "þ",
            "α",
            "я",
            "한",
            "\u{17000}",
            "㍻",
            "漢",
        ];

        // Act, Assert
        for (index, one) in sorted.iter().enumerate() {
            for other in &sorted[index + 1..] {
                assert_eq!(
                    locale_compare(one, other, "en"),
                    Ordering::Less,
                    "{one} before {other}"
                );
            }
        }
    }

    #[test]
    fn signs_that_nobody_sees_do_not_change_the_order() {
        // `"a\u00adb".localeCompare("ab")` is 0 in Node
        for name in ["a\u{ad}b", "a\u{200b}b", "\u{feff}ab", "ab\u{fe0f}", "a\0b"] {
            assert_eq!(locale_compare(name, "ab", "en"), Ordering::Equal, "{name:?}");
        }
    }

    #[test]
    fn numbers_in_names_sort_by_their_value_and_accents_do_not_count() {
        // Arrange
        // `new Intl.Collator("en", { numeric: true, sensitivity: "base" })` of Node sorts them so
        let sorted =
            ["_a", "$1", "2", "10", "²", "A9", "á10", "a010b", "ab", "é2", "E10", "ß", "z", "漢"];
        let equal = [("a", "Á"), ("a01", "A1"), ("ß", "SS"), ("１", "1")];

        // Act, Assert
        for (index, one) in sorted.iter().enumerate() {
            for other in &sorted[index + 1..] {
                let ordering = compare_base_numeric(one, other);
                assert_eq!(ordering, Ordering::Less, "{one} before {other}");
            }
        }
        for (one, other) in equal {
            assert_eq!(compare_base_numeric(one, other), Ordering::Equal, "{one} equals {other}");
        }
    }

    #[test]
    fn czech_names_sort_their_own_letters_behind_the_base_letter() {
        // Arrange
        // Node prints this order for `names.sort((a, b) => a.localeCompare(b, "cs"))`
        let sorted =
            ["cz", "čh", "d", "h", "hz", "ch", "cH", "Ch", "CH", "chh", "i", "rz", "řa", "s", "ša"];

        // Act, Assert
        for (index, one) in sorted.iter().enumerate() {
            for other in &sorted[index + 1..] {
                assert_eq!(
                    locale_compare(one, other, "cs"),
                    Ordering::Less,
                    "{one} before {other}"
                );
            }
        }
    }

    #[test]
    fn letter_with_a_combining_mark_sorts_like_the_one_character_for_both() {
        // Arrange
        // `\u{30c}` is the caron of `č`, `\u{302}` the circumflex of `ô`, and `\u{301}` the accent of `é`
        let sorted =
            [("czd", "c\u{30c}z", "cs"), ("oz", "o\u{302}a", "sk"), ("e\u{301}a", "eb", "en")];

        // Act, Assert
        for (one, other, locale) in sorted {
            assert_eq!(locale_compare(one, other, locale), Ordering::Less, "{one} before {other}");
        }
        assert_eq!(locale_compare("c\u{30c}", "č", "cs"), Ordering::Equal);
    }

    #[test]
    fn order_of_one_language_does_not_depend_on_the_language_before_it() {
        // Act
        let orders =
            ["cs", "en", "cs", "sk", "en"].map(|locale| locale_compare("čz", "czd", locale));

        // Assert
        assert_eq!(
            orders,
            [
                Ordering::Greater,
                Ordering::Less,
                Ordering::Greater,
                Ordering::Greater,
                Ordering::Less,
            ]
        );
    }

    #[test]
    fn slovak_names_sort_a_umlaut_and_o_circumflex_as_letters() {
        // Arrange
        // Node prints this order for `names.sort((a, b) => a.localeCompare(b, "sk"))`
        let sorted = ["az", "äa", "b", "oz", "ôa", "p", "zz", "ža"];

        // Act, Assert
        for (index, one) in sorted.iter().enumerate() {
            for other in &sorted[index + 1..] {
                assert_eq!(
                    locale_compare(one, other, "sk"),
                    Ordering::Less,
                    "{one} before {other}"
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("collation");
}
