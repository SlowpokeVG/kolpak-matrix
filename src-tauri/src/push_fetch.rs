//! Kolpak: fetching the event a push only names, natively, without the webview.
//!
//! With Firebase Cloud Messaging through a Sygnal push gateway (AI/FCM-SETUP.md) the app's
//! pusher asks for `event_id_only` pushes (NativePushNotifications.ts): the push says which
//! room and which event, and nothing else, so Google never sees a sender, a room name or a
//! message. Element does the same and fetches the event when the push arrives; so does this,
//! for the notifications plugin's native push path (`PushEventFetcher.fetch` in the plugin,
//! the JNI symbol at the end of this file), with the notification device's session
//! (notify_device.rs: the same Matrix user, so it may read the user's rooms).
//!
//! It answers with the fields a full push carries (`type`, `content`, `sender`,
//! `sender_display_name`, `room_name`, and `membership`/`user_is_target` for membership
//! events), so the plugin builds the same notification as for a full push, and an encrypted
//! event goes on to be decrypted the usual way (push_keys.rs).
//!
//! The HTTP helpers here are shared with push_backup.rs: short timeouts, one retry when the
//! connection or the request fails, a client per push so no connection is kept idle between
//! pushes (one left over from before the phone slept may be dead without anyone knowing),
//! and errors that carry their causes but never a query string.

use std::path::Path;
use std::time::{Duration, Instant};

#[cfg(target_os = "android")]
use jni::objects::{JObject, JString};
#[cfg(target_os = "android")]
use jni::EnvUnowned;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde_json::{json, Map, Value};
use tauri_plugin_http::reqwest;

/// The push service waits for these on its own thread, and the next push waits behind it.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// Room and sender names are a nicety: a short wait, one try, and the notification goes out
/// without them.
const OPTIONAL_TIMEOUT: Duration = Duration::from_millis(2500);
/// Less time than this left: not worth starting a name lookup.
const MIN_OPTIONAL: Duration = Duration::from_millis(300);
const RETRY_DELAY: Duration = Duration::from_millis(300);
/// Everything one fetch asks for, retries included. Firebase wants a push handled within about
/// ten seconds ("Handle message within 10 seconds" in its Android sample), and decrypting
/// comes after this.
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

/// The event a push named by id, with the fields a full push would have carried, as JSON:
/// `event_id`, `room_id`, `type`, `sender`, `sender_display_name` (the sender's name in the
/// room, else their user id), `content`, `origin_server_ts`, and when known `room_name` (the
/// room's name, else its main alias, as Synapse puts in full pushes). A membership event also
/// gets `membership` and `user_is_target`. An invite the server does not show the invitee yet
/// (Synapse) comes from the room's summary: an `m.room.member` invite with the room's name but
/// no sender. Uses the notification device's session; gives up after [`PUSH_DEADLINE`].
pub(crate) async fn fetch_push_event(
    base: &Path,
    user_id: &str,
    room_id: &str,
    event_id: &str,
) -> Result<String, String> {
    let (homeserver, token) = crate::notify_device::credentials(base, user_id)
        .ok_or_else(|| "no notification device is signed in to fetch the event with".to_owned())?;
    let deadline = Instant::now() + PUSH_DEADLINE;
    let fields = fetch_fields(&homeserver, &token, user_id, room_id, event_id, deadline).await?;
    Ok(fields.to_string())
}

