//! What the entry form shows and allows, independent of how it is drawn.

use jiff::civil::Date;

use super::calendar::YearMonth;
use super::work_hours::{hours_kept, is_day_full};
use super::{Activity, Hours, Issue, Project, TimeEntry};

pub const MAX_COMMENT_CHARS: usize = 255;
pub const COMMENT_WARNING_CHARS: usize = 240;

/// The fields as typed, for a new entry (`editing` is `None`) or an existing one.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub editing: Option<TimeEntry>,
    pub date: Date,
    pub hours: String,
    pub comments: String,
    pub project: Option<Project>,
    pub activity: Option<Activity>,
    pub issue: Option<Issue>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoursError {
    Invalid,
    NotPositive,
    AboveDaily,
}

/// The line under the hours field, by priority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoursHint {
    Error(HoursError),
    DayFullNoNewEntry,
    /// Redmine will keep nothing of this entry.
    DayFull,
    Capped {
        kept: Hours,
    },
    OtherEntries {
        other: Hours,
    },
}

/// The day the form shows, seen through the month's loaded entries.
#[derive(Clone, Debug, PartialEq)]
pub struct DayView {
    /// `false` outside the loaded month, where the day's entries are unknown.
    pub loaded: bool,
    pub entries: Vec<TimeEntry>,
    pub is_full: bool,
    /// Hours of the day's other entries: the entry being edited is left out.
    pub other_hours: Hours,
}

impl DayView {
    pub fn new(
        draft: &Draft,
        logged: &[TimeEntry],
        loaded_month: Option<YearMonth>,
        daily: Hours,
    ) -> DayView {
        let loaded = loaded_month == Some(YearMonth::of(draft.date));
        let entries: Vec<TimeEntry> = logged
            .iter()
            .filter(|entry| entry.date == draft.date)
            .cloned()
            .collect();
        let total: Hours = entries.iter().map(|entry| entry.hours).sum();
        let editing_id = draft.editing.as_ref().and_then(|entry| entry.id);
        let other_hours = entries
            .iter()
            .filter(|entry| editing_id.is_none() || entry.id != editing_id)
            .map(|entry| entry.hours)
            .sum();
        DayView {
            loaded,
            is_full: loaded && is_day_full(total, daily),
            entries,
            other_hours,
        }
    }

    /// What "full day" / "rest of day" fills in: the day's room, rounded down to what the field can show.
    pub fn remaining_hours(&self, daily: Hours) -> Hours {
        (daily - self.other_hours)
            .clamp_min_zero()
            .rounded_down_to_hundredths()
    }

    /// Where the form stands among the day's entries; a new entry comes after all of them.
    pub fn position(&self, draft: &Draft) -> Option<usize> {
        match &draft.editing {
            None => self.loaded.then_some(self.entries.len()),
            Some(entry) => self.entries.iter().position(|other| other.id == entry.id),
        }
    }
}

impl Draft {
    pub fn new(date: Date) -> Draft {
        Draft {
            editing: None,
            date,
            hours: String::new(),
            comments: String::new(),
            project: None,
            activity: None,
            issue: None,
        }
    }

    /// The form opened on `entry`. The project is restored once the projects are known.
    pub fn editing(entry: &TimeEntry) -> Draft {
        Draft {
            editing: Some(entry.clone()),
            date: entry.date,
            hours: entry.hours.to_string(),
            comments: entry.comments.clone().unwrap_or_default(),
            project: None,
            activity: Some(entry.activity.clone()),
            issue: Some(entry.issue.clone()),
        }
    }

    /// A list entry copied into a new-entry form, keeping the form's date.
    pub fn copy_of(&mut self, source: &TimeEntry, project: Project, activity: Activity) {
        self.hours = source.hours.to_string();
        self.comments = source.comments.clone().unwrap_or_default();
        self.project = Some(project);
        self.issue = Some(source.issue.clone());
        self.activity = Some(activity);
    }

