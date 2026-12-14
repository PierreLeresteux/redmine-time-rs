//! Read-only check against the configured Redmine: who am I, and how many entries this month. Writes nothing.

use redmine_time::config::ConfigStore;
use redmine_time::domain::calendar::YearMonth;
use redmine_time::redmine::RedmineClient;

fn main() {
    let config = ConfigStore::system().load();
    let client = RedmineClient::new(&config.redmine_uri, &config.api_key);
    let user = client.current_user();
    println!(
        "current user resolved: {}, admin: {:?}",
        user.is_some(),
        user.as_ref().map(|u| u.admin)
    );
    let month = YearMonth::current();
    match client.time_entries_for_month(month) {
        Ok(entries) => {
            let total: redmine_time::domain::Hours = entries.iter().map(|e| e.hours).sum();
            println!("{month}: {} entries, {total} h", entries.len());
        }
        Err(error) => println!("{month}: error {} ({})", error.status, error.message),
    }
    match client.projects_with_open_issues() {
        Ok(projects) => println!("projects with open issues: {}", projects.len()),
        Err(error) => println!("projects: error {}", error.message),
    }
}
