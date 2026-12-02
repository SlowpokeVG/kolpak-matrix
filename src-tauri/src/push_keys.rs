//! Kolpak: decrypting push notifications on Android without the webview.
//!
//! The room keys live in the webview's crypto store (matrix-js-sdk with the wasm Rust
//! crypto, in IndexedDB), which nothing outside the webview can read. When the app is in
//! the background the webview runs slowly or not at all, so a notification that waits for it
//! comes late, and one that does not shows "Encrypted message".
//!
//! So the webview keeps a copy of its room keys here (`kolpak_push_keys_import`, fed from
//! `src/kolpak/notifications/pushKeyMirror.ts` with the keys this copy does not have yet), in
//! an SQLite crypto store of its own, and the notifications plugin's native push path asks
//! this module to decrypt (`PushPayloadDecryptor.nativeDecryptPush`, the JNI symbol the
//! plugin looks up in the app's library). Only Megolm room keys are copied: no identity, no
//! cross-signing secrets, and nothing is ever sent anywhere from this store.
//!
//! Next to the keys: the room names, which some homeservers leave out of pushes
//! (`room-names.json`, read by the plugin), what happened last (`status.json`), shown in
//! the notification settings, and what happened to each recent push (`push_journal.rs`).
//!
//! The copy sits apart from the native crypto engine's store (`matrix_crypto`), on purpose:
//! the app refuses to start the webview's crypto while that one exists.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(target_os = "android")]
use jni::objects::{JObject, JString};
#[cfg(target_os = "android")]
use jni::EnvUnowned;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{DeviceId, RoomId, UserId};
use matrix_sdk_crypto::olm::ExportedRoomKey;
use matrix_sdk_crypto::types::events::room::encrypted::EncryptedEvent;
use matrix_sdk_crypto::{DecryptionSettings, OlmMachine, TrustRequirement};
use matrix_sdk_sqlite::SqliteCryptoStore;
use serde::{Deserialize, Serialize};
#[cfg(target_os = "android")]
use tauri::Manager as _;

use crate::notify_device::{self, Budget, DeviceReport};
use crate::push_backup;
use crate::push_fetch::PUSH_DEADLINE;
use crate::push_journal::{
    self, AttemptLog, Failure, FailureKind, STEP_BACKUP, STEP_COPY, STEP_DEVICE,
};

/// Under the app's data directory, which is what the plugin passes as `storeDir` (on Android
/// Tauri's app local data dir and the plugin's `context.dataDir` are the same place).
const MIRROR_DIR: &str = "kolpak-push-keys";
/// Room id to name, for every account; the plugin reads it when a push has no room name.
const ROOM_NAMES_FILE: &str = "room-names.json";
const STATUS_FILE: &str = "status.json";
const STORE_FILE: &str = "push-keys.sqlite3";
/// Kolpak: a push's whole native attempt, every step and request with its retries: the push
/// service's thread waits for it before it takes the next push.
pub(crate) const PUSH_BUDGET: Duration = Duration::from_secs(20);

/// Whether keys were ever copied for this account (the folder alone may hold just a status).
async fn has_store(dir: &Path) -> bool {
    tokio::fs::metadata(dir.join(STORE_FILE)).await.is_ok()
}

pub(crate) fn mirror_dir(base: &Path, user_id: &str, device_id: &str) -> PathBuf {
    let account = format!("{user_id}|{device_id}")
        .replace(['/', ':', '|', '\\', '<', '>', '"', '?', '*'], "_");
    base.join(MIRROR_DIR).join(account)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// One machine per store, shared by the importer (a Tauri command) and the decryptor (a JNI
/// call from the push service's thread).
fn machines() -> &'static Mutex<HashMap<PathBuf, Arc<OlmMachine>>> {
    static MACHINES: OnceLock<Mutex<HashMap<PathBuf, Arc<OlmMachine>>>> = OnceLock::new();
    MACHINES.get_or_init(Default::default)
}

