//! Persists, per Lucca leave type name, the Redmine target its absences are logged against, in the same preference the
//! Kotlin app uses.

use anyhow::{Result, bail};

use super::import::AbsenceTargets;
use crate::config::prefs::{MAX_VALUE_LENGTH, PreferenceStore};

const KEY: &str = "lucca.absenceTargets";

/// An unreadable value is treated as no mapping yet.
pub fn load_targets(store: &dyn PreferenceStore) -> AbsenceTargets {
    store
        .get(KEY)
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}

pub fn save_targets(store: &dyn PreferenceStore, targets: &AbsenceTargets) -> Result<()> {
    let json = serde_json::to_string(targets)?;
    if json.encode_utf16().count() > MAX_VALUE_LENGTH {
        bail!(
            "absence targets too large to persist ({} characters)",
            json.len()
        );
    }
    store.put_all(&[(KEY, json)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::prefs::MemoryStore;
    use crate::lucca::import::AbsenceTarget;

    fn target(issue_id: i32) -> AbsenceTarget {
        AbsenceTarget {
            project_id: 1,
            project_name: "Interne".into(),
            issue_id,
            issue_subject: "Congés".into(),
            activity_id: 9,
            activity_name: "Absence".into(),
        }
    }

    #[test]
    fn targets_round_trip() {
        let store = MemoryStore::default();
        let targets = AbsenceTargets::from([("CP".to_owned(), target(100))]);

        save_targets(&store, &targets).unwrap();

        assert_eq!(targets, load_targets(&store));
    }

    #[test]
    fn an_unreadable_value_is_no_mapping() {
        let store = MemoryStore::with(&[(KEY, "not json")]);

        assert!(load_targets(&store).is_empty());
    }

    #[test]
    fn targets_beyond_the_java_value_length_are_refused() {
        let store = MemoryStore::default();
        let targets: AbsenceTargets = (0..200).map(|i| (format!("Type {i}"), target(i))).collect();

        assert!(save_targets(&store, &targets).is_err());
        assert!(load_targets(&store).is_empty());
    }
}
