//! JavaScript dates, as V8 reads and writes them. Local time counts as UTC. `static_value` needs them.

use cow_utils::CowUtils;

use smallvec::SmallVec;

use super::static_value::{Evaluation, Value, number_of};
use crate::eslint_parity::source_code::is_whitespace;

const DAY: f64 = 86_400_000.0;

#[expect(clippy::cast_precision_loss, reason = "a time in milliseconds is small")]
pub fn now() -> f64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0.0, |since| since.as_millis() as f64)
}

/// A time that is too far away, or not a number, is no date.
pub fn time_clip(time: f64) -> f64 {
    if time.abs() <= 8.64e15 { time.trunc() + 0.0 } else { f64::NAN }
}

/// Days from 1970 to the first day of a month. A month can be outside of the year.
///
/// @returns `NaN` for a year or a month that V8 does not take.
fn days_to_month(year: f64, month: f64) -> f64 {
    const DAYS: [i32; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    if !(year.abs() <= 1e6 && month.abs() <= 1e7) {
        return f64::NAN;
    }
    #[expect(clippy::cast_possible_truncation, reason = "whole numbers in the limits above")]
    let (year, month) = (year as i32, month as i32);
    let (year, month) = (year + month.div_euclid(12), month.rem_euclid(12));
    #[expect(clippy::cast_sign_loss, reason = "`rem_euclid` is not negative")]
    let days_before = DAYS[month as usize];
    let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    // V8 moves the years to positive ones. The ones that stay negative are off by a day there too
    let years = year + 399_999;
    let days = 365 * years + years / 4 - years / 100 + years / 400 - 146_816_162;
    f64::from(days + days_before + i32::from(is_leap && month > 1))
}

/// `new Date(year, month, …)`.
#[expect(clippy::suboptimal_flops, reason = "V8 rounds after each step")]
pub fn date_from_parts(arguments: &[Value]) -> Evaluation<f64> {
    let mut parts = [f64::NAN, f64::NAN, 1.0, 0.0, 0.0, 0.0, 0.0];
    for (part, argument) in parts.iter_mut().zip(arguments) {
        *part = number_of(argument)?.trunc();
    }
    let [mut year, month, day, hours, minutes, seconds, milliseconds] = parts;
    if (0.0..=99.0).contains(&year) {
        year += 1900.0;
    }
    let days = days_to_month(year, month) + day - 1.0;
    let time = ((hours * 60.0 + minutes) * 60.0 + seconds) * 1000.0 + milliseconds;
    Ok(time_clip(days * DAY + time))
}

/// A part of a text with a date, as the scanner of V8 cuts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DateToken {
    Number {
        value: i32,
        length: usize,
    },
    /// One of `:`, `-`, `+`, `.` and `)`.
    Symbol(char),
    Month(i32),
    /// `AM` or `PM`, by the hours to add.
    HalfDay(i32),
    /// Hours from UTC, and whether it is the letter `Z`.
    Zone(i32, bool),
    /// The letter `T`.
    Time,
    Word,
    Space,
    Other,
}

