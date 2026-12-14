//! Business rules, free of any UI or I/O: what the Kotlin app computes in its models and `util` package.

pub mod bulk;
pub mod calendar;
pub mod day_copy;
pub mod entries;
pub mod form;
pub mod hours;
pub mod model;
pub mod progress;
pub mod work_hours;

pub use hours::Hours;
pub use model::{Activity, Issue, Project, TimeEntry, User};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Language {
    #[default]
    French,
    English,
}

impl Language {
    /// Any code other than "en" is French, the app's default.
    pub fn from_code(code: &str) -> Language {
        if code.eq_ignore_ascii_case("en") {
            Language::English
        } else {
            Language::French
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Language::French => "fr",
            Language::English => "en",
        }
    }

    pub fn decimal_separator(self) -> char {
        match self {
            Language::French => ',',
            Language::English => '.',
        }
    }
}
