//! `localeCompare` and `Intl.Collator` of JavaScript, for rules that sort names with them.
//!
//! `order.txt` holds the characters in the order that Node 24 (ICU 78) gives them. It was written by
//! sorting with `Intl.Collator` itself, so nobody has to keep a table of accents. A line break divides
//! letters, U+F8FE divides accents of one letter, and U+F8FF divides cases of it. The lines behind
//! U+F8FC hold characters that count as several, such as `æ` for `ae`, or as none. The sign behind
//! such a character says whether it differs from those in its accent or its case.
//!
//! Chinese characters follow behind a second U+F8FC, as pairs of the first and the last of a run. The
//! ones outside of the basic plane are missing, so they come behind all others here. ICU sorts them
//! between the rest by radical and stroke.

use std::{cmp::Ordering, iter::Peekable, str::Chars, sync::LazyLock};

use rustc_hash::FxHashMap;

use oxc_syntax::identifier::is_identifier_part;

/// What the collator compares: the letter first, then the accent, then the case.
#[derive(Debug, Clone, Copy, Default)]
struct Weight {
    /// Zero for an accent that stands alone, which decides nothing on this level.
    letter: (u32, u32),
    accent: u32,
    case: u32,
}

struct Order {
    weights: FxHashMap<char, Weight>,
    /// Characters that count as several, or as none if the text is empty.
    wide: FxHashMap<char, &'static str>,
    /// Runs of Chinese characters: first, last, and how many come before.
    chinese: Vec<(char, char, u32)>,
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
        // The first line holds the accents that stand alone
        let letter = if line_number == 0 { 0 } else { line_number + LINE_BREAKS };
        for (accent, group) in (0..).zip(line.split(ACCENT)) {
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
    let mut chinese = vec![];
    let mut count = 0;
    let mut runs = runs.trim_end().chars();
    while let (Some(first), Some(last)) = (runs.next(), runs.next()) {
        chinese.push((first, last, count));
        count += u32::from(last) - u32::from(first) + 1;
    }
    // Sorted by character, to search in it
    chinese.sort_unstable();
    Order { weights, wide: wide.collect(), chinese }
});

/// What a language sorts in another way than English does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Language {
    Czech,
    Slovak,
    Other,
}

