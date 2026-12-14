//! One change applied to several time entries at once.

use super::{Activity, Hours, Issue, Project, TimeEntry};

/// What a bulk edit replaces; a field left `None` keeps each entry's own value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BulkChange {
    pub project: Option<Project>,
    pub issue: Option<Issue>,
    pub activity: Option<Activity>,
    pub hours: Option<Hours>,
    pub comments: Option<String>,
}

impl BulkChange {
    pub fn apply(&self, entry: &TimeEntry) -> TimeEntry {
        TimeEntry {
            project: self
                .project
                .clone()
                .unwrap_or_else(|| entry.project.clone()),
            issue: self.issue.clone().unwrap_or_else(|| entry.issue.clone()),
            activity: self
                .activity
                .clone()
                .unwrap_or_else(|| entry.activity.clone()),
            hours: self.hours.unwrap_or(entry.hours),
            comments: self.comments.clone().or_else(|| entry.comments.clone()),
            ..entry.clone()
        }
    }
}

/// The project of every entry, whose issues and activities a bulk edit can offer; `None` for a mixed selection.
pub fn shared_project(entries: &[TimeEntry]) -> Option<&Project> {
    let (first, rest) = entries.split_first()?;
    rest.iter()
        .all(|entry| entry.project.id == first.project.id)
        .then_some(&first.project)
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    fn entry(project_id: i32) -> TimeEntry {
        TimeEntry {
            id: Some(1),
            date: date(2026, 12, 7),
            hours: Hours::of(2.0),
            activity: Activity {
                id: 8,
                name: "Développement".into(),
            },
            project: Project {
                id: project_id,
                name: format!("Projet {project_id}"),
            },
            issue: Issue {
                id: 101,
                subject: "Écran".into(),
            },
            comments: Some("Avant".into()),
        }
    }

    #[test]
    fn a_change_replaces_only_the_fields_it_names() {
        let change = BulkChange {
            hours: Some(Hours::of(3.5)),
            comments: Some("Après".into()),
            ..BulkChange::default()
        };
        let changed = change.apply(&entry(1));
        assert_eq!(Hours::of(3.5), changed.hours);
        assert_eq!(Some("Après".to_owned()), changed.comments);
        assert_eq!(entry(1).issue, changed.issue);
        assert_eq!(entry(1).date, changed.date);
        assert_eq!(entry(1).id, changed.id);
    }

    #[test]
    fn only_a_selection_on_one_project_shares_it() {
        assert_eq!(Some(1), shared_project(&[entry(1), entry(1)]).map(|p| p.id));
        assert_eq!(None, shared_project(&[entry(1), entry(2)]));
        assert_eq!(None, shared_project(&[]));
    }
}