fn date_tokens(text: &str) -> Vec<DateToken> {
    const MONTHS: [&str; 12] =
        ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let mut tokens = Vec::new();
    // V8 takes this character for the end
    let mut rest = text.split('\0').next().unwrap_or(text);
    while let Some(first) = rest.chars().next() {
        let is_in_word = |char: char| char >= 'A' && !is_whitespace(char);
        let mut depth = 0;
        let length = match first {
            '0'..='9' => rest.find(|char: char| !char.is_ascii_digit()),
            _ if is_in_word(first) => rest.find(|char| !is_in_word(char)),
            // Text in parentheses is a comment
            '(' => rest
                .find(|char| {
                    depth += i32::from(char == '(') - i32::from(char == ')');
                    depth == 0
                })
                .map(|end| end + 1),
            _ => Some(first.len_utf8()),
        }
        .unwrap_or(rest.len());
        let (part, after) = rest.split_at(length);
        rest = after;
        tokens.push(match first {
            '0'..='9' => {
                // Digits after the ninth do not count
                let digits = part.trim_start_matches('0');
                let value = digits[..digits.len().min(9)].parse().unwrap_or(0);
                DateToken::Number { value, length }
            }
            ':' | '-' | '+' | '.' | ')' => DateToken::Symbol(first),
            _ if is_whitespace(first) => DateToken::Space,
            _ if is_in_word(first) => {
                let word = part.cow_to_ascii_lowercase();
                let month = word
                    .get(..3)
                    .and_then(|start| MONTHS.iter().position(|month| *month == start))
                    .and_then(|month| i32::try_from(month).ok());
                match word.as_ref() {
                    _ if month.is_some() => DateToken::Month(month.unwrap_or(0) + 1),
                    "am" => DateToken::HalfDay(0),
                    "pm" => DateToken::HalfDay(12),
                    "z" => DateToken::Zone(0, true),
                    "ut" | "utc" | "gmt" => DateToken::Zone(0, false),
                    "edt" => DateToken::Zone(-4, false),
                    "cdt" | "est" => DateToken::Zone(-5, false),
                    "cst" | "mdt" => DateToken::Zone(-6, false),
                    "mst" | "pdt" => DateToken::Zone(-7, false),
                    "pst" => DateToken::Zone(-8, false),
                    "t" => DateToken::Time,
                    _ => DateToken::Word,
                }
            }
            _ => DateToken::Other,
        });
    }
    tokens
}

/// `DateParser` of V8, which reads ISO 8601 first and then nearly everything else.
#[derive(Default)]
struct DateParser {
    tokens: std::vec::IntoIter<DateToken>,
    /// Up to three numbers for the day, the month and the year.
    day: SmallVec<i32, 3>,
    named_month: Option<i32>,
    is_iso: bool,
    /// Hour, minute, second and millisecond.
    time: SmallVec<i32, 4>,
    half_day: Option<i32>,
    zone_sign: Option<i32>,
    zone_hour: Option<i32>,
    zone_minute: Option<i32>,
}

/// `Date.parse`.
pub fn parse_date(text: &str) -> f64 {
    let tokens = date_tokens(text).into_iter();
    DateParser { tokens, ..DateParser::default() }.parse().unwrap_or(f64::NAN)
}

impl DateParser {
    fn peek(&self) -> Option<DateToken> {
        self.tokens.as_slice().first().copied()
    }

    fn skip(&mut self, symbol: char) -> bool {
        let is_symbol = self.peek() == Some(DateToken::Symbol(symbol));
        if is_symbol {
            self.tokens.next();
        }
        is_symbol
    }

    /// Takes a number of this many digits that is not over the maximum.
    fn fixed(&mut self, digits: usize, minimum: i32, maximum: i32) -> Option<i32> {
        match self.peek() {
            Some(DateToken::Number { value, length })
                if length == digits && (minimum..=maximum).contains(&value) =>
            {
                self.tokens.next();
                Some(value)
            }
            _ => None,
        }
    }

    fn set_zone(&mut self, sign: i32, hour: i32, minute: Option<i32>) {
        (self.zone_sign, self.zone_hour, self.zone_minute) = (Some(sign), Some(hour), minute);
    }

    /// Reads the format of ISO 8601 from the start.
    ///
    /// @returns `Err` if no parser can read the rest, else the token to go on with.
    fn parse_iso(&mut self) -> Result<Option<DateToken>, ()> {
        let first = self.peek();
        if let Some(sign @ DateToken::Symbol('+' | '-')) = first {
            self.tokens.next();
            let is_negative = sign == DateToken::Symbol('-');
            let Some(DateToken::Number { value, length: 6 }) = self.peek() else {
                return Ok(Some(sign));
            };
            self.tokens.next();
            if is_negative && value == 0 {
                return Ok(Some(sign));
            }
            self.day.push(if is_negative { -value } else { value });
        } else {
            let Some(year) = self.fixed(4, 0, 9999) else { return Ok(self.tokens.next()) };
            self.day.push(year);
        }
        for maximum in [12, 31] {
            if !self.skip('-') {
                break;
            }
            let Some(part) = self.fixed(2, 1, maximum) else { return Ok(self.tokens.next()) };
            self.day.push(part);
        }
        if self.peek() == Some(DateToken::Time) {
            self.tokens.next();
            self.parse_iso_time().ok_or(())?;
        } else if self.peek().is_some() {
            return Ok(self.tokens.next());
        } else {
            self.set_zone(1, 0, Some(0));
        }
        self.is_iso = true;
        Ok(None)
    }

