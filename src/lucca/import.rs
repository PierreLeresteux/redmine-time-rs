use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use super::model::{AbsenceDay, AbsencePeriod, AbsenceSlot};
use crate::domain::work_hours::hours_kept;
use crate::domain::{Activity, Hours, Issue, Project, TimeEntry};

/// Separates the leave type from the period in the comment of an imported absence: "RTT — Morning".
pub const ABSENCE_COMMENT_SEPARATOR: &str = " — ";

pub fn half_day_hours() -> Hours {
    Hours::of(3.75)
}

pub fn full_day_hours() -> Hours {
    half_day_hours() * 2
}

pub fn period_hours(period: AbsencePeriod) -> Hours {
    match period {
        AbsencePeriod::FullDay => full_day_hours(),
        AbsencePeriod::Morning | AbsencePeriod::Afternoon => half_day_hours(),
    }
}

/// The Redmine project, issue and activity that absences of one Lucca leave type are logged against. Stored in the
/// preferences as the Kotlin app writes it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AbsenceTarget {
    pub project_id: i32,
    pub project_name: String,
    pub issue_id: i32,
    pub issue_subject: String,
    pub activity_id: i32,
    pub activity_name: String,
}

impl AbsenceTarget {
    pub fn project(&self) -> Project {
        Project {
            id: self.project_id,
            name: self.project_name.clone(),
        }
    }

    pub fn issue(&self) -> Issue {
        Issue {
            id: self.issue_id,
            subject: self.issue_subject.clone(),
        }
    }

    pub fn activity(&self) -> Activity {
        Activity {
            id: self.activity_id,
            name: self.activity_name.clone(),
        }
    }
}

/// Leave type name → where its absences are logged.
pub type AbsenceTargets = BTreeMap<String, AbsenceTarget>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AbsenceImportStatus {
    ToAdd,
    AlreadyEntered,
    /// Adding the absence could push the day past its hours: `other_hours` are already logged on other issues, of
    /// which `cancelled_hours` belong to cancelled absences offered for deletion, and `other_absence_hours` belong to
    /// other absences of that day not imported yet.
    Overbooked {
        other_hours: Hours,
        other_absence_hours: Hours,
        cancelled_hours: Hours,
    },
    /// The issue already has one entry that day, with other hours; importing replaces its hours.
    DifferentHours {
        existing: TimeEntry,
        exceeds_day: bool,
    },
    /// Several entries already exist on the issue that day; only a person can tell which one is right.
    Ambiguous {
        existing_hours: Hours,
    },
    /// The entry is on an absence issue but Lucca no longer has that absence (cancelled or refused); importing
    /// deletes it.
    Cancelled {
        existing: TimeEntry,
    },
    Unmapped,
}

/// One Redmine entry to create (or fix) for one day and one target issue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AbsenceImportItem {
    pub date: Date,
    pub slots: Vec<AbsenceSlot>,
    pub target: Option<AbsenceTarget>,
    pub hours: Hours,
    pub status: AbsenceImportStatus,
    /// What Redmine keeps of `hours` once the day reaches its daily hours.
    pub kept_hours: Hours,
}

impl AbsenceImportItem {
    pub fn key(&self) -> String {
        let what = match (&self.status, &self.target) {
            (AbsenceImportStatus::Cancelled { existing }, _) => {
                format!(
                    "entry:{}",
                    existing.id.map_or("null".to_owned(), |id| id.to_string())
                )
            }
            (_, Some(target)) => {
                format!("issue:{}/activity:{}", target.issue_id, target.activity_id)
            }
            (_, None) => format!(
                "type:{}",
                self.slots.first().map_or("", |slot| &slot.account_name)
            ),
        };
        format!("{}|{what}", self.date)
    }

    pub fn is_deletion(&self) -> bool {
        matches!(self.status, AbsenceImportStatus::Cancelled { .. })
    }

    pub fn is_selectable(&self) -> bool {
        matches!(
            self.status,
            AbsenceImportStatus::ToAdd
                | AbsenceImportStatus::Overbooked { .. }
                | AbsenceImportStatus::DifferentHours { .. }
                | AbsenceImportStatus::Cancelled { .. }
        )
    }

    /// Absences waiting for approval in Lucca may still be refused, so they are never pre-selected.
    pub fn is_selected_by_default(&self) -> bool {
        self.status == AbsenceImportStatus::ToAdd && self.slots.iter().all(|slot| slot.is_confirmed)
    }
}

