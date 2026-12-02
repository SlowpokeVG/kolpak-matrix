//! Kolpak: a notification device, so a push is decrypted natively even when the room key
//! reached the phone while the app slept.
//!
//! The way Element X does it (matrix-rust-sdk's `NotificationClient`): when the event in a
//! push cannot be decrypted, run a short "encryption sync" that fetches to-device messages,
//! which carry the room keys, and try again. Element shares one crypto store between the app
//! and the notification code. Kolpak's app keeps its crypto in the webview (wasm, IndexedDB),
//! which native code cannot share, and Sable's attempt to move the whole client's crypto to
//! native code was rolled back within weeks. So the native side gets a device of its own on
//! the same account, "Kolpak notifications": senders share room keys with every device of
//! the account, so this one receives them too, in its own to-device inbox, into its own
//! store. Nothing is shared with the webview's device, so nothing can be corrupted, and the
//! main encryption is untouched. The webview cross-signs the device so it counts as verified.
//!
//! The device only receives: it uploads its keys, syncs to-device messages when a push needs
//! a key (`decrypt_event`), and never sends messages. Its session (homeserver, access token,
//! sync token) sits in app-private storage next to its crypto store, like the webview's own.
//!
//! Its requests run when a push comes, often after the phone slept for a while, on whatever
//! network it woke up on, with the push service's thread waiting. So they are made to cope:
//! connections are not reused across pushes (`http`), a request that got no answer is sent
//! again within the push's time budget (`send_retrying`), one failed sync does not end the
//! attempt, and errors carry their whole chain of causes (`error_chain`).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use matrix_sdk::ruma::api::client::sync::sync_events::DeviceLists;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{OneTimeKeyAlgorithm, RoomId, UInt, UserId};
use matrix_sdk_crypto::types::events::room::encrypted::EncryptedEvent;
use matrix_sdk_crypto::vodozemac::megolm::DecryptionError;
use matrix_sdk_crypto::{
    DecryptionSettings, EncryptionSyncChanges, MegolmError, OlmMachine, TrustRequirement,
};
use matrix_sdk_sqlite::SqliteCryptoStore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri_plugin_http::reqwest;

use crate::matrix_crypto::requests;
use crate::matrix_crypto::wasm_enums::request_type;
use crate::push_journal::{Failure, FailureKind};

const DIR: &str = "kolpak-notify";
const SESSION_FILE: &str = "session.json";
const STORE_FILE: &str = "crypto.sqlite3";
pub const DEVICE_NAME: &str = "Kolpak notifications";
/// Only what carries keys: no rooms, presence or account data.
const SYNC_FILTER: &str =
    r#"{"room":{"rooms":[]},"presence":{"types":[]},"account_data":{"types":[]}}"#;

/// What is kept about the device between runs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    homeserver: String,
    user_id: String,
    device_id: String,
    access_token: String,
    next_batch: Option<String>,
    last_sync_at: Option<u64>,
    last_error: Option<String>,
    /// Room keys this device received, all told.
    keys_received: u64,
}

/// For the notification settings.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyDeviceStatus {
    pub device_id: String,
    pub last_sync_at: Option<u64>,
    pub last_error: Option<String>,
    pub keys_received: u64,
}

struct Device {
    dir: PathBuf,
    machine: Arc<OlmMachine>,
    /// One sync at a time; holds the session, whose sync token each sync advances.
    session: tokio::sync::Mutex<Session>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn device_dir(base: &Path, user_id: &str) -> PathBuf {
    let account = user_id.replace(['/', ':', '|', '\\', '<', '>', '"', '?', '*'], "_");
    base.join(DIR).join(account)
}

fn devices() -> &'static Mutex<HashMap<PathBuf, Arc<Device>>> {
    static DEVICES: OnceLock<Mutex<HashMap<PathBuf, Arc<Device>>>> = OnceLock::new();
    DEVICES.get_or_init(Default::default)
}

// --- Requests ----------------------------------------------------------------------------

/// A request on its own takes at most this, less when its operation has less time left.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// Waits before sending again a request that got no answer (or "later"): at most three
/// more tries.
const BACKOFF: [Duration; 3] = [
    Duration::from_millis(500),
    Duration::from_millis(1500),
    Duration::from_millis(3000),
];
/// A rate limit is waited out only when it is this short.
const MAX_RATE_LIMIT_WAIT: Duration = Duration::from_secs(5);
/// Not worth starting a request with less time than this left.
const MIN_TRY: Duration = Duration::from_millis(800);
/// Connections serve one burst of requests: reused only while used at least this often.
const REUSE_FOR: Duration = Duration::from_secs(15);
/// Signing in and the app's light syncs: nobody waits on a thread, but nothing hangs forever.
const APP_BUDGET: Duration = Duration::from_secs(60);
const LOGOUT_BUDGET: Duration = Duration::from_secs(10);
/// The last sync of a push waits this long for a key still on its way, when there is time.
const LAST_SYNC_WAIT_MS: u64 = 3000;

/// The time an operation has, all its requests and their retries together. A push's whole
/// native attempt has one (`push_keys::PUSH_BUDGET`): the push service's thread waits for it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Budget {
    deadline: Instant,
}

impl Budget {
    pub(crate) fn new(total: Duration) -> Self {
        Self {
            deadline: Instant::now() + total,
        }
    }

    pub(crate) fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }
}

/// An operation's budget, and how many of its requests had to be sent again.
#[derive(Debug)]
pub(crate) struct Net {
    pub(crate) budget: Budget,
    pub(crate) retries: u32,
}

impl Net {
    pub(crate) fn new(budget: Budget) -> Self {
        Self { budget, retries: 0 }
    }
}

/// When a request that got no answer may be sent again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resend {
    /// Whenever: GETs, and Matrix requests that do no harm twice (sync, key upload and query).
    Idempotent,
    /// Only when it cannot have reached the server (the connection failed): a login.
    IfUnsent,
}

struct Pooled {
    client: reqwest::Client,
    used_at: SystemTime,
}

fn pooled() -> &'static Mutex<Option<Pooled>> {
    static POOLED: OnceLock<Mutex<Option<Pooled>>> = OnceLock::new();
    POOLED.get_or_init(Default::default)
}

fn build_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        // Requests sent without a budget (best effort, tests) still end.
        .timeout(Duration::from_secs(25))
        .pool_idle_timeout(REUSE_FOR)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// The client for the next request. Kolpak: connections are reused within one burst of
/// requests only. Between pushes the phone sleeps, and a kept-alive connection that the
/// server or a NAT dropped meanwhile fails the next request ("error sending request"). The
/// pool's own idle timeout counts monotonic time, which stops while Android is suspended, so
/// the whole client is replaced when the wall clock says it sat unused (or ran backwards).
pub(crate) fn http() -> reqwest::Client {
    let mut slot = pooled().lock().unwrap_or_else(PoisonError::into_inner);
    let now = SystemTime::now();
    if !slot
        .as_ref()
        .is_some_and(|pooled| reusable(pooled.used_at, now))
    {
        *slot = None;
    }
    let pooled = slot.get_or_insert_with(|| Pooled {
        client: build_client(),
        used_at: now,
    });
    pooled.used_at = now;
    pooled.client.clone()
}

/// Whether a client last used at `used_at` may serve a request at `now`: by the wall clock,
/// not long ago (and not in the future: a clock set back).
fn reusable(used_at: SystemTime, now: SystemTime) -> bool {
    now.duration_since(used_at)
        .is_ok_and(|idle| idle <= REUSE_FOR)
}

/// A request just finished: its connection may serve the next one.
fn touch_http() {
    if let Some(pooled) = pooled()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
    {
        pooled.used_at = SystemTime::now();
    }
}

/// A request got no answer: the other pooled connections may be just as dead.
fn forget_connections() {
    *pooled().lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// An error with its causes, "a: b: c", so a failure says whether it was DNS, the
/// connection, TLS or the server (reqwest alone says only "error sending request"). URLs lose
/// their query: the sync token and the filter are noise.
pub(crate) fn error_chain(error: &dyn std::error::Error) -> String {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let text = cause.to_string();
        // Some errors repeat their cause in their own message.
        if !text.is_empty() && !message.contains(&text) {
            message.push_str(": ");
            message.push_str(&text);
        }
        source = cause.source();
    }
    strip_queries(&message)
}