async fn machine_at(dir: &Path, user_id: &str, device_id: &str) -> Result<Arc<OlmMachine>, String> {
    if let Some(machine) = machines().lock().map_err(|e| e.to_string())?.get(dir) {
        return Ok(Arc::clone(machine));
    }
    let user: &UserId = user_id
        .try_into()
        .map_err(|e| format!("bad user id: {e}"))?;
    let device: &DeviceId = device_id.into();
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|e| e.to_string())?;
    let store = SqliteCryptoStore::open(dir.join(STORE_FILE), None)
        .await
        .map_err(|e| format!("opening the push key store failed: {e}"))?;
    let machine = Arc::new(
        OlmMachine::with_store(user, device, Arc::new(store), None)
            .await
            .map_err(|e| format!("creating the push key machine failed: {e}"))?,
    );
    // Never ask other devices for keys from here; this store only reads.
    machine.set_room_key_requests_enabled(false);
    let mut cache = machines().lock().map_err(|e| e.to_string())?;
    Ok(Arc::clone(cache.entry(dir.to_owned()).or_insert(machine)))
}

/// The last copy of keys into this store.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyStatus {
    /// Unix time, ms.
    pub at: u64,
    /// Keys the webview handed over, and how many of them were new here.
    pub offered: usize,
    pub added: usize,
    pub ms: u64,
    pub error: Option<String>,
}

/// The last push this store was asked to decrypt.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushStatus {
    pub at: u64,
    pub ok: bool,
    pub error: Option<String>,
    /// "copy" (the app's copy of its keys) or "device" (the notification device).
    #[serde(default)]
    pub via: Option<String>,
    /// 0 for the push itself, then the plugin's retries.
    #[serde(default)]
    pub attempt: Option<u32>,
}

/// What the app (the webview) reported about itself: whether it runs at all while in the
/// background, and whether pushes reach it there.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStatus {
    /// "classic", or "sliding" (which the app pauses in the background).
    pub sync_mode: Option<String>,
    /// Last sign of life while the app was in the background.
    pub last_background_run: Option<u64>,
    /// Last push the app itself received.
    pub last_push_seen: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredStatus {
    last_copy: Option<CopyStatus>,
    last_push: Option<PushStatus>,
    #[serde(default)]
    app: AppStatus,
}

/// What the notification settings show.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushKeysStatus {
    /// Room keys in the copy.
    pub sessions: usize,
    pub last_copy: Option<CopyStatus>,
    pub last_push: Option<PushStatus>,
    pub app: AppStatus,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushKeysImport {
    pub added: usize,
    /// Room keys in the copy afterwards.
    pub sessions: usize,
}

/// The result of decrypting an event the way a push is decrypted.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushKeysCheck {
    pub ok: bool,
    pub body: Option<String>,
    pub error: Option<String>,
}

fn status_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(Default::default)
}

