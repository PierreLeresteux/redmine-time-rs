use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use jiff::civil::Date;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::model::{LuccaCookie, LuccaLeave, LuccaPerson, PUBLIC_HOLIDAY_ACCOUNT};
use crate::domain::calendar::is_weekend;
use crate::http::{Method, Request, Transport, TransportError, UreqTransport, query_string};

pub const LUCCA_BASE_URL: &str = "https://packsolutions.ilucca.net";

const PLANNING_PAGE_SIZE: usize = 500;
const DIRECTORY_PAGE_SIZE: usize = 1000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LuccaError {
    /// Lucca answered with a redirect to its login page, or refused the cookies.
    SessionExpired,
    Api {
        status: u16,
        body: String,
    },
    Transport(TransportError),
    Malformed(String),
}

impl fmt::Display for LuccaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LuccaError::SessionExpired => write!(f, "Lucca session expired"),
            LuccaError::Api { status, body } => {
                write!(
                    f,
                    "Lucca API error: {status} - {}",
                    body.chars().take(200).collect::<String>()
                )
            }
            LuccaError::Transport(error) => write!(f, "{error}"),
            LuccaError::Malformed(details) => write!(f, "Unexpected Lucca answer: {details}"),
        }
    }
}

pub type LuccaResult<T> = Result<T, LuccaError>;

#[derive(Deserialize)]
struct DataResponse<T> {
    data: T,
}

#[derive(Deserialize)]
struct Items<T> {
    items: Vec<T>,
}

#[derive(Deserialize)]
struct UserDto {
    id: i32,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct HalfDayDto {
    #[serde(default)]
    is_off: bool,
}

#[derive(Deserialize)]
struct UserDateDto {
    date: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    am: HalfDayDto,
    #[serde(default)]
    pm: HalfDayDto,
}

#[derive(Deserialize)]
struct PlanningUsersDto {
    items: Vec<PersonDto>,
    #[serde(default)]
    count: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersonDto {
    id: i32,
    #[serde(default)]
    first_name: String,
    #[serde(default)]
    last_name: String,
}

impl PersonDto {
    fn into_person(self) -> LuccaPerson {
        LuccaPerson {
            id: self.id,
            first_name: self.first_name,
            last_name: self.last_name,
        }
    }
}

#[derive(Deserialize)]
struct NamedDto {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeavePeriodDto {
    #[serde(default)]
    is_confirmed: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeaveDto {
    date: String,
    #[serde(rename = "isAM")]
    is_am: bool,
    #[serde(default = "yes")]
    is_active: bool,
    #[serde(default = "yes")]
    is_real_leave: bool,
    #[serde(default)]
    leave_account: Option<NamedDto>,
    #[serde(default)]
    leave_period: Option<LeavePeriodDto>,
}

/// Lucca may return a date-time ("2026-11-03T00:00:00") where the docs promise a date.
fn parse_day(text: &str) -> LuccaResult<Date> {
    text.get(..10)
        .and_then(|day| day.parse().ok())
        .ok_or_else(|| LuccaError::Malformed(format!("date {text}")))
}

pub struct LuccaClient {
    base_url: String,
    transport: Arc<dyn Transport>,
}

impl LuccaClient {
    pub fn new() -> LuccaClient {
        LuccaClient::with_transport(LUCCA_BASE_URL, Arc::new(UreqTransport::new(false)))
    }

