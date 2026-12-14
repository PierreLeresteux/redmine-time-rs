//! The FR/EN string table, its `String.format`-style placeholders and the date wording.

mod table;

use jiff::civil::Date;

use crate::domain::Language;
use crate::domain::calendar::iso_day;

/// A value for a `%s`, `%d` or `%.1f` placeholder.
#[derive(Clone, Debug)]
pub enum Arg {
    Str(String),
    Int(i64),
    Float(f64),
}

impl From<&str> for Arg {
    fn from(value: &str) -> Arg {
        Arg::Str(value.to_owned())
    }
}

impl From<String> for Arg {
    fn from(value: String) -> Arg {
        Arg::Str(value)
    }
}

impl From<i32> for Arg {
    fn from(value: i32) -> Arg {
        Arg::Int(value.into())
    }
}

impl From<usize> for Arg {
    fn from(value: usize) -> Arg {
        Arg::Int(value as i64)
    }
}

impl From<i8> for Arg {
    fn from(value: i8) -> Arg {
        Arg::Int(value.into())
    }
}

impl From<f32> for Arg {
    fn from(value: f32) -> Arg {
        Arg::Float(value.into())
    }
}

/// Looks `key` up in `language`, then in the other language, else returns the key itself.
pub fn text(language: Language, key: &str) -> String {
    let (first, second) = match language {
        Language::French => (table::FR, table::EN),
        Language::English => (table::EN, table::FR),
    };
    let lookup =
        |entries: &[(&str, &'static str)]| entries.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    let raw = lookup(first).or_else(|| lookup(second)).unwrap_or(key);
    raw.replace("{SAVE}", &save_shortcut())
}

/// [`text`] with its placeholders filled in order, formatted as Java's `String.format` does in `language`.
pub fn format(language: Language, key: &str, args: &[Arg]) -> String {
    fill(language, &text(language, key), args)
}

fn fill(language: Language, template: &str, args: &[Arg]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut args = args.iter();
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let mut spec = String::new();
        while let Some(&next) = chars.peek() {
            chars.next();
            if next.is_ascii_alphabetic() || next == '%' {
                spec.push(next);
                break;
            }
            spec.push(next);
        }
        match (spec.as_str(), args.next()) {
            ("%", _) => out.push('%'),
            (_, Some(Arg::Str(value))) => out.push_str(value),
            (_, Some(Arg::Int(value))) => out.push_str(&value.to_string()),
            (spec, Some(Arg::Float(value))) => {
                out.push_str(&format_float(language, *value, decimals(spec)))
            }
            (spec, None) => {
                out.push('%');
                out.push_str(spec);
            }
        }
    }
    out
}

fn decimals(spec: &str) -> usize {
    spec.strip_prefix('.')
        .and_then(|rest| rest.trim_end_matches('f').parse().ok())
        .unwrap_or(6)
}

/// Rounded half up, as `java.util.Formatter` does, with the language's decimal separator.
fn format_float(language: Language, value: f64, decimals: usize) -> String {
    let factor = 10f64.powi(decimals as i32);
    let rounded = (value * factor).round() / factor;
    format!("{rounded:.decimals$}").replace('.', &language.decimal_separator().to_string())
}

/// The save shortcut as the platform writes it: "⌘S" on macOS, "Ctrl+S" elsewhere.
pub fn save_shortcut() -> String {
    shortcut("S")
}

pub fn shortcut(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        format!("Ctrl+{key}")
    }
}

const MONTHS_EN: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const MONTHS_FR: [&str; 12] = [
    "janvier",
    "février",
    "mars",
    "avril",
    "mai",
    "juin",
    "juillet",
    "août",
    "septembre",
    "octobre",
    "novembre",
    "décembre",
];
const WEEKDAYS_EN: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const WEEKDAYS_FR: [&str; 7] = [
    "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche",
];
const WEEKDAYS_EN_SHORT: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const WEEKDAYS_FR_SHORT: [&str; 7] = ["Lun", "Mar", "Mer", "Jeu", "Ven", "Sam", "Dim"];

