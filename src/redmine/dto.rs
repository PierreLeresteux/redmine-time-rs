//! Redmine REST payloads, decoded leniently: unknown keys are ignored and missing ones take defaults.

use std::collections::HashMap;

use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use crate::domain::{Activity, Hours, Issue, Project, TimeEntry, User};

fn minus_one() -> i32 {
    -1
}

#[derive(Debug, Default, Deserialize)]
pub struct TimeEntriesPage {
    #[serde(default)]
    pub time_entries: Vec<RedmineTimeEntry>,
    #[serde(default)]
    pub total_count: usize,
}

#[derive(Debug, Deserialize)]
pub struct TimeEntryEnvelope {
    pub time_entry: RedmineTimeEntry,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RedmineTimeEntry {
    pub id: Option<i32>,
    #[serde(default)]
    pub spent_on: String,
    /// Read as a float, as Redmine stores it.
    #[serde(default)]
    pub hours: f32,
    #[serde(default)]
    pub activity: NamedRef,
    #[serde(default)]
    pub project: NamedRef,
    #[serde(default)]
    pub issue: IssueRef,
    pub comments: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct NamedRef {
    #[serde(default = "minus_one")]
    pub id: i32,
    #[serde(default)]
    pub name: String,
}

impl Default for NamedRef {
    fn default() -> NamedRef {
        NamedRef {
            id: -1,
            name: String::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct IssueRef {
    #[serde(default = "minus_one")]
    pub id: i32,
    #[serde(default)]
    pub subject: String,
}

impl Default for IssueRef {
    fn default() -> IssueRef {
        IssueRef {
            id: -1,
            subject: String::new(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct IssuesPage {
    #[serde(default)]
    pub issues: Vec<IssueRef>,
    #[serde(default)]
    pub total_count: usize,
}

#[derive(Debug, Default, Deserialize)]
pub struct ProjectIssuesPage {
    #[serde(default)]
    pub issues: Vec<ProjectIssue>,
    #[serde(default)]
    pub total_count: usize,
}

#[derive(Debug, Deserialize)]
pub struct ProjectIssue {
    #[serde(default = "minus_one")]
    pub id: i32,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub project: NamedRef,
}

#[derive(Debug, Deserialize)]
pub struct IssueEnvelope {
    pub issue: IssueRef,
}

#[derive(Debug, Default, Deserialize)]
pub struct ProjectsPage {
    #[serde(default)]
    pub projects: Vec<ProjectWithActivities>,
    #[serde(default)]
    pub total_count: usize,
}

#[derive(Debug, Deserialize)]
pub struct ProjectWithActivities {
    #[serde(default = "minus_one")]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub time_entry_activities: Vec<NamedRef>,
    #[serde(default)]
    pub parent: Option<NamedRef>,
}

#[derive(Debug, Deserialize)]
pub struct AccountEnvelope {
    pub user: RedmineUser,
}

#[derive(Debug, Default, Deserialize)]
pub struct UsersPage {
    #[serde(default)]
    pub users: Vec<RedmineUser>,
    #[serde(default)]
    pub total_count: usize,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RedmineUser {
    #[serde(default = "minus_one")]
    pub id: i32,
    #[serde(default)]
    pub login: String,
    #[serde(default)]
    pub admin: bool,
    #[serde(default)]
    pub firstname: String,
    #[serde(default)]
    pub lastname: String,
    #[serde(default)]
    pub custom_fields: Vec<CustomField>,
}

impl RedmineUser {
    pub fn to_domain(&self) -> User {
        User {
            id: self.id,
            first_name: self.firstname.clone(),
            last_name: self.lastname.clone(),
            login: self.login.clone(),
            admin: self.admin,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct CustomField {
    pub id: i32,
    /// A bare string for single-valued fields, an array for multi-valued ones.
    #[serde(default)]
    pub value: Option<serde_json::Value>,
}

impl CustomField {
    /// The scalar text of this field: `None` when absent, null or multi-valued.
    pub fn string_value(&self) -> Option<String> {
        match self.value.as_ref()? {
            serde_json::Value::String(text) => Some(text.clone()),
            serde_json::Value::Number(number) => Some(number.to_string()),
            serde_json::Value::Bool(flag) => Some(flag.to_string()),
            _ => None,
        }
    }
}

/// The body of a time-entry create or update, with explicit nulls.
#[derive(Debug, Serialize)]
pub struct TimeEntryRequestEnvelope {
    pub time_entry: TimeEntryRequest,
}

#[derive(Debug, Serialize)]
pub struct TimeEntryRequest {
    pub id: Option<i32>,
    pub spent_on: String,
    pub hours: f32,
    pub activity_id: i32,
    pub project_id: i32,
    pub issue_id: i32,
    pub comments: Option<String>,
}

impl TimeEntryRequestEnvelope {
    pub fn of(entry: &TimeEntry) -> TimeEntryRequestEnvelope {
        TimeEntryRequestEnvelope {
            time_entry: TimeEntryRequest {
                id: entry.id,
                spent_on: entry.date.to_string(),
                hours: entry.hours.to_f32(),
                activity_id: entry.activity.id,
                project_id: entry.project.id,
                issue_id: entry.issue.id,
                comments: entry.comments.clone(),
            },
        }
    }
}

impl RedmineTimeEntry {
    /// The domain entry, with the issue's subject from `issue_cache` when known. `None` when malformed.
    pub fn to_domain(&self, issue_cache: &HashMap<i32, Issue>) -> Option<TimeEntry> {
        let issue = match issue_cache.get(&self.issue.id) {
            Some(cached) if self.issue.id > 0 => cached.clone(),
            _ => Issue {
                id: self.issue.id,
                subject: self.issue.subject.clone(),
            },
        };
        Some(TimeEntry {
            id: self.id,
            date: parse_spent_on(&self.spent_on)?,
            hours: Hours::try_of(f64::from(self.hours))?,
            activity: Activity {
                id: self.activity.id,
                name: self.activity.name.clone(),
            },
            project: Project {
                id: self.project.id,
                name: self.project.name.clone(),
            },
            issue,
            comments: self.comments.clone(),
        })
    }
}

/// "YYYY-MM-DD"; any other shape falls back to 1970-01-01, and non-numbers are malformed.
fn parse_spent_on(text: &str) -> Option<Date> {
    let parts: Vec<&str> = text.split('-').collect();
    let numbers: Vec<i32> = parts
        .iter()
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    match numbers.as_slice() {
        [year, month, day] => Date::new(*year as i16, *month as i8, *day as i8).ok(),
        _ => Some(jiff::civil::date(1970, 1, 1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(issue_id: i32, subject: &str) -> RedmineTimeEntry {
        RedmineTimeEntry {
            id: Some(1),
            spent_on: "2024-01-15".into(),
            hours: 7.5,
            activity: NamedRef {
                id: 1,
                name: "Dev".into(),
            },
            project: NamedRef {
                id: 1,
                name: "Proj".into(),
            },
            issue: IssueRef {
                id: issue_id,
                subject: subject.into(),
            },
            comments: Some("c".into()),
        }
    }

    #[test]
    fn to_domain_uses_the_issue_cache_when_available() {
        let cache = HashMap::from([(
            100,
            Issue {
                id: 100,
                subject: "Cached subject".into(),
            },
        )]);
        let domain = entry(100, "").to_domain(&cache).unwrap();
        assert_eq!("Cached subject", domain.issue.subject);
        assert_eq!(jiff::civil::date(2024, 1, 15), domain.date);
        assert_eq!(Hours::of(7.5), domain.hours);
    }

    #[test]
    fn to_domain_falls_back_to_the_response_when_the_issue_is_not_cached() {
        let domain = entry(200, "From API").to_domain(&HashMap::new()).unwrap();
        assert_eq!(
            Issue {
                id: 200,
                subject: "From API".into()
            },
            domain.issue
        );
    }

    #[test]
    fn hours_beyond_what_the_app_can_hold_make_the_entry_malformed() {
        for hours in [1e-30, 1e30] {
            let malformed = RedmineTimeEntry {
                hours,
                ..entry(100, "")
            };
            assert!(malformed.to_domain(&HashMap::new()).is_none(), "{hours}");
        }
    }

    #[test]
    fn missing_fields_take_their_defaults() {
        let parsed: RedmineTimeEntry =
            serde_json::from_str(r#"{"id": 3, "hours": 1.5, "extra": true}"#).unwrap();
        assert_eq!(-1, parsed.issue.id);
        // Every part is parsed as a number first: an empty date makes the entry malformed.
        assert_eq!(None, parse_spent_on(&parsed.spent_on));
        assert_eq!(
            Some(jiff::civil::date(1970, 1, 1)),
            parse_spent_on("2024-01")
        );
        assert_eq!(None, parse_spent_on("2024-xx-01"));
    }

    #[test]
    fn a_multi_valued_custom_field_has_no_string_value() {
        let user: RedmineUser = serde_json::from_str(
            r#"{"id":1,"login":"jdoe","custom_fields":[{"id":27,"value":"37.5"},{"id":28,"value":["a","b"]}]}"#,
        )
        .unwrap();
        assert_eq!(
            Some("37.5".to_owned()),
            user.custom_fields[0].string_value()
        );
        assert_eq!(None, user.custom_fields[1].string_value());
    }

    #[test]
    fn requests_carry_explicit_nulls() {
        let entry = entry(100, "x").to_domain(&HashMap::new()).unwrap();
        let body = serde_json::to_string(&TimeEntryRequestEnvelope::of(&TimeEntry {
            id: None,
            comments: None,
            ..entry
        }))
        .unwrap();
        assert_eq!(
            r#"{"time_entry":{"id":null,"spent_on":"2024-01-15","hours":7.5,"activity_id":1,"project_id":1,"issue_id":100,"comments":null}}"#,
            body
        );
    }
}
