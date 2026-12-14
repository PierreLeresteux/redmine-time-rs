//! The settings of `ConfigurationManager`, stored under the same keys of the Java preferences node.

pub mod prefs;

use anyhow::Result;

use crate::domain::calendar::IsoDay;
use crate::domain::{Hours, Language};
use prefs::PreferenceStore;

pub const PREFERENCES_NODE: &str = "com/ps/redmine";

const KEY_REDMINE_URI: &str = "redmine.uri";
const KEY_API_KEY: &str = "redmine.apiKey";
const KEY_DARK_THEME: &str = "redmine.darkTheme";
const KEY_LANGUAGE: &str = "redmine.language";
const KEY_NON_WORKING_ISO_DAYS: &str = "redmine.nonWorkingIsoDays";
const KEY_DAILY_HOURS: &str = "redmine.dailyHours";
/// Rust port only: the Kotlin app has no theme choice and leaves this key alone.
const KEY_THEME: &str = "redmine.theme";

const DEFAULT_REDMINE_URI: &str = "https://redmine.local/";
const MAX_NON_WORKING_DAYS: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub redmine_uri: String,
    pub api_key: String,
    pub dark_theme: bool,
    /// A bundled kit theme by name; none is the kit's default light or dark theme.
    pub theme: Option<String>,
    pub language: Language,
    /// A subset of Monday (1) to Friday (5), at most four days.
    pub non_working_iso_days: Vec<IsoDay>,
    /// 6.0 to 7.5, in steps of 0.5.
    pub daily_hours: Hours,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            redmine_uri: String::new(),
            api_key: String::new(),
            dark_theme: false,
            theme: None,
            language: Language::French,
            non_working_iso_days: Vec::new(),
            daily_hours: daily_hours_max(),
        }
    }
}

/// The daily hours offered in the settings.
pub fn daily_hours_choices() -> Vec<Hours> {
    [6.0, 6.5, 7.0, 7.5].into_iter().map(Hours::of).collect()
}

fn daily_hours_max() -> Hours {
    Hours::of(7.5)
}

/// Clamps to 6.0..=7.5 and rounds to the nearest 0.5, half up.
pub fn normalize_daily_hours(value: Hours) -> Hours {
    let step = Hours::of(0.5);
    let clamped = value.clamp(Hours::of(6.0), daily_hours_max());
    step * (clamped.ratio(step) + 0.5).floor() as i32
}

/// The weekdays in `csv` that may be non-working: Monday to Friday, sorted, at most four.
pub fn parse_non_working_days(csv: &str) -> Vec<IsoDay> {
    let mut days: Vec<IsoDay> = csv
        .split(',')
        .filter_map(|part| part.trim().parse().ok())
        .filter(|day| (1..=5).contains(day))
        .collect();
    days.sort_unstable();
    days.dedup();
    days.truncate(MAX_NON_WORKING_DAYS);
    days
}

/// Java's `Boolean.parseBoolean`: true only for "true", whatever the case.
fn java_boolean(text: &str) -> bool {
    text.eq_ignore_ascii_case("true")
}

/// Reads an environment variable; injected so tests need not touch the process environment.
pub type EnvLookup = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

pub struct ConfigStore {
    store: Box<dyn PreferenceStore>,
    env: EnvLookup,
}

impl ConfigStore {
    /// The configuration the Kotlin app reads, with `REDMINE_*` environment variables as defaults.
    pub fn system() -> ConfigStore {
        ConfigStore::new(
            prefs::java_user_node(PREFERENCES_NODE),
            Box::new(|name| std::env::var(name).ok()),
        )
    }

    pub fn new(store: Box<dyn PreferenceStore>, env: EnvLookup) -> ConfigStore {
        ConfigStore { store, env }
    }

    /// The stored value wins over the environment variable, which wins over the default.
    pub fn load(&self) -> Config {
        let stored = |key: &str| self.store.get(key);
        let dark_theme = stored(KEY_DARK_THEME)
            .or_else(|| (self.env)("REDMINE_DARK_THEME"))
            .is_some_and(|value| java_boolean(&value));
        Config {
            redmine_uri: stored(KEY_REDMINE_URI)
                .or_else(|| (self.env)("REDMINE_URL"))
                .unwrap_or_else(|| DEFAULT_REDMINE_URI.to_owned()),
            api_key: stored(KEY_API_KEY)
                .or_else(|| (self.env)("REDMINE_API_KEY"))
                .unwrap_or_default(),
            dark_theme,
            theme: stored(KEY_THEME).filter(|name| !name.is_empty()),
            language: Language::from_code(&stored(KEY_LANGUAGE).unwrap_or_else(|| "fr".to_owned())),
            non_working_iso_days: parse_non_working_days(
                &stored(KEY_NON_WORKING_ISO_DAYS).unwrap_or_default(),
            ),
            daily_hours: normalize_daily_hours(
                stored(KEY_DAILY_HOURS)
                    .and_then(|text| Hours::parse(&text))
                    .unwrap_or_else(daily_hours_max),
            ),
        }
    }