/// Compares the Lucca absences with the Redmine entries already logged and decides, per day and target issue,
/// what importing would do, given that Redmine keeps no more than `daily_hours` a day. `entries` must cover the same
/// period as `days`: an imported absence entry with no matching Lucca absence is taken as cancelled. Nothing here
/// writes: existing entries are only ever changed by an explicit choice.
pub fn plan_absence_import(
    days: &[AbsenceDay],
    entries: &[TimeEntry],
    targets: &AbsenceTargets,
    daily_hours: Hours,
    unread_types: &HashSet<String>,
) -> Vec<AbsenceImportItem> {
    let issues = AbsenceIssues::new(targets, unread_types);
    let slots_by_date: HashMap<Date, &[AbsenceSlot]> = days
        .iter()
        .map(|day| (day.date, day.slots.as_slice()))
        .collect();
    let mut dates: BTreeSet<Date> = slots_by_date.keys().copied().collect();
    dates.extend(
        entries
            .iter()
            .filter(|entry| issues.imported_target(entry).is_some())
            .map(|entry| entry.date),
    );
    dates
        .into_iter()
        .flat_map(|date| {
            let day_slots = slots_by_date.get(&date).copied().unwrap_or_default();
            let day_entries: Vec<&TimeEntry> =
                entries.iter().filter(|entry| entry.date == date).collect();
            plan_day(date, day_slots, &day_entries, targets, &issues, daily_hours)
        })
        .collect()
}

struct AbsenceIssues<'a> {
    targets: &'a AbsenceTargets,
    unread_types: &'a HashSet<String>,
    activities_by_issue: HashMap<i32, Vec<i32>>,
}

impl<'a> AbsenceIssues<'a> {
    fn new(targets: &'a AbsenceTargets, unread_types: &'a HashSet<String>) -> Self {
        let mut activities_by_issue: HashMap<i32, Vec<i32>> = HashMap::new();
        for target in targets.values() {
            let activities = activities_by_issue.entry(target.issue_id).or_default();
            if !activities.contains(&target.activity_id) {
                activities.push(target.activity_id);
            }
        }
        AbsenceIssues {
            targets,
            unread_types,
            activities_by_issue,
        }
    }

    fn activity_count(&self, issue_id: i32) -> usize {
        self.activities_by_issue.get(&issue_id).map_or(0, Vec::len)
    }

    /// Telling two targets on the same issue apart takes the activity; otherwise the issue alone identifies an
    /// absence, whatever activity it was logged with.
    fn owns(&self, target: &AbsenceTarget, entry: &TimeEntry) -> bool {
        entry.issue.id == target.issue_id
            && (self.activity_count(target.issue_id) <= 1
                || entry.activity.id == target.activity_id)
    }

    fn has_unmapped_activity(&self, entry: &TimeEntry) -> bool {
        self.activities_by_issue
            .get(&entry.issue.id)
            .is_some_and(|activities| {
                activities.len() > 1 && !activities.contains(&entry.activity.id)
            })
    }

    /// Only an entry this import created can stand for a Lucca absence: hours logged by hand on the same issue have no
    /// Lucca counterpart, and a type Lucca could not be read for proves nothing, so neither is offered for deletion.
    fn imported_target(&self, entry: &TimeEntry) -> Option<&'a AbsenceTarget> {
        let comments = entry.comments.as_deref().unwrap_or_default();
        self.targets
            .iter()
            .find(|(leave_type, target)| {
                !self.unread_types.contains(*leave_type)
                    && target.issue_id == entry.issue.id
                    && comments.starts_with(&format!("{leave_type}{ABSENCE_COMMENT_SEPARATOR}"))
            })
            .map(|(_, target)| target)
    }
}

struct Group {
    target: AbsenceTarget,
    slots: Vec<AbsenceSlot>,
}

/// Grouped by ids only: two leave types mapped to the same issue and activity at different times may carry different
/// stored names, yet they must become one entry.
fn group_by_target(mapped: Vec<&AbsenceSlot>, targets: &AbsenceTargets) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for slot in mapped {
        let target = &targets[&slot.account_name];
        match groups.iter_mut().find(|group| {
            group.target.issue_id == target.issue_id
                && group.target.activity_id == target.activity_id
        }) {
            Some(group) => group.slots.push(slot.clone()),
            None => groups.push(Group {
                target: target.clone(),
                slots: vec![slot.clone()],
            }),
        }
    }
    groups
}

