//! A small blocking HTTP layer, so that API clients can be tested against a fake transport.

use std::io::Read;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

impl Request {
    pub fn new(method: Method, url: impl Into<String>) -> Request {
        Request {
            method,
            url: url.into(),
            headers: Vec::new(),
            body: None,
        }
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Request {
        self.headers.push((name.to_owned(), value.into()));
        self
    }

    pub fn json_body(self, body: String) -> Request {
        Request {
            body: Some(body),
            ..self.header("Content-Type", "application/json")
        }
    }

    pub fn header_value(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The decoded value of query parameter `name`.
    pub fn query(&self, name: &str) -> Option<String> {
        let query = self.url.split_once('?')?.1;
        query.split('&').find_map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(key) == name).then(|| percent_decode(value))
        })
    }

    pub fn path(&self) -> &str {
        let without_query = self.url.split('?').next().unwrap_or("");
        let after_scheme = without_query
            .split_once("://")
            .map_or(without_query, |(_, rest)| rest);
        after_scheme.find('/').map_or("", |at| &after_scheme[at..])
    }
}

#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

impl Response {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// The request never got an HTTP answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransportError {
    Connection(String),
    Timeout(String),
    Other(String),
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransportError::Connection(message)
            | TransportError::Timeout(message)
            | TransportError::Other(message) => f.write_str(message),
        }
    }
}

pub trait Transport: Send + Sync {
    /// Sends `request` and returns the answer whatever its status: redirects are not followed.
    fn send(&self, request: Request) -> Result<Response, TransportError>;
}

/// The Kotlin clients' Ktor settings: 10 s to connect, 30 s per request, no redirect.
pub struct UreqTransport {
    agent: ureq::Agent,
}

impl UreqTransport {
    /// `trust_any_certificate` accepts self-signed certificates and any host name, as the Redmine client did.
    pub fn new(trust_any_certificate: bool) -> UreqTransport {
        let tls = ureq::tls::TlsConfig::builder()
            .disable_verification(trust_any_certificate)
            .build();
        let config = ureq::Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(30)))
            .build();
        UreqTransport {
            agent: config.into(),
        }
    }
}

impl Transport for UreqTransport {
    fn send(&self, request: Request) -> Result<Response, TransportError> {
        let result = match request.method {
            Method::Get => with_headers(self.agent.get(&request.url), &request.headers).call(),
            Method::Delete => {
                with_headers(self.agent.delete(&request.url), &request.headers).call()
            }
            Method::Post => with_headers(self.agent.post(&request.url), &request.headers)
                .send(request.body.unwrap_or_default()),
            Method::Put => with_headers(self.agent.put(&request.url), &request.headers)
                .send(request.body.unwrap_or_default()),
        };
        let mut response = result.map_err(transport_error)?;
        let mut body = String::new();
        response
            .body_mut()
            .as_reader()
            .read_to_string(&mut body)
            .map_err(|e| TransportError::Other(e.to_string()))?;
        Ok(Response {
            status: response.status().as_u16(),
            body,
        })
    }
}

fn with_headers<B>(
    mut builder: ureq::RequestBuilder<B>,
    headers: &[(String, String)],
) -> ureq::RequestBuilder<B> {
    for (name, value) in headers {
        builder = builder.header(name, value);
    }
    builder
}

fn transport_error(error: ureq::Error) -> TransportError {
    match error {
        ureq::Error::Timeout(_) => TransportError::Timeout(error.to_string()),
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed | ureq::Error::Io(_) => {
            TransportError::Connection(error.to_string())
        }
        other => TransportError::Other(other.to_string()),
    }
}

/// Percent-encodes a query value (RFC 3986 unreserved characters are kept).
pub fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = |byte: u8| (byte as char).to_digit(16);
                match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    (Some(high), Some(low)) => {
                        out.push((high * 16 + low) as u8);
                        i += 3;
                    }
                    _ => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `key=value` pairs joined into a query string, values percent-encoded.
pub fn query_string(params: &[(&str, String)]) -> String {
    params
        .iter()
        .map(|(key, value)| format!("{key}={}", percent_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

#[cfg(test)]
pub mod fake {
    use std::sync::Mutex;

    use super::*;

    type Handler = Box<dyn Fn(&Request) -> Result<Response, TransportError> + Send + Sync>;

    /// Answers with a handler and records every request, as Ktor's `MockEngine` did in the Kotlin tests.
    pub struct FakeTransport {
        handler: Handler,
        pub requests: Mutex<Vec<Request>>,
    }

    impl FakeTransport {
        pub fn new(
            handler: impl Fn(&Request) -> Result<Response, TransportError> + Send + Sync + 'static,
        ) -> Self {
            FakeTransport {
                handler: Box::new(handler),
                requests: Mutex::new(Vec::new()),
            }
        }

        pub fn recorded(&self) -> Vec<Request> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl Transport for FakeTransport {
        fn send(&self, request: Request) -> Result<Response, TransportError> {
            self.requests.lock().unwrap().push(request.clone());
            (self.handler)(&request)
        }
    }

    pub fn ok(body: impl Into<String>) -> Result<Response, TransportError> {
        Ok(Response {
            status: 200,
            body: body.into(),
        })
    }

    pub fn status(status: u16, body: impl Into<String>) -> Result<Response, TransportError> {
        Ok(Response {
            status,
            body: body.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_round_trip() {
        let request = Request::new(
            Method::Get,
            format!(
                "https://x/a/b.json?{}",
                query_string(&[
                    ("date", "between,2026-01-01,2026-01-31".into()),
                    ("q", "é &".into())
                ])
            ),
        );
        assert_eq!(
            Some("between,2026-01-01,2026-01-31".to_owned()),
            request.query("date")
        );
        assert_eq!(Some("é &".to_owned()), request.query("q"));
        assert_eq!("/a/b.json", request.path());
    }
}