/// Within `deadline`, but a fetched event is never given up for a slow name lookup: those only
/// get the time that is left.
async fn fetch_fields(
    homeserver: &str,
    token: &str,
    user_id: &str,
    room_id: &str,
    event_id: &str,
    deadline: Instant,
) -> Result<Value, String> {
    let server = Homeserver::new(homeserver, token).map_err(|e| e.to_string())?;
    let room = segment(room_id);
    let fetched = until(deadline, "fetching the event", async {
        Ok(server
            .get(
                &format!("/v3/rooms/{room}/event/{}", segment(event_id)),
                &[],
                2,
                REQUEST_TIMEOUT,
            )
            .await)
    })
    .await?;
    let lookup_time = || {
        let left = deadline.saturating_duration_since(Instant::now());
        (left >= MIN_OPTIONAL).then(|| left.min(OPTIONAL_TIMEOUT))
    };
    let event = match fetched {
        Ok(event) => event,
        // Synapse hides an invite from the invitee until they join; the room's summary still
        // says whether it is an invite, and to which room.
        Err(
            error @ ApiError::Status {
                status: 403 | 404, ..
            },
        ) => {
            let summary = match lookup_time() {
                Some(time) => server
                    .get(&format!("/v1/room_summary/{room}"), &[], 1, time)
                    .await
                    .ok(),
                None => None,
            };
            return summary
                .and_then(|summary| invite_fields(room_id, event_id, &summary))
                .ok_or_else(|| format!("fetching the event failed: {error}"));
        }
        Err(error) => return Err(format!("fetching the event failed: {error}")),
    };
    let sender = event["sender"].as_str().unwrap_or_default();
    let time = lookup_time();
    let optional = |path: String| {
        let server = &server;
        async move {
            let time = time?;
            match server.get(&path, &[], 1, time).await {
                Ok(value) => Some(value),
                Err(error) => {
                    if !error.is_not_found() {
                        log::info!("push event: a name lookup failed: {error}");
                    }
                    None
                }
            }
        }
    };
    let member_path = format!("/v3/rooms/{room}/state/m.room.member/{}", segment(sender));
    let (member, name, alias) = futures_util::future::join3(
        async {
            if sender.is_empty() {
                None
            } else {
                optional(member_path).await
            }
        },
        optional(format!("/v3/rooms/{room}/state/m.room.name")),
        optional(format!("/v3/rooms/{room}/state/m.room.canonical_alias")),
    )
    .await;
    Ok(notification_fields(
        user_id,
        room_id,
        event_id,
        &event,
        member.as_ref(),
        name.as_ref(),
        alias.as_ref(),
    ))
}

