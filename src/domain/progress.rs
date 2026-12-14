use super::calendar::{IsoDay, WeekInfo, YearMonth, count_working_days, weeks_in_month};
use super::{Hours, TimeEntry};

#[derive(Clone, Debug, PartialEq)]
pub struct WeeklyProgress {
    pub week: WeekInfo,
    pub actual_hours: Hours,
    pub expected_hours: Hours,
    pub percentage: f32,
    /// The week has days in the month, none of them a working day.
    pub is_non_worked: bool,
}

impl WeeklyProgress {
    pub fn is_complete(&self) -> bool {
        self.is_non_worked
            || (self.expected_hours > Hours::ZERO && self.actual_hours >= self.expected_hours)
    }
}

/// Progress of every week overlapping `month`, oldest first; only days inside the month count as expected.
pub fn weekly_progress(
    entries: &[TimeEntry],
    month: YearMonth,
    excluded_iso_days: &[IsoDay],
    daily_hours: Hours,
) -> Vec<WeeklyProgress> {
    weeks_in_month(month)
        .into_iter()
        .map(|week| {
            let actual_hours = entries
                .iter()
                .filter(|entry| week.contains(entry.date))
                .map(|entry| entry.hours)
                .sum();
            let start = week.start.max(month.first_day());
            let end = week.end.min(month.last_day());
            let working_days = count_working_days(start, end, excluded_iso_days);
            let expected_hours = daily_hours * working_days;
            let is_non_worked = start <= end && working_days == 0;
            let percentage = if expected_hours > Hours::ZERO {
                Hours::percent_of(actual_hours, expected_hours).min(100.0)
            } else if is_non_worked {
                100.0
            } else {
                0.0
            };
            WeeklyProgress {
                week,
                actual_hours,
                expected_hours,
                percentage,
                is_non_worked,
            }
        })
        .collect()
}

/// The month totals shown above the entry list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonthProgress {
    pub total_hours: Hours,
    pub working_days: i32,
    pub expected_hours: Hours,
}

impl MonthProgress {
    pub fn new(
        entries: &[TimeEntry],
        month: YearMonth,
        excluded_iso_days: &[IsoDay],
        daily_hours: Hours,
    ) -> Self {
        let working_days = month.working_days(excluded_iso_days);
        MonthProgress {
            total_hours: entries.iter().map(|entry| entry.hours).sum(),
            working_days,
            expected_hours: daily_hours * working_days,
        }
    }

    pub fn is_complete(&self) -> bool {
        self.expected_hours > Hours::ZERO && self.total_hours >= self.expected_hours
    }

    /// Capped below 100 so that an unfinished month never reads as complete.
    pub fn percentage(&self) -> f32 {
        if self.is_complete() {
            100.0
        } else if self.expected_hours > Hours::ZERO {
            self.total_hours.percent_of(self.expected_hours).min(99.9)
        } else {
            0.0
        }
    }

    pub fn remaining_hours(&self) -> Option<Hours> {
        (self.expected_hours > self.total_hours).then(|| self.expected_hours - self.total_hours)
    }

    /// Whether going from `previous_total` to this total completes the month.
    pub fn just_completed(&self, previous_total: Hours) -> bool {
        previous_total < self.expected_hours && self.total_hours >= self.expected_hours
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Activity, Issue, Project, calendar::days};
    use jiff::civil::{Date, date};

    fn h(value: f64) -> Hours {
        Hours::of(value)
    }

    fn entry(id: i32, date: Date, hours: Hours) -> TimeEntry {
        TimeEntry {
            id: Some(id),
            date,
            hours,
            activity: Activity {
                id: 1,
                name: "Development".into(),
            },
            project: Project {
                id: 1,
                name: "Test Project".into(),
            },
            issue: Issue {
                id: 1,
                subject: "Test Issue".into(),
            },
            comments: None,
        }
    }

    fn expected_working_days(progress: &[WeeklyProgress], daily: Hours) -> i32 {
        progress
            .iter()
            .map(|week| week.expected_hours)
            .sum::<Hours>()
            .ratio(daily) as i32
    }

    fn month_percentage(progress: &[WeeklyProgress]) -> f32 {
        let expected: Hours = progress.iter().map(|week| week.expected_hours).sum();
        let actual: Hours = progress.iter().map(|week| week.actual_hours).sum();
        if expected > Hours::ZERO {
            actual.percent_of(expected).min(100.0)
        } else {
            0.0
        }
    }