    pub fn save(&self, config: &Config) -> Result<()> {
        let mut days = config.non_working_iso_days.clone();
        days.sort_unstable();
        days.truncate(MAX_NON_WORKING_DAYS);
        let days = days
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        self.store.put_all(&[
            (KEY_REDMINE_URI, config.redmine_uri.clone()),
            (KEY_API_KEY, config.api_key.clone()),
            (KEY_DARK_THEME, config.dark_theme.to_string()),
            (KEY_THEME, config.theme.clone().unwrap_or_default()),
            (KEY_LANGUAGE, config.language.code().to_owned()),
            (KEY_NON_WORKING_ISO_DAYS, days),
            (
                KEY_DAILY_HOURS,
                normalize_daily_hours(config.daily_hours).to_string(),
            ),
        ])
    }

    pub fn preferences(&self) -> &dyn PreferenceStore {
        self.store.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prefs::MemoryStore;

    fn store(values: &[(&str, &str)], env: &'static [(&'static str, &'static str)]) -> ConfigStore {
        ConfigStore::new(
            Box::new(MemoryStore::with(values)),
            Box::new(move |name| {
                env.iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            }),
        )
    }

    #[test]
    fn an_empty_store_gives_the_kotlin_defaults() {
        let config = store(&[], &[]).load();
        assert_eq!("https://redmine.local/", config.redmine_uri);
        assert_eq!("", config.api_key);
        assert!(!config.dark_theme);
        assert_eq!(None, config.theme);
        assert_eq!(Language::French, config.language);
        assert!(config.non_working_iso_days.is_empty());
        assert_eq!(Hours::of(7.5), config.daily_hours);
    }

    #[test]
    fn environment_variables_apply_only_without_a_stored_value() {
        let env = &[
            ("REDMINE_URL", "https://env/"),
            ("REDMINE_API_KEY", "k"),
            ("REDMINE_DARK_THEME", "TRUE"),
        ];
        let config = store(&[], env).load();
        assert_eq!(
            ("https://env/", "k", true),
            (
                config.redmine_uri.as_str(),
                config.api_key.as_str(),
                config.dark_theme
            )
        );
        let config = store(
            &[
                ("redmine.uri", "https://stored/"),
                ("redmine.darkTheme", "false"),
            ],
            env,
        )
        .load();
        assert_eq!("https://stored/", config.redmine_uri);
        assert!(!config.dark_theme);
    }

    #[test]
    fn stored_values_are_normalized() {
        let config = store(
            &[
                ("redmine.nonWorkingIsoDays", "5, 3,9,1,2,3,4"),
                ("redmine.dailyHours", "6.74"),
                ("redmine.language", "EN"),
            ],
            &[],
        )
        .load();
        assert_eq!(vec![1, 2, 3, 4], config.non_working_iso_days);
        assert_eq!(Hours::of(6.5), config.daily_hours);
        assert_eq!(Language::English, config.language);
        assert_eq!(Hours::of(7.0), normalize_daily_hours(Hours::of(6.75)));
        assert_eq!(Hours::of(6.0), normalize_daily_hours(Hours::of(2.0)));
        assert_eq!(Hours::of(7.5), normalize_daily_hours(Hours::of(9.0)));
    }

    #[test]
    fn the_default_theme_is_saved_as_an_empty_value() {
        let config_store = store(&[("redmine.theme", "Catppuccin Latte")], &[]);
        config_store.save(&Config::default()).unwrap();
        assert_eq!(
            Some(String::new()),
            config_store.preferences().get("redmine.theme")
        );
        assert_eq!(None, config_store.load().theme);
    }

    #[test]
    fn saving_writes_the_kotlin_formats() {
        let config_store = store(&[("lucca.absenceTargets", "{}")], &[]);
        let config = Config {
            redmine_uri: "https://r/".into(),
            api_key: "secret".into(),
            dark_theme: true,
            theme: Some("Catppuccin Mocha".into()),
            language: Language::English,
            non_working_iso_days: vec![5, 3],
            daily_hours: Hours::of(7.0),
        };
        config_store.save(&config).unwrap();
        let stored = |key| config_store.preferences().get(key).unwrap();
        assert_eq!("true", stored("redmine.darkTheme"));
        assert_eq!("Catppuccin Mocha", stored("redmine.theme"));
        assert_eq!("en", stored("redmine.language"));
        assert_eq!("3,5", stored("redmine.nonWorkingIsoDays"));
        assert_eq!("7.0", stored("redmine.dailyHours"));
        assert_eq!("{}", stored("lucca.absenceTargets"));
        assert_eq!(
            Config {
                non_working_iso_days: vec![3, 5],
                ..config
            },
            config_store.load()
        );
    }
}
