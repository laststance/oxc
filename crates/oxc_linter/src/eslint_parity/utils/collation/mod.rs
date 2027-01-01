//! `localeCompare` and `Intl.Collator` of JavaScript, for rules that sort names with them.
//!
//! `icu.postcard` holds how ICU 78 sorts the letters of every language. Node.js 24 and 26 have this
//! version. The data inside of the crate `icu_collator` sorts Chinese characters by their numbers,
//! where ICU goes by radical and stroke. `tasks/eslint_parity/record-collation.mjs` writes the file.

use std::{borrow::Cow, cell::RefCell, cmp::Ordering, sync::LazyLock};

use icu_collator::{
    Collator, CollatorPreferences,
    options::{CollatorOptions, Strength},
    preferences::CollationNumericOrdering,
};
use icu_locale::{Locale, LocaleCanonicalizer, LocaleFallbacker};
use icu_provider_adapters::fallback::LocaleFallbackProvider;
use icu_provider_blob::BlobDataProvider;

use super::ecma_regex::EcmaRegex;

static DATA: &[u8] = include_bytes!("icu.postcard");

/// Makes the collator of a language, or the one of English for a language that Node.js lacks.
fn collator(
    mut preferences: CollatorPreferences,
    locale: &Locale,
    options: CollatorOptions,
) -> Collator {
    preferences.extend(CollatorPreferences::from(locale));
    let data = BlobDataProvider::try_new_from_static_blob(DATA).expect("the file is valid");
    let data = LocaleFallbackProvider::new(data, LocaleFallbacker::new().static_to_owned());
    Collator::try_new_with_buffer_provider(&data, preferences, options)
        .expect("the file has every part that a collator needs")
}

/// The language that `Intl.Collator` takes for a name such as `da-DK`.
fn language_of(locale: &str) -> Locale {
    let Ok(mut locale) = Locale::try_from_str(locale) else { return Locale::UNKNOWN };
    // Such as `dan` for `da`
    LocaleCanonicalizer::new_extended().canonicalize(&mut locale);
    let id = &mut locale.id;
    let has_own_order = match id.language.as_str() {
        "bs" | "sr" | "zh" => true,
        // ICU4X has more languages than Node.js
        "yue" => return Locale::UNKNOWN,
        _ => false,
    };
    // `uz-Cyrl` gets the order of `uz`
    if !has_own_order {
        id.script = None;
    }
    locale
}

/// `one.localeCompare(other, locale)`. The value `"auto"` counts as English.
///
/// Every rule that sorts names like `localeCompare` calls it, with `"en"` where the original gives
/// no locale.
pub fn locale_compare(one: &str, other: &str, locale: &str) -> Ordering {
    thread_local! {
        /// The collators of the locales in the config, by name. A config seldom has more than one.
        static COLLATORS: RefCell<Vec<(String, Collator)>> = const { RefCell::new(vec![]) };
    }
    COLLATORS.with_borrow_mut(|collators| {
        let at = collators.iter().position(|(name, _)| name == locale).unwrap_or_else(|| {
            let options = CollatorOptions::default();
            let made = collator(CollatorPreferences::default(), &language_of(locale), options);
            collators.push((locale.to_string(), made));
            collators.len() - 1
        });
        collators[at].1.as_borrowed().compare(one, other)
    })
}

/// `new Intl.Collator('en', { numeric: true, sensitivity: 'base' }).compare(one, other)`.
///
/// Accents and cases do not count, and a run of digits counts as one number, so `a10` comes behind
/// `A9`. `typescript/sort-type-constituents` calls it.
pub fn compare_base_numeric(one: &str, other: &str) -> Ordering {
    thread_local! {
        static COLLATOR: Collator = {
            let mut preferences = CollatorPreferences::default();
            preferences.numeric_ordering = Some(CollationNumericOrdering::True);
            let mut options = CollatorOptions::default();
            options.strength = Some(Strength::Primary);
            collator(preferences, &Locale::UNKNOWN, options)
        };
    }
    COLLATOR.with(|collator| {
        collator.as_borrowed().compare(&with_ascii_digits(one), &with_ascii_digits(other))
    })
}

/// Writes the digits of every script as `0` to `9`, which counts the same here.
///
/// The crate ends a number where the script of its digits changes, and ICU does not.
fn with_ascii_digits(text: &str) -> Cow<'_, str> {
    static DIGIT: LazyLock<Option<EcmaRegex>> =
        LazyLock::new(|| EcmaRegex::new(r"\p{Nd}", "u").ok());
    let is_digit = |char: char| {
        !char.is_ascii()
            && DIGIT.as_ref().is_some_and(|digit| digit.is_match(char.encode_utf8(&mut [0; 4])))
    };
    if !text.contains(is_digit) {
        return Cow::Borrowed(text);
    }
    let written = |char: char| {
        if !is_digit(char) {
            return char;
        }
        // Unicode has the ten digits of a script in a row
        let before = (1..).map_while(|step| char::from_u32(u32::from(char) - step));
        let value = before.take_while(|char| is_digit(*char)).count() % 10;
        u8::try_from(value).map_or(char, |value| char::from(b'0' + value))
    };
    Cow::Owned(text.chars().map(written).collect())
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