fn non_empty(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

/// What a full push says about an invite, from the room's summary
/// (`/_matrix/client/v1/room_summary`) when the invitee cannot see the invite event: who
/// invited is not in it, so there is no sender. None when it is not an invite.
fn invite_fields(room_id: &str, event_id: &str, summary: &Value) -> Option<Value> {
    if summary["membership"] != "invite" {
        return None;
    }
    let mut fields = json!({
        "event_id": event_id,
        "room_id": room_id,
        "type": "m.room.member",
        "membership": "invite",
        "user_is_target": true,
        "content": { "membership": "invite" },
    });
    let room_name = non_empty(&summary["name"]).or_else(|| non_empty(&summary["canonical_alias"]));
    if let Some(room_name) = room_name {
        fields["room_name"] = room_name.into();
    }
    Some(fields)
}

/// The push gateway's notification fields for `event` (as `/rooms/{roomId}/event/{eventId}`
/// returns it), with the sender's member state and the room's name and alias state.
fn notification_fields(
    user_id: &str,
    room_id: &str,
    event_id: &str,
    event: &Value,
    member: Option<&Value>,
    name: Option<&Value>,
    alias: Option<&Value>,
) -> Value {
    let sender = event["sender"].as_str().unwrap_or_default();
    let mut fields = Map::new();
    fields.insert(
        "event_id".into(),
        event["event_id"].as_str().unwrap_or(event_id).into(),
    );
    fields.insert("room_id".into(), room_id.into());
    if let Some(kind) = event["type"].as_str() {
        fields.insert("type".into(), kind.into());
    }
    if !sender.is_empty() {
        fields.insert("sender".into(), sender.into());
        let display_name = member
            .and_then(|member| non_empty(&member["displayname"]))
            .unwrap_or(sender);
        fields.insert("sender_display_name".into(), display_name.into());
    }
    let content = match &event["content"] {
        Value::Object(content) => Value::Object(content.clone()),
        _ => json!({}),
    };
    if event["type"] == "m.room.member" {
        if let Some(membership) = content["membership"].as_str() {
            fields.insert("membership".into(), membership.into());
        }
        fields.insert(
            "user_is_target".into(),
            (event["state_key"].as_str() == Some(user_id)).into(),
        );
    }
    fields.insert("content".into(), content);
    if let Some(ts) = event["origin_server_ts"].as_u64() {
        fields.insert("origin_server_ts".into(), ts.into());
    }
    let room_name = name
        .and_then(|name| non_empty(&name["name"]))
        .or_else(|| alias.and_then(|alias| non_empty(&alias["alias"])));
    if let Some(room_name) = room_name {
        fields.insert("room_name".into(), room_name.into());
    }
    Value::Object(fields)
}

/// What the JNI call hands back: `{"event": {...}}`, or `{"error": "..."}` for the plugin's
/// log (a push service started cold has no Rust logger to write to).
fn native_answer(result: Result<String, String>) -> String {
    match result {
        Ok(fields) => format!("{{\"event\":{fields}}}"),
        Err(error) => json!({ "error": error }).to_string(),
    }
}

/// `PushEventFetcher.nativeFetchPushEvent` in the notifications plugin
/// (crates/tauri-plugin-notifications): called on the push service's thread, possibly in a
/// process the webview never started in. Blocks until the event is fetched or given up on.
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_app_tauri_notification_PushEventFetcher_nativeFetchPushEvent<
    'caller,
>(
    mut env: EnvUnowned<'caller>,
    _this: JObject<'caller>,
    store_dir: JString<'caller>,
    user_id: JString<'caller>,
    room_id: JString<'caller>,
    event_id: JString<'caller>,
) -> JObject<'caller> {
    env.with_env(|env| -> jni::errors::Result<JObject<'caller>> {
        let store_dir = store_dir.try_to_string(env)?;
        let user_id = user_id.try_to_string(env)?;
        let room_id = room_id.try_to_string(env)?;
        let event_id = event_id.try_to_string(env)?;
        let result = tauri::async_runtime::block_on(fetch_push_event(
            Path::new(&store_dir),
            &user_id,
            &room_id,
            &event_id,
        ));
        Ok(env.new_string(native_answer(result))?.into())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    #[test]
    fn ids_are_escaped_for_a_path() {
        assert_eq!(segment("!room:example.org"), "%21room%3Aexample.org");
        assert_eq!(segment("$ab+c/d="), "%24ab%2Bc%2Fd%3D");
        assert_eq!(segment("@a-b_c.d~e:x"), "%40a-b_c.d~e%3Ax");
    }

    #[test]
    fn fields_of_a_message_look_like_a_full_push() {
        let event = json!({
            "type": "m.room.message",
            "sender": "@alice:example.org",
            "event_id": "$event",
            "room_id": "!room:example.org",
            "origin_server_ts": 1_700_000_000_000u64,
            "content": { "msgtype": "m.text", "body": "hi" },
            "unsigned": { "age": 12 },
        });
        let member = json!({ "membership": "join", "displayname": "Alice" });
        let name = json!({ "name": "Kolpak" });
        let alias = json!({ "alias": "#kolpak:example.org" });
        let fields = notification_fields(
            "@bob:example.org",
            "!room:example.org",
            "$event",
            &event,
            Some(&member),
            Some(&name),
            Some(&alias),
        );
        assert_eq!(
            fields,
            json!({
                "event_id": "$event",
                "room_id": "!room:example.org",
                "type": "m.room.message",
                "sender": "@alice:example.org",
                "sender_display_name": "Alice",
                "content": { "msgtype": "m.text", "body": "hi" },
                "origin_server_ts": 1_700_000_000_000u64,
                "room_name": "Kolpak",
            })
        );
    }

    #[test]
    fn names_fall_back_like_synapse_does() {
        let event = json!({
            "type": "m.room.encrypted",
            "sender": "@alice:example.org",
            "content": { "algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "AwgA" },
        });
        // No display name: the user id. No room name: the alias.
        let member = json!({ "membership": "join", "displayname": "  " });
        let alias = json!({ "alias": "#kolpak:example.org" });
        let fields = notification_fields(
            "@bob:example.org",
            "!room:example.org",
            "$event",
            &event,
            Some(&member),
            None,
            Some(&alias),
        );
        assert_eq!(fields["sender_display_name"], "@alice:example.org");
        assert_eq!(fields["room_name"], "#kolpak:example.org");
        assert_eq!(fields["event_id"], "$event");
        assert_eq!(fields["content"]["ciphertext"], "AwgA");

        // Neither: no room name at all (the plugin has its own fallbacks), and nothing null.
        let fields = notification_fields(
            "@bob:example.org",
            "!room:example.org",
            "$event",
            &json!({ "type": "m.room.message", "sender": "@alice:example.org" }),
            None,
            None,
            None,
        );
        assert!(fields.get("room_name").is_none());
        assert_eq!(fields["content"], json!({}));
        assert!(fields
            .as_object()
            .unwrap()
            .values()
            .all(|value| !value.is_null()));
    }

    #[test]
    fn an_invite_says_who_it_is_for() {
        let event = json!({
            "type": "m.room.member",
            "sender": "@alice:example.org",
            "state_key": "@bob:example.org",
            "content": { "membership": "invite", "displayname": "Bob" },
        });
        let fields = notification_fields(
            "@bob:example.org",
            "!room:example.org",
            "$invite",
            &event,
            None,
            Some(&json!({ "name": "Party" })),
            None,
        );
        assert_eq!(fields["membership"], "invite");
        assert_eq!(fields["user_is_target"], true);
        assert_eq!(fields["content"]["membership"], "invite");
        assert_eq!(fields["room_name"], "Party");
    }

    #[test]
    fn an_invite_the_invitee_cannot_see_comes_from_the_summary() {
        let summary = json!({
            "room_id": "!room:example.org",
            "name": "Croquet",
            "membership": "invite",
            "join_rule": "invite",
        });
        let fields = invite_fields("!room:example.org", "$invite", &summary).unwrap();
        assert_eq!(
            fields,
            json!({
                "event_id": "$invite",
                "room_id": "!room:example.org",
                "type": "m.room.member",
                "membership": "invite",
                "user_is_target": true,
                "content": { "membership": "invite" },
                "room_name": "Croquet",
            })
        );
        let unnamed = json!({ "membership": "invite", "canonical_alias": "#c:example.org" });
        assert_eq!(
            invite_fields("!r:x", "$i", &unnamed).unwrap()["room_name"],
            "#c:example.org"
        );
        // Joined (the event is just gone) or not there at all: no invite to tell of.
        assert!(invite_fields("!r:x", "$i", &json!({ "membership": "join" })).is_none());
        assert!(invite_fields("!r:x", "$i", &json!({})).is_none());
    }

    #[test]
    fn the_native_answer_is_an_envelope() {
        let ok = native_answer(Ok(json!({ "type": "m.room.message" }).to_string()));
        let ok: Value = serde_json::from_str(&ok).unwrap();
        assert_eq!(ok["event"]["type"], "m.room.message");
        let failed: Value =
            serde_json::from_str(&native_answer(Err("no \"device\"".into()))).unwrap();
        assert_eq!(failed["error"], "no \"device\"");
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
    async fn gives_up_on_a_server_that_does_not_answer() {
        let (base, _) = serve(|_, _| {
            std::thread::sleep(Duration::from_secs(5));
            None
        });
        let started = Instant::now();
        let deadline = started + Duration::from_millis(800);
        let error = fetch_fields(&base, "token", "@bob:x", "!r:x", "$e", deadline)
            .await
            .unwrap_err();
        assert!(error.contains("no answer in time"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    /// The event came: slow name lookups get only the time left, and the notification goes
    /// out with the user id for a name.
    #[tokio::test]
    async fn a_slow_name_lookup_does_not_cost_the_event() {
        let (base, _) = serve(|_, line| {
            if line.contains("/event/") {
                return Some(json_response(
                    "200 OK",
                    r#"{"type":"m.room.message","sender":"@alice:x","content":{"body":"hi"}}"#,
                ));
            }
            std::thread::sleep(Duration::from_secs(3));
            None
        });
        let started = Instant::now();
        let deadline = started + Duration::from_secs(1);
        let fields = fetch_fields(&base, "token", "@bob:x", "!r:x", "$e", deadline)
            .await
            .unwrap();
        assert!(started.elapsed() < Duration::from_millis(1800));
        assert_eq!(fields["content"]["body"], "hi");
        assert_eq!(fields["sender_display_name"], "@alice:x");
        assert!(fields.get("room_name").is_none());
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
    async fn needs_a_notification_device() {
        let base = std::env::temp_dir().join(format!("kolpak-push-fetch-{}", std::process::id()));
        let error = fetch_push_event(&base, "@bob:example.org", "!r:x", "$e")
            .await
            .unwrap_err();
        assert!(error.contains("notification device"), "{error}");
    }

    // End-to-end against a real homeserver, like the notification device's tests:
    // `KOLPAK_TEST_HOMESERVER=http://127.0.0.1:8008 KOLPAK_TEST_SERVER_NAME=localhost
    //  cargo test push_fetch -- --ignored` (a Synapse with open registration).

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    async fn call(
        homeserver: &str,
        method: reqwest::Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> Value {
        let client = reqwest::Client::new();
        let mut request = client.request(
            method.clone(),
            format!("{homeserver}/_matrix/client/v3{path}"),
        );
        if let Some(body) = body {
            request = request
                .header("Content-Type", "application/json")
                .body(body.to_string());
        }
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        assert!(status.is_success(), "{method} {path}: {status} {text}");
        serde_json::from_str(&text).unwrap()
    }

    async fn register(homeserver: &str, user: &str, password: &str) -> String {
        let body =
            json!({ "username": user, "password": password, "auth": { "type": "m.login.dummy" } });
        let response = call(
            homeserver,
            reqwest::Method::POST,
            "/register",
            None,
            Some(body),
        )
        .await;
        response["access_token"].as_str().unwrap().to_owned()
    }

    fn server_name(homeserver: &str) -> String {
        std::env::var("KOLPAK_TEST_SERVER_NAME").unwrap_or_else(|_| {
            homeserver
                .trim_start_matches("http://")
                .trim_start_matches("https://")
                .to_owned()
        })
    }

    async fn send(homeserver: &str, token: &str, room: &str, kind: &str, content: Value) -> String {
        let path = format!(
            "/rooms/{}/send/{kind}/t{}",
            segment(room),
            now_ms() + rand_suffix()
        );
        let sent = call(
            homeserver,
            reqwest::Method::PUT,
            &path,
            Some(token),
            Some(content),
        )
        .await;
        sent["event_id"].as_str().unwrap().to_owned()
    }

    fn rand_suffix() -> u64 {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        NEXT.fetch_add(1, Ordering::SeqCst) as u64
    }

    /// Bob's phone gets an event-id-only push for Alice's message and fetches what a full push
    /// would have said, with the notification device's session: plain and encrypted messages,
    /// names from the room's name or alias, an invite, and an event that is not there.
    #[tokio::test]
    #[ignore = "needs a homeserver with open registration"]
    async fn fetches_an_event_named_only_by_id() {
        let homeserver = std::env::var("KOLPAK_TEST_HOMESERVER").unwrap();
        let tag = now_ms();
        let (alice_name, bob_name, password) =
            (format!("pfa{tag}"), format!("pfb{tag}"), "pass-word-1");
        let alice = register(&homeserver, &alice_name, password).await;
        let bob = register(&homeserver, &bob_name, password).await;
        let server = server_name(&homeserver);
        let (alice_id, bob_id) = (
            format!("@{alice_name}:{server}"),
            format!("@{bob_name}:{server}"),
        );
        let base = std::env::temp_dir().join(format!("kolpak-push-fetch-test-{tag}"));
        crate::notify_device::login(&base, &homeserver, &bob_id, Some(password), None)
            .await
            .unwrap();

        call(
            &homeserver,
            reqwest::Method::PUT,
            &format!("/profile/{}/displayname", segment(&alice_id)),
            Some(&alice),
            Some(json!({ "displayname": "Alice Liddell" })),
        )
        .await;
        let created = call(
            &homeserver,
            reqwest::Method::POST,
            "/createRoom",
            Some(&alice),
            Some(json!({ "name": "Tea party", "invite": [bob_id] })),
        )
        .await;
        let room = created["room_id"].as_str().unwrap().to_owned();
        call(
            &homeserver,
            reqwest::Method::POST,
            &format!("/join/{}", segment(&room)),
            Some(&bob),
            Some(json!({})),
        )
        .await;

        let message = send(
            &homeserver,
            &alice,
            &room,
            "m.room.message",
            json!({ "msgtype": "m.text", "body": "fetched by id" }),
        )
        .await;
        let fields: Value = serde_json::from_str(
            &fetch_push_event(&base, &bob_id, &room, &message)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(fields["type"], "m.room.message");
        assert_eq!(fields["event_id"], message.as_str());
        assert_eq!(fields["room_id"], room.as_str());
        assert_eq!(fields["sender"], alice_id.as_str());
        assert_eq!(fields["sender_display_name"], "Alice Liddell");
        assert_eq!(fields["room_name"], "Tea party");
        assert_eq!(fields["content"]["body"], "fetched by id");
        assert!(fields["origin_server_ts"].as_u64().unwrap() > 0);

        // Encrypted: handed over as it is, to be decrypted by the usual path.
        let encrypted_content = json!({
            "algorithm": "m.megolm.v1.aes-sha2",
            "ciphertext": "AwgAEnAciphertext",
            "session_id": "abc+def/ghi",
            "sender_key": "senderkey",
            "device_id": "ALICEDEV",
        });
        let encrypted = send(
            &homeserver,
            &alice,
            &room,
            "m.room.encrypted",
            encrypted_content.clone(),
        )
        .await;
        let fields: Value = serde_json::from_str(
            &fetch_push_event(&base, &bob_id, &room, &encrypted)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(fields["type"], "m.room.encrypted");
        assert_eq!(fields["content"], encrypted_content);
        assert_eq!(fields["sender_display_name"], "Alice Liddell");

        // A room without a name: its alias, as in a full push.
        let created = call(
            &homeserver,
            reqwest::Method::POST,
            "/createRoom",
            Some(&alice),
            Some(json!({ "room_alias_name": format!("pf{tag}"), "invite": [bob_id] })),
        )
        .await;
        let aliased = created["room_id"].as_str().unwrap().to_owned();
        call(
            &homeserver,
            reqwest::Method::POST,
            &format!("/join/{}", segment(&aliased)),
            Some(&bob),
            Some(json!({})),
        )
        .await;
        let in_aliased = send(
            &homeserver,
            &alice,
            &aliased,
            "m.room.message",
            json!({ "msgtype": "m.text", "body": "by alias" }),
        )
        .await;
        let fields: Value = serde_json::from_str(
            &fetch_push_event(&base, &bob_id, &aliased, &in_aliased)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(fields["room_name"], format!("#pf{tag}:{server}"));

        // Not there (or not visible): the server's reason.
        let error = fetch_push_event(&base, &bob_id, &room, "$nope")
            .await
            .unwrap_err();
        assert!(error.contains("M_NOT_FOUND"), "{error}");

        crate::notify_device::logout(&base, &bob_id).await.unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }

    /// An invite reaches a phone that is not in the room yet. Synapse does not show the
    /// invitee the invite event before they join, so the room's summary says it is an invite,
    /// and to which room (who invited is not in it).
    #[tokio::test]
    #[ignore = "needs a homeserver with open registration"]
    async fn fetches_an_invite_before_joining() {
        let homeserver = std::env::var("KOLPAK_TEST_HOMESERVER").unwrap();
        let tag = now_ms();
        let (alice_name, bob_name, password) =
            (format!("pia{tag}"), format!("pib{tag}"), "pass-word-1");
        let alice = register(&homeserver, &alice_name, password).await;
        let bob = register(&homeserver, &bob_name, password).await;
        let server = server_name(&homeserver);
        let bob_id = format!("@{bob_name}:{server}");
        let base = std::env::temp_dir().join(format!("kolpak-push-invite-test-{tag}"));
        crate::notify_device::login(&base, &homeserver, &bob_id, Some(password), None)
            .await
            .unwrap();
        let created = call(
            &homeserver,
            reqwest::Method::POST,
            "/createRoom",
            Some(&alice),
            Some(json!({ "name": "Croquet", "invite": [bob_id] })),
        )
        .await;
        let room = created["room_id"].as_str().unwrap().to_owned();
        let state = call(
            &homeserver,
            reqwest::Method::GET,
            &format!("/rooms/{}/state", segment(&room)),
            Some(&alice),
            None,
        )
        .await;
        let invite = state
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["type"] == "m.room.member" && event["state_key"] == bob_id.as_str())
            .unwrap()["event_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let fields: Value = serde_json::from_str(
            &fetch_push_event(&base, &bob_id, &room, &invite)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(fields["type"], "m.room.member");
        assert_eq!(fields["membership"], "invite");
        assert_eq!(fields["user_is_target"], true);
        assert_eq!(fields["content"]["membership"], "invite");
        assert_eq!(fields["room_name"], "Croquet");
        assert_eq!(fields["event_id"], invite.as_str());

        // Once joined, the room's own events are back to being fetched as they are.
        let joined = call(
            &homeserver,
            reqwest::Method::POST,
            &format!("/join/{}", segment(&room)),
            Some(&bob),
            Some(json!({})),
        )
        .await;
        assert_eq!(joined["room_id"], room.as_str());
        let fields: Value = serde_json::from_str(
            &fetch_push_event(&base, &bob_id, &room, &invite)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(fields["sender"], format!("@{alice_name}:{server}").as_str());
        assert_eq!(fields["membership"], "invite");
        crate::notify_device::logout(&base, &bob_id).await.unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }
}
