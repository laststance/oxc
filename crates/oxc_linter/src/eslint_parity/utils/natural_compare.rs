//! Port of the `natural-compare` package, which several ESLint originals sort names with.

use std::cmp::Ordering;

/// The `natural-compare` package, which compares runs of digits as numbers.
///
/// `sort-keys-fix` and `typescript/member-ordering` call it, with the UTF-16 units of each name.
pub fn natural_compare(a: &[u16], b: &[u16]) -> Ordering {
    // Ranks code units as `-`, `.`, `/`, digits, punctuation, upper case, lower case
    let rank = |text: &[u16], at: usize| -> u16 {
        let code = text.get(at).copied().unwrap_or(0);
        match code {
            0..=44 | 128.. => code,
            45 => 65,
            46..=47 => code - 1,
            48..=57 => code + 18,
            58..=64 => code - 11,
            65..=90 => code + 11,
            91..=96 => code - 37,
            97..=122 => code + 5,
            123..=127 => code - 63,
        }
    };
    let is_digit = |code: u16| (66..76).contains(&code);
    // The number that starts at `from`, and where it ends
    let number = |text: &[u16], from: usize| {
        let mut end = from + 1;
        while is_digit(rank(text, end)) {
            end += 1;
        }
        let digits = String::from_utf16_lossy(&text[from..end]);
        (digits.parse::<f64>().unwrap_or(f64::INFINITY), end)
    };

    if a == b {
        return Ordering::Equal;
    }
    let (mut at_a, mut at_b) = (0, 0);
    loop {
        let (code_a, code_b) = (rank(a, at_a), rank(b, at_b));
        // `0` does not start a number
        let (value_a, value_b) = if (67..76).contains(&code_a) && (67..76).contains(&code_b) {
            let (value_a, end_a) = number(a, at_a);
            let (value_b, end_b) = number(b, at_b);
            (at_a, at_b) = (end_a, end_b);
            (value_a, value_b)
        } else {
            (at_a, at_b) = (at_a + 1, at_b + 1);
            (f64::from(code_a), f64::from(code_b))
        };
        match value_a.partial_cmp(&value_b) {
            Some(Ordering::Equal) | None => {}
            Some(ordering) => return ordering,
        }
        // The end of `b` ends the search, and so does a NUL character in it
        if value_b == 0.0 {
            return Ordering::Equal;
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("natural_compare");
}