fn plan_day(
    date: Date,
    day_slots: &[AbsenceSlot],
    day_entries: &[&TimeEntry],
    targets: &AbsenceTargets,
    issues: &AbsenceIssues,
    daily_hours: Hours,
) -> Vec<AbsenceImportItem> {
    let (mapped, unmapped): (Vec<&AbsenceSlot>, Vec<&AbsenceSlot>) = day_slots
        .iter()
        .partition(|slot| targets.contains_key(&slot.account_name));
    let groups = group_by_target(mapped, targets);
    // An entry on a shared issue under none of its mapped activities can still be told apart when a single absence of
    // the day uses that issue.
    let owns = |target: &AbsenceTarget, entry: &TimeEntry| {
        issues.owns(target, entry)
            || (entry.issue.id == target.issue_id
                && issues.has_unmapped_activity(entry)
                && groups
                    .iter()
                    .filter(|group| group.target.issue_id == target.issue_id)
                    .count()
                    == 1)
    };

    // An unmapped leave may be the very absence an entry stands for (a leave account renamed in Lucca, say), so nothing
    // on that day is taken as cancelled.
    let cancelled: Vec<&TimeEntry> = if unmapped.is_empty() {
        day_entries
            .iter()
            .copied()
            .filter(|entry| {
                issues.imported_target(entry).is_some()
                    && !groups.iter().any(|group| owns(&group.target, entry))
            })
            .collect()
    } else {
        Vec::new()
    };
    let cancelled_hours: Hours = cancelled.iter().map(|entry| entry.hours).sum();
    let hours_of = |group: &Group| -> Hours {
        group
            .slots
            .iter()
            .map(|slot| period_hours(slot.period))
            .sum()
    };
    let pending: Vec<bool> = groups
        .iter()
        .map(|group| !day_entries.iter().any(|entry| owns(&group.target, entry)))
        .collect();

    let mapped_items = groups.iter().enumerate().map(|(index, group)| {
        let hours = hours_of(group);
        let (owned, others): (Vec<&TimeEntry>, Vec<&TimeEntry>) = day_entries
            .iter()
            .copied()
            .partition(|entry| owns(&group.target, entry));
        let owned_hours: Hours = owned.iter().map(|entry| entry.hours).sum();
        let other_hours: Hours = others.iter().map(|entry| entry.hours).sum();
        let other_pending: Hours = groups
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != index && pending[*other])
            .map(|(_, other)| hours_of(other))
            .sum();
        let exceeds_day = other_hours + other_pending + hours > daily_hours;
        let status = match owned.as_slice() {
            [_, ..] if owned_hours == hours => AbsenceImportStatus::AlreadyEntered,
            [existing] => AbsenceImportStatus::DifferentHours {
                existing: (*existing).clone(),
                exceeds_day,
            },
            [_, _, ..] => AbsenceImportStatus::Ambiguous {
                existing_hours: owned_hours,
            },
            [] if exceeds_day => AbsenceImportStatus::Overbooked {
                other_hours,
                other_absence_hours: other_pending,
                cancelled_hours,
            },
            [] => AbsenceImportStatus::ToAdd,
        };
        AbsenceImportItem {
            date,
            slots: group.slots.clone(),
            target: Some(group.target.clone()),
            hours,
            status,
            kept_hours: hours_kept(hours, other_hours, daily_hours),
        }
    });
    let unmapped_items = unmapped.into_iter().map(|slot| {
        let hours = period_hours(slot.period);
        AbsenceImportItem {
            date,
            slots: vec![slot.clone()],
            target: None,
            hours,
            status: AbsenceImportStatus::Unmapped,
            kept_hours: hours,
        }
    });
    let cancelled_items = cancelled.iter().map(|entry| AbsenceImportItem {
        date,
        slots: Vec::new(),
        target: issues.imported_target(entry).cloned(),
        hours: entry.hours,
        status: AbsenceImportStatus::Cancelled {
            existing: (*entry).clone(),
        },
        kept_hours: entry.hours,
    });
    mapped_items
        .chain(unmapped_items)
        .chain(cancelled_items)
        .collect()
}

