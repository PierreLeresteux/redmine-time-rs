//! What the absences dialog loads and writes, with the Lucca and Redmine clients: blocking, so run off the UI thread.

use std::collections::{BTreeSet, HashMap};

use jiff::civil::Date;

use super::client::{LuccaClient, LuccaError};
use super::import::{ABSENCE_COMMENT_SEPARATOR, AbsenceImportItem, AbsenceImportStatus};
use super::model::{AbsenceDay, AbsencePeriod, LuccaLeave, LuccaSession, group_absences_by_day};
use super::people::{FindPersonError, LuccaMatch, find_person};
use crate::domain::calendar::{IsoDay, YearMonth, iso_day};
use crate::domain::{TimeEntry, User};
use crate::redmine::RedmineClient;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonthAbsences {
    pub month: YearMonth,
    pub days: Vec<AbsenceDay>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedAbsences {
    /// The month shown in the app and the next one.
    pub months: Vec<MonthAbsences>,
    /// `None` when Redmine cannot be reached: the absences are shown, not imported.
    pub entries: Option<Vec<TimeEntry>>,
    /// Set when the absences belong to the impersonated user rather than to the signed-in one.
    pub owner_name: Option<String>,
    pub holidays_unavailable: bool,
    /// Outside the planning, an empty answer may be a silent refusal: only a leave proves the right to read.
    pub leaves_unverified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AbsencesLoad {
    SignedOut { expired: bool },
    NotInLucca { name: String },
    NotAllowed { name: String },
    PeopleUnreadable { name: String, details: String },
    Failed { details: String },
    Loaded(LoadedAbsences),
}

/// Whether someone is in the planning depends on who is signed in to Lucca: (Lucca user, Redmine user) → match.
pub type MatchCache = HashMap<(i32, i32), LuccaMatch>;

pub struct AbsencesRequest<'a> {
    pub month: YearMonth,
    pub impersonated: Option<&'a User>,
    pub non_working_iso_days: &'a [IsoDay],
}

/// `session` is the one stored in the keychain. On an expired session the caller clears it.
pub fn load_absences(
    lucca: &LuccaClient,
    redmine: &RedmineClient,
    session: Option<&LuccaSession>,
    request: &AbsencesRequest,
    matches: &mut MatchCache,
) -> AbsencesLoad {
    let Some(session) = session else {
        return AbsencesLoad::SignedOut { expired: false };
    };
    let months = [request.month, request.month.plus_months(1)];
    std::thread::scope(|scope| {
        let entries = scope.spawn(|| redmine_entries(redmine, &months));
        let lucca_part = load_lucca(lucca, session, request, &months, matches);
        let entries = entries.join().expect("Redmine read panicked");
        let name = || {
            request
                .impersonated
                .map(User::display_name)
                .unwrap_or_default()
        };
        match lucca_part {
            Ok(LuccaPart::Absences {
                days,
                holidays_unavailable,
                leaves_unverified,
            }) => AbsencesLoad::Loaded(LoadedAbsences {
                months: months
                    .iter()
                    .map(|month| MonthAbsences {
                        month: *month,
                        days: days
                            .iter()
                            .filter(|day| month.contains(day.date))
                            .cloned()
                            .collect(),
                    })
                    .collect(),
                entries,
                owner_name: request.impersonated.map(User::display_name),
                holidays_unavailable,
                leaves_unverified,
            }),
            Ok(LuccaPart::NotInLucca) => AbsencesLoad::NotInLucca { name: name() },
            Err(FindPersonError::Unreadable(error)) => AbsencesLoad::PeopleUnreadable {
                name: name(),
                details: error.to_string(),
            },
            Err(FindPersonError::Lucca(LuccaError::SessionExpired)) => {
                AbsencesLoad::SignedOut { expired: true }
            }
            Err(FindPersonError::Lucca(LuccaError::Api { status: 403, .. }))
                if request.impersonated.is_some() =>
            {
                AbsencesLoad::NotAllowed { name: name() }
            }
            Err(FindPersonError::Lucca(error)) => AbsencesLoad::Failed {
                details: error.to_string(),
            },
        }
    })
}

enum LuccaPart {
    NotInLucca,
    Absences {
        days: Vec<AbsenceDay>,
        holidays_unavailable: bool,
        leaves_unverified: bool,
    },
}

fn load_lucca(
    lucca: &LuccaClient,
    session: &LuccaSession,
    request: &AbsencesRequest,
    months: &[YearMonth; 2],
    matches: &mut MatchCache,
) -> Result<LuccaPart, FindPersonError> {
    let cookies = &session.cookies;
    let found = match request.impersonated {
        None => None,
        Some(user) => match matches.get(&(session.user_id, user.id)) {
            Some(cached) => Some(cached.clone()),
            None => {
                let Some(found) = find_person(lucca, cookies, user)? else {
                    return Ok(LuccaPart::NotInLucca);
                };
                matches.insert((session.user_id, user.id), found.clone());
                Some(found)
            }
        },
    };
    let owner_id = found
        .as_ref()
        .map_or(session.user_id, |found| found.person.id);
    let (from, to) = (months[0].first_day(), months[1].last_day());
    let (leaves, holidays) = std::thread::scope(|scope| {
        // Null when Lucca does not answer this planning route, even with a redirect: the leaves alone are still worth
        // showing, and an expired session shows up on their own call.
        let holidays = scope.spawn(|| lucca.public_holidays(cookies, owner_id, from, to).ok());
        let leaves = lucca.leaves(cookies, owner_id, from, to);
        (leaves, holidays.join().expect("holiday read panicked"))
    });
    let leaves = leaves.map_err(FindPersonError::Lucca)?;
    // The app's non-working days are the signed-in user's own; a colleague's part-time days are unknown here.
    let holiday_leaves: Option<Vec<LuccaLeave>> = holidays.map(|holidays| {
        holidays
            .into_iter()
            .filter(|leave| {
                request.impersonated.is_some()
                    || !request.non_working_iso_days.contains(&iso_day(leave.date))
            })
            .collect()
    });
    let leaves_unverified =
        found.as_ref().is_some_and(|found| !found.in_planning) && leaves.is_empty();
    let holidays_unavailable = holiday_leaves.is_none();
    let all: Vec<LuccaLeave> = leaves
        .into_iter()
        .chain(holiday_leaves.unwrap_or_default())
        .collect();
    Ok(LuccaPart::Absences {
        days: group_absences_by_day(&all),
        holidays_unavailable,
        leaves_unverified,
    })
}

/// `None` when Redmine cannot be reached.
fn redmine_entries(redmine: &RedmineClient, months: &[YearMonth; 2]) -> Option<Vec<TimeEntry>> {
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| redmine.time_entries_for_month(months[0]));
        let second = redmine.time_entries_for_month(months[1]);
        (first.join().expect("Redmine read panicked"), second)
    });
    Some(first.ok()?.into_iter().chain(second.ok()?).collect())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportOutcome {
    pub added: usize,
    pub updated: usize,
    pub deleted: usize,
    pub failures: Vec<String>,
}