/// `one.localeCompare(other, locale)`. Czech and Slovak have letters of their own, such as `ch` and
/// `č`. All other languages are read as English, which is also what `"auto"` gets.
///
/// A letter written as a base letter with a combining mark sorts apart from the same letter written
/// as one character, which `localeCompare` takes to be equal.
///
/// Every rule that sorts names like `localeCompare` calls it, with `"en"` where the original gives
/// no locale.
pub fn locale_compare(one: &str, other: &str, locale: &str) -> Ordering {
    let language = match locale.split(['-', '_']).next().unwrap_or_default() {
        language if language.eq_ignore_ascii_case("cs") => Language::Czech,
        language if language.eq_ignore_ascii_case("sk") => Language::Slovak,
        _ => Language::Other,
    };
    let (one, other) = (weights(one, language), weights(other, language));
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
        for char in text.chars() {
            for Weight { mut letter, .. } in weights(char.encode_utf8(&mut [0; 4]), Language::Other)
            {
                // An accent that stands alone does not end a number
                if letter.0 == 0 {
                    continue;
                }
                let is_digit = digits.contains(&letter.0);
                // `²` and `①` are no part of a number, and come behind all numbers
                if !is_digit || !is_identifier_part(char) {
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

/// What the collator does not see and `order.txt` does not list, such as control characters, the
/// soft hyphen and the zero width joiner. Each pair is the first and the last of a run, as Node 24
/// gives them.
#[rustfmt::skip]
const IGNORABLE: [(u32, u32); 50] = [
    (0x0, 0x8), (0xE, 0x1F), (0x7F, 0x84), (0x86, 0x9F), (0xAD, 0xAD), (0x488, 0x489),
    (0x600, 0x605), (0x61C, 0x61C), (0x6DD, 0x6DD), (0x70F, 0x70F), (0x890, 0x891),
    (0x8E2, 0x8E2), (0x180E, 0x180E), (0x200B, 0x200B), (0x200E, 0x200F), (0x202A, 0x202E),
    (0x2060, 0x2064), (0x2066, 0x206F), (0xA670, 0xA672), (0xFEFF, 0xFEFF), (0xFFF9, 0xFFFB),
    (0x102E0, 0x102E0), (0x10EFB, 0x10EFB), (0x10EFD, 0x10EFF), (0x110BD, 0x110BD),
    (0x110CD, 0x110CD), (0x11366, 0x1136C), (0x11370, 0x11374), (0x113E1, 0x113E2),
    (0x13430, 0x13440), (0x13447, 0x13455), (0x16FE4, 0x16FE4), (0x1BCA0, 0x1BCA3),
    (0x1CF00, 0x1CF2D), (0x1CF30, 0x1CF46), (0x1D165, 0x1D169), (0x1D16D, 0x1D182),
    (0x1D185, 0x1D18B), (0x1D1AA, 0x1D1AD), (0x1D242, 0x1D244), (0x1DA00, 0x1DA36),
    (0x1DA3B, 0x1DA6C), (0x1DA75, 0x1DA75), (0x1DA84, 0x1DA84), (0x1DA9B, 0x1DA9F),
    (0x1DAA1, 0x1DAAF), (0x1E8D0, 0x1E8D6), (0xE0001, 0xE0001), (0xE0020, 0xE007F),
    (0xE0100, 0xE01EF),
];

fn is_ignorable(char: char) -> bool {
    let code = u32::from(char);
    // The first run that does not end in front of the character
    let index = IGNORABLE.partition_point(|&(_, last)| last < code);
    IGNORABLE.get(index).is_some_and(|&(first, _)| first <= code)
}

/// The weight of a letter that Czech or Slovak has of its own, if one starts here: `ch` behind `h`,
/// and an accented letter behind its base letter.
fn own_letter(char: char, rest: &mut Peekable<Chars>, language: Language) -> Option<Weight> {
    if language == Language::Other {
        return None;
    }
    let is_slovak = language == Language::Slovak;
    let mut case = u32::from(char.is_uppercase());
    let base = match char.to_lowercase().next()? {
        'c' => {
            let h = rest.next_if(|next| matches!(next, 'h' | 'H'))?;
            // The cases go `ch`, `cH`, `Ch`, `CH`
            case = 2 * case + u32::from(h == 'H');
            'h'
        }
        'č' => 'c',
        'ř' => 'r',
        'š' => 's',
        'ž' => 'z',
        'ä' if is_slovak => 'a',
        'ô' if is_slovak => 'o',
        _ => return None,
    };
    // Behind the base letter, and in front of the next one
    let letter = (ORDER.weights.get(&base)?.letter.0, 1);
    Some(Weight { letter, accent: 0, case })
}

fn weights(text: &str, language: Language) -> Vec<Weight> {
    let order = &*ORDER;
    let line_of = |char: char| order.weights.get(&char).map_or(0, |weight| weight.letter.0);
    let mut weights = vec![];
    let mut chars = text.chars().peekable();
    while let Some(char) = chars.next() {
        if is_ignorable(char) {
            continue;
        }
        if let Some(weight) = own_letter(char, &mut chars, language) {
            weights.push(weight);
            continue;
        }
        if let Some(parts) = order.wide.get(&char) {
            let first = weights.len();
            weights.extend(parts.chars().filter_map(|part| order.weights.get(&part).copied()));
            if let Some(weight) = weights.get_mut(first) {
                if parts.starts_with(ACCENT) {
                    // `æ` comes behind `ae` with any other accent
                    weight.accent = u32::MAX;
                } else {
                    weight.case += 1;
                }
            }
            continue;
        }
        if let Some(weight) = order.weights.get(&char) {
            weights.push(*weight);
            continue;
        }
        // Chinese characters come last
        let run = order.chinese.partition_point(|(first, ..)| *first <= char).checked_sub(1);
        if let Some((first, last, before)) = run.map(|run| order.chinese[run])
            && char <= last
        {
            let rank = before + u32::from(char) - u32::from(first);
            weights.push(Weight { letter: (u32::MAX - 1, rank), ..Weight::default() });
            continue;
        }
        let block = match char {
            '\t'..='\r' => LINE_BREAKS,
            // Korean syllables follow each other, and the file only has the first one
            '\u{ac00}'..='\u{d7a3}' => line_of('\u{ac00}'),
            _ if char.is_alphanumeric() => u32::MAX,
            _ if char.is_control() => continue,
            // Emoji and other signs come right before the currencies
            _ => line_of('¤') - 1,
        };
        weights.push(Weight { letter: (block, u32::from(char)), ..Weight::default() });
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
            "_a", "$a", "1", "a", "A", "á", "ab", "aB", "æ", "e2", "eá", "éa", "onB", "ß", "z",
            "þ", "α", "я", "한", "漢",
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