fn read_status(dir: &Path) -> StoredStatus {
    std::fs::read(dir.join(STATUS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn update_status(dir: &Path, change: impl FnOnce(&mut StoredStatus)) {
    let _guard = status_lock().lock();
    let mut status = read_status(dir);
    change(&mut status);
    if std::fs::create_dir_all(dir).is_ok() {
        if let Ok(bytes) = serde_json::to_vec(&status) {
            let _ = std::fs::write(dir.join(STATUS_FILE), bytes);
        }
    }
}

async fn session_count(machine: &OlmMachine) -> Result<usize, String> {
    machine
        .store()
        .inbound_group_session_counts(None)
        .await
        .map(|counts| counts.total)
        .map_err(|e| format!("counting push keys failed: {e}"))
}

#[cfg(target_os = "android")]
pub(crate) fn base_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_local_data_dir()
        .map_err(|e| format!("resolving the app data dir failed: {e}"))
}

/// Copy room keys (the JSON of an `exportRoomKeys` call) into the push key store, and the
/// room names when given (`{roomId: name}`). Keys already there are kept or replaced by
/// better ones.
#[cfg(target_os = "android")]
#[tauri::command]
pub async fn kolpak_push_keys_import(
    app: tauri::AppHandle,
    user_id: String,
    device_id: String,
    keys_json: String,
    room_names_json: Option<String>,
) -> Result<PushKeysImport, String> {
    let base = base_dir(&app)?;
    if let Some(names) = room_names_json {
        write_room_names(&base, &names).await?;
    }
    import_keys(&base, &user_id, &device_id, &keys_json).await
}

/// Merged into what is there, so several accounts can share the file.
async fn write_room_names(base: &Path, names_json: &str) -> Result<(), String> {
    let names: HashMap<String, String> =
        serde_json::from_str(names_json).map_err(|e| format!("bad room names: {e}"))?;
    let path = base.join(MIRROR_DIR).join(ROOM_NAMES_FILE);
    let mut all: HashMap<String, String> = tokio::fs::read(&path)
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    all.extend(names);
    tokio::fs::create_dir_all(base.join(MIRROR_DIR))
        .await
        .map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec(&all).map_err(|e| e.to_string())?;
    tokio::fs::write(&path, bytes)
        .await
        .map_err(|e| format!("writing room names failed: {e}"))
}

/// Room keys (in the export format) into the copy, from native code: a key fetched from the
/// server-side key backup at push time (push_backup.rs).
pub(crate) async fn import_exported_keys(
    base: &Path,
    user_id: &str,
    device_id: &str,
    keys_json: &str,
) -> Result<usize, String> {
    import_keys(base, user_id, device_id, keys_json)
        .await
        .map(|import| import.added)
}

async fn import_keys(
    base: &Path,
    user_id: &str,
    device_id: &str,
    keys_json: &str,
) -> Result<PushKeysImport, String> {
    let started = Instant::now();
    let dir = mirror_dir(base, user_id, device_id);
    let result = async {
        let keys: Vec<ExportedRoomKey> =
            serde_json::from_str(keys_json).map_err(|e| format!("bad key export: {e}"))?;
        let offered = keys.len();
        let machine = machine_at(&dir, user_id, device_id).await?;
        let result = machine
            .store()
            .import_exported_room_keys(keys, |_, _| {})
            .await
            .map_err(|e| format!("importing push keys failed: {e}"))?;
        let sessions = session_count(&machine).await?;
        Ok::<_, String>((offered, result.imported_count, sessions))
    }
    .await;
    let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let copy = match &result {
        Ok((offered, added, _)) => CopyStatus {
            at: now_ms(),
            offered: *offered,
            added: *added,
            ms,
            error: None,
        },
        Err(error) => CopyStatus {
            at: now_ms(),
            offered: 0,
            added: 0,
            ms,
            error: Some(error.clone()),
        },
    };
    update_status(&dir, |status| status.last_copy = Some(copy));
    let (_, added, sessions) = result?;
    Ok(PushKeysImport { added, sessions })
}

/// The ids of the room keys already in the copy, so the webview hands over only new ones.
#[cfg(target_os = "android")]
#[tauri::command]
pub async fn kolpak_push_keys_known(
    app: tauri::AppHandle,
    user_id: String,
    device_id: String,
) -> Result<Vec<String>, String> {
    known_sessions(&base_dir(&app)?, &user_id, &device_id).await
}

async fn known_sessions(
    base: &Path,
    user_id: &str,
    device_id: &str,
) -> Result<Vec<String>, String> {
    let dir = mirror_dir(base, user_id, device_id);
    if !has_store(&dir).await {
        return Ok(Vec::new());
    }
    let machine = machine_at(&dir, user_id, device_id).await?;
    let sessions = machine
        .store()
        .get_inbound_group_sessions()
        .await
        .map_err(|e| format!("listing push keys failed: {e}"))?;
    Ok(sessions
        .iter()
        .map(|session| session.session_id().to_owned())
        .collect())
}

/// How the copy is doing, for the notification settings.
#[cfg(target_os = "android")]
#[tauri::command]
pub async fn kolpak_push_keys_status(
    app: tauri::AppHandle,
    user_id: String,
    device_id: String,
) -> Result<PushKeysStatus, String> {
    keys_status(&base_dir(&app)?, &user_id, &device_id).await
}

async fn keys_status(
    base: &Path,
    user_id: &str,
    device_id: &str,
) -> Result<PushKeysStatus, String> {
    let dir = mirror_dir(base, user_id, device_id);
    let stored = read_status(&dir);
    let sessions = if has_store(&dir).await {
        session_count(&*machine_at(&dir, user_id, device_id).await?).await?
    } else {
        0
    };
    Ok(PushKeysStatus {
        sessions,
        last_copy: stored.last_copy,
        last_push: stored.last_push,
        app: stored.app,
    })
}

/// The app reports a sign of life in the background (`event` "background") or a push it
/// received ("push"), with the kind of sync it runs.
#[cfg(target_os = "android")]
#[tauri::command]
pub async fn kolpak_push_keys_app_report(
    app: tauri::AppHandle,
    user_id: String,
    device_id: String,
    sync_mode: String,
    event: String,
) -> Result<(), String> {
    record_app_report(&base_dir(&app)?, &user_id, &device_id, &sync_mode, &event);
    Ok(())
}

fn record_app_report(base: &Path, user_id: &str, device_id: &str, sync_mode: &str, event: &str) {
    let now = now_ms();
    update_status(&mirror_dir(base, user_id, device_id), |status| {
        status.app.sync_mode = Some(sync_mode.to_owned());
        match event {
            "background" => status.app.last_background_run = Some(now),
            "push" => status.app.last_push_seen = Some(now),
            _ => {}
        }
    });
}

/// Decrypt an event exactly as a push would be, for the "check" button in the settings.
#[cfg(target_os = "android")]
#[tauri::command]
pub async fn kolpak_push_keys_check(
    app: tauri::AppHandle,
    user_id: String,
    device_id: String,
    room_id: String,
    event_json: String,
) -> Result<PushKeysCheck, String> {
    let base = base_dir(&app)?;
    Ok(check(&base, &user_id, &device_id, &room_id, &event_json).await)
}

async fn check(
    base: &Path,
    user_id: &str,
    device_id: &str,
    room_id: &str,
    event_json: &str,
) -> PushKeysCheck {
    match decrypt_any(base, user_id, device_id, room_id, event_json).await {
        Ok((clear, _)) => PushKeysCheck {
            ok: true,
            body: serde_json::from_str::<serde_json::Value>(&clear)
                .ok()
                .and_then(|event| event["content"]["body"].as_str().map(str::to_owned)),
            error: None,
        },
        Err(error) => PushKeysCheck {
            ok: false,
            body: None,
            error: Some(error),
        },
    }
}

/// Remove the push key store of an account (on logout).
#[cfg(target_os = "android")]
#[tauri::command]
pub async fn kolpak_push_keys_wipe(
    app: tauri::AppHandle,
    user_id: String,
    device_id: String,
) -> Result<(), String> {
    let dir = mirror_dir(&base_dir(&app)?, &user_id, &device_id);
    machines().lock().map_err(|e| e.to_string())?.remove(&dir);
    match tokio::fs::remove_dir_all(&dir).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("removing the push key store failed: {error}")),
    }
}

