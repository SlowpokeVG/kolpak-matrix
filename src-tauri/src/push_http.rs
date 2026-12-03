//! Kolpak: HTTP to the homeserver from the push service, without the webview (the key
//! backup's fetch, push_backup.rs): short timeouts, one retry when the connection or the request
//! fails, a client per push so no connection is kept idle between pushes (one left over from
//! before the phone slept may be dead without anyone knowing), and errors that carry their
//! causes but never a query string.

use std::time::{Duration, Instant};

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde_json::Value;
use tauri_plugin_http::reqwest;

/// The push service waits for these on its own thread, and the next push waits behind it.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const RETRY_DELAY: Duration = Duration::from_millis(300);
/// The most one push spends waiting on the network, retries included: the notification
/// (decrypted or not) should not lag the push by more than this.
pub(crate) const PUSH_DEADLINE: Duration = Duration::from_secs(8);

/// What a request to the homeserver can end with, short of an answer.
#[derive(Debug)]
pub(crate) enum ApiError {
    /// The server answered with an error status.
    Status { status: u16, message: String },
    /// No usable answer: the connection, TLS, a timeout, or a body that is not JSON.
    Transport(String),
}

impl ApiError {
    pub(crate) fn is_not_found(&self) -> bool {
        matches!(self, ApiError::Status { status: 404, .. })
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Status { message, .. } => f.write_str(message),
            ApiError::Transport(message) => f.write_str(message),
        }
    }
}

/// A homeserver session for one push: the client (and its connections) goes when it does.
pub(crate) struct Homeserver {
    base: String,
    token: String,
    client: reqwest::Client,
}

fn new_client() -> Result<reqwest::Client, ApiError> {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|error| ApiError::Transport(describe(error)))
}

impl Homeserver {
    pub(crate) fn new(homeserver: &str, token: &str) -> Result<Self, ApiError> {
        if !homeserver.starts_with("https://") && !homeserver.starts_with("http://") {
            return Err(ApiError::Transport(format!(
                "not a homeserver URL: {homeserver}"
            )));
        }
        Ok(Self {
            base: homeserver.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
            client: new_client()?,
        })
    }

    /// GET a client-server API path (after `/_matrix/client`, so `/v3/rooms/...`), answered
    /// with JSON. `attempts` 2 tries once more, with a fresh connection, when there was no
    /// answer at all.
    pub(crate) async fn get(
        &self,
        path: &str,
        query: &[(&str, &str)],
        attempts: u32,
        timeout: Duration,
    ) -> Result<Value, ApiError> {
        let url = format!("{}/_matrix/client{path}", self.base);
        let mut client = self.client.clone();
        let mut tries = 0;
        loop {
            tries += 1;
            let request = client
                .get(&url)
                .query(query)
                .timeout(timeout)
                .bearer_auth(&self.token);
            let failure = match request.send().await {
                Ok(response) => {
                    let status = response.status().as_u16();
                    match response.text().await {
                        Ok(body) => return answer(status, &body),
                        Err(error) => error,
                    }
                }
                Err(error) => error,
            };
            if tries >= attempts {
                return Err(ApiError::Transport(describe(failure)));
            }
            tokio::time::sleep(RETRY_DELAY).await;
            // A new client: nothing of the failed attempt's connections is reused.
            client = new_client()?;
        }
    }
}

fn answer(status: u16, body: &str) -> Result<Value, ApiError> {
    if !(200..300).contains(&status) {
        return Err(ApiError::Status {
            status,
            message: matrix_error(status, body),
        });
    }
    serde_json::from_str(body)
        .map_err(|error| ApiError::Transport(format!("the server's answer is not JSON: {error}")))
}

/// `M_NOT_FOUND: Event not found.`, or the status when the body is no Matrix error (a proxy's
/// error page, say).
fn matrix_error(status: u16, body: &str) -> String {
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    match (parsed["errcode"].as_str(), parsed["error"].as_str()) {
        (Some(code), Some(message)) => format!("{code}: {message}"),
        (Some(code), None) => code.to_owned(),
        _ => format!("HTTP {status}"),
    }
}

/// The host, the error and every cause under it ("matrix.example.org: error sending request:
/// client error (Connect): tcp connect error: Connection refused"), but no path or query.
pub(crate) fn describe(error: reqwest::Error) -> String {
    let host = error
        .url()
        .and_then(|url| url.host_str().map(str::to_owned));
    let error = error.without_url();
    let mut text = error.to_string();
    let mut source = std::error::Error::source(&error);
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        // Some errors repeat their cause in their own message.
        if !text.contains(&cause_text) {
            text.push_str(": ");
            text.push_str(&cause_text);
        }
        source = cause.source();
    }
    match host {
        Some(host) => format!("{host}: {text}"),
        None => text,
    }
}

