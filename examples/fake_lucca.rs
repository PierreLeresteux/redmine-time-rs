//! A small Lucca for trying the absences import without the real one.
//!
//! `cargo run --example fake_lucca -- 8090` serves http://127.0.0.1:8090: its home page signs in on its own with an
//! HttpOnly `authToken` cookie, and the API serves a few leaves and a public holiday for the current and next month.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};

use jiff::ToSpan;
use jiff::civil::{Date, Weekday};
use serde_json::{Value, json};

const TOKEN: &str = "authToken=fake-session";

fn query(target: &str, name: &str) -> Option<String> {
    let query = target.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == name).then(|| value.replace("%2C", ",").replace("%3A", ":"))
    })
}

/// The `n`th weekday (Monday to Friday) of the month holding `day`.
fn weekday_of_month(day: Date, n: i32) -> Date {
    let mut date = day.first_of_month();
    let mut seen = 0;
    loop {
        if !matches!(date.weekday(), Weekday::Saturday | Weekday::Sunday) {
            seen += 1;
            if seen == n {
                return date;
            }
        }
        date = date.checked_add(1.day()).unwrap();
    }
}

fn leave(owner: i32, date: Date, is_am: bool, account: &str, confirmed: bool) -> Value {
    json!({
        "id": format!("{owner}-{date}-{}", if is_am { "AM" } else { "PM" }),
        "date": format!("{date}T00:00:00"),
        "isAM": is_am,
        "isActive": true,
        "isRealLeave": true,
        "leaveAccount": { "id": 1, "name": account },
        "leavePeriod": { "id": 7, "isConfirmed": confirmed },
    })
}

fn leaves(owner: i32, from: Date, to: Date) -> Vec<Value> {
    let today = jiff::Zoned::now().date();
    let next = today.first_of_month().checked_add(1.month()).unwrap();
    let mut all = Vec::new();
    for half in [true, false] {
        all.push(leave(
            owner,
            weekday_of_month(today, 2),
            half,
            "Congés payés",
            true,
        ));
        all.push(leave(
            owner,
            weekday_of_month(next, 3),
            half,
            "Congés payés",
            true,
        ));
    }
    all.push(leave(owner, weekday_of_month(today, 4), true, "RTT", true));
    all.push(leave(owner, weekday_of_month(next, 6), false, "RTT", false));
    let mut remote = leave(owner, weekday_of_month(today, 5), true, "Télétravail", true);
    remote["isRealLeave"] = json!(false);
    all.push(remote);
    all.into_iter()
        .filter(|leave| {
            let day: Date = leave["date"].as_str().unwrap()[..10].parse().unwrap();
            day >= from && day <= to
        })
        .collect()
}

fn holidays(from: Date, to: Date) -> Vec<Value> {
    let christmas = Date::new(from.year(), 12, 25).unwrap();
    let mut days = vec![
        json!({"date": format!("{christmas}T00:00:00"), "name": "Noël", "am": {"isOff": true}, "pm": {"isOff": true}}),
    ];
    // A weekend day off without a name, which is no public holiday.
    let saturday = (0..7)
        .map(|d| from.checked_add(d.days()).unwrap())
        .find(|d| d.weekday() == Weekday::Saturday)
        .unwrap();
    days.push(json!({"date": format!("{saturday}T00:00:00"), "name": null, "am": {"isOff": true}, "pm": {"isOff": true}}));
    days.into_iter()
        .filter(|day| {
            let date: Date = day["date"].as_str().unwrap()[..10].parse().unwrap();
            date >= from && date <= to
        })
        .collect()
}

fn people() -> Vec<Value> {
    vec![
        json!({"id": 42, "firstName": "Camille", "lastName": "Démo"}),
        json!({"id": 7, "firstName": "Jean", "lastName": "Dupont"}),
    ]
}

