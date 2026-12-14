use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;

use super::dto::*;
use crate::domain::calendar::YearMonth;
use crate::domain::{Activity, Issue, Project, TimeEntry, User};
use crate::http::{Method, Request, Transport, TransportError, UreqTransport};

const PAGE_SIZE: usize = 100;
const PROJECTS_TTL: Duration = Duration::from_secs(10 * 60);
const ISSUES_TTL: Duration = Duration::from_secs(5 * 60);
const WEEKLY_HOURS_FIELD_ID: i32 = 27;
const UNKNOWN_ISSUE: &str = "Unknown Issue";

/// A failed Redmine call. `status` is 0 when no HTTP answer came back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiError {
    pub status: u16,
    pub body: String,
    pub message: String,
    /// The answer came but could not be read: not a connection problem.
    pub malformed: bool,
}

impl ApiError {
    fn from_status(status: u16, body: String) -> ApiError {
        let message = match status {
            401 | 403 => {
                "Configuration error: Please check your Redmine URL and API key.".to_owned()
            }
            404 => "Not found error: The requested resource was not found.".to_owned(),
            422 => format!(
                "Validation error: The time entry could not be saved due to validation errors: {body}"
            ),
            429 => "Rate limit error: Too many requests. Please try again later.".to_owned(),
            500..=599 => {
                "Server error: The Redmine server encountered an error. Please try again later."
                    .to_owned()
            }
            _ => format!("Unknown error: An unexpected error occurred (Status code: {status})."),
        };
        ApiError {
            status,
            body,
            message,
            malformed: false,
        }
    }

    fn from_transport(error: TransportError, context: &str) -> ApiError {
        let message = match &error {
            TransportError::Connection(_) => {
                "Connection error: Unable to connect to Redmine server.".to_owned()
            }
            TransportError::Timeout(_) => {
                "Request timeout: Unable to connect to Redmine server.".to_owned()
            }
            TransportError::Other(detail) => format!("{context}: {detail}"),
        };
        ApiError {
            status: 0,
            body: error.to_string(),
            message,
            malformed: false,
        }
    }

    fn malformed(context: &str, detail: String) -> ApiError {
        ApiError {
            status: 0,
            message: format!("{context}: {detail}"),
            body: detail,
            malformed: true,
        }
    }

    /// Redmine refused the entry (HTTP 422): the user can fix it, so it is not a connection problem.
    pub fn is_validation(&self) -> bool {
        self.status == 422
    }

    /// No answer, or any HTTP error but a validation one.
    pub fn is_connection(&self) -> bool {
        !self.is_validation() && !self.malformed
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

pub type ApiResult<T> = Result<T, ApiError>;

#[derive(Clone)]
struct ClientState {
    uri: String,
    api_key: String,
    impersonate_as: Option<String>,
    transport: Arc<dyn Transport>,
    /// Changes with the server or the impersonated user, whose answers must not be cached for the next one.
    generation: u64,
}

struct Cached<T> {
    value: T,
    at: Instant,
}

impl<T> Cached<T> {
    fn new(value: T) -> Cached<T> {
        Cached {
            value,
            at: Instant::now(),
        }
    }

    fn fresh(&self, ttl: Duration) -> bool {
        self.at.elapsed() < ttl
    }
}

#[derive(Default)]
struct Caches {
    projects: Option<Cached<Vec<Project>>>,
    activities: HashMap<i32, Vec<Activity>>,
    issues: HashMap<i32, Cached<Vec<Issue>>>,
    open_projects: Option<Cached<HashSet<i32>>>,
    parents: HashMap<i32, i32>,
    issue_subjects: HashMap<i32, Issue>,
}

/// Counts writes so that a month read never returns what was there before a write still in flight.
#[derive(Default)]
struct WriteTracker {
    counts: Mutex<(u32, u64)>,
    idle: Condvar,
}

struct WriteGuard<'a>(&'a WriteTracker);

impl WriteTracker {
    fn begin(&self) -> WriteGuard<'_> {
        let mut counts = self.counts.lock().unwrap();
        counts.0 += 1;
        counts.1 += 1;
        WriteGuard(self)
    }

    /// Waits for every write in flight, then returns how many writes ever started.
    fn wait_idle(&self) -> u64 {
        let counts = self
            .idle
            .wait_while(self.counts.lock().unwrap(), |(pending, _)| *pending > 0)
            .unwrap();
        counts.1
    }

    fn started(&self) -> u64 {
        self.counts.lock().unwrap().1
    }
}

impl Drop for WriteGuard<'_> {
    fn drop(&mut self) {
        self.0.counts.lock().unwrap().0 -= 1;
        self.0.idle.notify_all();
    }
}

/// The Redmine REST client: blocking calls, meant for a background executor; cheap to share behind an `Arc`.
pub struct RedmineClient {
    state: RwLock<ClientState>,
    transport_override: Option<Arc<dyn Transport>>,
    account: Mutex<Option<RedmineUser>>,
    caches: Mutex<Caches>,
    projects_loading: Mutex<()>,
    writes: WriteTracker,
}