/// The decrypted event as JSON, or why not, in words for the settings screen.
async fn decrypt(
    base: &Path,
    user_id: &str,
    device_id: &str,
    room_id: &str,
    event_json: &str,
) -> Result<String, Failure> {
    let dir = mirror_dir(base, user_id, device_id);
    if !has_store(&dir).await {
        return Err(Failure::missing_key("no keys copied for this account yet"));
    }
    let machine = machine_at(&dir, user_id, device_id).await?;
    let room: &RoomId = room_id
        .try_into()
        .map_err(|e| Failure::other(format!("bad room id: {e}")))?;
    let event: Raw<EncryptedEvent> =
        serde_json::from_str(event_json).map_err(|e| Failure::other(format!("bad event: {e}")))?;
    let settings = DecryptionSettings {
        sender_device_trust_requirement: TrustRequirement::Untrusted,
    };
    machine
        .decrypt_room_event(&event, room, &settings)
        .await
        .map(|decrypted| decrypted.event.json().get().to_owned())
        .map_err(notify_device::megolm_failure)
}

/// Decrypt the way a push is decrypted, without keeping a journal (the settings' check).
/// Says which step decrypted it.
pub(crate) async fn decrypt_any(
    base: &Path,
    user_id: &str,
    device_id: &str,
    room_id: &str,
    event_json: &str,
) -> Result<(String, &'static str), String> {
    decrypt_steps(
        base,
        user_id,
        device_id,
        room_id,
        event_json,
        &mut AttemptLog::new(0),
    )
    .await
    .map_err(|failure| failure.message)
}