fn api(target: &str, signed_in: bool) -> (u16, &'static str, String) {
    let path = target.split('?').next().unwrap_or("");
    if !signed_in {
        return (302, "/identity/login", String::new());
    }
    let between = |name: &str| -> Option<(Date, Date)> {
        let value = query(target, name)?;
        let mut parts = value.trim_start_matches("between,").split(',');
        Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
    };
    let body = match path {
        "/api/v3/users/me" => json!({"header": {}, "data": {"id": 42, "name": "Camille Démo"}}),
        "/api/v3/users" => {
            let offset: usize = query(target, "paging")
                .and_then(|p| p.split(',').next()?.parse().ok())
                .unwrap_or(0);
            json!({"data": {"items": people().into_iter().skip(offset).collect::<Vec<_>>()}})
        }
        "/timmi-absences/api/planning/v1.0/users" => json!({"items": people(), "count": 2}),
        "/api/v3/leaves" => {
            let owner: i32 = query(target, "leavePeriod.ownerId")
                .and_then(|o| o.parse().ok())
                .unwrap_or(0);
            let (from, to) = between("date").unwrap_or((Date::MIN, Date::MAX));
            json!({"data": {"items": leaves(owner, from, to)}})
        }
        "/timmi-absences/api/planning/v1.0/userDates" => {
            let from: Date = query(target, "start")
                .and_then(|d| d.parse().ok())
                .unwrap_or(Date::MIN);
            let to: Date = query(target, "end")
                .and_then(|d| d.parse().ok())
                .unwrap_or(Date::MAX);
            Value::Array(holidays(from, to))
        }
        _ => return (404, "", String::new()),
    };
    (200, "", body.to_string())
}

fn page(path: &str, signed_in: bool) -> (u16, &'static str, String, bool) {
    match path {
        // Signing in sets the session cookie, then lands on a page past the login, as Lucca does.
        "/" | "/identity/login" if !signed_in => (302, "/home", String::new(), true),
        "/" => (302, "/home", String::new(), false),
        _ => (
            200,
            "",
            "<html><body><h1>Fake Lucca</h1><p>Signed in as Camille Démo.</p></body></html>".into(),
            false,
        ),
    }
}

fn serve(stream: TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let target = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .to_owned();
    let mut signed_in = false;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        if line.trim_end().is_empty() {
            break;
        }
        if line.to_ascii_lowercase().starts_with("cookie:") {
            signed_in |= line.contains(TOKEN);
        }
    }
    let path = target.split('?').next().unwrap_or("/").to_owned();
    let (status, location, body, set_cookie, content_type) =
        if path.starts_with("/api/") || path.starts_with("/timmi-") {
            let (status, location, body) = api(&target, signed_in);
            (status, location, body, false, "application/json")
        } else {
            let (status, location, body, set_cookie) = page(&path, signed_in);
            (
                status,
                location,
                body,
                set_cookie,
                "text/html; charset=utf-8",
            )
        };
    println!(
        "GET {target} -> {status}{}",
        if signed_in { " (signed in)" } else { "" }
    );
    let mut headers = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if !location.is_empty() {
        headers += &format!("Location: {location}\r\n");
    }
    if set_cookie {
        headers += &format!(
            "Set-Cookie: {TOKEN}; Path=/; HttpOnly\r\nSet-Cookie: _tracking=1; Path=/\r\n"
        );
    }
    let mut stream = stream;
    write!(stream, "{headers}\r\n{body}")?;
    stream.flush()
}

fn main() {
    let port = std::env::args().nth(1).unwrap_or_else(|| "8090".to_owned());
    let listener = TcpListener::bind(format!("127.0.0.1:{port}")).expect("port free");
    println!("fake Lucca on http://127.0.0.1:{port}");
    for stream in listener.incoming().flatten() {
        std::thread::spawn(move || {
            if let Err(error) = serve(stream) {
                eprintln!("connection failed: {error}");
            }
        });
    }
}