    fn parse_iso_time(&mut self) -> Option<()> {
        let hour = self.fixed(2, 0, 24)?;
        self.time.push(hour);
        self.skip(':').then_some(())?;
        let minute = self.fixed(2, 0, 59)?;
        self.time.push(minute);
        if self.skip(':') {
            let second = self.fixed(2, 0, 59)?;
            self.time.push(second);
            if self.skip('.') {
                let fraction = self.tokens.next()?;
                // At 24:00, the digits behind the milliseconds have to be zeros too
                let is_zero = matches!(fraction, DateToken::Number { value: 0, .. });
                (hour < 24 || is_zero).then_some(())?;
                self.time.push(milliseconds(fraction)?);
            }
        }
        match self.tokens.next() {
            None => return Some(()),
            Some(DateToken::Zone(_, true)) => self.set_zone(1, 0, Some(0)),
            Some(DateToken::Symbol(sign @ ('+' | '-'))) => {
                let (hour, minute) = if let Some(both) = self.fixed(4, 0, 2359) {
                    (both / 100, both % 100)
                } else {
                    let hour = self.fixed(2, 0, 23)?;
                    self.skip(':').then_some(())?;
                    (hour, self.fixed(2, 0, 59)?)
                };
                (minute < 60).then_some(())?;
                self.set_zone(if sign == '-' { -1 } else { 1 }, hour, Some(minute));
            }
            _ => return None,
        }
        self.peek().is_none().then_some(())
    }

    fn parse(mut self) -> Option<f64> {
        let mut next = self.parse_iso().ok()?;
        let mut has_number = !self.day.is_empty();
        while let Some(token) = next {
            match token {
                DateToken::Number { value, .. } => {
                    has_number = true;
                    self.parse_number(value)?;
                }
                DateToken::HalfDay(hours) if !self.time.is_empty() => self.half_day = Some(hours),
                DateToken::Month(month) => {
                    self.named_month = Some(month);
                    self.skip('-');
                }
                DateToken::Zone(hours, _) if has_number => {
                    self.set_zone(hours.signum(), hours.abs(), Some(0));
                }
                DateToken::HalfDay(_) | DateToken::Zone(..) | DateToken::Time | DateToken::Word => {
                    // Other words only stand in front, and apart from the number
                    if has_number || matches!(self.peek(), Some(DateToken::Number { .. })) {
                        return None;
                    }
                }
                DateToken::Symbol(sign @ ('+' | '-'))
                    if !self.time.is_empty()
                        || (self.zone_hour == Some(0) && self.zone_minute == Some(0)) =>
                {
                    has_number = true;
                    let (value, length) = match self.peek() {
                        Some(DateToken::Number { value, length }) => {
                            self.tokens.next();
                            (value, length)
                        }
                        _ => (0, 0),
                    };
                    let sign = if sign == '-' { -1 } else { 1 };
                    match length {
                        _ if self.peek() == Some(DateToken::Symbol(':')) => {
                            self.set_zone(sign, value, None);
                        }
                        1 | 2 => self.set_zone(sign, value, Some(0)),
                        3 | 4 => self.set_zone(sign, value / 100, Some(value % 100)),
                        _ => return None,
                    }
                }
                DateToken::Symbol('+' | '-' | ')') if has_number => return None,
                _ => {}
            }
            next = self.tokens.next();
        }
        self.finish()
    }

    /// A number outside of the ISO format.
    fn parse_number(&mut self, value: i32) -> Option<()> {
        let is_next_time = match self.time.len() {
            1 | 2 => value < 60,
            3 => value < 1000,
            _ => false,
        };
        if self.skip(':') {
            if self.skip(':') {
                self.time.is_empty().then_some(())?;
                self.time.extend([value, 0]);
            } else {
                (self.time.len() < 4).then_some(())?;
                self.time.push(value);
                self.skip('.');
            }
        } else if self.skip('.') && is_next_time {
            self.time.push(value);
            self.time.push(milliseconds(self.tokens.next()?)?);
            self.time.resize(4, 0);
        } else if self.zone_hour.is_some() && self.zone_minute.is_none() && value < 60 {
            self.zone_minute = Some(value);
        } else if is_next_time {
            self.time.push(value);
            self.time.resize(4, 0);
            let is_end = matches!(
                self.peek(),
                None | Some(
                    DateToken::Space | DateToken::Zone(_, true) | DateToken::Symbol('+' | '-')
                )
            );
            is_end.then_some(())?;
        } else {
            (self.day.len() < 3).then_some(())?;
            self.day.push(value);
            self.skip('-');
        }
        Some(())
    }