/// `https://host/path?since=…` → `https://host/path`, wherever a URL appears in the text.
pub(crate) fn strip_queries(text: &str) -> String {
    static QUERY: OnceLock<regex::Regex> = OnceLock::new();
    let query = QUERY.get_or_init(|| {
        regex::Regex::new(r"(https?://[^\s?#()]+)[?#][^\s()]*").expect("a valid pattern")
    });
    query.replace_all(text, "$1").into_owned()
}

/// How one try of a request ended.
#[derive(Debug)]
enum Tried {
    /// An answer for the caller: success, or an error that will not change by asking again.
    Answer(u16, String),
    /// "Later": 429 (with how long to wait, when it says) or 5xx.
    Later {
        status: u16,
        body: String,
        wait: Option<Duration>,
    },
    /// No answer. `unsent`: the connection failed, so the server cannot have seen the
    /// request. `transient`: another try may get through.
    NoAnswer {
        unsent: bool,
        transient: bool,
        error: String,
    },
}

fn is_server_error(status: u16) -> bool {
    (500..600).contains(&status) && status != 501
}

/// `retry_after_ms` of a Matrix rate-limit error.
fn retry_after_ms(body: &str) -> Option<Duration> {
    serde_json::from_str::<Value>(body).ok()?["retry_after_ms"]
        .as_u64()
        .map(Duration::from_millis)
}

/// The try's answer, sorted. 429 is told apart for any request, as the server did nothing.
fn answered(status: u16, body: String, retry_after: Option<Duration>) -> Tried {
    if status == 429 {
        let wait = retry_after_ms(&body).or(retry_after);
        Tried::Later { status, body, wait }
    } else if is_server_error(status) {
        Tried::Later {
            status,
            body,
            wait: None,
        }
    } else {
        Tried::Answer(status, body)
    }
}

fn no_answer(mut error: reqwest::Error) -> Tried {
    if let Some(url) = error.url_mut() {
        url.set_query(None);
    }
    let unsent = error.is_connect();
    let transient = unsent || error.is_timeout() || error.is_request() || error.is_body();
    Tried::NoAnswer {
        unsent,
        transient,
        error: error_chain(&error),
    }
}

/// Whether to try again, and after how long: after `retries` retries, with `left` of the
/// budget. None to stop.
fn next_try(tried: &Tried, resend: Resend, retries: usize, left: Duration) -> Option<Duration> {
    let backoff = *BACKOFF.get(retries)?;
    let wait = match tried {
        Tried::Answer(..) => return None,
        Tried::Later {
            status: 429, wait, ..
        } => match wait {
            Some(wait) if *wait > MAX_RATE_LIMIT_WAIT => return None,
            Some(wait) => *wait,
            None => backoff,
        },
        // A 5xx may come after the server did the work.
        Tried::Later { .. } if resend == Resend::IfUnsent => return None,
        Tried::Later { .. } => backoff,
        Tried::NoAnswer {
            unsent, transient, ..
        } => {
            if !transient || (!unsent && resend == Resend::IfUnsent) {
                return None;
            }
            backoff
        }
    };
    (wait + MIN_TRY <= left).then_some(wait)
}

/// The caller's answer, or the failure of the last try.
fn finish(tried: Tried, retries: usize) -> Result<(u16, String), Failure> {
    let tries = if retries > 0 {
        format!(" ({} tries)", retries + 1)
    } else {
        String::new()
    };
    match tried {
        Tried::Answer(status, body) => Ok((status, body)),
        Tried::Later { status, body, .. } => Err(Failure::network(format!(
            "{}{tries}",
            matrix_error(status, &body)
        ))),
        Tried::NoAnswer {
            transient, error, ..
        } => Err(Failure::new(
            if transient {
                FailureKind::Network
            } else {
                FailureKind::Other
            },
            format!("{error}{tries}"),
        )),
    }
}

async fn try_once(
    request: reqwest::RequestBuilder,
    token: Option<&str>,
    timeout: Duration,
) -> Tried {
    let request = match token {
        Some(token) => request.bearer_auth(token),
        None => request,
    };
    let response = match request.timeout(timeout).send().await {
        Ok(response) => response,
        Err(error) => {
            forget_connections();
            return no_answer(error);
        }
    };
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(Duration::from_secs);
    match response.text().await {
        Ok(body) => {
            touch_http();
            answered(status, body, retry_after)
        }
        Err(error) => {
            forget_connections();
            no_answer(error)
        }
    }
}

/// Send a request, built afresh for each try, and send it again while it may get through
/// a moment later: no answer (the connection failed or dropped, a timeout), "later" (5xx,
/// and 429 with a short wait), after 0.5, 1.5 and 3 s, all within the operation's budget.
/// Other answers come back as they are, for the caller to read.
pub(crate) async fn send_retrying(
    net: &mut Net,
    resend: Resend,
    token: Option<&str>,
    build: impl Fn(&reqwest::Client) -> reqwest::RequestBuilder,
) -> Result<(u16, String), Failure> {
    let mut retries = 0;
    loop {
        let left = net.budget.remaining();
        if retries == 0 && left < MIN_TRY {
            return Err(Failure::network("no time left to send the request"));
        }
        let tried = try_once(build(&http()), token, left.min(REQUEST_TIMEOUT)).await;
        match next_try(&tried, resend, retries, net.budget.remaining()) {
            Some(wait) => {
                tokio::time::sleep(wait).await;
                retries += 1;
                net.retries += 1;
            }
            None => return finish(tried, retries),
        }
    }
}

fn read_session(dir: &Path) -> Option<Session> {
    std::fs::read(dir.join(SESSION_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

fn write_session(dir: &Path, session: &Session) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec(session).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!("{SESSION_FILE}.tmp"));
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dir.join(SESSION_FILE)).map_err(|e| e.to_string())
}

fn api(homeserver: &str, path: &str) -> String {
    format!(
        "{}/_matrix/client/v3{path}",
        homeserver.trim_end_matches('/')
    )
}

fn matrix_error(status: u16, body: &str) -> String {
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    match (parsed["errcode"].as_str(), parsed["error"].as_str()) {
        (Some(code), Some(message)) => format!("{code}: {message}"),
        (Some(code), None) => code.to_owned(),
        _ => format!("HTTP {status}"),
    }
}

async fn open_device(base: &Path, user_id: &str) -> Result<Option<Arc<Device>>, String> {
    let dir = device_dir(base, user_id);
    if let Some(device) = devices().lock().map_err(|e| e.to_string())?.get(&dir) {
        return Ok(Some(Arc::clone(device)));
    }
    let Some(session) = read_session(&dir) else {
        return Ok(None);
    };
    let user: &UserId = session
        .user_id
        .as_str()
        .try_into()
        .map_err(|e| format!("bad user id: {e}"))?;
    let store = SqliteCryptoStore::open(dir.join(STORE_FILE), None)
        .await
        .map_err(|e| format!("opening the notification device's store failed: {e}"))?;
    let machine = OlmMachine::with_store(
        user,
        session.device_id.as_str().into(),
        Arc::new(store),
        None,
    )
    .await
    .map_err(|e| format!("opening the notification device failed: {e}"))?;
    // It only receives: never ask other devices for keys.
    machine.set_room_key_requests_enabled(false);
    let device = Arc::new(Device {
        dir: dir.clone(),
        machine: Arc::new(machine),
        session: tokio::sync::Mutex::new(session),
    });
    let mut cache = devices().lock().map_err(|e| e.to_string())?;
    Ok(Some(Arc::clone(cache.entry(dir).or_insert(device))))
}

/// Send what the crypto machine wants sent that a receive-only device needs: its keys
/// (upload) and other devices' keys (query). Everything else stays queued.
async fn send_outgoing(
    machine: &OlmMachine,
    session: &Session,
    net: &mut Net,
) -> Result<(), Failure> {
    let list = requests::outgoing_requests(machine).await?;
    for entry in list.as_array().into_iter().flatten() {
        let kind = entry["type"].as_u64().unwrap_or(u64::MAX) as u8;
        let path = match kind {
            request_type::KEYS_UPLOAD => "/keys/upload",
            request_type::KEYS_QUERY => "/keys/query",
            _ => continue,
        };
        let body = entry["body"].as_str().unwrap_or("{}").to_owned();
        let url = api(&session.homeserver, path);
        let (status, response) = send_retrying(
            net,
            Resend::Idempotent,
            Some(&session.access_token),
            |client| {
                client
                    .post(&url)
                    .header("Content-Type", "application/json")
                    .body(body.clone())
            },
        )
        .await
        .map_err(|failure| failure.context(path))?;
        if status != 200 {
            return Err(Failure::other(format!(
                "{path}: {}",
                matrix_error(status, &response)
            )));
        }
        requests::mark_request_sent(
            machine,
            &json!({ "requestId": entry["id"], "requestType": kind, "response": response }),
        )
        .await?;
    }
    Ok(())
}