    fn assert_percentages_follow_the_formula(progress: &[WeeklyProgress]) {
        for week in progress {
            let expected = if week.expected_hours > Hours::ZERO {
                week.actual_hours.percent_of(week.expected_hours).min(100.0)
            } else {
                0.0
            };
            assert!((expected - week.percentage).abs() < 0.0001, "{week:?}");
        }
    }

    fn daily() -> Hours {
        h(7.5)
    }

    #[test]
    fn empty_entries_leave_every_week_at_zero() {
        let progress = weekly_progress(&[], YearMonth::new(2024, 1), &[], daily());
        assert!(!progress.is_empty());
        assert!(expected_working_days(&progress, daily()) > 0);
        for week in &progress {
            assert_eq!(Hours::ZERO, week.actual_hours);
            assert_eq!(daily() * week.week.working_days, week.expected_hours);
            assert_eq!(0.0, week.percentage);
        }
        assert_eq!(0.0, month_percentage(&progress));
    }

    #[test]
    fn entries_count_in_their_week() {
        let entries = [
            entry(1, date(2024, 1, 2), daily()),
            entry(2, date(2024, 1, 3), daily()),
            entry(3, date(2024, 1, 8), h(15.0)),
        ];
        let progress = weekly_progress(&entries, YearMonth::new(2024, 1), &[], daily());
        assert_percentages_follow_the_formula(&progress);
        assert_eq!(daily() * 2, progress[0].actual_hours);
        let second = progress
            .iter()
            .find(|week| week.week.contains(date(2024, 1, 8)))
            .unwrap();
        assert_eq!(h(15.0), second.actual_hours);
    }

    #[test]
    fn a_full_week_reads_100_percent() {
        let progress = weekly_progress(
            &[entry(1, date(2024, 1, 2), daily() * 5)],
            YearMonth::new(2024, 1),
            &[],
            daily(),
        );
        assert_eq!(daily() * 5, progress[0].expected_hours);
        assert_eq!(daily() * 5, progress[0].actual_hours);
        assert_eq!(100.0, progress[0].percentage);
        assert_percentages_follow_the_formula(&progress);
    }

    #[test]
    fn progress_is_capped_at_100_percent() {
        let progress = weekly_progress(
            &[entry(1, date(2024, 1, 2), h(50.0))],
            YearMonth::new(2024, 1),
            &[],
            daily(),
        );
        assert_eq!(h(50.0), progress[0].actual_hours);
        assert_eq!(100.0, progress[0].percentage);
        assert_percentages_follow_the_formula(&progress);
    }

    #[test]
    fn weekend_hours_count_but_weekends_expect_nothing() {
        let entries = [
            entry(1, date(2024, 1, 6), daily()),
            entry(2, date(2024, 1, 7), daily()),
        ];
        let progress = weekly_progress(&entries, YearMonth::new(2024, 1), &[], daily());
        assert_eq!(daily() * 2, progress[0].actual_hours);
        assert!(progress[0].expected_hours > Hours::ZERO);
        assert_percentages_follow_the_formula(&progress);
    }

    #[test]
    fn july_2025_working_days_with_exclusions() {
        let july = YearMonth::new(2025, 7);
        assert_eq!(
            23,
            expected_working_days(&weekly_progress(&[], july, &[], daily()), daily())
        );
        let full_month: Vec<TimeEntry> = days(july.first_day(), july.last_day())
            .filter(|day| crate::domain::calendar::iso_day(*day) <= 5)
            .enumerate()
            .map(|(index, day)| entry(index as i32 + 1, day, h(7.5)))
            .collect();
        let progress = weekly_progress(&full_month, july, &[], daily());
        assert_eq!(
            h(7.5) * 23,
            progress.iter().map(|week| week.actual_hours).sum()
        );
        assert!(
            progress
                .iter()
                .all(|week| week.expected_hours == Hours::ZERO || week.percentage == 100.0)
        );
        assert_eq!(100.0, month_percentage(&progress));
        assert_eq!(
            19,
            expected_working_days(&weekly_progress(&[], july, &[1], daily()), daily())
        );
        assert_eq!(
            18,
            expected_working_days(&weekly_progress(&[], july, &[2], daily()), daily())
        );
    }