impl RedmineClient {
    pub fn new(uri: &str, api_key: &str) -> RedmineClient {
        Self::build(uri, api_key, None)
    }

    pub fn with_transport(
        uri: &str,
        api_key: &str,
        transport: Arc<dyn Transport>,
    ) -> RedmineClient {
        Self::build(uri, api_key, Some(transport))
    }

    fn build(
        uri: &str,
        api_key: &str,
        transport_override: Option<Arc<dyn Transport>>,
    ) -> RedmineClient {
        let transport = transport_override
            .clone()
            .unwrap_or_else(|| Arc::new(UreqTransport::new(true)));
        RedmineClient {
            state: RwLock::new(ClientState {
                uri: uri.to_owned(),
                api_key: api_key.to_owned(),
                impersonate_as: None,
                transport,
                generation: 0,
            }),
            transport_override,
            account: Mutex::new(None),
            caches: Mutex::new(Caches::default()),
            projects_loading: Mutex::new(()),
            writes: WriteTracker::default(),
        }
    }

    /// Points the client at new credentials; impersonation and every cache are dropped.
    pub fn update_configuration(&self, uri: &str, api_key: &str) {
        let transport = self
            .transport_override
            .clone()
            .unwrap_or_else(|| Arc::new(UreqTransport::new(true)));
        let mut state = self.state.write().unwrap();
        *state = ClientState {
            uri: uri.to_owned(),
            api_key: api_key.to_owned(),
            impersonate_as: None,
            transport,
            generation: state.generation + 1,
        };
        drop(state);
        *self.caches.lock().unwrap() = Caches::default();
        *self.account.lock().unwrap() = None;
    }

    /// Acts on behalf of `login` through `X-Redmine-Switch-User` (admin API keys only), or as oneself with `None`.
    pub fn set_impersonation(&self, login: Option<String>) {
        let mut state = self.state.write().unwrap();
        state.impersonate_as = login;
        state.generation += 1;
        drop(state);
        // Project and issue visibility differ per user. The account keeps describing the real user.
        *self.caches.lock().unwrap() = Caches::default();
    }

    fn generation(&self) -> u64 {
        self.state.read().unwrap().generation
    }

    /// Caches what was read under `generation`, unless the server or the impersonated user has changed since.
    fn fill_caches(&self, generation: u64, fill: impl FnOnce(&mut Caches)) {
        let mut caches = self.caches.lock().unwrap();
        if self.generation() == generation {
            fill(&mut caches);
        }
    }

    fn send(
        &self,
        method: Method,
        endpoint: &str,
        body: Option<String>,
        as_self: bool,
    ) -> ApiResult<String> {
        let state = self.state.read().unwrap().clone();
        let mut request = Request::new(method, format!("{}{endpoint}", state.uri))
            .header("X-Redmine-API-Key", state.api_key.clone())
            .header("Accept", "application/json");
        if let Some(login) = state.impersonate_as.filter(|_| !as_self) {
            request = request.header("X-Redmine-Switch-User", login);
        }
        request = match body {
            Some(body) => request.json_body(body),
            None => request.header("Content-Type", "application/json"),
        };
        let context = match method {
            Method::Get => "Error retrieving data from Redmine",
            Method::Post => "Error saving data to Redmine",
            Method::Put => "Error updating data in Redmine",
            Method::Delete => "Error deleting data from Redmine",
        };
        let response = state
            .transport
            .send(request)
            .map_err(|error| ApiError::from_transport(error, context))?;
        if !response.is_success() {
            return Err(ApiError::from_status(response.status, response.body));
        }
        Ok(response.body)
    }

    fn get<T: DeserializeOwned>(&self, endpoint: &str, as_self: bool) -> ApiResult<T> {
        let body = self.send(Method::Get, endpoint, None, as_self)?;
        serde_json::from_str(&body).map_err(|error| {
            ApiError::malformed("Error retrieving data from Redmine", error.to_string())
        })
    }

