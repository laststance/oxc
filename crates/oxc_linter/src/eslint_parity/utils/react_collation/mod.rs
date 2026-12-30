//! `localeCompare` of JavaScript, for rules that sort names with it.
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

/// `one.localeCompare(other, locale)`. Czech and Slovak sort `ch` as one letter behind `h`. All
/// other languages are read as English, which is also what `"auto"` gets.
///
/// `react/sort-prop-types` and `react/jsx-sort-props` call it.
pub fn locale_compare(one: &str, other: &str, locale: &str) -> Ordering {
    let language = locale.split(['-', '_']).next().unwrap_or_default();
    let czech = language.eq_ignore_ascii_case("cs") || language.eq_ignore_ascii_case("sk");
    let (one, other) = (weights(one, czech), weights(other, czech));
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

/// The weight of `ch`, if the two letters start here.
fn czech_ch(char: char, rest: &mut Peekable<Chars>) -> Option<Weight> {
    if !matches!(char, 'c' | 'C') {
        return None;
    }
    let h = rest.next_if(|next| matches!(next, 'h' | 'H'))?;
    // Behind `h`, and in front of the next letter. The cases go `ch`, `cH`, `Ch`, `CH`.
    let letter = (ORDER.weights.get(&'h')?.letter.0, 1);
    let case = 2 * u32::from(char == 'C') + u32::from(h == 'H');
    Some(Weight { letter, accent: 0, case })
}

fn weights(text: &str, czech: bool) -> Vec<Weight> {
    let order = &*ORDER;
    let line_of = |char: char| order.weights.get(&char).map_or(0, |weight| weight.letter.0);
    let mut weights = vec![];
    let mut chars = text.chars().peekable();
    while let Some(char) = chars.next() {
        if czech && let Some(weight) = czech_ch(char, &mut chars) {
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

    use super::locale_compare;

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
    fn czech_names_sort_ch_behind_h() {
        // Arrange
        // Node prints this order for `names.sort((a, b) => a.localeCompare(b, "cs"))`
        let sorted = ["cg", "ci", "d", "h", "ha", "hz", "ch", "cH", "Ch", "CH", "chh", "i"];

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
}