    #[test]
    fn a_month_without_working_weekday_expects_nothing() {
        let progress = weekly_progress(&[], YearMonth::new(2025, 7), &[1, 2, 3, 4, 5], daily());
        assert_eq!(0, expected_working_days(&progress, daily()));
        assert!(
            progress
                .iter()
                .all(|week| week.expected_hours == Hours::ZERO)
        );
    }

    #[test]
    fn boundary_weeks_clamp_to_the_month_when_excluding_weekdays() {
        let progress = weekly_progress(&[], YearMonth::new(2025, 7), &[1], daily());
        assert_eq!(19, expected_working_days(&progress, daily()));
        assert!(progress.iter().all(|week| week.percentage == 0.0));
        let first = progress
            .iter()
            .find(|week| week.week.start == date(2025, 6, 30))
            .unwrap();
        assert_eq!(daily() * 4, first.expected_hours);
        let last = progress
            .iter()
            .find(|week| week.week.end == date(2025, 8, 3))
            .unwrap();
        assert_eq!(daily() * 3, last.expected_hours);
    }

    #[test]
    fn actual_hours_and_percentages_with_exclusions() {
        let tuesdays = [1, 8, 15, 22, 29].map(|day| date(2025, 7, day));
        let entries: Vec<TimeEntry> = tuesdays
            .iter()
            .enumerate()
            .map(|(index, day)| entry(index as i32 + 1, *day, daily()))
            .collect();
        let progress = weekly_progress(&entries, YearMonth::new(2025, 7), &[2], daily());
        for week in &progress {
            let expected_days = week.expected_hours.ratio(daily()) as f32;
            let expected = if expected_days > 0.0 {
                100.0 / expected_days
            } else {
                0.0
            };
            assert!((expected - week.percentage).abs() < 0.2, "{week:?}");
        }
        assert_eq!(18, expected_working_days(&progress, daily()));
        assert_eq!(
            daily() * 5,
            progress.iter().map(|week| week.actual_hours).sum()
        );
        let first = progress
            .iter()
            .find(|week| week.week.contains(date(2025, 7, 1)))
            .unwrap();
        assert_eq!(daily() * 3, first.expected_hours);
        assert!((33.3333 - first.percentage).abs() < 0.2);
        let second = progress
            .iter()
            .find(|week| week.week.contains(date(2025, 7, 8)))
            .unwrap();
        assert_eq!(daily() * 4, second.expected_hours);
        assert_eq!(25.0, second.percentage);
    }

    #[test]
    fn a_week_is_complete_exactly_when_its_hours_are_all_logged() {
        let first_week = |hours: &dyn Fn(i32) -> Hours| {
            let entries: Vec<TimeEntry> = (1..=5)
                .map(|day| entry(day, date(2024, 1, day as i8), hours(day - 1)))
                .collect();
            weekly_progress(&entries, YearMonth::new(2024, 1), &[], h(7.5)).remove(0)
        };
        assert!(first_week(&|i| if i % 2 == 0 { h(3.7) + h(3.8) } else { h(7.5) }).is_complete());
        assert!(!first_week(&|i| if i == 0 { h(7.49) } else { h(7.5) }).is_complete());
    }

    #[test]
    fn a_non_worked_week_reads_100_percent() {
        let progress = weekly_progress(&[], YearMonth::new(2025, 2), &[], daily());
        let zero_expected: Vec<_> = progress
            .iter()
            .filter(|week| week.expected_hours == Hours::ZERO)
            .collect();
        assert!(!zero_expected.is_empty());
        for week in zero_expected {
            assert!(week.is_non_worked);
            assert_eq!(100.0, week.percentage);
        }
    }

    #[test]
    fn the_month_completes_when_every_working_day_is_logged() {
        let month = YearMonth::new(2024, 1);
        let short = MonthProgress::new(
            &[entry(1, date(2024, 1, 2), h(7.5) * 23 - h(0.01))],
            month,
            &[],
            h(7.5),
        );
        assert!(!short.is_complete());
        assert!(short.percentage() <= 99.9);
        assert_eq!(Some(h(0.01)), short.remaining_hours());
        let full = MonthProgress::new(
            &[entry(1, date(2024, 1, 2), h(7.5) * 23)],
            month,
            &[],
            h(7.5),
        );
        assert!(full.is_complete());
        assert!(full.just_completed(short.total_hours));
        assert!(!full.just_completed(full.total_hours));
    }
}
