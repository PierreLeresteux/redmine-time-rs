use std::fmt;
use std::iter::Sum;
use std::ops::{Add, AddAssign, Mul, Sub, SubAssign};

use super::Language;

const SECONDS_PER_HOUR: i64 = 3600;
const SECONDS_PER_HUNDREDTH: i32 = 36;

/// A duration in whole seconds, so that sums and comparisons are exact: hours typed with two decimals
/// (0.01 h is 36 s) and minutes logged in Redmine (1h20 is stored as 1.3333 h, 4800 s) add up without drift.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hours(i32);

impl Hours {
    pub const ZERO: Hours = Hours(0);

    /// Hours from a float the way the Kotlin app read them: through the float's shortest decimal form.
    pub fn of(hours: f64) -> Hours {
        Self::try_of(hours).unwrap_or_else(|| panic!("{hours} h is not representable"))
    }

    /// [`Hours::of`] for a value from outside: `None` when it is too large or too precise to be hours.
    pub fn try_of(hours: f64) -> Option<Hours> {
        Self::parse_decimal(&format!("{hours}"))
    }

    /// Reads hours typed with a `.` or a `,`; `None` when the text is not a number or too large to be hours.
    pub fn parse(text: &str) -> Option<Hours> {
        Self::parse_decimal(&text.replace(',', "."))
    }

    /// Whether `text` is hours as typed so far: digits, then an optional `.` or `,` and up to two decimals.
    pub fn is_valid_input(text: &str) -> bool {
        let (integer, fraction) = match text.find(['.', ',']) {
            Some(at) => (&text[..at], Some(&text[at + 1..])),
            None => (text, None),
        };
        let digits = |part: &str| part.chars().all(|c| c.is_ascii_digit());
        digits(integer) && fraction.is_none_or(|f| f.len() <= 2 && digits(f))
    }

    pub fn as_seconds(self) -> i32 {
        self.0
    }

    /// The value sent to Redmine, which stores hours as a float.
    pub fn to_f32(self) -> f32 {
        self.0 as f32 / SECONDS_PER_HOUR as f32
    }

    /// The most hours the two-decimal input can hold without exceeding these.
    pub fn rounded_down_to_hundredths(self) -> Hours {
        Hours(self.0 - self.0 % SECONDS_PER_HUNDREDTH)
    }

    /// Exactly 100 when these hours equal `target`: both are whole numbers of seconds.
    pub fn percent_of(self, target: Hours) -> f32 {
        (self.0 as f64 * 100.0 / target.0 as f64) as f32
    }

    pub fn ratio(self, other: Hours) -> f64 {
        self.0 as f64 / other.0 as f64
    }

    pub fn clamp_min_zero(self) -> Hours {
        self.max(Hours::ZERO)
    }

    /// One or two decimals, rounded half up: "7.5", "3.75", "8.0" (with a comma in French).
    pub fn format(self, language: Language) -> String {
        self.format_with(language.decimal_separator())
    }

    fn format_with(self, separator: char) -> String {
        let hundredths = div_round_half_away(self.0 as i64, SECONDS_PER_HUNDREDTH as i64);
        let sign = if hundredths < 0 { "-" } else { "" };
        let hundredths = hundredths.abs();
        let (units, cents) = (hundredths / 100, hundredths % 100);
        if cents % 10 == 0 {
            format!("{sign}{units}{separator}{}", cents / 10)
        } else {
            format!("{sign}{units}{separator}{cents:02}")
        }
    }

    fn parse_decimal(text: &str) -> Option<Hours> {
        let (negative, unsigned) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text.strip_prefix('+').unwrap_or(text)),
        };
        let (integer, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
        let is_digits = |part: &str| part.chars().all(|c| c.is_ascii_digit());
        if integer.len() + fraction.len() == 0 || !is_digits(integer) || !is_digits(fraction) {
            return None;
        }
        // seconds = digits / 10^scale * 3600, rounded half away from zero, computed exactly.
        let fraction = fraction.trim_end_matches('0');
        let all_digits = format!("{integer}{fraction}");
        let digits: i128 = if all_digits.is_empty() {
            0
        } else {
            all_digits.parse().ok()?
        };
        let scale = 10i128.checked_pow(fraction.len() as u32)?;
        let scaled = digits.checked_mul(SECONDS_PER_HOUR as i128)?;
        let seconds = (scaled + scale / 2) / scale;
        let seconds = if negative { -seconds } else { seconds };
        i32::try_from(seconds).ok().map(Hours)
    }
}

fn div_round_half_away(value: i64, divisor: i64) -> i64 {
    let half = divisor / 2;
    if value >= 0 {
        (value + half) / divisor
    } else {
        (value - half) / divisor
    }
}