    pub fn parsed_hours(&self) -> Option<Hours> {
        Hours::parse(&self.hours)
    }

    pub fn hours_error(&self, daily: Hours) -> Option<HoursError> {
        typed_hours_error(&self.hours, daily)
    }

    pub fn hours_hint(&self, day: &DayView, daily: Hours) -> Option<HoursHint> {
        if let Some(error) = self.hours_error(daily) {
            return Some(HoursHint::Error(error));
        }
        if self.editing.is_none() && day.is_full {
            return Some(HoursHint::DayFullNoNewEntry);
        }
        if let Some(hours) = self.parsed_hours() {
            let kept = hours_kept(hours, day.other_hours, daily);
            if kept < hours {
                return Some(if kept == Hours::ZERO {
                    HoursHint::DayFull
                } else {
                    HoursHint::Capped { kept }
                });
            }
        }
        (day.other_hours > Hours::ZERO).then_some(HoursHint::OtherEntries {
            other: day.other_hours,
        })
    }

    /// Whether the fields hold something the user would lose by leaving the form.
    pub fn has_changes(&self) -> bool {
        let Some(entry) = &self.editing else {
            return !self.hours.is_empty()
                || !self.comments.is_empty()
                || self.project.is_some()
                || self.activity.is_some()
                || self.issue.is_some();
        };
        // A selection not restored yet is never an edit: the dropdowns cannot be cleared.
        let differs =
            |selected: Option<i32>, original: i32| selected.is_some_and(|id| id != original);
        // The field shows hours rounded to two decimals: 1h20 (1.3333 h) reads back as 1.33.
        self.parsed_hours() != Hours::parse(&entry.hours.to_string())
            || self.comments != entry.comments.clone().unwrap_or_default()
            || differs(self.project.as_ref().map(|p| p.id), entry.project.id)
            || differs(self.activity.as_ref().map(|a| a.id), entry.activity.id)
            || differs(self.issue.as_ref().map(|i| i.id), entry.issue.id)
            || self.date != entry.date
    }

    /// An untouched new-entry form flags no missing field: nothing has been left out yet.
    pub fn shows_missing_fields(&self) -> bool {
        self.editing.is_some() || self.has_changes()
    }

    pub fn is_filled_new_entry(&self) -> bool {
        self.editing.is_none() && self.has_changes()
    }

    /// Every field is set and acceptable, and the day has room for a new entry.
    pub fn is_complete(&self, day: &DayView, daily: Hours) -> bool {
        let hours_ok = self
            .parsed_hours()
            .is_some_and(|hours| hours > Hours::ZERO && hours <= daily);
        self.project.is_some()
            && self.activity.is_some()
            && self.issue.is_some()
            && !self.comments.is_empty()
            && hours_ok
            && self.has_room(day)
    }

    /// An open entry always fits its day; a new one needs a day that is not full yet.
    pub fn has_room(&self, day: &DayView) -> bool {
        self.editing.is_some() || !day.is_full
    }

    /// The entry to send to Redmine, when the fields are complete enough.
    pub fn to_entry(&self) -> Option<TimeEntry> {
        Some(TimeEntry {
            id: self.editing.as_ref().and_then(|entry| entry.id),
            date: self.date,
            hours: self.parsed_hours().unwrap_or(Hours::ZERO),
            activity: self.activity.clone()?,
            project: self.project.clone()?,
            issue: self.issue.clone()?,
            comments: Some(self.comments.clone()),
        })
    }
}

/// What is wrong with typed hours; nothing while the field is empty.
pub fn typed_hours_error(text: &str, daily: Hours) -> Option<HoursError> {
    if text.is_empty() {
        return None;
    }
    match Hours::parse(text) {
        None => Some(HoursError::Invalid),
        Some(hours) if hours <= Hours::ZERO => Some(HoursError::NotPositive),
        Some(hours) if hours > daily => Some(HoursError::AboveDaily),
        Some(_) => None,
    }
}

