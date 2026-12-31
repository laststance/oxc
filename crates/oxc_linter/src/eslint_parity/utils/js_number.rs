//! Texts of JavaScript numbers, as V8 reads and writes them. `static_value` and
//! `no-loss-of-precision` need them.

use cow_utils::CowUtils;

use num_bigint::BigInt;

use oxc_syntax::number::ToJsString;

use super::static_value::{Evaluation, Stop, Value, integer_of};
use crate::eslint_parity::source_code::is_whitespace;

/// `parseInt`.
pub fn parse_int(string: &str, mut radix: i32) -> f64 {
    let string = string.trim_start_matches(is_whitespace);
    let (sign, mut string) = match string.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, string.strip_prefix('+').unwrap_or(string)),
    };
    if matches!(radix, 0 | 16)
        && let Some(rest) = string.strip_prefix("0x").or_else(|| string.strip_prefix("0X"))
    {
        (radix, string) = (16, rest);
    }
    let radix = u32::try_from(if radix == 0 { 10 } else { radix }).unwrap_or(0);
    if !(2..=36).contains(&radix) {
        return f64::NAN;
    }
    let end = string.find(|char: char| !char.is_digit(radix)).unwrap_or(string.len());
    if end == 0 {
        return f64::NAN;
    }
    let digits = &string[..end];
    if radix != 10 && !radix.is_power_of_two() {
        return sign * add_up_digits(digits.trim_start_matches('0'), radix);
    }
    // Through a `BigInt`, because adding up digits rounds more than once
    let number = BigInt::parse_bytes(digits.as_bytes(), radix).unwrap_or_default();
    sign * number.to_string().parse::<f64>().unwrap_or(f64::NAN)
}

/// The value of digits, as V8 adds them up: in parts below 32 bits, with a rounding after each part.
#[expect(clippy::suboptimal_flops, reason = "V8 rounds after each step")]
fn add_up_digits(digits: &str, radix: u32) -> f64 {
    let mut number = 0.0;
    let (mut part, mut scale) = (0, 1);
    for digit in digits.chars().filter_map(|char| char.to_digit(radix)) {
        if scale * radix > u32::MAX / 36 {
            number = number * f64::from(scale) + f64::from(part);
            (part, scale) = (0, 1);
        }
        part = part * radix + digit;
        scale *= radix;
    }
    number * f64::from(scale) + f64::from(part)
}

