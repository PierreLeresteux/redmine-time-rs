//! Lucca sign-in through a web view in a child process (see `login_window`): the child reports the Lucca cookies it
//! holds on every page past the login pages, and the app keeps the first set Lucca accepts, as the Kotlin window did.

use std::io::{self, BufRead, BufReader};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde::{Deserialize, Serialize};

use super::client::LuccaClient;
use super::model::{LuccaCookie, LuccaSession};

/// Makes the app binary run the sign-in window instead of the app: `redmine-time --lucca-login <url> <title>`.
pub const HELPER_FLAG: &str = "--lucca-login";

/// What the sign-in window writes on its standard output, one JSON object per line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum HelperMessage {
    Cookies {
        cookies: Vec<BrowserCookie>,
    },
    /// The web view could not be created, such as on Windows without the WebView2 runtime.
    Failed {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserCookie {
    pub name: String,
    pub value: String,
    pub http_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInOutcome {
    SignedIn(LuccaSession),
    /// The window was closed before Lucca accepted a session.
    Closed,
    BrowserUnavailable(String),
}

/// The sign-in window; dropping it closes the window.
pub struct LoginWindow {
    child: Child,
    // Held so that the window closes itself if the app dies without dropping it.
    _stdin: Option<ChildStdin>,
}

impl LoginWindow {
    pub fn open(base_url: &str, title: &str) -> io::Result<(LoginWindow, LoginMessages)> {
        let mut child = Command::new(std::env::current_exe()?)
            .args([HELPER_FLAG, base_url, title])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take().expect("piped stdout");
        let stdin = child.stdin.take();
        Ok((
            LoginWindow {
                child,
                _stdin: stdin,
            },
            LoginMessages(BufReader::new(stdout)),
        ))
    }
}

impl Drop for LoginWindow {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Blocks until the window writes its next message; ends when the window closes.
pub struct LoginMessages(BufReader<ChildStdout>);

impl Iterator for LoginMessages {
    type Item = HelperMessage;

    fn next(&mut self) -> Option<HelperMessage> {
        let mut line = String::new();
        loop {
            line.clear();
            if self.0.read_line(&mut line).ok()? == 0 {
                return None;
            }
            if let Ok(message) = serde_json::from_str(&line) {
                return Some(message);
            }
        }
    }
}

/// Reads the window's messages until Lucca accepts one of the cookie sets, the window fails, or it closes.
pub fn accept_session(
    client: &LuccaClient,
    messages: impl Iterator<Item = HelperMessage>,
) -> SignInOutcome {
    for message in messages {
        match message {
            HelperMessage::Failed { message } => return SignInOutcome::BrowserUnavailable(message),
            HelperMessage::Cookies { cookies } => {
                if let Some(session) = accepted_session(client, &cookies) {
                    return SignInOutcome::SignedIn(session);
                }
            }
        }
    }
    SignInOutcome::Closed
}

fn accepted_session(client: &LuccaClient, cookies: &[BrowserCookie]) -> Option<LuccaSession> {
    candidate_sets(cookies).into_iter().find_map(|candidate| {
        let user_id = client.current_user_id(&candidate).ok()?;
        Some(LuccaSession {
            user_id,
            cookies: candidate,
        })
    })
}

/// Prefer the HttpOnly cookies alone: they carry the session and keep the keychain entry small.
fn candidate_sets(cookies: &[BrowserCookie]) -> Vec<Vec<LuccaCookie>> {
    let as_lucca = |cookie: &BrowserCookie| LuccaCookie {
        name: cookie.name.clone(),
        value: cookie.value.clone(),
    };
    let http_only: Vec<LuccaCookie> = cookies
        .iter()
        .filter(|cookie| cookie.http_only)
        .map(as_lucca)
        .collect();
    let all: Vec<LuccaCookie> = cookies.iter().map(as_lucca).collect();
    let mut sets = Vec::new();
    for set in [http_only, all] {
        if !set.is_empty() && !sets.contains(&set) {
            sets.push(set);
        }
    }
    sets
}

/// Lucca's own pages once signed in: on its host, past its identity and login pages.
pub fn is_signed_in_page(base_url: &str, page_url: &str) -> bool {
    const LOGIN_PATH_PREFIXES: [&str; 2] = ["/identity", "/login"];
    let (Some((lucca_host, _)), Some((host, path))) =
        (host_and_path(base_url), host_and_path(page_url))
    else {
        return false;
    };
    host.eq_ignore_ascii_case(lucca_host)
        && !LOGIN_PATH_PREFIXES
            .iter()
            .any(|prefix| path.starts_with(prefix))
}

/// Whether a cookie set for `domain` is sent to `host`, by the cookie domain-matching rule.
pub fn cookie_applies_to(domain: Option<&str>, host: &str) -> bool {
    let Some(domain) = domain.map(|domain| domain.trim_start_matches('.')) else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    let domain = domain.to_ascii_lowercase();
    host == domain || host.ends_with(&format!(".{domain}"))
}

pub fn host_of(url: &str) -> Option<&str> {
    host_and_path(url).map(|(host, _)| host)
}

fn host_and_path(url: &str) -> Option<(&str, &str)> {
    let rest = url.split_once("://")?.1;
    let rest = &rest[..rest.find(['?', '#']).unwrap_or(rest.len())];
    let (authority, path) = rest
        .find('/')
        .map_or((rest, "/"), |slash| (&rest[..slash], &rest[slash..]));
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = host_port.split(':').next()?;
    (!host.is_empty()).then_some((host, path))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::http::fake::{FakeTransport, ok, status};

    fn cookie(name: &str, value: &str, http_only: bool) -> BrowserCookie {
        BrowserCookie {
            name: name.into(),
            value: value.into(),
            http_only,
        }
    }

    fn lucca(name: &str, value: &str) -> LuccaCookie {
        LuccaCookie {
            name: name.into(),
            value: value.into(),
        }
    }

    /// Lucca accepts a request carrying `authToken=good`, and nothing else.
    fn client() -> (LuccaClient, Arc<FakeTransport>) {
        let transport = Arc::new(FakeTransport::new(|request| {
            if request
                .header_value("Cookie")
                .is_some_and(|cookies| cookies.contains("authToken=good"))
            {
                ok(r#"{"data":{"id":42}}"#)
            } else {
                status(401, "")
            }
        }));
        (
            LuccaClient::with_transport("https://lucca.test", transport.clone()),
            transport,
        )
    }

    #[test]
    fn the_http_only_cookies_alone_are_kept_when_lucca_accepts_them() {
        let (client, _) = client();
        let messages = vec![HelperMessage::Cookies {
            cookies: vec![
                cookie("authToken", "good", true),
                cookie("_ga", "tracking", false),
            ],
        }];

        let outcome = accept_session(&client, messages.into_iter());

        assert_eq!(
            SignInOutcome::SignedIn(LuccaSession {
                user_id: 42,
                cookies: vec![lucca("authToken", "good")]
            }),
            outcome
        );
    }

    #[test]
    fn every_cookie_is_tried_when_the_http_only_ones_are_not_enough() {
        let (client, transport) = client();
        let messages = vec![HelperMessage::Cookies {
            cookies: vec![
                cookie("session", "x", true),
                cookie("authToken", "good", false),
            ],
        }];

        let outcome = accept_session(&client, messages.into_iter());

        let SignInOutcome::SignedIn(session) = outcome else {
            panic!("{outcome:?}")
        };
        assert_eq!(
            vec![lucca("session", "x"), lucca("authToken", "good")],
            session.cookies
        );
        assert_eq!(2, transport.recorded().len());
    }

    #[test]
    fn a_refused_set_waits_for_the_next_page() {
        let (client, _) = client();
        let messages = vec![
            HelperMessage::Cookies {
                cookies: vec![cookie("authToken", "stale", true)],
            },
            HelperMessage::Cookies {
                cookies: vec![cookie("authToken", "good", true)],
            },
        ];

        assert!(matches!(
            accept_session(&client, messages.into_iter()),
            SignInOutcome::SignedIn(_)
        ));
    }

    #[test]
    fn closing_the_window_before_any_accepted_set_signs_nobody_in() {
        let (client, _) = client();
        let messages = vec![HelperMessage::Cookies {
            cookies: vec![cookie("authToken", "stale", true)],
        }];

        assert_eq!(
            SignInOutcome::Closed,
            accept_session(&client, messages.into_iter())
        );
    }

    #[test]
    fn a_window_without_web_view_tells_why() {
        let (client, _) = client();
        let messages = vec![HelperMessage::Failed {
            message: "WebView2 missing".into(),
        }];

        assert_eq!(
            SignInOutcome::BrowserUnavailable("WebView2 missing".into()),
            accept_session(&client, messages.into_iter())
        );
    }

    #[test]
    fn messages_are_one_json_object_per_line() {
        let message = HelperMessage::Cookies {
            cookies: vec![cookie("a", "b", true)],
        };

        assert_eq!(
            r#"{"type":"cookies","cookies":[{"name":"a","value":"b","httpOnly":true}]}"#,
            serde_json::to_string(&message).unwrap()
        );
    }

    #[test]
    fn signed_in_pages_are_lucca_pages_past_the_login() {
        let base = "https://packsolutions.ilucca.net";

        assert!(is_signed_in_page(
            base,
            "https://packsolutions.ilucca.net/home?x=1"
        ));
        assert!(is_signed_in_page(base, "https://PackSolutions.ilucca.net"));
        assert!(!is_signed_in_page(
            base,
            "https://packsolutions.ilucca.net/identity/login?ReturnUrl=/"
        ));
        assert!(!is_signed_in_page(
            base,
            "https://packsolutions.ilucca.net/login"
        ));
        assert!(!is_signed_in_page(
            base,
            "https://login.microsoftonline.com/common/oauth2"
        ));
        assert!(!is_signed_in_page(base, "about:blank"));
    }

    #[test]
    fn cookies_of_the_lucca_host_and_its_parent_domains_apply() {
        let host = "packsolutions.ilucca.net";

        assert!(cookie_applies_to(Some("packsolutions.ilucca.net"), host));
        assert!(cookie_applies_to(Some(".ilucca.net"), host));
        assert!(!cookie_applies_to(Some("login.microsoftonline.com"), host));
        assert!(!cookie_applies_to(Some("lucca.net"), host));
        assert!(!cookie_applies_to(None, host));
    }
}