/// Carries the user's choices over a new plan: an item whose status did not change keeps its checkbox, while a new
/// item or one whose status changed falls back to its default, so a choice never silently applies to a new situation.
pub fn reconcile_selection(
    items: &[AbsenceImportItem],
    previous_statuses: &HashMap<String, AbsenceImportStatus>,
    previous_selection: &HashSet<String>,
) -> HashSet<String> {
    items
        .iter()
        .filter_map(|item| {
            let key = item.key();
            let selected = if previous_statuses.get(&key) == Some(&item.status) {
                previous_selection.contains(&key)
            } else {
                item.is_selected_by_default()
            };
            selected.then_some(key)
        })
        .collect()
}

/// Days that would go past `daily_hours` if exactly `selected` were imported, counting what is already logged, the
/// hours each selected replacement or deletion removes and the hours each selected item adds.
pub fn days_exceeding_full_day(
    selected: &[&AbsenceImportItem],
    entries: &[TimeEntry],
    daily_hours: Hours,
) -> BTreeSet<Date> {
    let dates: BTreeSet<Date> = selected.iter().map(|item| item.date).collect();
    dates
        .into_iter()
        .filter(|date| {
            let items = selected.iter().filter(|item| item.date == *date);
            let logged: Hours = entries
                .iter()
                .filter(|entry| entry.date == *date)
                .map(|entry| entry.hours)
                .sum();
            let removed: Hours = items
                .clone()
                .map(|item| match &item.status {
                    AbsenceImportStatus::DifferentHours { existing, .. }
                    | AbsenceImportStatus::Cancelled { existing } => existing.hours,
                    _ => Hours::ZERO,
                })
                .sum();
            let added: Hours = items
                .filter(|item| !item.is_deletion())
                .map(|item| item.hours)
                .sum();
            logged - removed + added > daily_hours
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;
    use crate::lucca::model::PUBLIC_HOLIDAY_ACCOUNT;

    const DAY: Date = date(2026, 11, 3);

    fn h(hours: f64) -> Hours {
        Hours::of(hours)
    }

    fn target(issue_id: i32, subject: &str, activity_id: i32) -> AbsenceTarget {
        AbsenceTarget {
            project_id: 1,
            project_name: "Interne".into(),
            issue_id,
            issue_subject: subject.into(),
            activity_id,
            activity_name: "Absence".into(),
        }
    }

    fn paid_leave() -> AbsenceTarget {
        target(100, "Congés payés", 9)
    }

    fn rtt() -> AbsenceTarget {
        target(101, "RTT", 9)
    }

    fn targets_of(pairs: &[(&str, AbsenceTarget)]) -> AbsenceTargets {
        pairs
            .iter()
            .map(|(name, target)| (name.to_string(), target.clone()))
            .collect()
    }

    fn targets() -> AbsenceTargets {
        targets_of(&[("CP", paid_leave()), ("RTT", rtt())])
    }

    fn slot(account: &str, period: AbsencePeriod, confirmed: bool) -> AbsenceSlot {
        AbsenceSlot {
            account_name: account.into(),
            period,
            is_confirmed: confirmed,
        }
    }

    fn absence(slots: &[AbsenceSlot]) -> Vec<AbsenceDay> {
        vec![AbsenceDay {
            date: DAY,
            slots: slots.to_vec(),
        }]
    }

    fn entry_with(
        issue_id: i32,
        hours: Hours,
        id: i32,
        activity_id: i32,
        comments: Option<&str>,
    ) -> TimeEntry {
        TimeEntry {
            id: Some(id),
            date: DAY,
            hours,
            activity: Activity {
                id: activity_id,
                name: "Absence".into(),
            },
            project: Project {
                id: 1,
                name: "Interne".into(),
            },
            issue: Issue {
                id: issue_id,
                subject: "x".into(),
            },
            comments: comments.map(str::to_owned),
        }
    }

    fn entry(issue_id: i32, hours: Hours) -> TimeEntry {
        entry_with(issue_id, hours, issue_id, 9, None)
    }

    fn imported(
        leave_type: &str,
        issue_id: i32,
        hours: Hours,
        id: i32,
        activity_id: i32,
    ) -> TimeEntry {
        let comments = format!("{leave_type}{ABSENCE_COMMENT_SEPARATOR}Journée");
        entry_with(issue_id, hours, id, activity_id, Some(&comments))
    }

    fn plan(
        days: &[AbsenceDay],
        entries: &[TimeEntry],
        targets: &AbsenceTargets,
    ) -> Vec<AbsenceImportItem> {
        plan_absence_import(days, entries, targets, full_day_hours(), &HashSet::new())
    }

    fn plan_single(days: &[AbsenceDay], entries: &[TimeEntry]) -> AbsenceImportItem {
        let items = plan(days, entries, &targets());
        assert_eq!(1, items.len(), "{items:?}");
        items.into_iter().next().unwrap()
    }

    fn statuses(items: &[AbsenceImportItem]) -> Vec<AbsenceImportStatus> {
        items.iter().map(|item| item.status.clone()).collect()
    }

    fn overbooked(other: f64, other_absences: f64, cancelled: f64) -> AbsenceImportStatus {
        AbsenceImportStatus::Overbooked {
            other_hours: h(other),
            other_absence_hours: h(other_absences),
            cancelled_hours: h(cancelled),
        }
    }

    fn exceeding(items: &[AbsenceImportItem], entries: &[TimeEntry]) -> BTreeSet<Date> {
        days_exceeding_full_day(&items.iter().collect::<Vec<_>>(), entries, full_day_hours())
    }

    use AbsencePeriod::{Afternoon, FullDay, Morning};

    #[test]
    fn a_half_day_is_3_75_h_whether_morning_or_afternoon() {
        assert_eq!(
            h(3.75),
            plan_single(&absence(&[slot("CP", Morning, true)]), &[]).hours
        );
        assert_eq!(
            h(3.75),
            plan_single(&absence(&[slot("CP", Afternoon, true)]), &[]).hours
        );
        assert_eq!(
            h(7.5),
            plan_single(&absence(&[slot("CP", FullDay, true)]), &[]).hours
        );
    }

    #[test]
    fn free_day_is_proposed_and_selectable() {
        let item = plan_single(&absence(&[slot("CP", FullDay, true)]), &[]);

        assert_eq!(AbsenceImportStatus::ToAdd, item.status);
        assert_eq!(Some(paid_leave()), item.target);
        assert!(item.is_selectable());
    }

    #[test]
    fn absence_already_logged_with_the_same_hours_is_not_proposed_again() {
        let item = plan_single(
            &absence(&[slot("CP", Morning, true)]),
            &[entry(100, h(3.75))],
        );

        assert_eq!(AbsenceImportStatus::AlreadyEntered, item.status);
        assert!(!item.is_selectable());
    }

    #[test]
    fn absence_logged_with_other_hours_is_a_replaceable_conflict() {
        let existing = entry(100, h(7.5));
        let item = plan_single(
            &absence(&[slot("CP", Morning, true)]),
            std::slice::from_ref(&existing),
        );

        assert_eq!(
            AbsenceImportStatus::DifferentHours {
                existing,
                exceeds_day: false
            },
            item.status
        );
        assert!(item.is_selectable());
    }

    #[test]
    fn replacing_an_absence_flags_a_day_that_would_then_exceed_a_full_day() {
        let existing = entry(100, h(3.75));
        let item = plan_single(
            &absence(&[slot("CP", FullDay, true)]),
            &[existing.clone(), entry(500, h(4.0))],
        );

        assert_eq!(
            AbsenceImportStatus::DifferentHours {
                existing,
                exceeds_day: true
            },
            item.status
        );
    }

    #[test]
    fn several_entries_on_the_absence_issue_cannot_be_resolved_automatically() {
        let item = plan_single(
            &absence(&[slot("CP", FullDay, true)]),
            &[
                entry_with(100, h(2.0), 1, 9, None),
                entry_with(100, h(3.0), 2, 9, None),
            ],
        );

        assert_eq!(
            AbsenceImportStatus::Ambiguous {
                existing_hours: h(5.0)
            },
            item.status
        );
        assert!(!item.is_selectable());
    }

    #[test]
    fn half_day_absence_next_to_a_half_day_of_work_fits() {
        let item = plan_single(
            &absence(&[slot("CP", Afternoon, true)]),
            &[entry(500, h(3.75))],
        );

        assert_eq!(AbsenceImportStatus::ToAdd, item.status);
    }

    #[test]
    fn absence_that_would_exceed_a_full_day_is_an_overbooking_conflict() {
        let item = plan_single(
            &absence(&[slot("CP", FullDay, true)]),
            &[entry(500, h(4.0))],
        );

        assert_eq!(overbooked(4.0, 0.0, 0.0), item.status);
        assert!(item.is_selectable());
    }

    #[test]
    fn morning_and_afternoon_of_different_types_fill_the_day_together_without_conflict() {
        let items = plan(
            &absence(&[slot("CP", Morning, true), slot("RTT", Afternoon, true)]),
            &[],
            &targets(),
        );

        assert_eq!(
            vec![AbsenceImportStatus::ToAdd, AbsenceImportStatus::ToAdd],
            statuses(&items)
        );
        assert_eq!(
            vec![h(3.75), h(3.75)],
            items.iter().map(|item| item.hours).collect::<Vec<_>>()
        );
    }

    #[test]
    fn types_sharing_an_issue_but_not_an_activity_stay_separate_entries() {
        let paid_leave_activity = target(100, "Congés payés", 10);
        let items = plan(
            &absence(&[slot("CP", Morning, true), slot("RTT", Afternoon, true)]),
            &[entry_with(100, h(3.75), 100, 10, None)],
            &targets_of(&[("CP", paid_leave_activity), ("RTT", paid_leave())]),
        );

        assert_eq!(
            vec![Some(10), Some(9)],
            items
                .iter()
                .map(|i| i.target.as_ref().map(|t| t.activity_id))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            vec![
                AbsenceImportStatus::AlreadyEntered,
                AbsenceImportStatus::ToAdd
            ],
            statuses(&items)
        );
        assert_ne!(items[0].key(), items[1].key());
    }

    #[test]
    fn types_sharing_an_issue_become_a_single_entry() {
        let items = plan(
            &absence(&[slot("CP", Morning, true), slot("RTT", Afternoon, true)]),
            &[],
            &targets_of(&[("CP", paid_leave()), ("RTT", paid_leave())]),
        );

        assert_eq!(1, items.len());
        assert_eq!(h(7.5), items[0].hours);
        assert_eq!(2, items[0].slots.len());
    }

    #[test]
    fn types_mapped_to_the_same_issue_and_activity_under_different_stored_names_become_a_single_entry()
     {
        let renamed = target(100, "Congés payés 2026", 9);
        let items = plan(
            &absence(&[slot("CP", Morning, true), slot("RTT", Afternoon, true)]),
            &[],
            &targets_of(&[("CP", paid_leave()), ("RTT", renamed)]),
        );

        assert_eq!(1, items.len());
        assert_eq!(h(7.5), items[0].hours);
        assert_eq!(AbsenceImportStatus::ToAdd, items[0].status);
    }

    fn with_sick_leave() -> AbsenceTargets {
        let mut targets = targets();
        targets.insert("Maladie".into(), target(102, "Maladie", 9));
        targets
    }

    #[test]
    fn overbooking_counts_the_other_absences_of_the_day_not_imported_yet() {
        let items = plan(
            &absence(&[slot("CP", FullDay, true), slot("Maladie", Morning, false)]),
            &[],
            &with_sick_leave(),
        );

        let paid = items
            .iter()
            .find(|item| item.target == Some(paid_leave()))
            .unwrap();
        assert_eq!(overbooked(0.0, 3.75, 0.0), paid.status);
    }

    #[test]
    fn a_day_only_exceeds_a_full_day_through_what_is_actually_selected() {
        let items = plan(
            &absence(&[slot("CP", FullDay, true), slot("Maladie", Morning, true)]),
            &[],
            &with_sick_leave(),
        );
        let paid_only: Vec<AbsenceImportItem> = items
            .iter()
            .filter(|item| item.target == Some(paid_leave()))
            .cloned()
            .collect();

        assert_eq!(BTreeSet::new(), exceeding(&paid_only, &[]));
        assert_eq!(BTreeSet::from([DAY]), exceeding(&items, &[]));
    }

    #[test]
    fn a_replacement_only_counts_its_new_hours_towards_the_day() {
        let logged = [entry(100, h(7.5)), entry(500, h(3.75))];
        let item = plan_single(&absence(&[slot("CP", Morning, true)]), &logged);

        assert_eq!(BTreeSet::new(), exceeding(&[item], &logged));
    }

    #[test]
    fn an_absence_entry_no_longer_backed_by_lucca_is_offered_for_deletion_unticked() {
        let existing = imported("CP", 100, h(7.5), 100, 9);
        let item = plan_single(&[], &[existing.clone(), entry(500, h(2.0))]);

        assert_eq!(AbsenceImportStatus::Cancelled { existing }, item.status);
        assert_eq!(Some(paid_leave()), item.target);
        assert!(item.is_selectable());
        assert!(!item.is_selected_by_default());
    }

    #[test]
    fn each_cancelled_entry_of_a_day_is_its_own_item() {
        let items = plan(
            &[],
            &[
                imported("CP", 100, h(3.75), 1, 9),
                imported("CP", 100, h(3.75), 2, 9),
            ],
            &targets(),
        );

        assert_eq!(2, items.len());
        assert_ne!(items[0].key(), items[1].key());
    }

    #[test]
    fn a_leave_whose_type_changed_is_not_pre_selected_while_the_old_entry_still_fills_the_day() {
        let old_rtt = imported("RTT", 101, h(7.5), 101, 9);
        let logged = [old_rtt.clone()];
        let items = plan(&absence(&[slot("CP", FullDay, true)]), &logged, &targets());

        assert_eq!(
            vec![
                overbooked(7.5, 0.0, 7.5),
                AbsenceImportStatus::Cancelled { existing: old_rtt }
            ],
            statuses(&items)
        );
        assert!(!items[0].is_selected_by_default());
        assert_eq!(BTreeSet::new(), exceeding(&items, &logged));
        assert_eq!(BTreeSet::from([DAY]), exceeding(&items[..1], &logged));
    }

    #[test]
    fn a_leave_whose_type_changed_on_a_shared_issue_is_told_apart_by_its_activity() {
        let old_rtt = imported("RTT", 100, h(7.5), 100, 9);
        let items = plan(
            &absence(&[slot("CP", FullDay, true)]),
            std::slice::from_ref(&old_rtt),
            &targets_of(&[
                ("CP", target(100, "Congés payés", 10)),
                ("RTT", paid_leave()),
            ]),
        );

        assert_eq!(
            vec![
                overbooked(7.5, 0.0, 7.5),
                AbsenceImportStatus::Cancelled { existing: old_rtt }
            ],
            statuses(&items)
        );
    }

    #[test]
    fn nothing_is_taken_as_cancelled_on_a_day_with_an_unmapped_leave() {
        let items = plan(
            &absence(&[slot("CP 2026-2027", FullDay, true)]),
            &[imported("CP", 100, h(7.5), 100, 9)],
            &targets(),
        );

        assert_eq!(vec![AbsenceImportStatus::Unmapped], statuses(&items));
    }

    #[test]
    fn an_imported_entry_of_a_type_lucca_could_not_be_read_for_is_not_taken_as_cancelled() {
        let holiday = imported(PUBLIC_HOLIDAY_ACCOUNT, 103, h(7.5), 103, 9);
        let mut with_holidays = targets();
        with_holidays.insert(
            PUBLIC_HOLIDAY_ACCOUNT.into(),
            target(103, "Jours fériés", 9),
        );
        let unread = HashSet::from([PUBLIC_HOLIDAY_ACCOUNT.to_owned()]);
        let logged = [holiday.clone()];

        assert_eq!(
            Vec::<AbsenceImportItem>::new(),
            plan_absence_import(&[], &logged, &with_holidays, full_day_hours(), &unread)
        );
        assert_eq!(
            vec![AbsenceImportStatus::Cancelled { existing: holiday }],
            statuses(&plan(&[], &logged, &with_holidays))
        );
    }

    #[test]
    fn an_entry_on_an_absence_issue_that_the_import_did_not_create_is_never_offered_for_deletion() {
        let public_holiday = entry_with(100, h(7.5), 100, 9, Some("Jour férié"));

        assert_eq!(
            Vec::<AbsenceImportItem>::new(),
            plan(&[], &[public_holiday], &targets())
        );
    }

    #[test]
    fn an_entry_on_a_shared_issue_under_an_unmapped_activity_still_counts_for_the_only_absence_of_the_day_on_it()
     {
        let items = plan(
            &absence(&[slot("CP", Morning, true)]),
            &[entry_with(100, h(3.75), 100, 12, None)],
            &targets_of(&[
                ("CP", target(100, "Congés payés", 10)),
                ("RTT", paid_leave()),
            ]),
        );

        assert_eq!(vec![AbsenceImportStatus::AlreadyEntered], statuses(&items));
    }

    #[test]
    fn the_day_is_capped_at_the_configured_daily_hours() {
        let days = absence(&[slot("CP", Morning, true)]);
        let logged = [entry(500, h(4.25))];

        let eight_hours = plan_absence_import(&days, &logged, &targets(), h(8.0), &HashSet::new());
        assert_eq!(vec![AbsenceImportStatus::ToAdd], statuses(&eight_hours));
        assert!(matches!(
            plan_single(&days, &logged).status,
            AbsenceImportStatus::Overbooked { .. }
        ));
    }

    #[test]
    fn a_cancelled_entry_on_a_shared_issue_under_an_unmapped_activity_is_attributed_by_its_comment()
    {
        let existing = imported("RTT", 100, h(7.5), 100, 11);
        let items = plan(
            &[],
            std::slice::from_ref(&existing),
            &targets_of(&[
                ("CP", target(100, "Congés payés", 10)),
                ("RTT", paid_leave()),
            ]),
        );

        assert_eq!(
            vec![AbsenceImportStatus::Cancelled { existing }],
            statuses(&items)
        );
        assert_eq!(Some(paid_leave()), items[0].target);
    }

    #[test]
    fn an_absence_overflowing_the_day_tells_how_many_hours_redmine_will_keep() {
        let overbooked = plan_single(
            &absence(&[slot("CP", FullDay, true)]),
            &[entry(500, h(5.0))],
        );
        let replaced = plan_single(
            &absence(&[slot("CP", FullDay, true)]),
            &[entry(100, h(3.75)), entry(500, h(4.0))],
        );
        let fitting = plan_single(
            &absence(&[slot("CP", Morning, true)]),
            &[entry(500, h(3.75))],
        );

        assert_eq!(h(2.5), overbooked.kept_hours);
        assert_eq!(h(3.5), replaced.kept_hours);
        assert_eq!(h(3.75), fitting.kept_hours);
    }

    #[test]
    fn unmapped_type_waits_for_a_target() {
        let item = plan_single(&absence(&[slot("Maladie", FullDay, true)]), &[]);

        assert_eq!(AbsenceImportStatus::Unmapped, item.status);
        assert!(!item.is_selectable());
    }

    #[test]
    fn pending_absences_are_never_selected_by_default() {
        let item = plan_single(&absence(&[slot("CP", FullDay, false)]), &[]);

        assert_eq!(AbsenceImportStatus::ToAdd, item.status);
        assert!(!item.is_selected_by_default());
    }

    fn previous(items: &[AbsenceImportItem]) -> HashMap<String, AbsenceImportStatus> {
        items
            .iter()
            .map(|item| (item.key(), item.status.clone()))
            .collect()
    }

    #[test]
    fn reconciling_keeps_the_users_choice_on_unchanged_items_and_defaults_the_others() {
        let days = vec![
            AbsenceDay {
                date: DAY,
                slots: vec![slot("CP", FullDay, true)],
            },
            AbsenceDay {
                date: date(2026, 11, 4),
                slots: vec![slot("CP", FullDay, true)],
            },
            AbsenceDay {
                date: date(2026, 11, 5),
                slots: vec![slot("Maladie", FullDay, true)],
            },
        ];
        let before = plan(&days, &[], &targets());
        let unchecked = before[0].key();
        let selection: HashSet<String> = before
            .iter()
            .filter(|item| item.is_selected_by_default())
            .map(|item| item.key())
            .filter(|key| *key != unchecked)
            .collect();

        let mut mapped = targets();
        mapped.insert("Maladie".into(), rtt());
        let after = plan(&days, &[], &mapped);
        let reconciled = reconcile_selection(&after, &previous(&before), &selection);

        assert_eq!(HashSet::from([after[1].key(), after[2].key()]), reconciled);
    }

    #[test]
    fn a_selected_item_whose_status_changed_falls_back_to_its_default() {
        let days = absence(&[slot("CP", FullDay, true)]);
        let before = plan(&days, &[], &targets());
        let after = plan(&days, &[entry(500, h(4.0))], &targets());

        let reconciled = reconcile_selection(
            &after,
            &previous(&before),
            &HashSet::from([before[0].key()]),
        );

        assert!(reconciled.is_empty());
    }

    #[test]
    fn a_target_reads_the_kotlin_preference_format() {
        let json = r#"{"CP":{"projectId":1,"projectName":"Interne","issueId":100,"issueSubject":"Congés payés","activityId":9,"activityName":"Absence"}}"#;

        let targets: AbsenceTargets = serde_json::from_str(json).unwrap();

        assert_eq!(paid_leave(), targets["CP"]);
        assert_eq!(json, serde_json::to_string(&targets).unwrap());
    }
}