    /// Puts the parts together, if they are in range.
    #[expect(clippy::suboptimal_flops, reason = "V8 rounds after each step")]
    fn finish(mut self) -> Option<f64> {
        (!self.day.is_empty()).then_some(())?;
        self.day.resize(3, 1);
        let is_day = |value: i32| (1..=31).contains(&value);
        let [first, second, third] = self.day[..] else { return None };
        let (mut year, month, day) = match self.named_month {
            None if self.is_iso || !is_day(first) => (first, second, third),
            None => (third, first, second),
            Some(month) if !is_day(first) => (first, month, second),
            Some(month) => (second, month, first),
        };
        if !self.is_iso {
            year += match year {
                0..=49 => 2000,
                50..=99 => 1900,
                _ => 0,
            };
        }
        self.time.resize(4, 0);
        let [mut hour, minute, second, fraction] = self.time[..] else { return None };
        if let Some(hours) = self.half_day {
            (hour <= 12).then_some(())?;
            hour = hour % 12 + hours;
        }
        // 24:00 is the only time with this hour
        let is_in_range = hour < 24 && minute < 60 && second < 60 && fraction < 1000;
        let is_midnight = (hour, minute, second, fraction) == (24, 0, 0, 0);
        ((1..=12).contains(&month) && is_day(day) && (is_in_range || is_midnight)).then_some(())?;
        // V8 counts the seconds of the zone in 32 bits, and takes what is left of too many
        let zone_hours = self.zone_hour.unwrap_or(0).wrapping_mul(3600);
        let offset = zone_hours.wrapping_add(self.zone_minute.unwrap_or(0) * 60);
        (offset >= 0).then_some(())?;
        let offset = f64::from(self.zone_sign.unwrap_or(1)) * f64::from(offset);
        let days = days_to_month(f64::from(year), f64::from(month - 1)) + f64::from(day - 1);
        let seconds = f64::from((hour * 60 + minute) * 60 + second) - offset;
        Some(time_clip(days * DAY + seconds * 1000.0 + f64::from(fraction)))
    }
}

/// The digits after the point of a second, as three of them.
fn milliseconds(token: DateToken) -> Option<i32> {
    let DateToken::Number { value, length } = token else { return None };
    // The value has nine digits at most
    let missing = u32::try_from(9 - length.min(9)).ok()?;
    Some(value * 10_i32.pow(missing) / 1_000_000)
}

/// `String(date)`.
pub fn date_text(time: f64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    if time.is_nan() {
        return "Invalid Date".to_string();
    }
    let days = (time / DAY).floor();
    let seconds = (time.rem_euclid(DAY) / 1000.0).floor() + 0.0;
    // The mean length of a year leads to the right one or to a neighbor of it
    let close = 1970.0 + (days / 365.2425).floor();
    let mut years = [close + 1.0, close].into_iter();
    let year = years.find(|year| days_to_month(*year, 0.0) <= days).unwrap_or(close - 1.0);
    let (month, name) = MONTHS
        .iter()
        .enumerate()
        .map(|(month, name)| {
            (days_to_month(year, f64::from(u8::try_from(month).unwrap_or(0))), name)
        })
        .rfind(|(start, _)| *start <= days)
        .unwrap_or((days, &"Jan"));
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "below 7")]
    let weekday = DAYS[days.rem_euclid(7.0) as usize];
    let sign = if year < 0.0 { "-" } else { "" };
    let year = format!("{sign}{:04}", year.abs());
    format!(
        "{weekday} {name} {:02} {year} {:02}:{:02}:{:02} GMT+0000 (Coordinated Universal Time)",
        days - month + 1.0,
        (seconds / 3600.0).floor(),
        (seconds / 60.0).floor() % 60.0,
        seconds % 60.0,
    )
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("js_date");
}