/// Decrypt for the push path: the copy of the app's keys first (local and quick), then the
/// notification device, which fetches a missing key itself (src/notify_device.rs), all
/// within `PUSH_BUDGET`. Each step goes into `steps`, for the push journal; another step is
/// one more `steps.run(name, …)`. Says which step decrypted it.
pub(crate) async fn decrypt_steps(
    base: &Path,
    user_id: &str,
    device_id: &str,
    room_id: &str,
    event_json: &str,
    steps: &mut AttemptLog,
) -> Result<(String, &'static str), Failure> {
    let budget = Budget::new(PUSH_BUDGET);
    let copy = steps
        .run(
            STEP_COPY,
            decrypt(base, user_id, device_id, room_id, event_json),
        )
        .await;
    let copy_failure = match copy {
        Ok(clear) => return Ok((clear, STEP_COPY)),
        Err(failure) => failure,
    };
    let started = Instant::now();
    let mut report = DeviceReport::default();
    let device =
        notify_device::decrypt_event(base, user_id, room_id, event_json, budget, &mut report).await;
    steps.record(STEP_DEVICE, started, &device, report.detail());
    let device_failure = match device {
        Ok(clear) => return Ok((clear, STEP_DEVICE)),
        Err(failure) => failure,
    };
    // Kolpak: last, the server-side key backup, which the account's other sessions (Kolpak on
    // a computer, Element) fill with every key they get: it has the key when the notification
    // device was never sent it. One request; it gets what is left of the budget, but at
    // least a few seconds.
    let deadline = Instant::now() + budget.remaining().max(BACKUP_MIN_TIME).min(PUSH_DEADLINE);
    let backup = steps
        .run(STEP_BACKUP, async {
            push_backup::fetch_key_from_backup(
                base, user_id, device_id, room_id, event_json, deadline,
            )
            .await?;
            decrypt(base, user_id, device_id, room_id, event_json).await
        })
        .await;
    match backup {
        Ok(clear) => Ok((clear, STEP_BACKUP)),
        Err(backup_failure) => Err(Failure::new(
            FailureKind::of_all([copy_failure.kind, device_failure.kind, backup_failure.kind]),
            format!(
                "{copy_failure} (notification device: {device_failure}) (key backup: {backup_failure})"
            ),
        )),
    }
}

/// The key backup's step always gets at least this long, even when the device used up the
/// push's budget.
const BACKUP_MIN_TIME: Duration = Duration::from_secs(3);

/// What the plugin gets back for a push (`PushPayloadDecryptor.parseReply`): the clear event
/// and the step that decrypted it, or why not and what kind of failure it was ("network"
/// makes it retry as soon as the phone is online again).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct PushReply {
    #[serde(skip_serializing_if = "Option::is_none")]
    clear: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    via: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
}

