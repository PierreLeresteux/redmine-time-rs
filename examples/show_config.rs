//! Prints the configuration as the port reads it from the Kotlin app's preferences, API key masked.

use redmine_time::config::{ConfigStore, prefs};

fn main() {
    let store = ConfigStore::system();
    let mut config = store.load();
    config.api_key = format!("<{} chars>", config.api_key.len());
    println!("{config:#?}");
    let targets = store
        .preferences()
        .get("lucca.absenceTargets")
        .map(|json| json.len());
    println!("lucca.absenceTargets: {targets:?} chars");
    let update = prefs::java_user_node("com/ps/redmine/update");
    println!(
        "update/last_update_check: {:?}",
        update.get("last_update_check")
    );
}
