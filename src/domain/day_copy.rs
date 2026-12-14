use jiff::civil::Date;

use super::calendar::{IsoDay, is_business_day};
use super::{Hours, TimeEntry};

/// The entries to create on a day so that it repeats the work logged on `source_date`.
#[derive(Clone, Debug, PartialEq)]
pub struct DayCopy {
    pub source_date: Date,
    pub entries: Vec<TimeEntry>,
}

impl DayCopy {
    pub fn hours(&self) -> Hours {
        self.entries.iter().map(|entry| entry.hours).sum()
    }
}

/// Copies onto the business day `target` the last earlier business day with work, up to what is left of
/// `daily_hours`, skipping entries `target` already holds. `None` when there is nothing to copy or no room left.
pub fn plan_day_copy(
    target: Date,
    entries: &[TimeEntry],
    absence_issue_ids: &[i32],
    non_working_iso_days: &[IsoDay],
    daily_hours: Hours,
) -> Option<DayCopy> {
    if !is_business_day(target, non_working_iso_days) {
        return None;
    }
    let work: Vec<&TimeEntry> = entries
        .iter()
        .filter(|entry| !absence_issue_ids.contains(&entry.issue.id) && entry.hours > Hours::ZERO)
        .collect();
    let source_date = work
        .iter()
        .map(|entry| entry.date)
        .filter(|&date| date < target && is_business_day(date, non_working_iso_days))
        .max()?;
    let on_target: Vec<&TimeEntry> = entries
        .iter()
        .filter(|entry| entry.date == target)
        .collect();
    let mut already_there: Vec<CopyKey> = on_target.iter().map(|entry| copy_key(entry)).collect();
    let mut room = (daily_hours - on_target.iter().map(|entry| entry.hours).sum())
        .rounded_down_to_hundredths();
    let mut copies = Vec::new();
    for entry in work.iter().filter(|entry| entry.date == source_date) {
        if let Some(index) = already_there.iter().position(|key| *key == copy_key(entry)) {
            already_there.remove(index);
            continue;
        }
        if room <= Hours::ZERO {
            break;
        }
        let hours = entry.hours.min(room);
        copies.push(TimeEntry {
            id: None,
            date: target,
            hours,
            ..(*entry).clone()
        });
        room -= hours;
    }
    (!copies.is_empty()).then_some(DayCopy {
        source_date,
        entries: copies,
    })
}

type CopyKey<'a> = (i32, i32, &'a str);