/// One go at a push: `attempt` 0 for the push itself, then the plugin's retries. Decrypts and
/// remembers how it went, in the status (the last push) and in the journal (every push).
async fn decrypt_push(
    base: &Path,
    user_id: &str,
    device_id: &str,
    room_id: &str,
    event_json: &str,
    attempt: u32,
) -> PushReply {
    let mut steps = AttemptLog::new(attempt);
    let result = decrypt_steps(base, user_id, device_id, room_id, event_json, &mut steps).await;
    let dir = mirror_dir(base, user_id, device_id);
    let (via, kind) = match &result {
        Ok((_, via)) => (Some(*via), None),
        Err(failure) => (None, Some(failure.kind)),
    };
    let event_id = serde_json::from_str::<serde_json::Value>(event_json)
        .ok()
        .and_then(|event| event["event_id"].as_str().map(str::to_owned))
        .unwrap_or_default();
    push_journal::record_attempt(&dir, &event_id, steps.finish(via, kind));
    let push = PushStatus {
        at: now_ms(),
        ok: result.is_ok(),
        error: result.as_ref().err().map(|failure| failure.message.clone()),
        via: via.map(str::to_owned),
        attempt: Some(attempt),
    };
    if let Err(failure) = &result {
        log::info!("push (attempt {attempt}) could not be decrypted: {failure}");
    }
    update_status(&dir, |status| status.last_push = Some(push));
    match result {
        Ok((clear, via)) => PushReply {
            clear: Some(clear),
            via: Some(via.to_owned()),
            ..Default::default()
        },
        Err(failure) => PushReply {
            error: Some(failure.message),
            kind: Some(failure.kind.as_str().to_owned()),
            ..Default::default()
        },
    }
}

/// `PushPayloadDecryptor.nativeDecryptPush` in the notifications plugin
/// (crates/tauri-plugin-notifications): called on the push service's thread, possibly in a
/// process the webview never started in, for the push (`attempt` 0) and for each retry.
/// Returns the `PushReply` as JSON.
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_app_tauri_notification_PushPayloadDecryptor_nativeDecryptPush<
    'caller,