/// Everything but unreserved characters escaped, for ids in a path (`!room:server`,
/// `$event`, `@user:server`, Megolm session ids with `+` and `/`).
const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub(crate) fn segment(value: &str) -> String {
    utf8_percent_encode(value, SEGMENT).to_string()
}

/// `work`, given up on at `deadline`.
pub(crate) async fn until<T>(
    deadline: Instant,
    what: &str,
    work: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), work)
        .await
        .unwrap_or_else(|_| Err(format!("{what}: no answer in time, given up")))
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use super::*;

    #[test]
    fn ids_are_escaped_for_a_path() {
        assert_eq!(segment("!room:example.org"), "%21room%3Aexample.org");
        assert_eq!(segment("$ab+c/d="), "%24ab%2Bc%2Fd%3D");
        assert_eq!(segment("@a-b_c.d~e:x"), "%40a-b_c.d~e%3Ax");
    }

    /// A one-request-per-connection HTTP server on localhost: `respond` gets the connection's
    /// number (from 0) and the request line and returns the raw response, or None to drop
    /// the connection without answering.
    fn serve(
        respond: impl Fn(usize, &str) -> Option<String> + Send + 'static,
    ) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&count);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let number = seen.fetch_add(1, Ordering::SeqCst);
                let mut request = Vec::new();
                let mut buffer = [0u8; 4096];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    match stream.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => request.extend_from_slice(&buffer[..read]),
                    }
                }
                let request = String::from_utf8_lossy(&request).to_string();
                let line = request.lines().next().unwrap_or_default().to_owned();
                if let Some(response) = respond(number, &line) {
                    let _ = stream.write_all(response.as_bytes());
                }
            }
        });
        (format!("http://{address}"), count)
    }

    fn json_response(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[tokio::test]
    async fn retries_once_after_a_dropped_connection() {
        let (base, count) = serve(|number, line| {
            assert!(line.starts_with("GET /_matrix/client/v3/rooms/%21r%3Ax/event/%24e "));
            (number > 0).then(|| json_response("200 OK", r#"{"type":"m.room.message"}"#))
        });
        let server = Homeserver::new(&base, "token").unwrap();
        let event = server
            .get("/v3/rooms/%21r%3Ax/event/%24e", &[], 2, REQUEST_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(event["type"], "m.room.message");
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_matrix_error_is_not_retried() {
        let (base, count) = serve(|_, _| {
            Some(json_response(
                "404 Not Found",
                r#"{"errcode":"M_NOT_FOUND","error":"Event not found."}"#,
            ))
        });
        let server = Homeserver::new(&base, "token").unwrap();
        let error = server
            .get("/v3/rooms/x/event/y", &[], 2, REQUEST_TIMEOUT)
            .await
            .unwrap_err();
        assert!(error.is_not_found());
        assert_eq!(error.to_string(), "M_NOT_FOUND: Event not found.");
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn errors_carry_their_causes_but_no_query() {
        // A port nobody listens on any more.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let server = Homeserver::new(&format!("http://127.0.0.1:{port}"), "token").unwrap();
        let error = server
            .get(
                "/v3/room_keys/keys/x/y",
                &[("version", "secret-ish")],
                2,
                REQUEST_TIMEOUT,
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(!error.contains("secret-ish"), "{error}");
        assert!(!error.contains('?'), "{error}");
        assert!(!error.contains("room_keys"), "{error}");
        assert!(error.contains("127.0.0.1"), "{error}");
        // The cause under reqwest's own message (the connection was refused).
        assert!(error.matches(": ").count() >= 2, "{error}");
    }

    #[tokio::test]
    async fn gives_up_on_a_server_that_does_not_answer() {
        let (base, _) = serve(|_, _| {
            std::thread::sleep(Duration::from_secs(5));
            None
        });
        let server = Homeserver::new(&base, "token").unwrap();
        let started = Instant::now();
        let error = until(
            started + Duration::from_millis(800),
            "asking the key backup",
            async {
                server
                    .get("/v3/room_keys/keys/x/y", &[], 2, REQUEST_TIMEOUT)
                    .await
                    .map_err(|error| error.to_string())
            },
        )
        .await
        .unwrap_err();
        assert!(error.contains("no answer in time"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