/// Writes the selected items to Redmine, one at a time. `period_label` names a period in the comment of a created
/// entry; `skipped_after_delete` explains a day left alone after its deletion failed.
pub fn apply_absence_import(
    redmine: &RedmineClient,
    items: &[&AbsenceImportItem],
    period_label: impl Fn(AbsencePeriod) -> String,
    skipped_after_delete: &str,
) -> ImportOutcome {
    let mut outcome = ImportOutcome::default();
    let mut failed_deletion_days: BTreeSet<Date> = BTreeSet::new();
    let mut ordered: Vec<&&AbsenceImportItem> = items.iter().collect();
    ordered.sort_by_key(|item| write_order(item));
    for item in ordered {
        let Some(target) = &item.target else { continue };
        if !item.is_deletion() && failed_deletion_days.contains(&item.date) {
            outcome
                .failures
                .push(format!("{} : {skipped_after_delete}", item.date));
            continue;
        }
        let result = match &item.status {
            AbsenceImportStatus::Cancelled { existing } => redmine
                .delete_time_entry(existing.id.unwrap_or_default())
                .map(|()| outcome.deleted += 1),
            AbsenceImportStatus::DifferentHours { existing, .. } => redmine
                .update_time_entry(&TimeEntry {
                    hours: item.hours,
                    ..existing.clone()
                })
                .map(|_| outcome.updated += 1),
            _ => {
                let comments = item
                    .slots
                    .iter()
                    .map(|slot| {
                        format!(
                            "{}{ABSENCE_COMMENT_SEPARATOR}{}",
                            slot.account_name,
                            period_label(slot.period)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let entry = TimeEntry {
                    id: None,
                    date: item.date,
                    hours: item.hours,
                    activity: target.activity(),
                    project: target.project(),
                    issue: target.issue(),
                    comments: Some(comments),
                };
                redmine
                    .create_time_entry(&entry)
                    .map(|_| outcome.added += 1)
            }
        };
        if let Err(error) = result {
            outcome.failures.push(format!("{} : {error}", item.date));
            if item.is_deletion() {
                failed_deletion_days.insert(item.date);
            }
        }
    }
    outcome
}

// Hours leave a day before others arrive: Redmine truncates what a full day receives. A day whose deletion failed
// gets no new hours for the same reason.
fn write_order(item: &AbsenceImportItem) -> u8 {
    match &item.status {
        _ if item.is_deletion() => 0,
        AbsenceImportStatus::DifferentHours { existing, .. } if item.hours < existing.hours => 1,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::{Arc, Mutex};

    use jiff::civil::date;
    use serde_json::Value;

    use super::*;
    use crate::domain::{Activity, Hours, Issue, Project};
    use crate::http::fake::{FakeTransport, ok, status};
    use crate::http::{Method, Request, Response, TransportError};
    use crate::lucca::import::{
        AbsenceTarget, AbsenceTargets, full_day_hours, plan_absence_import,
    };
    use crate::lucca::model::{AbsenceSlot, LuccaCookie};

    fn lucca(
        handler: impl Fn(&Request) -> Result<Response, TransportError> + Send + Sync + 'static,
    ) -> LuccaClient {
        LuccaClient::with_transport("https://lucca.test", Arc::new(FakeTransport::new(handler)))
    }

    fn redmine(
        handler: impl Fn(&Request) -> Result<Response, TransportError> + Send + Sync + 'static,
    ) -> (RedmineClient, Arc<FakeTransport>) {
        let transport = Arc::new(FakeTransport::new(handler));
        (
            RedmineClient::with_transport("https://redmine.test", "key", transport.clone()),
            transport,
        )
    }

    /// A Redmine with no entry logged; reading the entries also reads the projects.
    fn no_entries(request: &Request) -> Result<Response, TransportError> {
        match request.path() {
            "/time_entries.json" => ok(r#"{"time_entries":[],"total_count":0}"#),
            "/projects.json" => ok(r#"{"projects":[],"total_count":0}"#),
            other => panic!("unexpected {other}"),
        }
    }

    fn session() -> LuccaSession {
        LuccaSession {
            user_id: 42,
            cookies: vec![LuccaCookie {
                name: "authToken".into(),
                value: "abc".into(),
            }],
        }
    }

    fn user(first: &str, last: &str) -> User {
        User {
            id: 10,
            first_name: first.into(),
            last_name: last.into(),
            login: "login".into(),
            admin: false,
        }
    }

    const NOVEMBER: YearMonth = YearMonth {
        year: 2026,
        month: 11,
    };

    fn request(impersonated: Option<&User>) -> AbsencesRequest<'_> {
        AbsencesRequest {
            month: NOVEMBER,
            impersonated,
            non_working_iso_days: &[],
        }
    }

    fn signed_in_lucca(leaves: &'static str) -> LuccaClient {
        lucca(move |request| match request.path() {
            "/api/v3/leaves" => ok(leaves),
            "/timmi-absences/api/planning/v1.0/userDates" => ok("[]"),
            "/timmi-absences/api/planning/v1.0/users" => {
                ok(r#"{"items":[{"id":42,"firstName":"Camille","lastName":"Démo"}]}"#)
            }
            "/api/v3/users" => {
                ok(r#"{"data":{"items":[{"id":7,"firstName":"Jean","lastName":"Dupont"}]}}"#)
            }
            other => panic!("unexpected {other}"),
        })
    }

    const ONE_LEAVE: &str = r#"{"data":{"items":[{"id":"1","date":"2026-11-03","isAM":true,
        "leaveAccount":{"id":1,"name":"CP"},"leavePeriod":{"id":1,"isConfirmed":true}}]}}"#;

    #[test]
    fn without_a_stored_session_the_user_is_asked_to_sign_in() {
        let (redmine, _) = redmine(no_entries);

        let load = load_absences(
            &signed_in_lucca(ONE_LEAVE),
            &redmine,
            None,
            &request(None),
            &mut MatchCache::new(),
        );

        assert_eq!(AbsencesLoad::SignedOut { expired: false }, load);
    }

    #[test]
    fn the_signed_in_users_absences_of_the_month_and_the_next_are_loaded() {
        let (redmine, transport) = redmine(no_entries);

        let load = load_absences(
            &signed_in_lucca(ONE_LEAVE),
            &redmine,
            Some(&session()),
            &request(None),
            &mut MatchCache::new(),
        );

        let AbsencesLoad::Loaded(loaded) = load else {
            panic!("{load:?}")
        };
        assert_eq!(
            vec![NOVEMBER, YearMonth::new(2026, 12)],
            loaded.months.iter().map(|m| m.month).collect::<Vec<_>>()
        );
        assert_eq!(1, loaded.months[0].days.len());
        assert_eq!(Some(Vec::new()), loaded.entries);
        assert_eq!(None, loaded.owner_name);
        assert!(!loaded.leaves_unverified);
        let months_read: Vec<Option<String>> = transport
            .recorded()
            .iter()
            .filter(|request| request.path() == "/time_entries.json")
            .map(|request| request.query("from"))
            .collect();
        assert_eq!(
            2,
            months_read.len(),
            "both months of Redmine entries are read: {months_read:?}"
        );
    }

    #[test]
    fn an_expired_session_asks_to_sign_in_again() {
        let (redmine, _) = redmine(no_entries);
        let expired = lucca(|_| status(302, ""));

        let load = load_absences(
            &expired,
            &redmine,
            Some(&session()),
            &request(None),
            &mut MatchCache::new(),
        );

        assert_eq!(AbsencesLoad::SignedOut { expired: true }, load);
    }

    #[test]
    fn an_impersonated_user_missing_from_lucca_is_explained() {
        let (redmine, _) = redmine(no_entries);
        let nobody = user("Paul", "Durand");

        let load = load_absences(
            &signed_in_lucca(ONE_LEAVE),
            &redmine,
            Some(&session()),
            &request(Some(&nobody)),
            &mut MatchCache::new(),
        );

        assert_eq!(
            AbsencesLoad::NotInLucca {
                name: "Paul Durand".into()
            },
            load
        );
    }

    #[test]
    fn a_colleague_outside_the_planning_with_no_leave_may_be_hidden() {
        let (redmine, _) = redmine(no_entries);
        let jean = user("Jean", "Dupont");
        let mut matches = MatchCache::new();

        let load = load_absences(
            &signed_in_lucca(r#"{"data":{"items":[]}}"#),
            &redmine,
            Some(&session()),
            &request(Some(&jean)),
            &mut matches,
        );

        let AbsencesLoad::Loaded(loaded) = load else {
            panic!("{load:?}")
        };
        assert!(loaded.leaves_unverified);
        assert_eq!(Some("Jean Dupont".into()), loaded.owner_name);
        assert_eq!(
            Some(7),
            matches.get(&(42, 10)).map(|m| m.person.id),
            "the match is kept for the next load"
        );
    }

    #[test]
    fn a_forbidden_colleague_is_not_allowed_rather_than_failed() {
        let (redmine, _) = redmine(no_entries);
        let jean = user("Jean", "Dupont");
        let forbidden = lucca(|request| match request.path() {
            "/api/v3/leaves" => status(403, ""),
            "/timmi-absences/api/planning/v1.0/userDates" => status(403, ""),
            "/timmi-absences/api/planning/v1.0/users" => ok(r#"{"items":[]}"#),
            _ => ok(r#"{"data":{"items":[{"id":7,"firstName":"Jean","lastName":"Dupont"}]}}"#),
        });

        let load = load_absences(
            &forbidden,
            &redmine,
            Some(&session()),
            &request(Some(&jean)),
            &mut MatchCache::new(),
        );

        assert_eq!(
            AbsencesLoad::NotAllowed {
                name: "Jean Dupont".into()
            },
            load
        );
    }

    #[test]
    fn unreachable_redmine_still_shows_the_absences() {
        let (redmine, _) = redmine(|_| Err(TransportError::Connection("refused".into())));

        let load = load_absences(
            &signed_in_lucca(ONE_LEAVE),
            &redmine,
            Some(&session()),
            &request(None),
            &mut MatchCache::new(),
        );

        let AbsencesLoad::Loaded(loaded) = load else {
            panic!("{load:?}")
        };
        assert_eq!(None, loaded.entries);
    }

    fn target() -> AbsenceTarget {
        AbsenceTarget {
            project_id: 1,
            project_name: "Interne".into(),
            issue_id: 100,
            issue_subject: "Congés".into(),
            activity_id: 9,
            activity_name: "Absence".into(),
        }
    }

    fn label(period: AbsencePeriod) -> String {
        format!("{period:?}")
    }

    fn entry(id: i32, day: Date, hours: f64, comments: &str) -> TimeEntry {
        TimeEntry {
            id: Some(id),
            date: day,
            hours: Hours::of(hours),
            activity: Activity {
                id: 9,
                name: "Absence".into(),
            },
            project: Project {
                id: 1,
                name: "Interne".into(),
            },
            issue: Issue {
                id: 100,
                subject: "Congés".into(),
            },
            comments: Some(comments.into()),
        }
    }

    #[test]
    fn a_new_absence_is_created_with_the_leave_type_and_period_in_its_comment() {
        let created = Arc::new(Mutex::new(Vec::new()));
        let sink = created.clone();
        let (redmine, _) = redmine(move |request| match request.method {
            Method::Post => {
                sink.lock()
                    .unwrap()
                    .push(serde_json::from_str::<Value>(request.body.as_deref().unwrap()).unwrap());
                status(
                    201,
                    r#"{"time_entry":{"id":5,"spent_on":"2026-11-03","hours":7.5,"issue":{"id":100},
                    "project":{"id":1,"name":"Interne"},"activity":{"id":9,"name":"Absence"},"comments":""}}"#,
                )
            }
            _ => ok(r#"{"issue":{"id":100,"subject":"Congés"}}"#),
        });
        let days = vec![AbsenceDay {
            date: date(2026, 11, 3),
            slots: vec![AbsenceSlot {
                account_name: "CP".into(),
                period: AbsencePeriod::FullDay,
                is_confirmed: true,
            }],
        }];
        let targets = AbsenceTargets::from([("CP".to_owned(), target())]);
        let items = plan_absence_import(&days, &[], &targets, full_day_hours(), &HashSet::new());

        let outcome = apply_absence_import(
            &redmine,
            &items.iter().collect::<Vec<_>>(),
            label,
            "skipped",
        );

        assert_eq!(
            ImportOutcome {
                added: 1,
                ..ImportOutcome::default()
            },
            outcome
        );
        let sent = &created.lock().unwrap()[0]["time_entry"];
        assert_eq!(
            ("CP — FullDay", 7.5, 100),
            (
                sent["comments"].as_str().unwrap(),
                sent["hours"].as_f64().unwrap(),
                sent["issue_id"].as_i64().unwrap() as i32
            )
        );
    }

    #[test]
    fn a_day_whose_cancelled_absence_could_not_be_deleted_gets_no_new_hours() {
        let day = date(2026, 11, 3);
        let (redmine, transport) = redmine(|request| match request.method {
            Method::Delete => status(500, "boom"),
            _ => panic!("nothing is written after a failed deletion"),
        });
        let cancelled = AbsenceImportItem {
            date: day,
            slots: Vec::new(),
            target: Some(target()),
            hours: Hours::of(7.5),
            status: AbsenceImportStatus::Cancelled {
                existing: entry(1, day, 7.5, "RTT — Journée"),
            },
            kept_hours: Hours::of(7.5),
        };
        let added = AbsenceImportItem {
            date: day,
            slots: vec![AbsenceSlot {
                account_name: "CP".into(),
                period: AbsencePeriod::FullDay,
                is_confirmed: true,
            }],
            target: Some(target()),
            hours: Hours::of(7.5),
            status: AbsenceImportStatus::ToAdd,
            kept_hours: Hours::of(7.5),
        };

        let outcome = apply_absence_import(&redmine, &[&added, &cancelled], label, "skipped");

        assert_eq!(0, outcome.deleted + outcome.added);
        assert_eq!(2, outcome.failures.len());
        assert_eq!("2026-11-03 : skipped", outcome.failures[1]);
        assert_eq!(
            vec![Method::Delete],
            transport
                .recorded()
                .iter()
                .map(|r| r.method)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn replacing_an_absence_sends_the_new_hours_on_the_existing_entry() {
        let day = date(2026, 11, 3);
        let (redmine, transport) = redmine(|_| status(204, ""));
        let existing = entry(8, day, 3.75, "CP — Matin");
        let item = AbsenceImportItem {
            date: day,
            slots: vec![AbsenceSlot {
                account_name: "CP".into(),
                period: AbsencePeriod::FullDay,
                is_confirmed: true,
            }],
            target: Some(target()),
            hours: Hours::of(7.5),
            status: AbsenceImportStatus::DifferentHours {
                existing,
                exceeds_day: false,
            },
            kept_hours: Hours::of(7.5),
        };

        let outcome = apply_absence_import(&redmine, &[&item], label, "skipped");

        assert_eq!(1, outcome.updated);
        let put = &transport.recorded()[0];
        assert_eq!("/time_entries/8.json", put.path());
        let body: Value = serde_json::from_str(put.body.as_deref().unwrap()).unwrap();
        assert_eq!(7.5, body["time_entry"]["hours"].as_f64().unwrap());
    }

    #[test]
    fn hours_lowered_on_a_day_are_freed_before_another_absence_is_added() {
        let day = date(2026, 11, 3);
        let (redmine, transport) = redmine(|request| match request.method {
            Method::Post => status(
                201,
                r#"{"time_entry":{"id":5,"spent_on":"2026-11-03","hours":3.75,"issue":{"id":100},
                "project":{"id":1,"name":"Interne"},"activity":{"id":9,"name":"Absence"},"comments":""}}"#,
            ),
            _ => status(204, ""),
        });
        let morning = AbsenceImportItem {
            date: day,
            slots: vec![AbsenceSlot {
                account_name: "CP".into(),
                period: AbsencePeriod::Morning,
                is_confirmed: true,
            }],
            target: Some(target()),
            hours: Hours::of(3.75),
            status: AbsenceImportStatus::Overbooked {
                other_hours: Hours::of(7.5),
                other_absence_hours: Hours::of(7.5),
                cancelled_hours: Hours::ZERO,
            },
            kept_hours: Hours::of(3.75),
        };
        let afternoon = AbsenceImportItem {
            date: day,
            slots: vec![AbsenceSlot {
                account_name: "RTT".into(),
                period: AbsencePeriod::Afternoon,
                is_confirmed: true,
            }],
            target: Some(target()),
            hours: Hours::of(3.75),
            status: AbsenceImportStatus::DifferentHours {
                existing: entry(8, day, 7.5, "RTT — Journée"),
                exceeds_day: false,
            },
            kept_hours: Hours::of(3.75),
        };

        apply_absence_import(&redmine, &[&morning, &afternoon], label, "skipped");

        let writes: Vec<Method> = transport
            .recorded()
            .iter()
            .map(|r| r.method)
            .filter(|method| *method != Method::Get)
            .collect();
        assert_eq!(vec![Method::Put, Method::Post], writes);
    }
}