/// The month's name (1..=12); the short form is its first three letters.
pub fn month_name(language: Language, month: i8, full: bool) -> String {
    let name = match language {
        Language::English => MONTHS_EN[month as usize - 1],
        Language::French => MONTHS_FR[month as usize - 1],
    };
    if full {
        name.to_owned()
    } else {
        name.chars().take(3).collect()
    }
}

/// The weekday's name (ISO 1..=7); French full names are lowercase.
pub fn weekday_name(language: Language, iso_day: i8, full: bool) -> &'static str {
    let index = iso_day as usize - 1;
    match (language, full) {
        (Language::English, true) => WEEKDAYS_EN[index],
        (Language::English, false) => WEEKDAYS_EN_SHORT[index],
        (Language::French, true) => WEEKDAYS_FR[index],
        (Language::French, false) => WEEKDAYS_FR_SHORT[index],
    }
}

/// "25/12/2023" in French, "12/25/23" in English.
pub fn format_short(language: Language, date: Date) -> String {
    match language {
        Language::English => format!(
            "{:02}/{:02}/{:02}",
            date.month(),
            date.day(),
            date.year() % 100
        ),
        Language::French => format!("{:02}/{:02}/{:04}", date.day(), date.month(), date.year()),
    }
}

/// "Lundi 25 décembre" in French, "Monday, December 25" in English.
pub fn format_day(language: Language, date: Date) -> String {
    let weekday = weekday_label(language, date);
    let month = month_name(language, date.month(), true);
    match language {
        Language::English => format!("{weekday}, {month} {}", date.day()),
        Language::French => format!("{weekday} {} {month}", date.day()),
    }
}

/// "Lundi 25 décembre 2023" in French, "Monday, December 25, 2023" in English.
pub fn format_full(language: Language, date: Date) -> String {
    match language {
        Language::English => format!("{}, {}", format_day(language, date), date.year()),
        Language::French => format!("{} {}", format_day(language, date), date.year()),
    }
}

fn weekday_label(language: Language, date: Date) -> String {
    let name = weekday_name(language, iso_day(date), true);
    let mut chars = name.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    const CHRISTMAS: Date = date(2023, 12, 25);

    #[test]
    fn dates_in_french() {
        assert_eq!("25/12/2023", format_short(Language::French, CHRISTMAS));
        assert_eq!(
            "Lundi 25 décembre 2023",
            format_full(Language::French, CHRISTMAS)
        );
        assert_eq!("Lundi 25 décembre", format_day(Language::French, CHRISTMAS));
    }

    #[test]
    fn dates_in_english() {
        assert_eq!("12/25/23", format_short(Language::English, CHRISTMAS));
        assert_eq!(
            "Monday, December 25, 2023",
            format_full(Language::English, CHRISTMAS)
        );
        assert_eq!(
            "Monday, December 25",
            format_day(Language::English, CHRISTMAS)
        );
    }

    #[test]
    fn every_key_exists_in_both_languages() {
        let keys = |entries: &[(&str, &str)]| {
            let mut keys: Vec<String> = entries.iter().map(|(key, _)| key.to_string()).collect();
            keys.sort();
            keys
        };
        assert_eq!(keys(table::FR), keys(table::EN));
    }

    #[test]
    fn a_missing_key_falls_back_to_itself() {
        assert_eq!("no_such_key", text(Language::French, "no_such_key"));
    }

    #[test]
    fn placeholders_follow_java_formatting() {
        assert_eq!(
            "a 3 b",
            fill(
                Language::French,
                "%s %d %s",
                &["a".into(), 3.into(), "b".into()]
            )
        );
        assert_eq!(
            "45,3 %",
            fill(Language::French, "%.1f %%", &[45.25f32.into()])
        );
        assert_eq!(
            "45.3%",
            fill(Language::English, "%.1f%%", &[45.25f32.into()])
        );
    }

    #[test]
    fn the_save_shortcut_is_spelled_for_the_platform() {
        let label = text(Language::English, "add_entry");
        assert!(label.contains(&save_shortcut()), "{label}");
    }
}