fn copy_key(entry: &TimeEntry) -> CopyKey<'_> {
    (
        entry.issue.id,
        entry.activity.id,
        entry.comments.as_deref().unwrap_or(""),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Activity, Issue, Project};
    use jiff::civil::date;

    const ABSENCE_ISSUE: i32 = 99;
    // 2026-12-03 is a Thursday, 2026-12-04 a Friday, 2026-12-07 the next Monday.
    const THURSDAY: Date = date(2026, 12, 3);
    const FRIDAY: Date = date(2026, 12, 4);
    const MONDAY: Date = date(2026, 12, 7);

    fn entry_on_issue(id: i32, date: Date, hours: f64, issue: i32) -> TimeEntry {
        TimeEntry {
            id: Some(id),
            date,
            hours: Hours::of(hours),
            activity: Activity {
                id: 1,
                name: "Dev".into(),
            },
            project: Project {
                id: 1,
                name: "Project".into(),
            },
            issue: Issue {
                id: issue,
                subject: format!("Issue {issue}"),
            },
            comments: Some(format!("Work on {issue}")),
        }
    }

    fn entry(id: i32, date: Date, hours: f64) -> TimeEntry {
        entry_on_issue(id, date, hours, id)
    }

    fn moved(entry: &TimeEntry, date: Date) -> TimeEntry {
        TimeEntry {
            id: None,
            date,
            ..entry.clone()
        }
    }

    fn plan(target: Date, entries: &[TimeEntry], non_working: &[IsoDay]) -> Option<DayCopy> {
        plan_day_copy(
            target,
            entries,
            &[ABSENCE_ISSUE],
            non_working,
            Hours::of(7.5),
        )
    }

    fn hours_of(copy: Option<DayCopy>) -> Vec<Hours> {
        copy.unwrap()
            .entries
            .iter()
            .map(|entry| entry.hours)
            .collect()
    }

    #[test]
    fn an_empty_day_repeats_the_last_day_with_work_in_order() {
        let a = entry(1, FRIDAY, 4.0);
        let b = entry(2, FRIDAY, 3.5);
        let copy = plan(
            MONDAY,
            &[entry(3, THURSDAY, 7.5), a.clone(), b.clone()],
            &[],
        )
        .unwrap();
        assert_eq!(FRIDAY, copy.source_date);
        assert_eq!(vec![moved(&a, MONDAY), moved(&b, MONDAY)], copy.entries);
        assert_eq!(Hours::of(7.5), copy.hours());
    }

    #[test]
    fn a_partly_filled_day_takes_copies_up_to_what_is_left_the_last_one_shortened() {
        let entries = [
            entry(1, THURSDAY, 4.0),
            entry(2, THURSDAY, 3.5),
            entry(3, FRIDAY, 3.0),
        ];
        assert_eq!(
            vec![Hours::of(4.0), Hours::of(0.5)],
            hours_of(plan(FRIDAY, &entries, &[]))
        );
    }

    #[test]
    fn absences_are_neither_copied_nor_taken_as_the_day_to_repeat() {
        let work = entry(1, THURSDAY, 7.5);
        let copy = plan(
            MONDAY,
            &[work.clone(), entry_on_issue(2, FRIDAY, 7.5, ABSENCE_ISSUE)],
            &[],
        )
        .unwrap();
        assert_eq!(THURSDAY, copy.source_date);
        assert_eq!(vec![moved(&work, MONDAY)], copy.entries);
    }

    #[test]
    fn an_absence_on_the_target_day_leaves_less_room() {
        let entries = [
            entry(1, THURSDAY, 7.5),
            entry_on_issue(2, FRIDAY, 3.75, ABSENCE_ISSUE),
        ];
        assert_eq!(vec![Hours::of(3.75)], hours_of(plan(FRIDAY, &entries, &[])));
    }

    #[test]
    fn entries_redmine_cut_to_zero_hours_are_not_copied() {
        let a = entry(1, THURSDAY, 7.5);
        let copy = plan(FRIDAY, &[a.clone(), entry(2, THURSDAY, 0.0)], &[]).unwrap();
        assert_eq!(vec![moved(&a, FRIDAY)], copy.entries);
    }

    #[test]
    fn non_working_days_are_not_repeated() {
        let copy = plan(
            MONDAY,
            &[entry(1, THURSDAY, 7.5), entry(2, FRIDAY, 7.5)],
            &[5],
        )
        .unwrap();
        assert_eq!(THURSDAY, copy.source_date);
    }

    #[test]
    fn entries_already_on_the_target_day_are_not_copied_again() {
        let a = entry(1, THURSDAY, 4.0);
        let b = entry(2, THURSDAY, 3.5);
        let on_friday = TimeEntry {
            id: Some(3),
            date: FRIDAY,
            ..a.clone()
        };
        let copy = plan(FRIDAY, &[a, b.clone(), on_friday], &[]).unwrap();
        assert_eq!(vec![moved(&b, FRIDAY)], copy.entries);
    }

    #[test]
    fn weekends_and_non_working_days_are_not_filled() {
        let work = [entry(1, FRIDAY, 7.5)];
        assert_eq!(None, plan(date(2026, 12, 5), &work, &[]));
        assert_eq!(None, plan(MONDAY, &work, &[1]));
    }

    #[test]
    fn nothing_to_copy_without_an_earlier_day_with_work_or_without_room() {
        assert_eq!(None, plan(THURSDAY, &[entry(1, FRIDAY, 7.5)], &[]));
        assert_eq!(
            None,
            plan(
                FRIDAY,
                &[entry(1, THURSDAY, 7.5), entry(2, FRIDAY, 7.5)],
                &[]
            )
        );
    }
}