/// The server hands out to-device messages in batches (Synapse: 100 a sync); a full batch
/// means more are waiting.
const TO_DEVICE_BATCH: usize = 100;
/// Batches fetched in one go when a backlog waits (the device was not synced for a while).
const MAX_BACKLOG_ROUNDS: usize = 10;

/// What one sync brought.
#[derive(Debug, Default)]
struct Synced {
    /// Room keys among its to-device messages.
    keys: usize,
    /// To-device messages (a full batch means more wait).
    messages: usize,
    /// Uploading keys or querying devices afterwards failed: worth knowing, but the room keys
    /// that came are in the store all the same.
    outgoing: Option<Failure>,
}

/// One sync of to-device messages, device lists and key counts, fed to the machine.
async fn sync_once(device: &Device, timeout_ms: u64, net: &mut Net) -> Result<Synced, Failure> {
    // Another sync of the device (the app's light one) holds the session meanwhile; waiting
    // for it counts against the budget too.
    let Ok(mut session) = tokio::time::timeout(net.budget.remaining(), device.session.lock()).await
    else {
        return Err(Failure::other(
            "sync: another sync of the device took all the time",
        ));
    };
    let result = sync_locked(device, &mut session, timeout_ms, net).await;
    match &result {
        Ok(synced) => {
            session.last_sync_at = Some(now_ms());
            session.last_error = synced
                .outgoing
                .as_ref()
                .map(|failure| failure.message.clone());
            session.keys_received += synced.keys as u64;
        }
        Err(failure) => session.last_error = Some(failure.message.clone()),
    }
    let _ = write_session(&device.dir, &session);
    result
}

/// Sync until the to-device backlog is drained (or `MAX_BACKLOG_ROUNDS`).
async fn sync_backlog(device: &Device, net: &mut Net) -> Result<(), Failure> {
    for _ in 0..MAX_BACKLOG_ROUNDS {
        // Batches one after another on purpose.
        let synced = sync_once(device, 0, net).await?;
        if let Some(failure) = synced.outgoing {
            return Err(failure);
        }
        if synced.messages < TO_DEVICE_BATCH {
            break;
        }
    }
    Ok(())
}