impl Add for Hours {
    type Output = Hours;
    fn add(self, other: Hours) -> Hours {
        Hours(self.0 + other.0)
    }
}

impl AddAssign for Hours {
    fn add_assign(&mut self, other: Hours) {
        self.0 += other.0;
    }
}

impl Sub for Hours {
    type Output = Hours;
    fn sub(self, other: Hours) -> Hours {
        Hours(self.0 - other.0)
    }
}

impl SubAssign for Hours {
    fn sub_assign(&mut self, other: Hours) {
        self.0 -= other.0;
    }
}

impl Mul<i32> for Hours {
    type Output = Hours;
    fn mul(self, factor: i32) -> Hours {
        Hours(self.0 * factor)
    }
}

impl Sum for Hours {
    fn sum<I: Iterator<Item = Hours>>(iter: I) -> Hours {
        iter.fold(Hours::ZERO, Add::add)
    }
}

/// The locale-free form ("7.5"), used to fill the hours field and to persist the daily hours.
impl fmt::Display for Hours {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format_with('.'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(value: f64) -> Hours {
        Hours::of(value)
    }

    #[test]
    fn sums_of_decimal_hours_are_exact() {
        let day: Hours = [3.75, 3.7, 0.05].into_iter().map(h).sum();
        assert_eq!(h(7.5), day);
        assert_eq!(h(7.5), h(0.1) * 75);
    }

    #[test]
    fn a_month_of_days_adds_up_to_exactly_the_expected_hours() {
        let month: Hours = (0..23).map(|_| h(3.7) + h(3.8)).sum();
        assert_eq!(h(7.5) * 23, month);
        assert_eq!(100.0, month.percent_of(h(7.5) * 23));
    }

    #[test]
    fn one_hundredth_short_is_never_complete() {
        let target = h(7.5) * 23;
        let logged = target - h(0.01);
        assert!(logged < target);
        assert!(logged.percent_of(target) < 100.0);
    }

    #[test]
    fn hours_read_from_redmine_as_floats_are_the_hours_logged() {
        assert_eq!(h(3.7), Hours::of(3.7f32 as f64));
        assert_eq!(h(3.75), Hours::of(3.75f32 as f64));
    }

    #[test]
    fn minutes_logged_in_redmine_add_up_exactly() {
        let one_hour_twenty = Hours::of((4f32 / 3.0) as f64);
        let day = one_hour_twenty * 3 + h(3.5);
        assert_eq!(h(7.5), day);
        assert_eq!("1.33", one_hour_twenty.format(Language::English));
    }

    #[test]
    fn hours_rounded_down_to_hundredths_never_exceed_the_original() {
        let forty_minutes = Hours::of((2f32 / 3.0) as f64);
        assert_eq!("0.67", forty_minutes.format(Language::English));
        assert_eq!(h(0.66), forty_minutes.rounded_down_to_hundredths());
        assert_eq!(h(3.75), h(3.75).rounded_down_to_hundredths());
    }

    #[test]
    fn hours_sent_to_redmine_keep_their_two_decimals() {
        assert_eq!(3.75f32, h(3.75).to_f32());
        assert_eq!(3.7f32, h(3.7).to_f32());
    }

    #[test]
    fn typed_hours_accept_a_dot_or_a_comma() {
        assert_eq!(Some(h(3.75)), Hours::parse("3.75"));
        assert_eq!(Some(h(3.75)), Hours::parse("3,75"));
        assert_eq!(Some(h(3.0)), Hours::parse("3."));
        assert_eq!(Some(h(0.5)), Hours::parse(",5"));
    }

    #[test]
    fn hours_are_typed_with_up_to_two_decimals() {
        for valid in ["", "3", "3.", "3,7", "3.75", ",5"] {
            assert!(Hours::is_valid_input(valid), "{valid}");
        }
        for invalid in ["3.751", "3,75,", "a", "-1"] {
            assert!(!Hours::is_valid_input(invalid), "{invalid}");
        }
    }

    #[test]
    fn text_that_is_not_hours_parses_to_none() {
        for text in ["", ".", "abc", "99999999999"] {
            assert_eq!(None, Hours::parse(text), "{text}");
        }
    }

    #[test]
    fn hours_show_one_or_two_decimals() {
        assert_eq!("3.75", h(3.75).format(Language::English));
        assert_eq!("3,75", h(3.75).format(Language::French));
        assert_eq!("7.5", h(7.5).format(Language::English));
        assert_eq!("8.0", h(8.0).format(Language::English));
        assert_eq!("127.5", (h(7.5) * 17).format(Language::English));
    }

    #[test]
    fn negative_hours_round_away_from_zero() {
        assert_eq!("-0.5", (h(7.0) - h(7.5)).format(Language::English));
    }
}
