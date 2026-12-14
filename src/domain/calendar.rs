use std::fmt;

use jiff::ToSpan;
use jiff::civil::Date;

/// An ISO weekday number of the week, 1 (Monday) to 7 (Sunday).
pub type IsoDay = i8;

pub fn today() -> Date {
    jiff::Zoned::now().date()
}

pub fn iso_day(date: Date) -> IsoDay {
    date.weekday().to_monday_one_offset()
}

pub fn is_weekend(date: Date) -> bool {
    iso_day(date) >= 6
}

pub fn is_business_day(date: Date, non_working_iso_days: &[IsoDay]) -> bool {
    !is_weekend(date) && !non_working_iso_days.contains(&iso_day(date))
}

pub fn next_day(date: Date) -> Date {
    date.tomorrow().expect("date within jiff's range")
}

pub fn previous_day(date: Date) -> Date {
    date.yesterday().expect("date within jiff's range")
}

pub fn add_days(date: Date, days: i32) -> Date {
    date.checked_add(days.days())
        .expect("date within jiff's range")
}

/// The next business day, skipping weekends and the `non_working_iso_days` weekdays.
pub fn next_business_day(date: Date, non_working_iso_days: &[IsoDay]) -> Date {
    let mut day = next_day(date);
    while !is_business_day(day, non_working_iso_days) {
        day = next_day(day);
    }
    day
}

/// The previous business day, skipping weekends and the `non_working_iso_days` weekdays.
pub fn previous_business_day(date: Date, non_working_iso_days: &[IsoDay]) -> Date {
    let mut day = previous_day(date);
    while !is_business_day(day, non_working_iso_days) {
        day = previous_day(day);
    }
    day
}

/// Every day of `start..=end`.
pub fn days(start: Date, end: Date) -> impl Iterator<Item = Date> {
    std::iter::successors(Some(start), move |&day| (day < end).then(|| next_day(day)))
        .filter(move |&day| day <= end)
}

/// Business days in `start..=end`, minus the excluded weekdays.
pub fn count_working_days(start: Date, end: Date, excluded_iso_days: &[IsoDay]) -> i32 {
    days(start, end)
        .filter(|&day| is_business_day(day, excluded_iso_days))
        .count() as i32
}

/// The Monday starting the ISO week of `date`.
pub fn week_start(date: Date) -> Date {
    add_days(date, -(i32::from(iso_day(date)) - 1))
}

pub fn iso_week_number(date: Date) -> i8 {
    date.iso_week_date().week()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct YearMonth {
    pub year: i16,
    pub month: i8,
}

impl YearMonth {
    pub fn new(year: i16, month: i8) -> YearMonth {
        assert!((1..=12).contains(&month), "month must be 1..12");
        YearMonth { year, month }
    }

    pub fn of(date: Date) -> YearMonth {
        YearMonth::new(date.year(), date.month())
    }

    pub fn current() -> YearMonth {
        YearMonth::of(today())
    }

    pub fn first_day(self) -> Date {
        Date::new(self.year, self.month, 1).expect("valid month")
    }

    pub fn last_day(self) -> Date {
        self.first_day().last_of_month()
    }

    pub fn length(self) -> i8 {
        self.first_day().days_in_month()
    }

    pub fn contains(self, date: Date) -> bool {
        YearMonth::of(date) == self
    }

    pub fn plus_months(self, months: i32) -> YearMonth {
        let total = i32::from(self.year) * 12 + i32::from(self.month) - 1 + months;
        YearMonth::new(
            total.div_euclid(12) as i16,
            (total.rem_euclid(12) + 1) as i8,
        )
    }

    pub fn working_days(self, excluded_iso_days: &[IsoDay]) -> i32 {
        count_working_days(self.first_day(), self.last_day(), excluded_iso_days)
    }
}

impl fmt::Display for YearMonth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{:02}", self.year, self.month)
    }
}

/// A Monday-to-Sunday week overlapping a month, with its Monday-to-Friday days inside that month.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WeekInfo {
    pub start: Date,
    pub end: Date,
    pub working_days: i32,
}

impl WeekInfo {
    pub fn contains(&self, date: Date) -> bool {
        self.start <= date && date <= self.end
    }
}

/// The ISO weeks (Monday start) overlapping `month`, oldest first.
pub fn weeks_in_month(month: YearMonth) -> Vec<WeekInfo> {
    let (first, last) = (month.first_day(), month.last_day());
    let mut weeks = Vec::new();
    let mut start = week_start(first);
    while start <= last {
        let end = add_days(start, 6);
        let working_days = days(start.max(first), end.min(last))
            .filter(|&day| !is_weekend(day))
            .count() as i32;
        weeks.push(WeekInfo {
            start,
            end,
            working_days,
        });
        start = next_day(end);
    }
    weeks
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    #[test]
    fn working_days_of_whole_months() {
        assert_eq!(23, YearMonth::new(2024, 1).working_days(&[]));
        assert_eq!(21, YearMonth::new(2024, 2).working_days(&[]));
        assert_eq!(20, YearMonth::new(2023, 2).working_days(&[]));
        assert_eq!(22, YearMonth::new(2024, 12).working_days(&[]));
        let current = YearMonth::current().working_days(&[]);
        assert!((1..=31).contains(&current));
    }

    #[test]
    fn iso_week_numbers_at_year_boundaries() {
        assert_eq!(53, iso_week_number(date(2021, 1, 1)));
        assert_eq!(1, iso_week_number(date(2024, 12, 30)));
        assert_eq!(1, iso_week_number(date(2024, 1, 1)));
        assert_eq!(52, iso_week_number(date(2023, 1, 1)));
        assert_eq!(1, iso_week_number(date(2023, 1, 2)));
        assert_eq!(30, iso_week_number(date(2025, 7, 21)));
        assert_eq!(30, iso_week_number(date(2025, 7, 25)));
    }

    #[test]
    fn business_days_skip_weekends() {
        assert_eq!(date(2024, 1, 8), next_business_day(date(2024, 1, 5), &[]));
        assert_eq!(
            date(2024, 1, 5),
            previous_business_day(date(2024, 1, 8), &[])
        );
    }

    #[test]
    fn business_days_skip_the_configured_non_working_weekdays() {
        let wednesdays_and_fridays_off = [3, 5];
        assert_eq!(
            date(2024, 1, 4),
            next_business_day(date(2024, 1, 2), &wednesdays_and_fridays_off)
        );
        assert_eq!(
            date(2024, 1, 8),
            next_business_day(date(2024, 1, 4), &wednesdays_and_fridays_off)
        );
        assert_eq!(
            date(2024, 1, 4),
            previous_business_day(date(2024, 1, 8), &wednesdays_and_fridays_off)
        );
    }

    #[test]
    fn months_roll_over_years() {
        assert_eq!(
            YearMonth::new(2025, 1),
            YearMonth::new(2024, 12).plus_months(1)
        );
        assert_eq!(
            YearMonth::new(2024, 12),
            YearMonth::new(2025, 1).plus_months(-1)
        );
        assert_eq!(
            YearMonth::new(2023, 11),
            YearMonth::new(2025, 1).plus_months(-14)
        );
    }

    #[test]
    fn weeks_span_the_month_from_monday_to_sunday() {
        let weeks = weeks_in_month(YearMonth::new(2025, 7));
        assert_eq!(date(2025, 6, 30), weeks[0].start);
        assert_eq!(4, weeks[0].working_days);
        assert_eq!(date(2025, 8, 3), weeks.last().unwrap().end);
        assert_eq!(23, weeks.iter().map(|week| week.working_days).sum::<i32>());
    }
}