    pub fn with_transport(base_url: &str, transport: Arc<dyn Transport>) -> LuccaClient {
        LuccaClient {
            base_url: base_url.trim_end_matches('/').to_owned(),
            transport,
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn current_user_id(&self, cookies: &[LuccaCookie]) -> LuccaResult<i32> {
        let me: DataResponse<UserDto> =
            self.get(cookies, "/api/v3/users/me", &[("fields", "id".into())])?;
        Ok(me.data.id)
    }

    /// The people the signed-in user sees by default in the Lucca planning, whose absences that user can read.
    pub fn planning_people(&self, cookies: &[LuccaCookie]) -> LuccaResult<Vec<LuccaPerson>> {
        let mut people = Vec::new();
        for page in 1.. {
            let params = [
                ("page", page.to_string()),
                ("limit", PLANNING_PAGE_SIZE.to_string()),
                ("fields.root", "count".into()),
                ("population.relativeUsers", "0".into()),
            ];
            let response: PlanningUsersDto =
                self.get(cookies, "/timmi-absences/api/planning/v1.0/users", &params)?;
            let page_size = response.items.len();
            people.extend(response.items.into_iter().map(PersonDto::into_person));
            let complete = response.count.is_some_and(|count| people.len() >= count);
            if page_size < PLANNING_PAGE_SIZE || complete {
                break;
            }
        }
        Ok(people)
    }

    /// Every current employee of the Lucca directory; being listed does not grant the right to read their absences.
    pub fn directory_people(&self, cookies: &[LuccaCookie]) -> LuccaResult<Vec<LuccaPerson>> {
        let mut people: Vec<LuccaPerson> = Vec::new();
        let mut index_of: HashMap<i32, usize> = HashMap::new();
        let mut offset = 0;
        loop {
            let params = [
                ("fields", "id,firstName,lastName".into()),
                ("orderBy", "id,asc".into()),
                ("paging", format!("{offset},{DIRECTORY_PAGE_SIZE}")),
            ];
            let page: DataResponse<Items<PersonDto>> =
                self.get(cookies, "/api/v3/users", &params)?;
            let already_read = people.len();
            let page_size = page.data.items.len();
            for person in page.data.items.into_iter().map(PersonDto::into_person) {
                match index_of.get(&person.id) {
                    Some(&index) => people[index] = person,
                    None => {
                        index_of.insert(person.id, people.len());
                        people.push(person);
                    }
                }
            }
            // A short page is no proof of the end, as Lucca may cap pages lower than asked; a page with nobody new is.
            if people.len() == already_read {
                return Ok(people);
            }
            offset += page_size;
        }
    }

    pub fn leaves(
        &self,
        cookies: &[LuccaCookie],
        owner_id: i32,
        from: Date,
        to: Date,
    ) -> LuccaResult<Vec<LuccaLeave>> {
        let params = [
            ("leavePeriod.ownerId", owner_id.to_string()),
            ("date", format!("between,{from},{to}")),
            ("paging", "0,1000".into()),
            ("fields", "id,date,isAM,isActive,isRealLeave,leaveAccount[id,name],leavePeriod[id,isConfirmed]".into()),
        ];
        let response: DataResponse<Items<LeaveDto>> =
            self.get(cookies, "/api/v3/leaves", &params)?;
        response
            .data
            .items
            .into_iter()
            // Remote work is booked in Lucca like a leave, but it is a working day.
            .filter(|dto| dto.is_active && dto.is_real_leave)
            .map(|dto| {
                Ok(LuccaLeave {
                    date: parse_day(&dto.date)?,
                    is_am: dto.is_am,
                    account_name: dto
                        .leave_account
                        .map(|account| account.name)
                        .unwrap_or_default(),
                    // An unknown approval status is treated as pending, so the leave is never imported by default.
                    is_confirmed: dto.leave_period.is_some_and(|period| period.is_confirmed),
                })
            })
            .collect()
    }

    /// Public holidays of `owner_id` falling on weekdays, as half-day leaves of [`PUBLIC_HOLIDAY_ACCOUNT`].
    pub fn public_holidays(
        &self,
        cookies: &[LuccaCookie],
        owner_id: i32,
        from: Date,
        to: Date,
    ) -> LuccaResult<Vec<LuccaLeave>> {
        let params = [
            ("owner.id", owner_id.to_string()),
            ("start", from.to_string()),
            ("end", to.to_string()),
            ("amOrPmIsOff", "true".into()),
        ];
        let days: Vec<UserDateDto> = self.get(
            cookies,
            "/timmi-absences/api/planning/v1.0/userDates",
            &params,
        )?;
        let mut holidays = Vec::new();
        // Weekends and part-time days are off too, but only a public holiday has a name.
        for day in days.into_iter().filter(|day| {
            day.name
                .as_deref()
                .is_some_and(|name| !name.trim().is_empty())
        }) {
            let date = parse_day(&day.date)?;
            if is_weekend(date) {
                continue;
            }
            for (is_am, half) in [(true, &day.am), (false, &day.pm)] {
                if half.is_off {
                    holidays.push(LuccaLeave {
                        date,
                        is_am,
                        account_name: PUBLIC_HOLIDAY_ACCOUNT.to_owned(),
                        is_confirmed: true,
                    });
                }
            }
        }
        Ok(holidays)
    }

    fn get<T: DeserializeOwned>(
        &self,
        cookies: &[LuccaCookie],
        path: &str,
        params: &[(&str, String)],
    ) -> LuccaResult<T> {
        let cookie_header = cookies
            .iter()
            .map(|cookie| format!("{}={}", cookie.name, cookie.value))
            .collect::<Vec<_>>()
            .join("; ");
        let url = format!("{}{path}?{}", self.base_url, query_string(params));
        let request = Request::new(Method::Get, url)
            .header("Cookie", cookie_header)
            .header("Accept", "application/json");
        let response = self
            .transport
            .send(request)
            .map_err(LuccaError::Transport)?;
        if (300..400).contains(&response.status) || response.status == 401 {
            return Err(LuccaError::SessionExpired);
        }
        if !response.is_success() {
            return Err(LuccaError::Api {
                status: response.status,
                body: response.body,
            });
        }
        serde_json::from_str(&response.body)
            .map_err(|error| LuccaError::Malformed(error.to_string()))
    }
}

impl Default for LuccaClient {
    fn default() -> Self {
        LuccaClient::new()
    }
}

#[cfg(test)]
mod tests {

    use jiff::civil::date;

    use super::*;
    use crate::http::Response;
    use crate::http::fake::{FakeTransport, ok, status};

    fn cookies() -> Vec<LuccaCookie> {
        vec![
            LuccaCookie {
                name: "authToken".into(),
                value: "abc".into(),
            },
            LuccaCookie {
                name: "other".into(),
                value: "x".into(),
            },
        ]
    }

    fn client(
        handler: impl Fn(&Request) -> Result<Response, TransportError> + Send + Sync + 'static,
    ) -> (LuccaClient, Arc<FakeTransport>) {
        let transport = Arc::new(FakeTransport::new(handler));
        (
            LuccaClient::with_transport("https://lucca.test", transport.clone()),
            transport,
        )
    }

    fn leave(date: Date, is_am: bool, account: &str, confirmed: bool) -> LuccaLeave {
        LuccaLeave {
            date,
            is_am,
            account_name: account.into(),
            is_confirmed: confirmed,
        }
    }

    const NOVEMBER: (Date, Date) = (date(2026, 11, 1), date(2026, 11, 30));

    #[test]
    fn current_user_id_reads_the_id_of_the_signed_in_user() {
        let (api, transport) = client(|_| ok(r#"{"header":{},"data":{"id":42,"name":"Jane"}}"#));

        assert_eq!(Ok(42), api.current_user_id(&cookies()));
        let request = &transport.recorded()[0];
        assert_eq!("/api/v3/users/me", request.path());
        assert_eq!(
            Some("authToken=abc; other=x"),
            request.header_value("Cookie")
        );
    }

    #[test]
    fn leaves_sends_the_session_cookies_and_filters_the_stored_users_month() {
        let (api, transport) = client(|request| {
            assert_eq!("/api/v3/leaves", request.path());
            ok(r#"{"data":{"items":[
              {"id":"42-2026-11-03-AM","date":"2026-11-03T00:00:00","isAM":true,"isActive":true,
               "leaveAccount":{"id":1,"name":"Congés payés"},"leavePeriod":{"id":7,"isConfirmed":true}},
              {"id":"42-2026-11-04-PM","date":"2026-11-04","isAM":false,"isActive":false,
               "leaveAccount":{"id":1,"name":"Congés payés"},"leavePeriod":{"id":8,"isConfirmed":true}}
            ]}}"#)
        });

        let leaves = api.leaves(&cookies(), 42, NOVEMBER.0, NOVEMBER.1).unwrap();

        assert_eq!(
            vec![leave(date(2026, 11, 3), true, "Congés payés", true)],
            leaves
        );
        let request = &transport.recorded()[0];
        assert_eq!(
            Some("authToken=abc; other=x"),
            request.header_value("Cookie")
        );
        assert_eq!(Some("42".into()), request.query("leavePeriod.ownerId"));
        assert_eq!(
            Some("between,2026-11-01,2026-11-30".into()),
            request.query("date")
        );
    }

    #[test]
    fn remote_work_is_not_an_absence() {
        let (api, _) = client(|_| {
            ok(r#"{"data":{"items":[
              {"id":"1","date":"2026-11-03","isAM":true,"isRealLeave":false,
               "leaveAccount":{"id":9,"name":"Télétravail"},"leavePeriod":{"id":1,"isConfirmed":true}},
              {"id":"2","date":"2026-11-04","isAM":true,"isRealLeave":true,
               "leaveAccount":{"id":1,"name":"RTT"},"leavePeriod":{"id":2,"isConfirmed":true}}
            ]}}"#)
        });

        let leaves = api.leaves(&cookies(), 42, NOVEMBER.0, NOVEMBER.1).unwrap();

        assert_eq!(
            vec!["RTT"],
            leaves
                .iter()
                .map(|l| l.account_name.as_str())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn leaves_can_be_read_for_another_person_of_the_planning() {
        let (api, transport) = client(|_| ok(r#"{"data":{"items":[]}}"#));

        api.leaves(&cookies(), 77, NOVEMBER.0, NOVEMBER.1).unwrap();

        assert_eq!(
            Some("77".into()),
            transport.recorded()[0].query("leavePeriod.ownerId")
        );
    }

    fn people_json(ids: impl Iterator<Item = i32>) -> String {
        ids.map(|id| format!(r#"{{"id":{id},"firstName":"P{id}","lastName":"N{id}"}}"#))
            .collect::<Vec<_>>()
            .join(",")
    }

    #[test]
    fn planning_people_are_read_page_by_page_until_the_count_is_reached() {
        let (api, transport) = client(|request| {
            assert_eq!("/timmi-absences/api/planning/v1.0/users", request.path());
            assert_eq!(Some("0".into()), request.query("population.relativeUsers"));
            let ids = if request.query("page").as_deref() == Some("1") {
                1..=500
            } else {
                501..=502
            };
            ok(format!(r#"{{"items":[{}],"count":502}}"#, people_json(ids)))
        });

        let people = api.planning_people(&cookies()).unwrap();

        let pages: Vec<_> = transport
            .recorded()
            .iter()
            .map(|r| r.query("page").unwrap())
            .collect();
        assert_eq!(vec!["1", "2"], pages);
        assert_eq!(502, people.len());
        assert_eq!(
            LuccaPerson {
                id: 501,
                first_name: "P501".into(),
                last_name: "N501".into()
            },
            people[500]
        );
    }

    fn directory_page(ids: impl Iterator<Item = i32>) -> Result<Response, TransportError> {
        ok(format!(r#"{{"data":{{"items":[{}]}}}}"#, people_json(ids)))
    }

    #[test]
    fn directory_people_are_read_by_offset_until_a_page_brings_nobody_new() {
        let (api, transport) = client(|request| {
            assert_eq!("/api/v3/users", request.path());
            assert_eq!(
                Some("id,firstName,lastName".into()),
                request.query("fields")
            );
            assert_eq!(Some("id,asc".into()), request.query("orderBy"));
            match request.query("paging").as_deref() {
                Some("0,1000") => directory_page(1..=1000),
                Some("1000,1000") => directory_page(1001..=1002),
                _ => directory_page(0..0),
            }
        });

        let people = api.directory_people(&cookies()).unwrap();

        let pagings: Vec<_> = transport
            .recorded()
            .iter()
            .map(|r| r.query("paging").unwrap())
            .collect();
        assert_eq!(vec!["0,1000", "1000,1000", "1002,1000"], pagings);
        assert_eq!(1002, people.len());
        assert_eq!(1001, people[1000].id);
    }

    #[test]
    fn a_directory_capped_below_the_asked_page_size_is_still_read_to_the_end() {
        let (api, _) = client(|request| {
            let paging = request.query("paging").unwrap();
            let offset: i32 = paging.split(',').next().unwrap().parse().unwrap();
            directory_page((offset + 1..=250).take(100))
        });

        assert_eq!(250, api.directory_people(&cookies()).unwrap().len());
    }

    #[test]
    fn a_directory_repeating_the_same_page_is_read_once() {
        let (api, transport) = client(|_| directory_page(1..=1000));

        assert_eq!(1000, api.directory_people(&cookies()).unwrap().len());
        assert_eq!(2, transport.recorded().len());
    }

    #[test]
    fn public_holidays_on_weekdays_become_confirmed_half_day_leaves() {
        let (api, transport) = client(|_| {
            ok(r#"[
              {"date":"2026-11-01T00:00:00","name":"Toussaint","ownerId":77,"am":{"isOff":true},"pm":{"isOff":true}},
              {"date":"2026-11-11T00:00:00","name":"Armistice","ownerId":77,"am":{"isOff":true},"pm":{"isOff":true}},
              {"date":"2026-11-18T00:00:00","name":null,"ownerId":77,"am":{"isOff":false},"pm":{"isOff":true}}
            ]"#)
        });

        let holidays = api
            .public_holidays(&cookies(), 77, NOVEMBER.0, NOVEMBER.1)
            .unwrap();

        let armistice = date(2026, 11, 11);
        assert_eq!(
            vec![
                leave(armistice, true, PUBLIC_HOLIDAY_ACCOUNT, true),
                leave(armistice, false, PUBLIC_HOLIDAY_ACCOUNT, true)
            ],
            holidays
        );
        let request = &transport.recorded()[0];
        assert_eq!(
            "/timmi-absences/api/planning/v1.0/userDates",
            request.path()
        );
        assert_eq!(Some("77".into()), request.query("owner.id"));
        assert_eq!(Some("2026-11-01".into()), request.query("start"));
        assert_eq!(Some("2026-11-30".into()), request.query("end"));
    }

    #[test]
    fn a_public_holiday_on_a_half_day_only_gives_that_half() {
        let (api, _) = client(|_| {
            ok(
                r#"[{"date":"2026-12-24T00:00:00","name":"Veille de Noël","ownerId":77,"am":{"isOff":false},"pm":{"isOff":true}}]"#,
            )
        });

        let holidays = api
            .public_holidays(&cookies(), 77, date(2026, 12, 1), date(2026, 12, 31))
            .unwrap();

        assert_eq!(
            vec![leave(
                date(2026, 12, 24),
                false,
                PUBLIC_HOLIDAY_ACCOUNT,
                true
            )],
            holidays
        );
    }

    #[test]
    fn leave_without_an_approval_status_is_treated_as_pending() {
        let (api, _) = client(|_| {
            ok(
                r#"{"data":{"items":[{"id":"1","date":"2026-11-03","isAM":true,"leaveAccount":{"id":1,"name":"CP"}}]}}"#,
            )
        });

        let leaves = api.leaves(&cookies(), 42, NOVEMBER.0, NOVEMBER.1).unwrap();

        assert!(!leaves[0].is_confirmed);
    }

    #[test]
    fn unauthorized_response_means_the_session_expired() {
        let (api, _) = client(|_| status(401, ""));

        assert_eq!(
            Err(LuccaError::SessionExpired),
            api.current_user_id(&cookies())
        );
    }

    #[test]
    fn redirect_to_the_login_page_means_the_session_expired() {
        let (api, _) = client(|_| status(302, ""));

        assert_eq!(
            Err(LuccaError::SessionExpired),
            api.current_user_id(&cookies())
        );
    }

    #[test]
    fn forbidden_response_is_an_api_error_not_an_expired_session() {
        let (api, _) = client(|_| status(403, ""));

        assert_eq!(
            Err(LuccaError::Api {
                status: 403,
                body: String::new()
            }),
            api.current_user_id(&cookies())
        );
    }

    #[test]
    fn server_error_is_reported_as_an_api_error() {
        let (api, _) = client(|_| status(500, "boom"));

        assert_eq!(
            Err(LuccaError::Api {
                status: 500,
                body: "boom".into()
            }),
            api.current_user_id(&cookies())
        );
    }
}