/// `parseFloat`.
pub fn parse_float(string: &str) -> f64 {
    let string = string.trim_start_matches(is_whitespace);
    let unsigned = string.strip_prefix(['+', '-']).unwrap_or(string);
    if unsigned.starts_with("Infinity") {
        return if string.starts_with('-') { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    // The longest start that reads as a decimal number
    let end = string
        .find(|char: char| !(char.is_ascii_digit() || "+-.eE".contains(char)))
        .unwrap_or(string.len());
    (1..=end).rev().find_map(|end| string[..end].parse().ok()).unwrap_or(f64::NAN)
}

/// The `Number.prototype` methods that the original may call.
pub fn format_number(method: &str, number: f64, argument: &Value) -> Evaluation<String> {
    let is_missing = matches!(argument, Value::Undefined);
    let places = integer_of(Some(argument), 0)?;
    if method == "toString" {
        return match if is_missing { 10 } else { places } {
            10 => Ok(number.to_js_string()),
            radix @ 2..=36 => Ok(in_radix(number, u32::try_from(radix).unwrap_or(10))),
            _ => Err(Stop::Throws),
        };
    }
    let check = |minimum: i64| {
        usize::try_from(places)
            .ok()
            .filter(|_| (minimum..=100).contains(&places))
            .ok_or(Stop::Throws)
    };
    let sign = if number < 0.0 { "-" } else { "" };
    let magnitude = number.abs();
    let text = match method {
        "toFixed" => {
            let places = check(0)?;
            if number.is_nan() || magnitude >= 1e21 {
                return Ok(number.to_js_string());
            }
            fixed(magnitude, places)
        }
        "toExponential" | "toPrecision" if !number.is_finite() => return Ok(number.to_js_string()),
        "toExponential" if is_missing => {
            let text = format!("{magnitude:e}");
            if text.contains("e-") { text } else { text.cow_replacen('e', "e+", 1).into_owned() }
        }
        "toExponential" => {
            let places = check(0)?;
            let (digits, exponent) = rounded_digits(magnitude, |_| places + 1);
            exponential(&digits, exponent)
        }
        "toPrecision" if is_missing => return Ok(number.to_js_string()),
        "toPrecision" => {
            let precision = check(1)?;
            let (digits, exponent) = rounded_digits(magnitude, |_| precision);
            match usize::try_from(exponent) {
                Ok(exponent) if exponent < precision => fixed(magnitude, precision - 1 - exponent),
                Err(_) if exponent >= -6 => {
                    let zeros = usize::try_from(-exponent).unwrap_or(0) - 1;
                    format!("0.{}{digits}", "0".repeat(zeros))
                }
                _ => exponential(&digits, exponent),
            }
        }
        _ => return Err(Stop::Unknown),
    };
    Ok(format!("{sign}{text}"))
}

/// The first decimal digits of a number, rounded with halves up, and the exponent of the first.
///
/// @param count - How many digits to keep, from the exponent.
fn rounded_digits(number: f64, count: impl Fn(i32) -> usize) -> (String, i32) {
    // Enough places to be exact
    let exact = format!("{number:.1100e}");
    let (digits, exponent) = exact.split_once('e').unwrap_or((&exact, "0"));
    let digits = digits.cow_replacen('.', "", 1);
    let mut exponent: i32 = exponent.parse().unwrap_or(0);
    let count = count(exponent);
    let mut kept = digits[..count].to_string();
    if digits.as_bytes()[count] >= b'5' {
        // Only the digits before a run of nines stay
        let stay = kept.trim_end_matches('9').len();
        let zeros = "0".repeat(count - stay);
        kept.truncate(stay);
        if let Some(last) = kept.pop() {
            kept.push(char::from_u32(u32::from(last) + 1).unwrap_or(last));
        } else {
            kept.push('1');
            exponent += 1;
        }
        kept.push_str(&zeros);
    }
    // One more digit after `99` became `100`. `toFixed` adds the zero itself.
    kept.truncate(count.max(1));
    (kept, exponent)
}

/// Whether the value of a literal is another number than its text says.
///
/// `eslint/no-loss-of-precision` and `typescript/no-loss-of-precision` call it for every number.
///
/// @param `raw` - The text of the literal, with prefix and `_`.
pub fn loses_precision(raw: &str, value: f64) -> bool {
    let digits = raw.cow_replace('_', "");
    let bits_of_digit = match digits.as_bytes() {
        [b'0', b'x' | b'X', ..] => 4,
        [b'0', b'o' | b'O', ..] => 3,
        [b'0', b'b' | b'B', ..] => 1,
        // `010`, but not `08` or `0.5`
        [b'0', rest @ ..] if rest.iter().all(|digit| matches!(digit, b'0'..=b'7')) => {
            return loses_bits(&digits, 3);
        }
        _ => return loses_digits(&digits, value),
    };
    loses_bits(&digits[2..], bits_of_digit)
}

/// The same for the digits of a number in base 2, 8 or 16.
fn loses_bits(digits: &str, bits_of_digit: usize) -> bool {
    let digits = digits.trim_start_matches('0');
    let significant = digits.trim_end_matches('0');
    let digit = |char: Option<char>| char.and_then(|char| char.to_digit(16)).unwrap_or(0);
    let (first, last) = (digit(significant.chars().next()), digit(significant.chars().next_back()));
    // Zeros that fill up the first digit
    let unused = first.leading_zeros() as usize + bits_of_digit - 32;
    let zeros = last.trailing_zeros() as usize;
    // A number has 53 bits, and the largest one is below `2 ** 1024`
    !significant.is_empty()
        && (significant.len() * bits_of_digit > 53 + unused + zeros
            || digits.len() * bits_of_digit > 1024 + unused)
}

/// The same for a number in base 10.
fn loses_digits(raw: &str, value: f64) -> bool {
    let (coefficient, exponent) = raw.split_once(['e', 'E']).unwrap_or((raw, "0"));
    let (whole, fraction) = coefficient.split_once('.').unwrap_or((coefficient, ""));
    // Every number of 15 digits stays the same, unless it is too large or too small
    if whole.len() + fraction.len() <= 15 && (f64::MIN_POSITIVE..f64::INFINITY).contains(&value) {
        return false;
    }
    let digits = format!("{whole}{fraction}");
    let significant = digits.trim_start_matches('0');
    let zeros = digits.len() - significant.len();
    // The original only drops zeros at the end if no digit follows a point
    let significant =
        if fraction.is_empty() { significant.trim_end_matches('0') } else { significant };
    if significant.is_empty() {
        return false;
    }
    if !value.is_finite() || significant.len() > 100 {
        return true;
    }
    let magnitude = i64::try_from(whole.len()).unwrap_or(0) - i64::try_from(zeros).unwrap_or(0) - 1;
    let (stored, stored_exponent) = rounded_digits(value, |_| significant.len());
    stored != significant || exponent.parse::<i64>() != Ok(i64::from(stored_exponent) - magnitude)
}

/// `toFixed` for a number that is not negative.
fn fixed(number: f64, places: usize) -> String {
    if number == 0.0 {
        return if places == 0 { "0".to_string() } else { format!("0.{}", "0".repeat(places)) };
    }
    let wide = i32::try_from(places).unwrap_or(0) + 1;
    let mut is_too_small = false;
    // A number such as 0.001 has no digit before that place
    let (digits, exponent) = if format!("{number:e}")
        .split_once('e')
        .and_then(|(_, exponent)| exponent.parse::<i32>().ok())
        .is_some_and(|exponent| exponent + wide < 0)
    {
        is_too_small = true;
        (String::new(), 0)
    } else {
        rounded_digits(number, |exponent| usize::try_from(exponent + wide).unwrap_or(0))
    };
    let is_zero = is_too_small || (exponent + wide <= 0);
    let mut all = String::new();
    if is_zero {
        all.push('0');
    } else if exponent < 0 {
        all.push_str(&"0".repeat(usize::try_from(-exponent).unwrap_or(0)));
        all.push_str(&digits);
    } else {
        all.push_str(&digits);
    }
    let whole = if is_zero { 1 } else { usize::try_from(exponent.max(0)).unwrap_or(0) + 1 };
    while all.len() < whole + places {
        all.push('0');
    }
    if places > 0 {
        all.insert(whole, '.');
    }
    all
}

/// `1.5e+3` from the digits and the exponent.
fn exponential(digits: &str, exponent: i32) -> String {
    let (first, rest) = digits.split_at(1);
    let point = if rest.is_empty() { "" } else { "." };
    let sign = if exponent < 0 { '-' } else { '+' };
    format!("{first}{point}{rest}e{sign}{}", exponent.abs())
}

/// `toString(radix)`, which follows `DoubleToRadixCString` of V8.
fn in_radix(number: f64, radix: u32) -> String {
    if !number.is_finite() {
        return number.to_js_string();
    }
    let digit = |value: u32| char::from_digit(value, radix).unwrap_or('0');
    let base = f64::from(radix);
    let value = number.abs();
    let mut whole = value.floor();
    let mut fraction = value - whole;
    // Half the distance to the next number
    let mut delta = (0.5 * (value.next_up() - value)).max(0.0_f64.next_up());
    let mut places: Vec<u32> = Vec::new();
    if fraction >= delta {
        loop {
            fraction *= base;
            delta *= base;
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "below 36")]
            let place = fraction as u32;
            places.push(place);
            fraction -= f64::from(place);
            #[expect(clippy::float_cmp, reason = "V8 rounds a half to even")]
            let is_up = fraction > 0.5 || (fraction == 0.5 && place % 2 == 1);
            if is_up && fraction + delta > 1.0 {
                // Round up, which can go on to the place before
                while let Some(place) = places.pop() {
                    if place + 1 < radix {
                        places.push(place + 1);
                        break;
                    }
                }
                if places.is_empty() {
                    whole += 1.0;
                }
                break;
            }
            if fraction < delta {
                break;
            }
        }
    }
    let mut reversed = String::new();
    // Zeros stand for the digits that such a number is not exact enough for
    while whole / base >= 9_007_199_254_740_992.0 {
        whole /= base;
        reversed.push('0');
    }
    loop {
        let rest = whole % base;
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "below 36")]
        reversed.push(digit(rest as u32));
        whole = (whole - rest) / base;
        if whole <= 0.0 {
            break;
        }
    }
    let sign = if number < 0.0 { "-" } else { "" };
    let mut text: String = sign.chars().chain(reversed.chars().rev()).collect();
    if !places.is_empty() {
        text.push('.');
        text.extend(places.into_iter().map(digit));
    }
    text
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("js_number");
}