>(
    mut env: EnvUnowned<'caller>,
    _this: JObject<'caller>,
    store_dir: JString<'caller>,
    user_id: JString<'caller>,
    device_id: JString<'caller>,
    room_id: JString<'caller>,
    event_json: JString<'caller>,
    attempt: jni::sys::jint,
) -> JObject<'caller> {
    env.with_env(|env| -> jni::errors::Result<JObject<'caller>> {
        let store_dir = store_dir.try_to_string(env)?;
        let user_id = user_id.try_to_string(env)?;
        let device_id = device_id.try_to_string(env)?;
        let room_id = room_id.try_to_string(env)?;
        let event_json = event_json.try_to_string(env)?;
        let reply = tauri::async_runtime::block_on(decrypt_push(
            Path::new(&store_dir),
            &user_id,
            &device_id,
            &room_id,
            &event_json,
            u32::try_from(attempt).unwrap_or(0),
        ));
        let json = serde_json::to_string(&reply).unwrap_or_default();
        Ok(env.new_string(json)?.into())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// `PushPayloadDecryptor.nativePushNote`: the plugin's word on a push, for the journal (it
/// waits for the network; or why it stopped retrying, `closing`).
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_app_tauri_notification_PushPayloadDecryptor_nativePushNote<'caller>(
    mut env: EnvUnowned<'caller>,
    _this: JObject<'caller>,
    store_dir: JString<'caller>,
    user_id: JString<'caller>,
    device_id: JString<'caller>,
    event_id: JString<'caller>,
    text: JString<'caller>,
    closing: jni::sys::jboolean,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let store_dir = store_dir.try_to_string(env)?;
        let user_id = user_id.try_to_string(env)?;
        let device_id = device_id.try_to_string(env)?;
        let event_id = event_id.try_to_string(env)?;
        let text = text.try_to_string(env)?;
        push_journal::note(
            &mirror_dir(Path::new(&store_dir), &user_id, &device_id),
            &event_id,
            &text,
            closing,
        );
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

#[cfg(test)]
mod tests {
    use matrix_sdk::ruma::{room_id, user_id};
    use matrix_sdk_crypto::EncryptionSettings;
    use serde_json::{json, Value};

    use super::*;

    #[test]
    fn mirror_dir_is_apart_from_the_engine_store() {
        let dir = mirror_dir(Path::new("/data/app"), "@a:b.c", "DEV");
        assert_eq!(dir, Path::new("/data/app/kolpak-push-keys/@a_b.c_DEV"));
        assert!(!dir.starts_with("/data/app/matrix-crypto"));
    }

    /// The whole trip: Alice sends in a room, Bob's webview exports its keys into the copy,
    /// and the push path decrypts the event built the way UnifiedPushNotifier builds it,
    /// knowing nothing about Alice's device.
    #[tokio::test]
    async fn decrypts_a_push_with_the_copied_keys() {
        let base = std::env::temp_dir().join(format!("kolpak-push-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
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
                &Raw::new(&json!({ "msgtype": "m.text", "body": "дать пососать" }))
                    .unwrap()
                    .cast_unchecked(),
            )
            .await
            .unwrap();
        let export = alice.store().export_room_keys(|_| true).await.unwrap();
        let session_id = export[0].session_id.clone();
        let keys_json = serde_json::to_string(&export).unwrap();

        let (bob, dev) = ("@bob:example.org", "BOBPHONE");
        let event = json!({
            "type": "m.room.encrypted",
            "room_id": room,
            "content": encrypted.content,
            "event_id": "$event",
            "sender": "@alice:example.org",
            "origin_server_ts": 1_700_000_000_000u64,
        })
        .to_string();

        // Nothing copied yet: no answer, a reason, and no store created.
        let reply = decrypt_push(&base, bob, dev, room.as_str(), &event, 0).await;
        assert_eq!(reply.clear, None);
        // No key in the copy, no notification device: retry later, not when online.
        assert_eq!(reply.kind.as_deref(), Some("missing_key"));
        assert!(reply.error.unwrap().contains("no keys copied"));
        assert!(!mirror_dir(&base, bob, dev).join(STORE_FILE).exists());
        assert!(known_sessions(&base, bob, dev).await.unwrap().is_empty());
        let failed = check(&base, bob, dev, room.as_str(), &event).await;
        assert!(!failed.ok);
        assert!(failed.error.unwrap().contains("no keys copied"));

        let imported = import_keys(&base, bob, dev, &keys_json).await.unwrap();
        assert_eq!((imported.added, imported.sessions), (1, 1));
        // Copying the same keys again adds nothing.
        assert_eq!(
            import_keys(&base, bob, dev, &keys_json)
                .await
                .unwrap()
                .added,
            0
        );
        assert_eq!(
            known_sessions(&base, bob, dev).await.unwrap(),
            vec![session_id]
        );

        // The plugin's first retry.
        let reply = decrypt_push(&base, bob, dev, room.as_str(), &event, 1).await;
        assert_eq!(reply.via.as_deref(), Some("copy"));
        let clear: Value = serde_json::from_str(&reply.clear.expect("decrypted")).unwrap();
        assert_eq!(clear["content"]["body"], "дать пососать");
        assert_eq!(clear["type"], "m.room.message");

        // The journal has the push and its retry, step by step, and no message text.
        let journal = push_journal::read(&mirror_dir(&base, bob, dev));
        assert_eq!(journal.entries.len(), 1);
        let entry = &journal.entries[0];
        assert_eq!(entry.event, "$event");
        assert_eq!(entry.outcome, push_journal::OUTCOME_DECRYPTED);
        assert_eq!(entry.via.as_deref(), Some(STEP_COPY));
        let attempts: Vec<_> = entry.attempts.iter().map(|a| (a.n, a.ok)).collect();
        assert_eq!(attempts, [(0, false), (1, true)]);
        let first = &entry.attempts[0];
        assert_eq!(first.kind.as_deref(), Some("missing_key"));
        let steps: Vec<_> = first.steps.iter().map(|step| step.name.as_str()).collect();
        assert_eq!(steps, [STEP_COPY, STEP_DEVICE, STEP_BACKUP]);
        assert_eq!(
            first.steps[1].error.as_deref(),
            Some("no notification device")
        );
        assert_eq!(
            first.steps[2].error.as_deref(),
            Some("the app has not handed over its key backup key")
        );
        assert_eq!(entry.attempts[1].steps.len(), 1);
        let raw =
            std::fs::read_to_string(mirror_dir(&base, bob, dev).join(push_journal::JOURNAL_FILE))
                .unwrap();
        assert!(!raw.contains("пососать"));
        let ciphertext = serde_json::to_value(&encrypted.content).unwrap()["ciphertext"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(!raw.contains(&ciphertext));

        let checked = check(&base, bob, dev, room.as_str(), &event).await;
        assert!(checked.ok);
        assert_eq!(checked.body.as_deref(), Some("дать пососать"));

        record_app_report(&base, bob, dev, "classic", "push");
        let status = keys_status(&base, bob, dev).await.unwrap();
        assert_eq!(status.sessions, 1);
        assert_eq!(status.app.sync_mode.as_deref(), Some("classic"));
        assert!(status.app.last_push_seen.is_some());
        assert!(status.app.last_background_run.is_none());
        assert_eq!(status.last_copy.unwrap().offered, 1);
        let last_push = status.last_push.unwrap();
        assert!(last_push.ok);
        assert_eq!(last_push.attempt, Some(1));

        // A machine opened afresh (another process) reads the same copy.
        machines().lock().unwrap().clear();
        assert!(decrypt_push(&base, bob, dev, room.as_str(), &event, 0)
            .await
            .clear
            .is_some());

        let _ = std::fs::remove_dir_all(&base);
    }

    /// The webview's side for real: keys exported and an event encrypted by
    /// matrix-sdk-crypto-wasm (what matrix-js-sdk runs), from files a Node script wrote.
    /// `KOLPAK_WASM_CHECK=<dir with keys.json and event.json> cargo test wasm_export -- --ignored`
    #[tokio::test]
    #[ignore = "needs files written by the wasm crypto"]
    async fn decrypts_with_a_wasm_export() {
        let dir = PathBuf::from(std::env::var("KOLPAK_WASM_CHECK").unwrap());
        let keys = std::fs::read_to_string(dir.join("keys.json")).unwrap();
        let event = std::fs::read_to_string(dir.join("event.json")).unwrap();
        let base = std::env::temp_dir().join(format!("kolpak-wasm-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (bob, dev) = ("@bob:example.org", "BOBPHONE");
        assert_eq!(import_keys(&base, bob, dev, &keys).await.unwrap().added, 1);
        let checked = check(&base, bob, dev, "!room:example.org", &event).await;
        assert_eq!(checked.error, None);
        assert_eq!(checked.body.as_deref(), Some("через wasm"));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// What `PushPayloadDecryptor.parseReply` reads.
    #[test]
    fn the_reply_says_what_the_plugin_needs() {
        let decrypted = PushReply {
            clear: Some(r#"{"type":"m.room.message"}"#.into()),
            via: Some(STEP_DEVICE.into()),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&decrypted).unwrap(),
            json!({ "clear": r#"{"type":"m.room.message"}"#, "via": "device" })
        );
        let failed = PushReply {
            error: Some("sync: error sending request".into()),
            kind: Some(FailureKind::Network.as_str().into()),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&failed).unwrap(),
            json!({ "error": "sync: error sending request", "kind": "network" })
        );
    }

    #[tokio::test]
    async fn room_names_merge_across_accounts() {
        let base = std::env::temp_dir().join(format!("kolpak-room-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        write_room_names(&base, r#"{"!a:x":"Alpha"}"#)
            .await
            .unwrap();
        write_room_names(&base, r#"{"!b:x":"Beta","!a:x":"Alpha 2"}"#)
            .await
            .unwrap();
        let names: HashMap<String, String> = serde_json::from_slice(
            &std::fs::read(base.join(MIRROR_DIR).join(ROOM_NAMES_FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(names["!a:x"], "Alpha 2");
        assert_eq!(names["!b:x"], "Beta");
        let _ = std::fs::remove_dir_all(&base);
    }
}
