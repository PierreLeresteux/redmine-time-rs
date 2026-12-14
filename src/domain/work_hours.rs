use super::Hours;

/// Hours Redmine keeps of an entry of `hours` on a day already holding `other_hours`: the server silently
/// truncates entries so that a day never goes past `daily_hours`, and still answers the write with the hours sent.
pub fn hours_kept(hours: Hours, other_hours: Hours, daily_hours: Hours) -> Hours {
    hours.min((daily_hours - other_hours).clamp_min_zero())
}

/// Whether a day holding `logged` takes no new entry: less than the 0.01 h the hours field can hold is left.
pub fn is_day_full(logged: Hours, daily_hours: Hours) -> bool {
    (daily_hours - logged).rounded_down_to_hundredths() <= Hours::ZERO
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(value: f64) -> Hours {
        Hours::of(value)
    }

    #[test]
    fn an_entry_that_fits_in_the_day_is_kept_whole() {
        assert_eq!(h(2.5), hours_kept(h(2.5), h(5.0), h(7.5)));
    }

    #[test]
    fn an_entry_overflowing_the_day_keeps_only_what_is_left_of_it() {
        assert_eq!(h(2.5), hours_kept(h(4.0), h(5.0), h(7.5)));
    }

    #[test]
    fn nothing_is_kept_on_a_day_already_full_or_over() {
        assert_eq!(Hours::ZERO, hours_kept(h(3.75), h(8.0), h(7.5)));
    }

    #[test]
    fn a_day_is_full_once_less_than_a_hundredth_is_left() {
        assert!(is_day_full(h(7.5), h(7.5)));
        assert!(is_day_full(Hours::of(7.5) - Hours::of(0.005), h(7.5)));
        assert!(!is_day_full(h(7.49), h(7.5)));
    }
}