async fn sync_locked(
    device: &Device,
    session: &mut Session,
    timeout_ms: u64,
    net: &mut Net,
) -> Result<Synced, Failure> {
    let mut query = vec![
        ("filter", SYNC_FILTER.to_owned()),
        ("timeout", timeout_ms.to_string()),
        ("set_presence", "offline".to_owned()),
    ];
    if let Some(since) = &session.next_batch {
        query.push(("since", since.clone()));
    }
    let url = api(&session.homeserver, "/sync");
    let (status, body) = send_retrying(
        net,
        Resend::Idempotent,
        Some(&session.access_token),
        |client| client.get(&url).query(&query),
    )
    .await
    .map_err(|failure| failure.context("sync"))?;
    if status != 200 {
        return Err(Failure::other(format!(
            "sync: {}",
            matrix_error(status, &body)
        )));
    }
    let sync: Value =
        serde_json::from_str(&body).map_err(|e| Failure::other(format!("sync: bad json: {e}")))?;

    let to_device_count = sync["to_device"]["events"].as_array().map_or(0, Vec::len);
    let to_device_events: Vec<Raw<_>> = sync["to_device"]["events"]
        .as_array()
        .map(|events| {
            events
                .iter()
                .filter_map(|event| serde_json::from_value(event.clone()).ok())
                .collect()
        })
        .unwrap_or_default();
    let users = |key: &str| -> Vec<matrix_sdk::ruma::OwnedUserId> {
        sync["device_lists"][key]
            .as_array()
            .map(|ids| {
                ids.iter()
                    .filter_map(|id| UserId::parse(id.as_str()?).ok())
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut device_lists = DeviceLists::new();
    device_lists.changed = users("changed");
    device_lists.left = users("left");
    let key_counts: BTreeMap<OneTimeKeyAlgorithm, UInt> = sync["device_one_time_keys_count"]
        .as_object()
        .map(|counts| {
            counts
                .iter()
                .filter_map(|(alg, count)| {
                    Some((
                        OneTimeKeyAlgorithm::from(alg.as_str()),
                        UInt::try_from(count.as_u64()?).ok()?,
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let fallback_keys: Option<Vec<OneTimeKeyAlgorithm>> = sync["device_unused_fallback_key_types"]
        .as_array()
        .map(|keys| {
            keys.iter()
                .filter_map(Value::as_str)
                .map(OneTimeKeyAlgorithm::from)
                .collect()
        });
    let next_batch = sync["next_batch"].as_str().map(str::to_owned);

    let (_, room_keys) = device
        .machine
        .receive_sync_changes(
            EncryptionSyncChanges {
                to_device_events,
                changed_devices: &device_lists,
                one_time_keys_counts: &key_counts,
                unused_fallback_keys: fallback_keys.as_deref(),
                next_batch_token: next_batch.clone(),
            },
            &decryption_settings(),
        )
        .await
        .map_err(|e| Failure::other(format!("processing the sync failed: {e}")))?;
    if next_batch.is_some() {
        session.next_batch = next_batch;
    }
    let outgoing = send_outgoing(&device.machine, session, net).await.err();
    Ok(Synced {
        keys: room_keys.len(),
        messages: to_device_count,
        outgoing,
    })
}

fn decryption_settings() -> DecryptionSettings {
    DecryptionSettings {
        sender_device_trust_requirement: TrustRequirement::Untrusted,
    }
}

/// A decryption error, as a missing key when the key is what is missing (none at all, or
/// one that starts after the message).
pub(crate) fn megolm_failure(error: MegolmError) -> Failure {
    let kind = match &error {
        MegolmError::MissingRoomKey(_)
        | MegolmError::Decryption(DecryptionError::UnknownMessageIndex(..)) => {
            FailureKind::MissingKey
        }
        _ => FailureKind::Other,
    };
    Failure::new(kind, error.to_string())
}

async fn try_decrypt(
    machine: &OlmMachine,
    room: &RoomId,
    event: &Raw<EncryptedEvent>,
) -> Result<String, Failure> {
    machine
        .decrypt_room_event(event, room, &decryption_settings())
        .await
        .map(|decrypted| decrypted.event.json().get().to_owned())
        .map_err(megolm_failure)
}

/// What the notification device did for a push, for the journal.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct DeviceReport {
    /// The key was in its store before any sync (an earlier sync brought it).
    pub(crate) had_key: bool,
    /// Syncs that came back, and the room keys they brought.
    pub(crate) syncs: u32,
    pub(crate) keys: usize,
    /// Requests sent again after getting no answer.
    pub(crate) retries: u32,
}

impl DeviceReport {
    fn add(&mut self, synced: &Synced) {
        self.syncs += 1;
        self.keys += synced.keys;
    }

    /// "2 syncs, 1 room key, 1 request resent", or nothing when it did nothing.
    pub(crate) fn detail(&self) -> Option<String> {
        let count =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut parts = Vec::new();
        if self.had_key {
            parts.push("had the key already".to_owned());
        }
        if self.syncs > 0 {
            parts.push(count(self.syncs as usize, "sync", "syncs"));
            parts.push(count(self.keys, "room key", "room keys"));
        }
        if self.retries > 0 {
            parts.push(count(
                self.retries as usize,
                "request resent",
                "requests resent",
            ));
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

/// Decrypt a push's event with the notification device, syncing its keys when it does not
/// have the one needed: at once, then once more waiting a little for a key still on its way,
/// all within `budget`. `report` says what it did.
pub(crate) async fn decrypt_event(
    base: &Path,
    user_id: &str,
    room_id: &str,
    event_json: &str,
    budget: Budget,
    report: &mut DeviceReport,
) -> Result<String, Failure> {
    let device = open_device(base, user_id)
        .await?
        .ok_or_else(|| Failure::other("no notification device"))?;
    let room: &RoomId = room_id
        .try_into()
        .map_err(|e| Failure::other(format!("bad room id: {e}")))?;
    let event: Raw<EncryptedEvent> =
        serde_json::from_str(event_json).map_err(|e| Failure::other(format!("bad event: {e}")))?;
    if let Ok(clear) = try_decrypt(&device.machine, room, &event).await {
        report.had_key = true;
        return Ok(clear);
    }
    let mut net = Net::new(budget);
    let result = sync_and_decrypt(&device, room, &event, &mut net, report).await;
    report.retries = net.retries;
    result
}

/// Whatever is waiting first (a backlog if the device was not synced for a while), then
/// once more giving a key still on its way a few seconds. A sync that fails does not end it:
/// the next one may get through, and one before may have brought the key already.
async fn sync_and_decrypt(
    device: &Device,
    room: &RoomId,
    event: &Raw<EncryptedEvent>,
    net: &mut Net,
    report: &mut DeviceReport,
) -> Result<String, Failure> {
    let mut sync_failure = None;
    for _ in 0..MAX_BACKLOG_ROUNDS {
        match sync_once(device, 0, net).await {
            Ok(synced) => {
                report.add(&synced);
                sync_failure = None;
                if synced.messages < TO_DEVICE_BATCH {
                    break;
                }
            }
            Err(failure) => {
                sync_failure = Some(failure);
                break;
            }
        }
    }
    if let Ok(clear) = try_decrypt(&device.machine, room, event).await {
        return Ok(clear);
    }
    if let Some(wait_ms) = last_sync_wait(net.budget.remaining(), sync_failure.is_some()) {
        match sync_once(device, wait_ms, net).await {
            Ok(synced) => {
                report.add(&synced);
                sync_failure = None;
            }
            Err(failure) => sync_failure = Some(failure),
        }
    }
    match (
        try_decrypt(&device.machine, room, event).await,
        sync_failure,
    ) {
        (Ok(clear), _) => Ok(clear),
        // The key could not come: the sync did not get through.
        (Err(_), Some(failure)) => Err(failure),
        (Err(failure), None) => Err(failure),
    }
}

/// How long the last sync of a push waits for a key on its way: the full wait when there is
/// time for it; no wait, only to try once more, when the syncs before failed; else no sync.
fn last_sync_wait(left: Duration, failed_before: bool) -> Option<u64> {
    if left >= Duration::from_millis(LAST_SYNC_WAIT_MS) + MIN_TRY * 2 {
        Some(LAST_SYNC_WAIT_MS)
    } else if failed_before && left >= MIN_TRY * 2 {
        Some(0)
    } else {
        None
    }
}

/// A light sync while the app runs, so the device's to-device backlog stays short and its
/// one-time keys stay topped up. Nothing to do without a device.
pub async fn sync_now(base: &Path, user_id: &str) -> Result<(), String> {
    match open_device(base, user_id).await? {
        Some(device) => sync_backlog(&device, &mut Net::new(Budget::new(APP_BUDGET)))
            .await
            .map_err(|failure| failure.message),
        None => Ok(()),
    }
}

/// Sign the device in (with a password or a login token from the app's own session),
/// upload its keys and take a first sync. Replaces a device signed in before.
pub async fn login(
    base: &Path,
    homeserver: &str,
    user_id: &str,
    password: Option<&str>,
    login_token: Option<&str>,
) -> Result<String, String> {
    let body = match (login_token, password) {
        (Some(token), _) => json!({
            "type": "m.login.token",
            "token": token,
            "initial_device_display_name": DEVICE_NAME,
        }),
        (None, Some(password)) => json!({
            "type": "m.login.password",
            "identifier": { "type": "m.id.user", "user": user_id },
            "password": password,
            "initial_device_display_name": DEVICE_NAME,
        }),
        (None, None) => return Err("a password or a login token is needed".into()),
    }
    .to_string();
    let mut net = Net::new(Budget::new(APP_BUDGET));
    let url = api(homeserver, "/login");
    // Sent again only when it cannot have arrived: a second login would be a second device.
    let (status, response) = send_retrying(&mut net, Resend::IfUnsent, None, |client| {
        client
            .post(&url)
            .header("Content-Type", "application/json")
            .body(body.clone())
    })
    .await
    .map_err(|failure| format!("login: {failure}"))?;
    if status != 200 {
        return Err(format!("login: {}", matrix_error(status, &response)));
    }
    let response: Value = serde_json::from_str(&response).map_err(|e| e.to_string())?;
    let (Some(token), Some(device_id), Some(logged_in_as)) = (
        response["access_token"].as_str(),
        response["device_id"].as_str(),
        response["user_id"].as_str(),
    ) else {
        return Err("login: the server's answer has no token or device".into());
    };
    if logged_in_as != user_id {
        return Err(format!("login: signed in as {logged_in_as}, not {user_id}"));
    }

    logout(base, user_id).await.ok();
    let dir = device_dir(base, user_id);
    let session = Session {
        homeserver: homeserver.trim_end_matches('/').to_owned(),
        user_id: user_id.to_owned(),
        device_id: device_id.to_owned(),
        access_token: token.to_owned(),
        ..Default::default()
    };
    write_session(&dir, &session)?;
    let device = open_device(base, user_id)
        .await?
        .ok_or_else(|| "the new device's session was not saved".to_owned())?;
    {
        let session = device.session.lock().await;
        send_outgoing(&device.machine, &session, &mut net)
            .await
            .map_err(|failure| failure.message)?;
    }
    sync_backlog(&device, &mut net)
        .await
        .map_err(|failure| failure.message)?;
    Ok(device_id.to_owned())
}

/// Sign the device out on the server and forget it here.
pub async fn logout(base: &Path, user_id: &str) -> Result<(), String> {
    let dir = device_dir(base, user_id);
    devices().lock().map_err(|e| e.to_string())?.remove(&dir);
    if let Some(session) = read_session(&dir) {
        let url = api(&session.homeserver, "/logout");
        let mut net = Net::new(Budget::new(LOGOUT_BUDGET));
        // Best effort: the token may be gone already.
        let _ = send_retrying(
            &mut net,
            Resend::Idempotent,
            Some(&session.access_token),
            |client| {
                client
                    .post(&url)
                    .header("Content-Type", "application/json")
                    .body("{}")
            },
        )
        .await;
    }
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

/// The homeserver and access token of the account's notification device, for other native
/// requests at push time (key backup, fetching an event a push named only by id).
pub(crate) fn credentials(base: &Path, user_id: &str) -> Option<(String, String)> {
    read_session(&device_dir(base, user_id))
        .map(|session| (session.homeserver, session.access_token))
}

pub fn status(base: &Path, user_id: &str) -> Option<NotifyDeviceStatus> {
    read_session(&device_dir(base, user_id)).map(|session| NotifyDeviceStatus {
        device_id: session.device_id,
        last_sync_at: session.last_sync_at,
        last_error: session.last_error,
        keys_received: session.keys_received,
    })
}

#[cfg(target_os = "android")]
fn base_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    use tauri::Manager as _;
    app.path()
        .app_local_data_dir()
        .map_err(|e| format!("resolving the app data dir failed: {e}"))
}

/// Sign in the notification device; returns its device id, which the webview then
/// cross-signs.
#[cfg(target_os = "android")]
#[tauri::command]
pub async fn kolpak_notify_login(
    app: tauri::AppHandle,
    homeserver: String,
    user_id: String,
    password: Option<String>,
    login_token: Option<String>,
) -> Result<String, String> {
    login(
        &base_dir(&app)?,
        &homeserver,
        &user_id,
        password.as_deref(),
        login_token.as_deref(),
    )
    .await
}

/// Sign the notification device out and forget it.
#[cfg(target_os = "android")]
#[tauri::command]
pub async fn kolpak_notify_logout(app: tauri::AppHandle, user_id: String) -> Result<(), String> {
    logout(&base_dir(&app)?, &user_id).await
}

/// A light sync of the notification device (none signed in: nothing).
#[cfg(target_os = "android")]
#[tauri::command]
pub async fn kolpak_notify_sync(app: tauri::AppHandle, user_id: String) -> Result<(), String> {
    sync_now(&base_dir(&app)?, &user_id).await
}

/// The notification device of an account, if one is signed in.
#[cfg(target_os = "android")]
#[tauri::command]
pub async fn kolpak_notify_status(
    app: tauri::AppHandle,
    user_id: String,
) -> Result<Option<NotifyDeviceStatus>, String> {
    Ok(status(&base_dir(&app)?, &user_id))
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    use matrix_sdk::config::SyncSettings;
    use matrix_sdk::ruma::api::client::room::create_room::v3::Request as CreateRoom;
    use matrix_sdk::ruma::events::room::encryption::RoomEncryptionEventContent;
    use matrix_sdk::ruma::events::room::message::RoomMessageEventContent;
    use matrix_sdk::ruma::events::InitialStateEvent;
    use matrix_sdk::ruma::{room_id, user_id};
    use matrix_sdk_crypto::EncryptionSettings;

    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn device_dir_is_per_account_and_apart_from_the_key_copy() {
        let dir = device_dir(Path::new("/data/app"), "@a:b.c");
        assert_eq!(dir, Path::new("/data/app/kolpak-notify/@a_b.c"));
    }

    // --- Error chains and when to send again --------------------------------------------

    #[derive(Debug)]
    struct Layer(&'static str, Option<Box<Layer>>);

    impl std::fmt::Display for Layer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.0)
        }
    }

    impl std::error::Error for Layer {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            self.1
                .as_deref()
                .map(|cause| cause as &(dyn std::error::Error + 'static))
        }
    }

    #[test]
    fn error_chain_walks_every_cause() {
        let error = Layer(
            "error sending request for url (https://matrix.klpq.io/_matrix/client/v3/sync?filter=%7B%7D&timeout=0&since=s72_1)",
            Some(Box::new(Layer(
                "client error (SendRequest)",
                Some(Box::new(Layer(
                    "connection closed before message completed",
                    None,
                ))),
            ))),
        );
        assert_eq!(
            error_chain(&error),
            "error sending request for url (https://matrix.klpq.io/_matrix/client/v3/sync): \
             client error (SendRequest): connection closed before message completed"
        );
        // A cause the error already spells out is not repeated.
        let repeated = Layer(
            "io error: reset by peer",
            Some(Box::new(Layer("reset by peer", None))),
        );
        assert_eq!(error_chain(&repeated), "io error: reset by peer");
    }

    #[test]
    fn queries_are_stripped_from_urls() {
        assert_eq!(
            strip_queries("GET https://a.b/c?since=x&filter=y failed"),
            "GET https://a.b/c failed"
        );
        assert_eq!(
            strip_queries("for url (http://127.0.0.1:8008/_matrix/client/v3/sync?since=s1)"),
            "for url (http://127.0.0.1:8008/_matrix/client/v3/sync)"
        );
        assert_eq!(
            strip_queries("https://a.b/c#frag and https://d.e/?q"),
            "https://a.b/c and https://d.e/"
        );
        assert_eq!(strip_queries("no url? here"), "no url? here");
    }

    #[test]
    fn requests_without_an_answer_are_sent_again_with_backoff() {
        let no_answer = |unsent, transient| Tried::NoAnswer {
            unsent,
            transient,
            error: String::new(),
        };
        let plenty = Duration::from_secs(20);
        // The connection failed: sent again, even a login, after 0.5, 1.5 and 3 s, then no more.
        for resend in [Resend::Idempotent, Resend::IfUnsent] {
            let waits: Vec<_> = (0..4)
                .map(|retries| next_try(&no_answer(true, true), resend, retries, plenty))
                .collect();
            assert_eq!(waits, [Some(ms(500)), Some(ms(1500)), Some(ms(3000)), None]);
        }
        // It may have arrived (a dropped connection, a timeout): only when harmless twice.
        assert_eq!(
            next_try(&no_answer(false, true), Resend::Idempotent, 0, plenty),
            Some(ms(500))
        );
        assert_eq!(
            next_try(&no_answer(false, true), Resend::IfUnsent, 0, plenty),
            None
        );
        // Not the network (a bad URL): never.
        assert_eq!(
            next_try(&no_answer(false, false), Resend::Idempotent, 0, plenty),
            None
        );
        // The wait and one more try must fit in what is left.
        assert_eq!(
            next_try(&no_answer(true, true), Resend::Idempotent, 1, ms(2200)),
            None
        );
        assert_eq!(
            next_try(&no_answer(true, true), Resend::Idempotent, 1, ms(2400)),
            Some(ms(1500))
        );
        assert_eq!(
            next_try(
                &Tried::Answer(404, String::new()),
                Resend::Idempotent,
                0,
                plenty
            ),
            None
        );
    }

    #[test]
    fn busy_servers_are_waited_for_briefly() {
        let plenty = Duration::from_secs(20);
        let limited = |body: &str, header| answered(429, body.to_owned(), header);
        // 429: the server's own wait, from the body or the Retry-After header; safe to send
        // again even for a login, the server did nothing.
        let tried = limited(
            r#"{"errcode":"M_LIMIT_EXCEEDED","retry_after_ms":1200}"#,
            None,
        );
        assert_eq!(
            next_try(&tried, Resend::IfUnsent, 0, plenty),
            Some(ms(1200))
        );
        let tried = limited(
            r#"{"errcode":"M_LIMIT_EXCEEDED"}"#,
            Some(Duration::from_secs(2)),
        );
        assert_eq!(
            next_try(&tried, Resend::Idempotent, 0, plenty),
            Some(ms(2000))
        );
        let tried = limited("{}", None);
        assert_eq!(
            next_try(&tried, Resend::Idempotent, 1, plenty),
            Some(ms(1500))
        );
        // A long one is not waited out.
        let tried = limited(r#"{"retry_after_ms":60000}"#, None);
        assert_eq!(next_try(&tried, Resend::Idempotent, 0, plenty), None);
        // 5xx: again, unless the request must not be done twice.
        for status in [500, 502, 503, 504] {
            let tried = answered(status, String::new(), None);
            assert_eq!(
                next_try(&tried, Resend::Idempotent, 0, plenty),
                Some(ms(500)),
                "{status}"
            );
            assert_eq!(
                next_try(&tried, Resend::IfUnsent, 0, plenty),
                None,
                "{status}"
            );
        }
        // Other answers are for the caller.
        for status in [200, 400, 401, 403, 404, 501] {
            assert!(
                matches!(answered(status, String::new(), None), Tried::Answer(..)),
                "{status}"
            );
        }
    }

    #[test]
    fn failures_say_their_kind_and_how_often_they_were_tried() {
        let tried = Tried::NoAnswer {
            unsent: true,
            transient: true,
            error: "tcp connect error".into(),
        };
        assert_eq!(
            finish(tried, 2),
            Err(Failure::network("tcp connect error (3 tries)"))
        );
        let tried = Tried::NoAnswer {
            unsent: false,
            transient: false,
            error: "builder error".into(),
        };
        assert_eq!(finish(tried, 0), Err(Failure::other("builder error")));
        let tried = answered(
            503,
            r#"{"errcode":"M_UNKNOWN","error":"down"}"#.into(),
            None,
        );
        assert_eq!(
            finish(tried, 1),
            Err(Failure::network("M_UNKNOWN: down (2 tries)"))
        );
        assert_eq!(
            finish(Tried::Answer(401, "x".into()), 0),
            Ok((401, "x".into()))
        );
    }

    #[test]
    fn the_last_sync_waits_only_when_there_is_time() {
        assert_eq!(
            last_sync_wait(Duration::from_secs(10), false),
            Some(LAST_SYNC_WAIT_MS)
        );
        assert_eq!(last_sync_wait(Duration::from_secs(4), false), None);
        assert_eq!(last_sync_wait(Duration::from_secs(4), true), Some(0));
        assert_eq!(last_sync_wait(ms(1000), true), None);
    }

    #[test]
    fn the_device_report_reads_well() {
        assert_eq!(DeviceReport::default().detail(), None);
        let report = DeviceReport {
            had_key: false,
            syncs: 2,
            keys: 1,
            retries: 1,
        };
        assert_eq!(
            report.detail().as_deref(),
            Some("2 syncs, 1 room key, 1 request resent")
        );
        let report = DeviceReport {
            had_key: true,
            ..Default::default()
        };
        assert_eq!(report.detail().as_deref(), Some("had the key already"));
    }

    #[test]
    fn connections_are_kept_for_one_burst_only() {
        let used = SystemTime::now();
        assert!(reusable(used, used + Duration::from_secs(5)));
        assert!(reusable(used, used + REUSE_FOR));
        // After a pause by the wall clock (the phone slept), or with the clock set back.
        assert!(!reusable(used, used + REUSE_FOR + Duration::from_secs(1)));
        assert!(!reusable(used, used - Duration::from_secs(60)));
    }

    // --- A homeserver on a local socket -------------------------------------------------

    /// What the test homeserver does with a request.
    #[derive(Clone, Debug)]
    enum Reply {
        /// Read it, then close the connection without a word (a connection that died).
        Drop,
        /// Never answer.
        Hang,
        /// A status, a JSON body and maybe one more header line.
        With(u16, &'static str, Option<&'static str>),
    }

    fn json_reply(status: u16, body: &'static str) -> Reply {
        Reply::With(status, body, None)
    }

    /// Reads one request; returns "METHOD /path" (without the query).
    fn read_request(stream: &mut TcpStream) -> String {
        let mut request = Vec::new();
        let mut chunk = [0_u8; 4096];
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(read) => request.extend_from_slice(&chunk[..read]),
            }
        }
        let head_len = request
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .map_or(request.len(), |at| at + 4);
        let head = String::from_utf8_lossy(&request[..head_len]).into_owned();
        let length = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let mut body = request.len() - head_len;
        while body < length {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(read) => body += read,
            }
        }
        let mut parts = head.lines().next().unwrap_or_default().split(' ');
        let method = parts.next().unwrap_or_default();
        let target = parts.next().unwrap_or_default();
        format!("{method} {}", target.split('?').next().unwrap_or_default())
    }

    fn respond(mut stream: TcpStream, reply: Reply) {
        match reply {
            Reply::Drop => drop(stream),
            Reply::Hang => {
                std::thread::sleep(Duration::from_secs(5));
                drop(stream);
            }
            Reply::With(status, body, header) => {
                let header = header.map(|line| format!("{line}\r\n")).unwrap_or_default();
                let response = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{header}\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        }
    }

    /// A homeserver answering each request with `route(n, "GET /path")`, `n` counting the
    /// requests for the same path before it. Returns its URL and the requests it saw.
    fn homeserver(
        route: impl Fn(usize, &str) -> Reply + Send + 'static,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = Arc::clone(&seen);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let request = read_request(&mut stream);
                let n = {
                    let mut log = log.lock().unwrap();
                    let n = log.iter().filter(|seen| **seen == request).count();
                    log.push(request.clone());
                    n
                };
                let reply = route(n, &request);
                // A hanging answer must not hold up the next connection.
                std::thread::spawn(move || respond(stream, reply));
            }
        });
        (url, seen)
    }

    async fn get_sync(
        homeserver: &str,
        resend: Resend,
        budget: Duration,
    ) -> (Result<(u16, String), Failure>, u32) {
        let mut net = Net::new(Budget::new(budget));
        let url = format!("{homeserver}/_matrix/client/v3/sync?since=s1_token");
        let result =
            send_retrying(&mut net, resend, Some("token"), |client| client.get(&url)).await;
        (result, net.retries)
    }

    #[tokio::test]
    async fn a_dropped_connection_is_sent_again() {
        let (url, seen) = homeserver(|n, _| {
            if n == 0 {
                Reply::Drop
            } else {
                json_reply(200, r#"{"ok":true}"#)
            }
        });
        let (result, retries) = get_sync(&url, Resend::Idempotent, Duration::from_secs(10)).await;
        assert_eq!(result.unwrap(), (200, r#"{"ok":true}"#.to_owned()));
        assert_eq!(retries, 1);
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_login_that_may_have_arrived_is_not_sent_again() {
        let (url, seen) = homeserver(|n, _| {
            if n == 0 {
                Reply::Drop
            } else {
                json_reply(200, "{}")
            }
        });
        let (result, retries) = get_sync(&url, Resend::IfUnsent, Duration::from_secs(10)).await;
        let failure = result.unwrap_err();
        assert_eq!(failure.kind, FailureKind::Network);
        assert_eq!(retries, 0);
        assert_eq!(seen.lock().unwrap().len(), 1);
        // The URL is there, its query is not; and the cause behind "error sending request".
        assert!(
            failure.message.contains("/_matrix/client/v3/sync): "),
            "{}",
            failure.message
        );
        assert!(!failure.message.contains("since"), "{}", failure.message);
    }

    #[tokio::test]
    async fn a_refused_connection_names_its_cause() {
        let port = {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let started = Instant::now();
        let (result, retries) = get_sync(
            &format!("http://127.0.0.1:{port}"),
            Resend::IfUnsent,
            ms(2500),
        )
        .await;
        let failure = result.unwrap_err();
        assert_eq!(failure.kind, FailureKind::Network);
        // Sent again, although a login: it never left. Then no time for the next wait.
        assert_eq!(retries, 1);
        assert!(
            failure.message.ends_with("(2 tries)"),
            "{}",
            failure.message
        );
        assert!(
            failure.message.to_lowercase().contains("refused"),
            "{}",
            failure.message
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn busy_answers_are_waited_out_unless_long() {
        let (url, _) = homeserver(|n, _| match n {
            0 => json_reply(
                429,
                r#"{"errcode":"M_LIMIT_EXCEEDED","error":"Too many requests","retry_after_ms":100}"#,
            ),
            1 => json_reply(503, "{}"),
            _ => json_reply(200, r#"{"next_batch":"s2"}"#),
        });
        let (result, retries) = get_sync(&url, Resend::Idempotent, Duration::from_secs(10)).await;
        assert_eq!(result.unwrap().0, 200);
        assert_eq!(retries, 2);

        let (url, _) = homeserver(|_, _| {
            Reply::With(
                429,
                r#"{"errcode":"M_LIMIT_EXCEEDED","error":"Too many requests"}"#,
                Some("Retry-After: 120"),
            )
        });
        let (result, retries) = get_sync(&url, Resend::Idempotent, Duration::from_secs(10)).await;
        assert_eq!(
            result.unwrap_err(),
            Failure::network("M_LIMIT_EXCEEDED: Too many requests")
        );
        assert_eq!(retries, 0);
    }

    #[tokio::test]
    async fn a_server_that_never_answers_ends_with_the_budget() {
        let (url, _) = homeserver(|_, _| Reply::Hang);
        let started = Instant::now();
        let (result, _) = get_sync(&url, Resend::Idempotent, ms(1500)).await;
        let failure = result.unwrap_err();
        assert_eq!(failure.kind, FailureKind::Network);
        assert!(failure.message.contains("timed out"), "{}", failure.message);
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "{:?}",
            started.elapsed()
        );
    }

    /// An event Alice encrypted in a room, as a push would carry it, that no one else has
    /// the key for.
    async fn encrypted_event() -> (String, String) {
        let room = room_id!("!room:example.org");
        let alice = OlmMachine::new(user_id!("@alice:example.org"), "ALICE".into()).await;
        alice
            .share_room_key(room, std::iter::empty(), EncryptionSettings::default())
            .await
            .unwrap();
        let encrypted = alice
            .encrypt_room_event_raw(
                room,
                "m.room.message",
                &Raw::new(&json!({ "msgtype": "m.text", "body": "secret" }))
                    .unwrap()
                    .cast_unchecked(),
            )
            .await
            .unwrap();
        let event = json!({
            "type": "m.room.encrypted",
            "room_id": room,
            "content": encrypted.content,
            "event_id": "$event",
            "sender": "@alice:example.org",
            "origin_server_ts": 1_700_000_000_000u64,
        })
        .to_string();
        (room.to_string(), event)
    }

    fn test_base(name: &str) -> PathBuf {
        let base =
            std::env::temp_dir().join(format!("kolpak-notify-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        base
    }

    /// A notification device signed in on `homeserver`, as `login` leaves it.
    fn signed_in(base: &Path, homeserver: &str) -> &'static str {
        let user = "@bob:example.org";
        let session = Session {
            homeserver: homeserver.to_owned(),
            user_id: user.to_owned(),
            device_id: "NOTIFY".to_owned(),
            access_token: "token".to_owned(),
            ..Default::default()
        };
        write_session(&device_dir(base, user), &session).unwrap();
        user
    }

    /// A homeserver with nothing new for the device.
    fn quiet(request: &str) -> Reply {
        match request {
            "GET /_matrix/client/v3/sync" => json_reply(
                200,
                r#"{"next_batch":"s2","to_device":{"events":[]},"device_one_time_keys_count":{"signed_curve25519":50},"device_unused_fallback_key_types":["signed_curve25519"]}"#,
            ),
            "POST /_matrix/client/v3/keys/upload" => {
                json_reply(200, r#"{"one_time_key_counts":{"signed_curve25519":50}}"#)
            }
            "POST /_matrix/client/v3/keys/query" => {
                json_reply(200, r#"{"device_keys":{},"failures":{}}"#)
            }
            _ => json_reply(
                404,
                r#"{"errcode":"M_UNRECOGNIZED","error":"Unrecognized"}"#,
            ),
        }
    }

    /// What started this: the first sync after a while dies with "error sending request".
    /// It is sent again and gets through, so the push ends as a missing key (the server had
    /// nothing for the device), not as a network failure.
    #[tokio::test]
    async fn a_sync_that_lost_its_connection_is_sent_again() {
        let (url, seen) = homeserver(|n, request| {
            if n == 0 && request.ends_with("/sync") {
                Reply::Drop
            } else {
                quiet(request)
            }
        });
        let base = test_base("dropped-sync");
        let user = signed_in(&base, &url);
        let (room, event) = encrypted_event().await;
        let mut report = DeviceReport::default();
        let failure = decrypt_event(
            &base,
            user,
            &room,
            &event,
            Budget::new(Duration::from_secs(20)),
            &mut report,
        )
        .await
        .unwrap_err();
        assert_eq!(failure.kind, FailureKind::MissingKey, "{}", failure.message);
        // The backlog sync (sent twice) and the one that waits for a key on its way.
        assert_eq!(report.syncs, 2, "{report:?}");
        assert!(report.retries >= 1, "{report:?}");
        let syncs = seen
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.ends_with("/sync"))
            .count();
        assert_eq!(syncs, 3);
        assert_eq!(status(&base, user).unwrap().last_error, None);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The network stays down: the push ends as a network failure (the plugin then retries
    /// as soon as the phone is online), within its budget.
    #[tokio::test]
    async fn a_sync_that_never_gets_through_is_a_network_failure() {
        let (url, _) = homeserver(|_, request| {
            if request.ends_with("/sync") {
                Reply::Drop
            } else {
                quiet(request)
            }
        });
        let base = test_base("no-sync");
        let user = signed_in(&base, &url);
        let (room, event) = encrypted_event().await;
        let mut report = DeviceReport::default();
        let started = Instant::now();
        let failure = decrypt_event(
            &base,
            user,
            &room,
            &event,
            Budget::new(Duration::from_secs(4)),
            &mut report,
        )
        .await
        .unwrap_err();
        assert_eq!(failure.kind, FailureKind::Network, "{}", failure.message);
        assert!(failure.message.starts_with("sync: "), "{}", failure.message);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(report.syncs, 0);
        assert!(report.retries >= 2, "{report:?}");
        assert!(status(&base, user)
            .unwrap()
            .last_error
            .unwrap()
            .starts_with("sync: "));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn no_device_is_not_a_network_failure() {
        let base = test_base("none");
        let (room, event) = encrypted_event().await;
        let failure = decrypt_event(
            &base,
            "@nobody:example.org",
            &room,
            &event,
            Budget::new(Duration::from_secs(5)),
            &mut DeviceReport::default(),
        )
        .await
        .unwrap_err();
        assert_eq!(failure, Failure::other("no notification device"));
    }

    /// The app's light sync holds the device: a push does not wait for it past its budget.
    #[tokio::test]
    async fn a_push_does_not_wait_past_its_budget_for_another_sync() {
        let (url, _) = homeserver(|_, request| quiet(request));
        let base = test_base("busy-device");
        let user = signed_in(&base, &url);
        let (room, event) = encrypted_event().await;
        let device = open_device(&base, user).await.unwrap().unwrap();
        let busy = device.session.lock().await;
        let started = Instant::now();
        let failure = decrypt_event(
            &base,
            user,
            &room,
            &event,
            Budget::new(ms(1200)),
            &mut DeviceReport::default(),
        )
        .await
        .unwrap_err();
        assert_eq!(failure.kind, FailureKind::Other, "{}", failure.message);
        assert!(
            failure.message.contains("another sync"),
            "{}",
            failure.message
        );
        assert!(started.elapsed() < Duration::from_secs(3));
        drop(busy);
        let _ = std::fs::remove_dir_all(&base);
    }

    // --- End to end, against a real homeserver --------------------------------------------

    /// A request sent once, for setting up the end-to-end tests.
    async fn send(
        request: reqwest::RequestBuilder,
        token: Option<&str>,
    ) -> Result<(u16, String), String> {
        let request = match token {
            Some(token) => request.bearer_auth(token),
            None => request,
        };
        let response = request.send().await.map_err(|e| error_chain(&e))?;
        let status = response.status().as_u16();
        let body = response.text().await.map_err(|e| error_chain(&e))?;
        Ok((status, body))
    }

    async fn device_decrypt(
        base: &Path,
        user_id: &str,
        room_id: &str,
        event_json: &str,
    ) -> Result<String, Failure> {
        decrypt_event(
            base,
            user_id,
            room_id,
            event_json,
            Budget::new(Duration::from_secs(20)),
            &mut DeviceReport::default(),
        )
        .await
    }

    async fn register(homeserver: &str, user: &str, password: &str) -> String {
        let body =
            json!({ "username": user, "password": password, "auth": { "type": "m.login.dummy" } });
        let request = http()
            .post(api(homeserver, "/register"))
            .header("Content-Type", "application/json")
            .body(body.to_string());
        let (status, response) = send(request, None).await.unwrap();
        assert_eq!(status, 200, "register {user}: {response}");
        let response: Value = serde_json::from_str(&response).unwrap();
        response["access_token"].as_str().unwrap().to_owned()
    }

    /// The whole trip against a real homeserver: Bob signs in a notification device, Alice (a
    /// real Matrix client, matrix-sdk) sends him an encrypted message, and the device fetches
    /// the room key with a to-device sync and decrypts the event as a push would carry it.
    /// `KOLPAK_TEST_HOMESERVER=http://127.0.0.1:8008 cargo test notify_device -- --ignored`
    /// (a Synapse with open registration).
    #[tokio::test]
    #[ignore = "needs a homeserver with open registration"]
    async fn decrypts_a_message_sent_after_the_device_signed_in() {
        let homeserver = std::env::var("KOLPAK_TEST_HOMESERVER").unwrap();
        let tag = now_ms();
        let (alice_name, bob_name, password) =
            (format!("alice{tag}"), format!("bob{tag}"), "pass-word-1");
        register(&homeserver, &alice_name, password).await;
        let bob_token = register(&homeserver, &bob_name, password).await;
        let host = homeserver
            .trim_start_matches("http://")
            .trim_start_matches("https://");
        let server_name =
            std::env::var("KOLPAK_TEST_SERVER_NAME").unwrap_or_else(|_| host.to_owned());
        let bob_id = format!("@{bob_name}:{server_name}");

        let base = std::env::temp_dir().join(format!("kolpak-notify-test-{tag}"));
        let device_id = login(&base, &homeserver, &bob_id, Some(password), None)
            .await
            .unwrap();
        assert_eq!(status(&base, &bob_id).unwrap().device_id, device_id);

        let alice = matrix_sdk::Client::builder()
            .homeserver_url(&homeserver)
            .sqlite_store(base.join("alice"), None)
            .build()
            .await
            .unwrap();
        alice
            .matrix_auth()
            .login_username(&alice_name, password)
            .send()
            .await
            .unwrap();
        alice.sync_once(SyncSettings::default()).await.unwrap();
        let mut create = CreateRoom::new();
        create.invite = vec![UserId::parse(&bob_id).unwrap()];
        create.initial_state = vec![InitialStateEvent::with_empty_state_key(
            RoomEncryptionEventContent::with_recommended_defaults(),
        )
        .to_raw_any()];
        let room = alice.create_room(create).await.unwrap();
        let room_id = room.room_id().to_owned();

        let join = http()
            .post(api(
                &homeserver,
                &format!("/join/{}", urlencode(room_id.as_str())),
            ))
            .header("Content-Type", "application/json")
            .body("{}");
        let (status_code, response) = send(join, Some(&bob_token)).await.unwrap();
        assert_eq!(status_code, 200, "join: {response}");
        alice.sync_once(SyncSettings::default()).await.unwrap();
        let sent = room
            .send(RoomMessageEventContent::text_plain(
                "дать пососать, natively",
            ))
            .await
            .unwrap();

        let fetch = http().get(api(
            &homeserver,
            &format!(
                "/rooms/{}/event/{}",
                urlencode(room_id.as_str()),
                urlencode(sent.response.event_id.as_str())
            ),
        ));
        let (status_code, raw) = send(fetch, Some(&bob_token)).await.unwrap();
        assert_eq!(status_code, 200, "event: {raw}");
        let raw: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(raw["type"], "m.room.encrypted");
        // Built the way the plugin builds it from a push.
        let event = json!({
            "type": "m.room.encrypted",
            "room_id": room_id.as_str(),
            "content": raw["content"],
            "event_id": raw["event_id"],
            "sender": raw["sender"],
            "origin_server_ts": now_ms(),
        })
        .to_string();

        let clear = device_decrypt(&base, &bob_id, room_id.as_str(), &event)
            .await
            .unwrap();
        let clear: Value = serde_json::from_str(&clear).unwrap();
        assert_eq!(clear["content"]["body"], "дать пососать, natively");
        assert!(status(&base, &bob_id).unwrap().keys_received >= 1);

        // The chain the push service runs: no copy of the app's keys here, so the device.
        let (_, via) =
            crate::push_keys::decrypt_any(&base, &bob_id, "MAINDEVICE", room_id.as_str(), &event)
                .await
                .unwrap();
        assert_eq!(via, "device");

        sync_now(&base, &bob_id).await.unwrap();

        // A fresh process reads the same device from disk.
        devices().lock().unwrap().clear();
        assert!(device_decrypt(&base, &bob_id, room_id.as_str(), &event)
            .await
            .is_ok());

        logout(&base, &bob_id).await.unwrap();
        assert!(status(&base, &bob_id).is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The usual case: a conversation already going (its Megolm session started before the
    /// device existed). The sender shares the session with the new device with its next
    /// message, and that message decrypts.
    #[tokio::test]
    #[ignore = "needs a homeserver with open registration"]
    async fn decrypts_in_a_session_that_started_before_the_device() {
        let homeserver = std::env::var("KOLPAK_TEST_HOMESERVER").unwrap();
        let tag = now_ms();
        let (alice_name, bob_name, password) =
            (format!("carol{tag}"), format!("dave{tag}"), "pass-word-1");
        register(&homeserver, &alice_name, password).await;
        let bob_token = register(&homeserver, &bob_name, password).await;
        let host = homeserver
            .trim_start_matches("http://")
            .trim_start_matches("https://");
        let server_name =
            std::env::var("KOLPAK_TEST_SERVER_NAME").unwrap_or_else(|_| host.to_owned());
        let bob_id = format!("@{bob_name}:{server_name}");
        let base = std::env::temp_dir().join(format!("kolpak-notify-test2-{tag}"));

        let alice = matrix_sdk::Client::builder()
            .homeserver_url(&homeserver)
            .sqlite_store(base.join("alice"), None)
            .build()
            .await
            .unwrap();
        alice
            .matrix_auth()
            .login_username(&alice_name, password)
            .send()
            .await
            .unwrap();
        alice.sync_once(SyncSettings::default()).await.unwrap();
        let mut create = CreateRoom::new();
        create.invite = vec![UserId::parse(&bob_id).unwrap()];
        create.initial_state = vec![InitialStateEvent::with_empty_state_key(
            RoomEncryptionEventContent::with_recommended_defaults(),
        )
        .to_raw_any()];
        let room = alice.create_room(create).await.unwrap();
        let room_id = room.room_id().to_owned();
        let join = http()
            .post(api(
                &homeserver,
                &format!("/join/{}", urlencode(room_id.as_str())),
            ))
            .header("Content-Type", "application/json")
            .body("{}");
        assert_eq!(send(join, Some(&bob_token)).await.unwrap().0, 200);
        alice.sync_once(SyncSettings::default()).await.unwrap();
        room.send(RoomMessageEventContent::text_plain("before the device"))
            .await
            .unwrap();

        // Now the notification device appears; Alice's client learns of it by syncing.
        login(&base, &homeserver, &bob_id, Some(password), None)
            .await
            .unwrap();
        alice.sync_once(SyncSettings::default()).await.unwrap();
        let sent = room
            .send(RoomMessageEventContent::text_plain("after the device"))
            .await
            .unwrap();

        let fetch = http().get(api(
            &homeserver,
            &format!(
                "/rooms/{}/event/{}",
                urlencode(room_id.as_str()),
                urlencode(sent.response.event_id.as_str())
            ),
        ));
        let (_, raw) = send(fetch, Some(&bob_token)).await.unwrap();
        let raw: Value = serde_json::from_str(&raw).unwrap();
        let event = json!({
            "type": "m.room.encrypted",
            "room_id": room_id.as_str(),
            "content": raw["content"],
            "event_id": raw["event_id"],
            "sender": raw["sender"],
            "origin_server_ts": now_ms(),
        })
        .to_string();
        let clear = device_decrypt(&base, &bob_id, room_id.as_str(), &event)
            .await
            .unwrap();
        let clear: Value = serde_json::from_str(&clear).unwrap();
        assert_eq!(clear["content"]["body"], "after the device");
        logout(&base, &bob_id).await.unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The device was not synced for a while: more than a server batch of to-device messages
    /// waits ahead of the room key. Draining the backlog reaches it.
    #[tokio::test]
    #[ignore = "needs a homeserver with open registration"]
    async fn decrypts_after_a_backlog_of_to_device_messages() {
        let homeserver = std::env::var("KOLPAK_TEST_HOMESERVER").unwrap();
        let tag = now_ms();
        let (alice_name, bob_name, password) =
            (format!("erin{tag}"), format!("frank{tag}"), "pass-word-1");
        let alice_token = register(&homeserver, &alice_name, password).await;
        let bob_token = register(&homeserver, &bob_name, password).await;
        let host = homeserver
            .trim_start_matches("http://")
            .trim_start_matches("https://");
        let server_name =
            std::env::var("KOLPAK_TEST_SERVER_NAME").unwrap_or_else(|_| host.to_owned());
        let bob_id = format!("@{bob_name}:{server_name}");
        let base = std::env::temp_dir().join(format!("kolpak-notify-test3-{tag}"));
        let device_id = login(&base, &homeserver, &bob_id, Some(password), None)
            .await
            .unwrap();

        // 150 harmless to-device messages first.
        for n in 0..150 {
            let body = json!({ "messages": { &bob_id: { &device_id: { "n": n } } } });
            let request = http()
                .put(api(
                    &homeserver,
                    &format!("/sendToDevice/org.kolpak.test/txn{tag}{n}"),
                ))
                .header("Content-Type", "application/json")
                .body(body.to_string());
            assert_eq!(send(request, Some(&alice_token)).await.unwrap().0, 200);
        }

        let alice = matrix_sdk::Client::builder()
            .homeserver_url(&homeserver)
            .sqlite_store(base.join("alice"), None)
            .build()
            .await
            .unwrap();
        alice
            .matrix_auth()
            .login_username(&alice_name, password)
            .send()
            .await
            .unwrap();
        alice.sync_once(SyncSettings::default()).await.unwrap();
        let mut create = CreateRoom::new();
        create.invite = vec![UserId::parse(&bob_id).unwrap()];
        create.initial_state = vec![InitialStateEvent::with_empty_state_key(
            RoomEncryptionEventContent::with_recommended_defaults(),
        )
        .to_raw_any()];
        let room = alice.create_room(create).await.unwrap();
        let room_id = room.room_id().to_owned();
        let join = http()
            .post(api(
                &homeserver,
                &format!("/join/{}", urlencode(room_id.as_str())),
            ))
            .header("Content-Type", "application/json")
            .body("{}");
        assert_eq!(send(join, Some(&bob_token)).await.unwrap().0, 200);
        alice.sync_once(SyncSettings::default()).await.unwrap();
        let sent = room
            .send(RoomMessageEventContent::text_plain("behind the backlog"))
            .await
            .unwrap();

        let fetch = http().get(api(
            &homeserver,
            &format!(
                "/rooms/{}/event/{}",
                urlencode(room_id.as_str()),
                urlencode(sent.response.event_id.as_str())
            ),
        ));
        let (_, raw) = send(fetch, Some(&bob_token)).await.unwrap();
        let raw: Value = serde_json::from_str(&raw).unwrap();
        let event = json!({
            "type": "m.room.encrypted",
            "room_id": room_id.as_str(),
            "content": raw["content"],
            "event_id": raw["event_id"],
            "sender": raw["sender"],
            "origin_server_ts": now_ms(),
        })
        .to_string();
        let clear = device_decrypt(&base, &bob_id, room_id.as_str(), &event)
            .await
            .unwrap();
        let clear: Value = serde_json::from_str(&clear).unwrap();
        assert_eq!(clear["content"]["body"], "behind the backlog");
        logout(&base, &bob_id).await.unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }

    fn urlencode(value: &str) -> String {
        value
            .bytes()
            .map(|byte| match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    (byte as char).to_string()
                }
                _ => format!("%{byte:02X}"),
            })
            .collect()
    }
}
