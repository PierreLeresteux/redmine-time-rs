use std::collections::BTreeMap;

use jiff::civil::Date;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LuccaCookie {
    pub name: String,
    pub value: String,
}

/// Stored in the keychain as the Kotlin app writes it: `{"userId":1,"cookies":[{"name":..,"value":..}]}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LuccaSession {
    pub user_id: i32,
    pub cookies: Vec<LuccaCookie>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LuccaLeave {
    pub date: Date,
    pub is_am: bool,
    pub account_name: String,
    pub is_confirmed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LuccaPerson {
    pub id: i32,
    pub first_name: String,
    pub last_name: String,
}

/// Leave type public holidays are listed and imported under, next to the Lucca leave accounts.
pub const PUBLIC_HOLIDAY_ACCOUNT: &str = "Jour férié";

/// Declared in the order a day lists its slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AbsencePeriod {
    FullDay,
    Morning,
    Afternoon,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AbsenceSlot {
    pub account_name: String,
    pub period: AbsencePeriod,
    pub is_confirmed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AbsenceDay {
    pub date: Date,
    pub slots: Vec<AbsenceSlot>,
}

/// Lucca stores one leave per half-day; a morning and an afternoon of the same account collapse into a full day.
pub fn group_absences_by_day(leaves: &[LuccaLeave]) -> Vec<AbsenceDay> {
    let mut by_date: BTreeMap<Date, Vec<&LuccaLeave>> = BTreeMap::new();
    for leave in leaves {
        by_date.entry(leave.date).or_default().push(leave);
    }
    by_date
        .into_iter()
        .map(|(date, day_leaves)| AbsenceDay {
            date,
            slots: slots_of_day(&day_leaves),
        })
        .collect()
}

fn slots_of_day(day_leaves: &[&LuccaLeave]) -> Vec<AbsenceSlot> {
    let mut accounts: Vec<&str> = Vec::new();
    for leave in day_leaves {
        if !accounts.contains(&leave.account_name.as_str()) {
            accounts.push(&leave.account_name);
        }
    }
    let mut slots: Vec<AbsenceSlot> = accounts
        .into_iter()
        .map(|account| {
            let halves: Vec<&&LuccaLeave> = day_leaves
                .iter()
                .filter(|l| l.account_name == account)
                .collect();
            let morning = halves.iter().any(|l| l.is_am);
            let afternoon = halves.iter().any(|l| !l.is_am);
            let period = match (morning, afternoon) {
                (true, true) => AbsencePeriod::FullDay,
                (true, false) => AbsencePeriod::Morning,
                _ => AbsencePeriod::Afternoon,
            };
            AbsenceSlot {
                account_name: account.to_owned(),
                period,
                is_confirmed: halves.iter().all(|l| l.is_confirmed),
            }
        })
        .collect();
    slots.sort_by_key(|slot| slot.period);
    slots
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    fn leave(date: Date, is_am: bool, account: &str, confirmed: bool) -> LuccaLeave {
        LuccaLeave {
            date,
            is_am,
            account_name: account.to_owned(),
            is_confirmed: confirmed,
        }
    }

    fn slot(account: &str, period: AbsencePeriod, confirmed: bool) -> AbsenceSlot {
        AbsenceSlot {
            account_name: account.to_owned(),
            period,
            is_confirmed: confirmed,
        }
    }

    const NOV3: Date = date(2026, 11, 3);
    const NOV4: Date = date(2026, 11, 4);

    #[test]
    fn morning_and_afternoon_of_the_same_account_make_a_full_day() {
        let days = group_absences_by_day(&[
            leave(NOV3, false, "CP", true),
            leave(NOV3, true, "CP", true),
        ]);

        assert_eq!(
            vec![AbsenceDay {
                date: NOV3,
                slots: vec![slot("CP", AbsencePeriod::FullDay, true)]
            }],
            days
        );
    }

    #[test]
    fn half_days_of_different_accounts_stay_separate_and_days_are_sorted() {
        let days = group_absences_by_day(&[
            leave(NOV4, true, "CP", true),
            leave(NOV3, false, "RTT", false),
            leave(NOV3, true, "CP", true),
        ]);

        assert_eq!(
            vec![
                AbsenceDay {
                    date: NOV3,
                    slots: vec![
                        slot("CP", AbsencePeriod::Morning, true),
                        slot("RTT", AbsencePeriod::Afternoon, false)
                    ],
                },
                AbsenceDay {
                    date: NOV4,
                    slots: vec![slot("CP", AbsencePeriod::Morning, true)]
                },
            ],
            days
        );
    }

    #[test]
    fn a_full_day_is_pending_when_either_half_is_pending() {
        let days = group_absences_by_day(&[
            leave(NOV3, true, "CP", true),
            leave(NOV3, false, "CP", false),
        ]);

        assert_eq!(
            vec![slot("CP", AbsencePeriod::FullDay, false)],
            days[0].slots
        );
    }

    #[test]
    fn a_session_reads_the_kotlin_keychain_format() {
        let json = r#"{"userId":42,"cookies":[{"name":"authToken","value":"abc"}]}"#;

        let session: LuccaSession = serde_json::from_str(json).unwrap();

        assert_eq!(42, session.user_id);
        assert_eq!(json, serde_json::to_string(&session).unwrap());
    }
}