    /// Every page of a paginated endpoint: the first one gives the total, the others are read in parallel.
    fn all_pages<P: Send>(
        &self,
        page: impl Fn(usize, usize) -> ApiResult<P> + Sync,
        total_of: impl Fn(&P) -> usize,
    ) -> ApiResult<Vec<P>> {
        let first = page(PAGE_SIZE, 0)?;
        let offsets: Vec<usize> = (PAGE_SIZE..total_of(&first)).step_by(PAGE_SIZE).collect();
        let mut pages = vec![first];
        let rest: Vec<ApiResult<P>> = std::thread::scope(|scope| {
            let page = &page;
            let handles: Vec<_> = offsets
                .iter()
                .map(|&offset| scope.spawn(move || page(PAGE_SIZE, offset)))
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().expect("page fetch panicked"))
                .collect()
        });
        for result in rest {
            pages.push(result?);
        }
        Ok(pages)
    }

    fn account(&self) -> ApiResult<RedmineUser> {
        if let Some(account) = self.account.lock().unwrap().clone() {
            return Ok(account);
        }
        let generation = self.generation();
        let account = self.get::<AccountEnvelope>("/my/account.json", true)?.user;
        let mut cached = self.account.lock().unwrap();
        if self.generation() == generation {
            *cached = Some(account.clone());
        }
        Ok(account)
    }

    /// The real authenticated user, even while impersonating; `None` when Redmine cannot tell.
    pub fn current_user(&self) -> Option<User> {
        match self.account() {
            Ok(account) => Some(account.to_domain()),
            Err(error) => {
                log::warn!("Failed to load current user from Redmine: {error}");
                None
            }
        }
    }

    /// The theoretical weekly hours of the account (custom field 27), when set.
    pub fn weekly_hours(&self) -> Option<f32> {
        let account = self.account().ok()?;
        let field = account
            .custom_fields
            .iter()
            .find(|field| field.id == WEEKLY_HOURS_FIELD_ID)?;
        field
            .string_value()?
            .parse::<f32>()
            .ok()
            .filter(|hours| *hours > 0.0)
    }

    /// Every active user, sorted by display name. Needs an administrator's API key.
    pub fn list_users(&self) -> ApiResult<Vec<User>> {
        let pages = self.all_pages(
            |limit, offset| {
                self.get::<UsersPage>(&format!("/users.json?limit={limit}&offset={offset}"), true)
            },
            |page| page.total_count,
        )?;
        let mut users: Vec<User> = pages
            .into_iter()
            .flat_map(|page| page.users)
            .map(|user| user.to_domain())
            .collect();
        users.sort_by_key(|user| user.display_name().to_lowercase());
        Ok(users)
    }

    pub fn time_entries_for_month(&self, month: YearMonth) -> ApiResult<Vec<TimeEntry>> {
        loop {
            let writes_before = self.writes.wait_idle();
            let entries = self.fetch_time_entries(month)?;
            if self.writes.started() == writes_before {
                return Ok(entries);
            }
        }
    }

    fn fetch_time_entries(&self, month: YearMonth) -> ApiResult<Vec<TimeEntry>> {
        let (from, to) = (month.first_day(), month.last_day());
        let pages = self.all_pages(
            |limit, offset| {
                self.get::<TimeEntriesPage>(
                    &format!("/time_entries.json?from={from}&to={to}&user_id=me&limit={limit}&offset={offset}"),
                    false,
                )
            },
            |page| page.total_count,
        )?;
        let entries: Vec<RedmineTimeEntry> = pages
            .into_iter()
            .flat_map(|page| page.time_entries)
            .collect();
        self.projects_with_activities()?;

        let mut missing: Vec<i32> = entries
            .iter()
            .map(|entry| entry.issue.id)
            .filter(|id| *id > 0)
            .collect();
        missing.sort_unstable();
        missing.dedup();
        let generation = self.generation();
        missing.retain(|id| !self.caches.lock().unwrap().issue_subjects.contains_key(id));
        let mut resolved = self.caches.lock().unwrap().issue_subjects.clone();
        if !missing.is_empty() {
            let unknown = |id: i32| Issue {
                id,
                subject: UNKNOWN_ISSUE.to_owned(),
            };
            // Placeholders are cached only when the fetch worked: the cache has no expiry.
            if let Ok(fetched) = self.issues_by_ids(&missing) {
                self.fill_caches(generation, |caches| {
                    for &id in &missing {
                        caches
                            .issue_subjects
                            .insert(id, fetched.get(&id).cloned().unwrap_or_else(|| unknown(id)));
                    }
                });
            }
            let caches = self.caches.lock().unwrap();
            for &id in &missing {
                resolved.insert(
                    id,
                    caches
                        .issue_subjects
                        .get(&id)
                        .cloned()
                        .unwrap_or_else(|| unknown(id)),
                );
            }
        }
        Ok(entries
            .iter()
            .filter_map(|entry| {
                let domain = entry.to_domain(&resolved);
                if domain.is_none() {
                    log::warn!("Skipping malformed time entry {:?}", entry.id);
                }
                domain
            })
            .collect())
    }

    fn issues_by_ids(&self, ids: &[i32]) -> ApiResult<HashMap<i32, Issue>> {
        let batches: Vec<ApiResult<IssuesPage>> = std::thread::scope(|scope| {
            let handles: Vec<_> = ids
                .chunks(PAGE_SIZE)
                .map(|batch| {
                    let list = batch
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(",");
                    // status_id=* returns closed issues too.
                    let endpoint =
                        format!("/issues.json?issue_id={list}&status_id=*&limit={PAGE_SIZE}");
                    scope.spawn(move || self.get::<IssuesPage>(&endpoint, false))
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().expect("issue fetch panicked"))
                .collect()
        });
        let mut issues = HashMap::new();
        for batch in batches {
            for issue in batch?.issues {
                if issue.id > 0 && !issue.subject.is_empty() {
                    issues.insert(
                        issue.id,
                        Issue {
                            id: issue.id,
                            subject: issue.subject,
                        },
                    );
                }
            }
        }
        Ok(issues)
    }

    /// Creates `entry` and returns it as Redmine answered, which still shows the hours sent even when the
    /// server capped the day.
    pub fn create_time_entry(&self, entry: &TimeEntry) -> ApiResult<TimeEntry> {
        let _write = self.writes.begin();
        let generation = self.generation();
        let body = serde_json::to_string(&TimeEntryRequestEnvelope::of(entry))
            .expect("serializable entry");
        let answer = self.send(Method::Post, "/time_entries.json", Some(body), false)?;
        let created: TimeEntryEnvelope = serde_json::from_str(&answer)
            .map_err(|error| ApiError::malformed("Error creating time entry", error.to_string()))?;
        let created = created.time_entry;
        let issue_id = created.issue.id;
        let mut resolved = self.caches.lock().unwrap().issue_subjects.clone();
        if issue_id > 0 && !resolved.contains_key(&issue_id) {
            match self.get::<IssueEnvelope>(&format!("/issues/{issue_id}.json"), false) {
                Ok(envelope) => {
                    let issue = Issue {
                        id: envelope.issue.id,
                        subject: envelope.issue.subject,
                    };
                    self.fill_caches(generation, |caches| {
                        caches.issue_subjects.insert(issue.id, issue.clone());
                    });
                    resolved.insert(issue.id, issue);
                }
                Err(_) => {
                    resolved.insert(
                        issue_id,
                        Issue {
                            id: issue_id,
                            subject: UNKNOWN_ISSUE.to_owned(),
                        },
                    );
                }
            }
        }
        created
            .to_domain(&resolved)
            .ok_or_else(|| ApiError::malformed("Error creating time entry", answer))
    }

    /// Redmine answers an update with an empty body: the entry sent is returned as it was accepted.
    pub fn update_time_entry(&self, entry: &TimeEntry) -> ApiResult<TimeEntry> {
        let id = entry
            .id
            .expect("Time entry ID cannot be null for update operation");
        let _write = self.writes.begin();
        let body = serde_json::to_string(&TimeEntryRequestEnvelope::of(entry))
            .expect("serializable entry");
        self.send(
            Method::Put,
            &format!("/time_entries/{id}.json"),
            Some(body),
            false,
        )?;
        if entry.issue.id > 0 {
            self.caches
                .lock()
                .unwrap()
                .issue_subjects
                .entry(entry.issue.id)
                .or_insert_with(|| entry.issue.clone());
        }
        Ok(entry.clone())
    }

    pub fn delete_time_entry(&self, id: i32) -> ApiResult<()> {
        let _write = self.writes.begin();
        self.send(
            Method::Delete,
            &format!("/time_entries/{id}.json"),
            None,
            false,
        )
        .map(drop)
    }

    pub fn activities_for_project(&self, project_id: i32) -> ApiResult<Vec<Activity>> {
        if let Some(activities) = self.caches.lock().unwrap().activities.get(&project_id) {
            return Ok(activities.clone());
        }
        self.projects_with_activities()?;
        Ok(self
            .caches
            .lock()
            .unwrap()
            .activities
            .get(&project_id)
            .cloned()
            .unwrap_or_default())
    }

    /// Every visible project, read with its activities in one paginated call and cached for ten minutes.
    pub fn projects_with_activities(&self) -> ApiResult<Vec<Project>> {
        let cached = |caches: &Caches| {
            caches
                .projects
                .as_ref()
                .filter(|cached| cached.fresh(PROJECTS_TTL))
                .map(|cached| cached.value.clone())
        };
        if let Some(projects) = cached(&self.caches.lock().unwrap()) {
            return Ok(projects);
        }
        let _loading = self.projects_loading.lock().unwrap();
        if let Some(projects) = cached(&self.caches.lock().unwrap()) {
            return Ok(projects);
        }
        let generation = self.generation();
        let pages = self.all_pages(
            |limit, offset| {
                self.get::<ProjectsPage>(
                    &format!(
                        "/projects.json?include=time_entry_activities&limit={limit}&offset={offset}"
                    ),
                    false,
                )
            },
            |page| page.total_count,
        )?;
        let mut projects = Vec::new();
        let mut activities = HashMap::new();
        let mut parents = HashMap::new();
        for project in pages.into_iter().flat_map(|page| page.projects) {
            if project.id <= 0 || project.name.is_empty() {
                continue;
            }
            if let Some(parent) = &project.parent {
                parents.insert(project.id, parent.id);
            }
            let project_activities: Vec<Activity> = project
                .time_entry_activities
                .iter()
                .filter(|activity| activity.id > 0 && !activity.name.is_empty())
                .map(|activity| Activity {
                    id: activity.id,
                    name: activity.name.clone(),
                })
                .collect();
            if !project.time_entry_activities.is_empty() {
                activities.insert(project.id, project_activities);
            }
            projects.push(Project {
                id: project.id,
                name: project.name,
            });
        }
        self.fill_caches(generation, |caches| {
            caches.projects = Some(Cached::new(projects.clone()));
            caches.activities = activities;
            caches.parents = parents;
        });
        Ok(projects)
    }

    /// Projects holding an open issue, themselves or through a subproject. All stay listed when the issues cannot be read.
    pub fn projects_with_open_issues(&self) -> ApiResult<Vec<Project>> {
        let projects = self.projects_with_activities()?;
        let Some(open) = self.projects_holding_open_issues(&projects) else {
            return Ok(projects);
        };
        Ok(projects
            .into_iter()
            .filter(|project| open.contains(&project.id))
            .collect())
    }

    /// One paginated read of every open issue, which also fills the issue lists of the projects without subprojects:
    /// a parent's list holds its subprojects' issues too, so it is still read on its own.
    fn projects_holding_open_issues(&self, projects: &[Project]) -> Option<HashSet<i32>> {
        let cached = self
            .caches
            .lock()
            .unwrap()
            .open_projects
            .as_ref()
            .filter(|cached| cached.fresh(ISSUES_TTL))
            .map(|cached| cached.value.clone());
        if cached.is_some() {
            return cached;
        }
        let generation = self.generation();
        let pages = self
            .all_pages(
                |limit, offset| {
                    self.get::<ProjectIssuesPage>(
                        &format!(
                            "/issues.json?status_id=open&limit={limit}&offset={offset}&sort=updated_on:desc"
                        ),
                        false,
                    )
                },
                |page| page.total_count,
            )
            .ok()?;
        let parents = self.caches.lock().unwrap().parents.clone();
        let mut leaf_issues: HashMap<i32, Vec<Issue>> = projects
            .iter()
            .filter(|project| !parents.values().any(|parent| *parent == project.id))
            .map(|project| (project.id, Vec::new()))
            .collect();
        let mut open = HashSet::new();
        for issue in pages.into_iter().flat_map(|page| page.issues) {
            let mut project = Some(issue.project.id);
            while let Some(id) = project.filter(|id| open.insert(*id)) {
                project = parents.get(&id).copied();
            }
            if issue.id <= 0 || issue.subject.is_empty() {
                continue;
            }
            if let Some(issues) = leaf_issues.get_mut(&issue.project.id) {
                issues.push(Issue {
                    id: issue.id,
                    subject: issue.subject,
                });
            }
        }
        self.fill_caches(generation, |caches| {
            caches.open_projects = Some(Cached::new(open.clone()));
            for (project_id, issues) in leaf_issues {
                caches.issues.insert(project_id, Cached::new(issues));
            }
        });
        Some(open)
    }

    /// What an entry of `project_id` can be logged on: its activities, then its open issues.
    pub fn project_lists(&self, project_id: i32) -> ApiResult<(Vec<Activity>, Vec<Issue>)> {
        let activities = self.activities_for_project(project_id)?;
        Ok((activities, self.issues(project_id)))
    }

    /// The open issues of a project, most recently updated first; empty, and not cached, when the read fails.
    pub fn issues(&self, project_id: i32) -> Vec<Issue> {
        if let Some(cached) = self
            .caches
            .lock()
            .unwrap()
            .issues
            .get(&project_id)
            .filter(|cached| cached.fresh(ISSUES_TTL))
        {
            return cached.value.clone();
        }
        let generation = self.generation();
        let pages = self.all_pages(
            |limit, offset| self.open_issues_page(project_id, limit, offset),
            |page| page.total_count,
        );
        let Ok(pages) = pages else { return Vec::new() };
        let issues: Vec<Issue> = pages
            .into_iter()
            .flat_map(|page| page.issues)
            .filter(|issue| issue.id > 0 && !issue.subject.is_empty())
            .map(|issue| Issue {
                id: issue.id,
                subject: issue.subject,
            })
            .collect();
        self.fill_caches(generation, |caches| {
            caches
                .issues
                .insert(project_id, Cached::new(issues.clone()));
        });
        issues
    }

    fn open_issues_page(
        &self,
        project_id: i32,
        limit: usize,
        offset: usize,
    ) -> ApiResult<IssuesPage> {
        self.get(
            &format!(
                "/issues.json?project_id={project_id}&status_id=open&limit={limit}&offset={offset}&sort=updated_on:desc"
            ),
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    use super::*;
    use crate::domain::Hours;
    use crate::http::fake::{FakeTransport, ok, status};

    fn client(transport: Arc<FakeTransport>) -> RedmineClient {
        RedmineClient::with_transport("http://localhost", "test-key", transport)
    }

    fn entry_json(id: i32, day: i32) -> String {
        format!(
            r#"{{"id":{id},"spent_on":"2024-01-{day:02}","hours":7.5,"activity":{{"id":1,"name":"Dev"}},"project":{{"id":1,"name":"Proj"}},"issue":{{"id":100}},"comments":"c{id}"}}"#
        )
    }

    fn page(ids: std::ops::RangeInclusive<i32>, total: usize) -> String {
        let entries: Vec<String> = ids.map(|id| entry_json(id, id % 28 + 1)).collect();
        format!(
            r#"{{"time_entries":[{}],"total_count":{total}}}"#,
            entries.join(",")
        )
    }

    const PROJECTS: &str = r#"{"projects":[{"id":1,"name":"Proj","time_entry_activities":[{"id":1,"name":"Dev"}]}],"total_count":1}"#;

    #[test]
    fn weekly_hours_are_read_once_and_cached() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let transport = Arc::new(FakeTransport::new(move |request| {
            assert!(request.path().ends_with("/my/account.json"));
            counted.fetch_add(1, Ordering::SeqCst);
            ok(
                r#"{"user":{"id":1,"login":"jdoe","custom_fields":[{"id":27,"name":"Hours","value":"37.5"}]}}"#,
            )
        }));
        let api = client(transport);
        assert_eq!(Some(37.5), api.weekly_hours());
        assert_eq!(Some(37.5), api.weekly_hours());
        assert_eq!(1, calls.load(Ordering::SeqCst));
    }

    #[test]
    fn a_multi_valued_custom_field_still_resolves_the_current_user() {
        let transport = Arc::new(FakeTransport::new(|_| {
            ok(
                r#"{"user":{"id":1,"login":"jdoe","firstname":"John","lastname":"Doe","admin":false,
                "custom_fields":[{"id":12,"name":"Teams","multiple":true,"value":["a","b"]},{"id":27,"value":"37.5"}]}}"#,
            )
        }));
        let api = client(transport);
        assert_eq!("jdoe", api.current_user().unwrap().login);
        assert_eq!(Some(37.5), api.weekly_hours());
    }

    #[test]
    fn time_entries_are_paginated_and_mapped() {
        let transport = Arc::new(FakeTransport::new(|request| match request.path() {
            "/time_entries.json" if request.query("offset").as_deref() == Some("0") => {
                ok(page(1..=100, 150))
            }
            "/time_entries.json" if request.query("offset").as_deref() == Some("100") => {
                ok(page(101..=150, 150))
            }
            "/projects.json" => ok(PROJECTS),
            "/issues.json" => {
                let ids = request.query("issue_id").unwrap();
                let issues: Vec<String> = ids
                    .split(',')
                    .map(|id| format!(r#"{{"id":{id},"subject":"Issue {id}"}}"#))
                    .collect();
                ok(format!(
                    r#"{{"issues":[{}],"total_count":{}}}"#,
                    issues.join(","),
                    issues.len()
                ))
            }
            other => panic!("unexpected {other}"),
        }));
        let entries = client(transport.clone())
            .time_entries_for_month(YearMonth::new(2024, 1))
            .unwrap();
        assert_eq!(150, entries.len());
        let sample = &entries[0];
        assert_eq!(Hours::of(7.5), sample.hours);
        assert_eq!(
            ("Dev", "Proj"),
            (sample.activity.name.as_str(), sample.project.name.as_str())
        );
        assert_eq!(
            Issue {
                id: 100,
                subject: "Issue 100".into()
            },
            sample.issue
        );
        let first = &transport.recorded()[0];
        assert_eq!(Some("2024-01-01".to_owned()), first.query("from"));
        assert_eq!(Some("2024-01-31".to_owned()), first.query("to"));
        assert_eq!(Some("me".to_owned()), first.query("user_id"));
    }

    #[test]
    fn creating_an_entry_sends_the_api_key_and_returns_the_created_entry() {
        let transport = Arc::new(FakeTransport::new(|request| {
            match (request.method, request.path()) {
                (Method::Post, "/time_entries.json") => {
                    let body: serde_json::Value =
                        serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
                    assert_eq!(7.5, body["time_entry"]["hours"]);
                    assert_eq!(100, body["time_entry"]["issue_id"]);
                    status(201, format!(r#"{{"time_entry":{}}}"#, entry_json(10, 15)))
                }
                (Method::Get, "/issues/100.json") => {
                    ok(r#"{"issue":{"id":100,"subject":"Issue 100"}}"#)
                }
                other => panic!("unexpected {other:?}"),
            }
        }));
        let api = client(transport.clone());
        let entry = TimeEntry {
            id: None,
            date: jiff::civil::date(2024, 1, 15),
            hours: Hours::of(7.5),
            activity: Activity {
                id: 1,
                name: "Dev".into(),
            },
            project: Project {
                id: 1,
                name: "Proj".into(),
            },
            issue: Issue {
                id: 100,
                subject: "Issue 100".into(),
            },
            comments: Some("c".into()),
        };
        let created = api.create_time_entry(&entry).unwrap();
        assert_eq!(Some(10), created.id);
        assert_eq!("Issue 100", created.issue.subject);
        assert!(
            transport
                .recorded()
                .iter()
                .all(|request| request.header_value("X-Redmine-API-Key") == Some("test-key"))
        );
    }

    #[test]
    fn a_422_is_a_validation_error() {
        let transport = Arc::new(FakeTransport::new(|_| {
            status(422, r#"{"errors":["Hours is invalid"]}"#)
        }));
        let entry = TimeEntry {
            id: Some(5),
            date: jiff::civil::date(2024, 1, 15),
            hours: Hours::of(1.0),
            activity: Activity {
                id: 1,
                name: "Dev".into(),
            },
            project: Project {
                id: 1,
                name: "Proj".into(),
            },
            issue: Issue {
                id: 100,
                subject: "x".into(),
            },
            comments: Some("c".into()),
        };
        let error = client(transport).update_time_entry(&entry).unwrap_err();
        assert_eq!(422, error.status);
        assert!(error.is_validation());
        assert!(error.message.contains("Validation error"));
    }

    #[test]
    fn connection_failures_are_not_validation_errors() {
        let transport = Arc::new(FakeTransport::new(|_| {
            Err(TransportError::Connection("refused".into()))
        }));
        let error = client(transport).delete_time_entry(1).unwrap_err();
        assert_eq!(0, error.status);
        assert!(!error.is_validation());
        assert_eq!(
            "Connection error: Unable to connect to Redmine server.",
            error.message
        );
    }

    #[test]
    fn impersonation_applies_to_writes_and_ordinary_reads_but_not_to_the_account() {
        let transport = Arc::new(FakeTransport::new(|request| match request.path() {
            "/my/account.json" => ok(r#"{"user":{"id":1,"login":"admin","admin":true}}"#),
            "/time_entries/1.json" => status(204, ""),
            "/time_entries.json" => ok(r#"{"time_entries":[],"total_count":0}"#),
            "/projects.json" => ok(PROJECTS),
            other => panic!("unexpected {other}"),
        }));
        let api = client(transport.clone());
        api.set_impersonation(Some("jdoe".into()));
        assert!(api.current_user().unwrap().admin);
        api.delete_time_entry(1).unwrap();
        api.time_entries_for_month(YearMonth::new(2024, 1)).unwrap();
        for request in transport.recorded() {
            let expected = if request.path() == "/my/account.json" {
                None
            } else {
                Some("jdoe")
            };
            assert_eq!(
                expected,
                request.header_value("X-Redmine-Switch-User"),
                "{}",
                request.url
            );
        }
    }

    #[test]
    fn users_are_paginated_sorted_and_read_as_oneself() {
        let transport = Arc::new(FakeTransport::new(|request| {
            let offset: usize = request.query("offset").unwrap().parse().unwrap();
            let users: Vec<String> = (offset..(offset + 100).min(130))
                .map(|i| {
                    format!(
                        r#"{{"id":{i},"login":"u{i}","firstname":"N{:03}","lastname":"L"}}"#,
                        130 - i
                    )
                })
                .collect();
            ok(format!(
                r#"{{"users":[{}],"total_count":130}}"#,
                users.join(",")
            ))
        }));
        let api = client(transport.clone());
        api.set_impersonation(Some("jdoe".into()));
        let users = api.list_users().unwrap();
        assert_eq!(130, users.len());
        assert_eq!("N001 L", users[0].display_name());
        assert!(
            transport
                .recorded()
                .iter()
                .all(|request| request.header_value("X-Redmine-Switch-User").is_none())
        );
    }

    #[test]
    fn reading_time_entries_waits_for_a_write_still_in_flight() {
        let (delete_started, started) = mpsc::channel::<()>();
        let (release_delete, release) = mpsc::channel::<()>();
        let release = Mutex::new(release);
        let delete_started = Mutex::new(delete_started);
        let served = Arc::new(Mutex::new(Vec::new()));
        let log = served.clone();
        let transport = Arc::new(FakeTransport::new(move |request| {
            match (request.method, request.path()) {
                (Method::Delete, _) => {
                    delete_started.lock().unwrap().send(()).unwrap();
                    release.lock().unwrap().recv().unwrap();
                    log.lock().unwrap().push("delete");
                    status(204, "")
                }
                (_, "/time_entries.json") => {
                    log.lock().unwrap().push("read");
                    ok(r#"{"time_entries":[],"total_count":0}"#)
                }
                (_, "/projects.json") => ok(r#"{"projects":[]}"#),
                other => panic!("unexpected {other:?}"),
            }
        }));
        let api = Arc::new(client(transport));
        let deleting = {
            let api = api.clone();
            std::thread::spawn(move || api.delete_time_entry(1))
        };
        started.recv().unwrap();
        let reading = {
            let api = api.clone();
            std::thread::spawn(move || api.time_entries_for_month(YearMonth::new(2024, 1)))
        };
        std::thread::sleep(Duration::from_millis(300));
        assert!(served.lock().unwrap().is_empty());
        release_delete.send(()).unwrap();
        reading.join().unwrap().unwrap();
        deleting.join().unwrap().unwrap();
        assert_eq!(vec!["delete", "read"], *served.lock().unwrap());
    }

    #[test]
    fn a_read_already_in_flight_when_a_write_lands_is_done_again() {
        let (read_started, started) = mpsc::channel::<()>();
        let (release_read, release) = mpsc::channel::<()>();
        let release = Mutex::new(release);
        let read_started = Mutex::new(Some(read_started));
        let served = Arc::new(Mutex::new(Vec::new()));
        let log = served.clone();
        let transport = Arc::new(FakeTransport::new(move |request| {
            match (request.method, request.path()) {
                (Method::Delete, _) => {
                    log.lock().unwrap().push("delete");
                    status(204, "")
                }
                (_, "/time_entries.json") => {
                    if let Some(first) = read_started.lock().unwrap().take() {
                        first.send(()).unwrap();
                        release.lock().unwrap().recv().unwrap();
                    }
                    log.lock().unwrap().push("read");
                    ok(r#"{"time_entries":[],"total_count":0}"#)
                }
                (_, "/projects.json") => ok(r#"{"projects":[]}"#),
                other => panic!("unexpected {other:?}"),
            }
        }));
        let api = Arc::new(client(transport));
        let reading = {
            let api = api.clone();
            std::thread::spawn(move || api.time_entries_for_month(YearMonth::new(2024, 1)))
        };
        started.recv().unwrap();
        api.delete_time_entry(1).unwrap();
        release_read.send(()).unwrap();
        reading.join().unwrap().unwrap();
        assert_eq!(vec!["delete", "read", "read"], *served.lock().unwrap());
    }

    #[test]
    fn projects_read_before_switching_user_are_not_kept_for_the_new_one() {
        let (read_started, started) = mpsc::channel::<()>();
        let (release_read, release) = mpsc::channel::<()>();
        let release = Mutex::new(release);
        let read_started = Mutex::new(Some(read_started));
        let transport = Arc::new(FakeTransport::new(move |request| {
            assert_eq!("/projects.json", request.path());
            if let Some(first) = read_started.lock().unwrap().take() {
                first.send(()).unwrap();
                release.lock().unwrap().recv().unwrap();
            }
            match request.header_value("X-Redmine-Switch-User") {
                Some(_) => ok(r#"{"projects":[{"id":2,"name":"Theirs"}],"total_count":1}"#),
                None => ok(r#"{"projects":[{"id":1,"name":"Mine"}],"total_count":1}"#),
            }
        }));
        let api = Arc::new(client(transport));
        let reading = {
            let api = api.clone();
            std::thread::spawn(move || api.projects_with_activities())
        };
        started.recv().unwrap();
        api.set_impersonation(Some("jdoe".into()));
        release_read.send(()).unwrap();
        reading.join().unwrap().unwrap();

        let projects = api.projects_with_activities().unwrap();
        assert_eq!(vec![2], projects.iter().map(|p| p.id).collect::<Vec<_>>());
    }

    #[test]
    fn projects_without_open_issues_are_left_out_but_parents_of_open_ones_stay() {
        let transport = Arc::new(FakeTransport::new(|request| match request.path() {
            "/projects.json" => ok(r#"{"projects":[
                {"id":1,"name":"Parent"},
                {"id":2,"name":"Child","parent":{"id":1,"name":"Parent"}},
                {"id":3,"name":"Empty"},
                {"id":4,"name":"Leaf"}
            ],"total_count":4}"#),
            "/issues.json" if request.query("project_id").is_none() => ok(r#"{"issues":[
                {"id":9,"subject":"Child issue","project":{"id":2,"name":"Child"}},
                {"id":10,"subject":"Leaf issue","project":{"id":4,"name":"Leaf"}}
            ],"total_count":2}"#),
            other => panic!("unexpected {other}"),
        }));
        let api = client(transport);

        let names: Vec<String> = api
            .projects_with_open_issues()
            .unwrap()
            .into_iter()
            .map(|project| project.name)
            .collect();

        assert_eq!(vec!["Parent", "Child", "Leaf"], names);
        let leaf: Vec<i32> = api.issues(4).into_iter().map(|issue| issue.id).collect();
        assert_eq!(vec![10], leaf);
        assert!(api.issues(3).is_empty());
    }

    #[test]
    fn every_project_stays_listed_when_the_open_issues_cannot_be_read() {
        let transport = Arc::new(FakeTransport::new(|request| match request.path() {
            "/projects.json" => {
                ok(r#"{"projects":[{"id":1,"name":"A"},{"id":2,"name":"B"}],"total_count":2}"#)
            }
            "/issues.json" => status(500, ""),
            other => panic!("unexpected {other}"),
        }));

        let projects = client(transport).projects_with_open_issues().unwrap();

        assert_eq!(2, projects.len());
    }
}