/// Accepts a typed hours value only when it can still become valid hours.
pub fn accepts_hours_input(text: &str) -> bool {
    text.is_empty() || Hours::is_valid_input(text)
}

/// Counted in UTF-16 units, as Java's `String.length`.
pub fn comment_length(text: &str) -> usize {
    text.encode_utf16().count()
}

pub fn accepts_comment_input(text: &str) -> bool {
    comment_length(text) <= MAX_COMMENT_CHARS
}

/// The entry of `day` that the form opens on, preferring one on the issue being shown.
pub fn entry_to_show(
    logged: &[TimeEntry],
    day: Date,
    preferred_issue_id: Option<i32>,
) -> Option<TimeEntry> {
    let mut candidates = logged.iter().filter(|entry| entry.date == day);
    let first = candidates.clone().next();
    candidates
        .find(|entry| Some(entry.issue.id) == preferred_issue_id)
        .or(first)
        .cloned()
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    const DAY: Date = date(2026, 3, 10);

    fn daily() -> Hours {
        Hours::of(7.5)
    }

    fn entry(id: i32, day: Date, hours: f64, issue: i32) -> TimeEntry {
        TimeEntry {
            id: Some(id),
            date: day,
            hours: Hours::of(hours),
            activity: Activity {
                id: 9,
                name: "Dev".into(),
            },
            project: Project {
                id: 1,
                name: "P".into(),
            },
            issue: Issue {
                id: issue,
                subject: format!("Issue {issue}"),
            },
            comments: Some(format!("c{id}")),
        }
    }

    fn filled(day: Date) -> Draft {
        Draft {
            hours: "2".into(),
            comments: "work".into(),
            project: Some(Project {
                id: 1,
                name: "P".into(),
            }),
            activity: Some(Activity {
                id: 9,
                name: "Dev".into(),
            }),
            issue: Some(Issue {
                id: 5,
                subject: "x".into(),
            }),
            ..Draft::new(day)
        }
    }

    fn view(draft: &Draft, logged: &[TimeEntry]) -> DayView {
        DayView::new(draft, logged, Some(YearMonth::of(DAY)), daily())
    }

    #[test]
    fn an_untouched_new_entry_has_no_changes_and_flags_nothing() {
        let draft = Draft::new(DAY);
        assert!(!draft.has_changes());
        assert!(!draft.shows_missing_fields());
    }

    #[test]
    fn an_entry_reopened_unchanged_has_no_changes_even_before_its_lists_load() {
        let original = entry(1, DAY, 4.0 / 3.0, 5);
        let draft = Draft::editing(&original);
        assert_eq!("1.33", draft.hours);
        assert!(!draft.has_changes());
        let restored = Draft {
            project: Some(original.project.clone()),
            activity: Some(original.activity.clone()),
            ..draft.clone()
        };
        assert!(!restored.has_changes());
        assert!(
            Draft {
                date: date(2026, 3, 11),
                ..draft
            }
            .has_changes()
        );
    }

    #[test]
    fn hours_errors_come_in_a_fixed_order() {
        let mut draft = Draft::new(DAY);
        assert_eq!(None, draft.hours_error(daily()));
        draft.hours = "abc".into();
        assert_eq!(Some(HoursError::Invalid), draft.hours_error(daily()));
        draft.hours = "0".into();
        assert_eq!(Some(HoursError::NotPositive), draft.hours_error(daily()));
        draft.hours = "7.6".into();
        assert_eq!(Some(HoursError::AboveDaily), draft.hours_error(daily()));
        draft.hours = "7,5".into();
        assert_eq!(None, draft.hours_error(daily()));
    }

    #[test]
    fn a_full_day_takes_no_new_entry_but_its_entries_stay_editable() {
        let logged = [entry(1, DAY, 7.5, 5)];
        let draft = filled(DAY);
        let day = view(&draft, &logged);
        assert!(day.is_full);
        assert!(!draft.is_complete(&day, daily()));
        assert_eq!(
            Some(HoursHint::DayFullNoNewEntry),
            draft.hours_hint(&day, daily())
        );

        let editing = Draft {
            hours: "7.5".into(),
            project: filled(DAY).project,
            activity: filled(DAY).activity,
            ..Draft::editing(&logged[0])
        };
        let day = view(&editing, &logged);
        assert_eq!(Hours::ZERO, day.other_hours);
        assert!(editing.is_complete(&day, daily()));
        assert_eq!(None, editing.hours_hint(&day, daily()));
    }

    #[test]
    fn hours_past_the_day_are_flagged_as_capped() {
        let logged = [entry(1, DAY, 6.0, 5)];
        let mut draft = filled(DAY);
        draft.hours = "2".into();
        let day = view(&draft, &logged);
        assert_eq!(
            Some(HoursHint::Capped {
                kept: Hours::of(1.5)
            }),
            draft.hours_hint(&day, daily())
        );
        assert_eq!(Hours::of(1.5), day.remaining_hours(daily()));
        draft.hours = "1".into();
        assert_eq!(
            Some(HoursHint::OtherEntries {
                other: Hours::of(6.0)
            }),
            draft.hours_hint(&day, daily())
        );
    }

    #[test]
    fn the_rest_of_the_day_is_rounded_down_to_hundredths() {
        let logged = [entry(1, DAY, 1.0 / 3.0, 5)];
        let day = view(&Draft::new(DAY), &logged);
        assert_eq!("7.16", day.remaining_hours(daily()).to_string());
    }

    #[test]
    fn the_form_needs_every_field_and_valid_hours() {
        let draft = filled(DAY);
        let day = view(&draft, &[]);
        assert!(draft.is_complete(&day, daily()));
        assert!(
            !Draft {
                comments: String::new(),
                ..draft.clone()
            }
            .is_complete(&day, daily())
        );
        assert!(
            !Draft {
                issue: None,
                ..draft.clone()
            }
            .is_complete(&day, daily())
        );
        assert!(
            !Draft {
                hours: "8".into(),
                ..draft.clone()
            }
            .is_complete(&day, daily())
        );
        let sent = draft.to_entry().unwrap();
        assert_eq!(
            (None, Hours::of(2.0), Some("work".to_owned())),
            (sent.id, sent.hours, sent.comments)
        );
    }

    #[test]
    fn a_new_entry_comes_after_the_days_entries_and_is_unknown_outside_the_loaded_month() {
        let logged = [entry(1, DAY, 2.0, 5), entry(2, DAY, 2.0, 6)];
        let draft = Draft::new(DAY);
        assert_eq!(Some(2), view(&draft, &logged).position(&draft));
        let second = Draft::editing(&logged[1]);
        assert_eq!(Some(1), view(&second, &logged).position(&second));
        let elsewhere = Draft::new(date(2026, 4, 1));
        assert_eq!(None, view(&elsewhere, &logged).position(&elsewhere));
        assert!(!view(&elsewhere, &logged).is_full);
    }

    #[test]
    fn the_day_opens_on_the_entry_of_the_issue_shown() {
        let logged = [entry(1, DAY, 2.0, 5), entry(2, DAY, 2.0, 6)];
        assert_eq!(
            Some(2),
            entry_to_show(&logged, DAY, Some(6)).and_then(|e| e.id)
        );
        assert_eq!(
            Some(1),
            entry_to_show(&logged, DAY, Some(99)).and_then(|e| e.id)
        );
        assert_eq!(None, entry_to_show(&logged, date(2026, 3, 11), Some(5)));
    }

    #[test]
    fn typed_input_is_filtered() {
        assert!(accepts_hours_input(""));
        assert!(accepts_hours_input("7,"));
        assert!(!accepts_hours_input("7.555"));
        assert!(accepts_comment_input(&"é".repeat(255)));
        assert!(!accepts_comment_input(&"a".repeat(256)));
    }
}
