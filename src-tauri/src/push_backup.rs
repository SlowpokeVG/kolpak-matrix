//! Kolpak: the server-side key backup as a third place a push's room key can come from.
//!
//! A push is decrypted with the copy of the app's room keys (push_keys.rs), then with the
//! notification device (notify_device.rs). Both only know keys that reached this phone. The
//! account's key backup on the server, which the app fills like Element does, holds the keys
//! every device of the user backed up: one that only reached the user's laptop, or one that
//! reached the phone while it was off and never got copied. The backup is encrypted to the
//! backup key (`m.megolm_backup.v1.curve25519-aes-sha2`), which only the user's devices hold;
//! the webview hands it over (`kolpak_push_backup_key_set`, fed from
//! src/kolpak/notifications/backupKeyMirror.ts) into the push key copy's folder.
//!
//! At push time [`fetch_key_from_backup`] asks the backup for the one Megolm session the event
//! needs (`GET /room_keys/keys/{roomId}/{sessionId}`) with the notification device's session
//! (the same Matrix user), decrypts it, checks it is the session asked for, and imports it
//! into the copy, which then decrypts the event the usual way.
//!
//! The backup key opens every room key in the backup. It sits in app-private storage next to
//! the copy (which holds room keys in the clear already), written for the owner only, and
//! never reaches a log or an error message. Logging out removes it with the copy
//! (`kolpak_push_keys_wipe` deletes the folder).

use std::path::{Path, PathBuf};

use matrix_sdk::ruma::api::client::backup::KeyBackupData;
use matrix_sdk::ruma::OwnedRoomId;
use matrix_sdk_crypto::olm::{BackedUpRoomKey, ExportedRoomKey};
use matrix_sdk_crypto::store::types::BackupDecryptionKey;
use matrix_sdk_crypto::types::EventEncryptionAlgorithm;
use matrix_sdk_crypto::vodozemac::megolm::{InboundGroupSession, SessionConfig};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(target_os = "android")]
use tauri::Manager as _;
use zeroize::{Zeroize, Zeroizing};

use crate::push_fetch::{segment, ApiError, Homeserver, REQUEST_TIMEOUT};
use crate::push_journal::Failure;

/// The push key copy's folder (push_keys.rs), where the backup key goes too.
const MIRROR_DIR: &str = "kolpak-push-keys";
const BACKUP_KEY_FILE: &str = "backup-key.json";
const MEGOLM_V1: &str = "m.megolm.v1.aes-sha2";

/// Same as push_keys.rs's: the copy's folder for an account (the webview's user and device).
fn mirror_dir(base: &Path, user_id: &str, device_id: &str) -> PathBuf {
    let account = format!("{user_id}|{device_id}")
        .replace(['/', ':', '|', '\\', '<', '>', '"', '?', '*'], "_");
    base.join(MIRROR_DIR).join(account)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredBackupKey {
    /// The backup version the key opens.
    version: String,
    /// The private key, base64.
    key: String,
}

impl Drop for StoredBackupKey {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

fn read_backup_key(dir: &Path) -> Option<StoredBackupKey> {
    let bytes = Zeroizing::new(std::fs::read(dir.join(BACKUP_KEY_FILE)).ok()?);
    serde_json::from_slice(&bytes).ok()
}

/// Written whole (a temporary file renamed over the old one) and readable by the owner only.
fn write_private(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write as _;

    std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let tmp = dir.join(format!("{name}.tmp"));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options
        .open(&tmp)
        .map_err(|e| format!("writing the backup key failed: {e}"))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("writing the backup key failed: {e}"))?;
    std::fs::rename(&tmp, dir.join(name)).map_err(|e| format!("writing the backup key failed: {e}"))
}

/// Keep the backup key for an account's pushes; `None` for the key or the version forgets
/// the one kept. When `public_key` (the backup's `auth_data.public_key`) is given, a key that
/// does not belong to it is refused. Returns whether anything changed.
pub(crate) fn store_backup_key(
    base: &Path,
    user_id: &str,
    device_id: &str,
    version: Option<&str>,
    key_base64: Option<&str>,
    public_key: Option<&str>,
) -> Result<bool, String> {
    let dir = mirror_dir(base, user_id, device_id);
    let given = version
        .filter(|version| !version.is_empty())
        .zip(key_base64.filter(|key| !key.is_empty()));
    let Some((version, key_base64)) = given else {
        return match std::fs::remove_file(dir.join(BACKUP_KEY_FILE)) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(format!("forgetting the backup key failed: {error}")),
        };
    };
    // Never let the key itself reach a log or an error string.
    let key = BackupDecryptionKey::from_base64(key_base64)
        .map_err(|e| format!("not a backup key: {e}"))?;
    if let Some(expected) = public_key {
        let actual = key.megolm_v1_public_key().to_base64();
        if actual.trim_end_matches('=') != expected.trim_end_matches('=') {
            return Err("the backup key does not open the server's key backup".into());
        }
    }
    let stored = StoredBackupKey {
        version: version.to_owned(),
        key: key.to_base64(),
    };
    if read_backup_key(&dir)
        .is_some_and(|kept| kept.version == stored.version && kept.key == stored.key)
    {
        return Ok(false);
    }
    let json = Zeroizing::new(serde_json::to_vec(&stored).map_err(|e| e.to_string())?);
    write_private(&dir, BACKUP_KEY_FILE, &json)?;
    Ok(true)
}

/// The Megolm session an encrypted event (as the push path builds it) needs.
fn session_id_of(event_json: &str) -> Result<String, String> {
    let event: Value = serde_json::from_str(event_json).map_err(|e| format!("bad event: {e}"))?;
    let content = &event["content"];
    if content["algorithm"] != MEGOLM_V1 {
        return Err(format!(
            "not a Megolm event ({})",
            content["algorithm"].as_str().unwrap_or("no algorithm")
        ));
    }
    content["session_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "the event names no Megolm session".to_owned())
}

/// A backed-up session (`KeyBackupData`, as `/room_keys/keys/{roomId}/{sessionId}` answers)
/// decrypted with the backup key, as the JSON of a one-key room key export. Refused unless
/// it is a Megolm v1 key for exactly `session_id`: anyone who knows the backup's public key,
/// the server included, can put keys into a backup.
fn exported_key_json(
    key: &BackupDecryptionKey,
    room_id: &str,
    session_id: &str,
    backup_data: Value,
) -> Result<Zeroizing<String>, String> {
    let room: OwnedRoomId = room_id
        .try_into()
        .map_err(|e| format!("bad room id: {e}"))?;
    let data: KeyBackupData = serde_json::from_value(backup_data)
        .map_err(|e| format!("the key backup's answer is not a backed-up key: {e}"))?;
    let room_key: BackedUpRoomKey = key
        .decrypt_session_data(data.session_data)
        .map_err(|e| format!("decrypting the backed-up key failed (another backup's key?): {e}"))?;
    if !matches!(
        room_key.algorithm,
        EventEncryptionAlgorithm::MegolmV1AesSha2
    ) {
        return Err("the backed-up key is not a Megolm v1 key".into());
    }
    let actual =
        InboundGroupSession::import(&room_key.session_key, SessionConfig::version_1()).session_id();
    if actual != session_id {
        return Err("the key backup answered with the key of another session".into());
    }
    let exported = ExportedRoomKey::from_backed_up_room_key(room, session_id.to_owned(), room_key);
    serde_json::to_string(&[exported])
        .map(Zeroizing::new)
        .map_err(|e| e.to_string())
}

/// Fetch the room key an encrypted push needs from the account's key backup into the push
/// key copy (push_keys.rs), so decrypting from the copy works afterwards. Ok means the copy
/// now holds the backup's copy of the key; try decrypting again. Needs the backup key from
/// the app (`kolpak_push_backup_key_set`) and a notification device signed in (its session
/// reaches the backup). `device_id` is the webview's device, as for the copy. Gives up at
/// `deadline`. Failures say whether the server did not answer (worth retrying once online) or
/// answered that it has no such key.
pub(crate) async fn fetch_key_from_backup(
    base: &Path,
    user_id: &str,
    device_id: &str,
    room_id: &str,
    event_json: &str,
    deadline: std::time::Instant,
) -> Result<(), Failure> {
    let session_id = session_id_of(event_json)?;
    let stored = read_backup_key(&mirror_dir(base, user_id, device_id))
        .ok_or_else(|| "the app has not handed over its key backup key".to_owned())?;
    let key = BackupDecryptionKey::from_base64(&stored.key)
        .map_err(|_| "the backup key kept here is damaged".to_owned())?;
    let (homeserver, token) = crate::notify_device::credentials(base, user_id)
        .ok_or_else(|| "no notification device is signed in to reach the key backup".to_owned())?;
    let backup_data = tokio::time::timeout_at(
        tokio::time::Instant::from_std(deadline),
        fetch_backed_up_session(&homeserver, &token, &stored.version, room_id, &session_id),
    )
    .await
    .unwrap_or_else(|_| {
        Err(Failure::network(
            "asking the key backup: no answer in time, given up",
        ))
    })?;
    let keys_json = exported_key_json(&key, room_id, &session_id, backup_data)?;
    crate::push_keys::import_exported_keys(base, user_id, device_id, &keys_json).await?;
    Ok(())
}

async fn fetch_backed_up_session(
    homeserver: &str,
    token: &str,
    version: &str,
    room_id: &str,
    session_id: &str,
) -> Result<Value, Failure> {
    let server = Homeserver::new(homeserver, token).map_err(|e| Failure::other(e.to_string()))?;
    let path = format!(
        "/v3/room_keys/keys/{}/{}",
        segment(room_id),
        segment(session_id)
    );
    server
        .get(&path, &[("version", version)], 2, REQUEST_TIMEOUT)
        .await
        .map_err(|error| match &error {
            ApiError::Status { status: 404, .. } => Failure::missing_key(format!(
                "the key backup (version {version}) does not have this session: {error}"
            )),
            ApiError::Status { status, .. } if *status == 429 || *status >= 500 => {
                Failure::network(format!("asking the key backup failed: {error}"))
            }
            ApiError::Status { .. } => {
                Failure::other(format!("asking the key backup failed: {error}"))
            }
            ApiError::Transport(_) => {
                Failure::network(format!("asking the key backup failed: {error}"))
            }
        })
}

#[cfg(target_os = "android")]
fn base_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_local_data_dir()
        .map_err(|e| format!("resolving the app data dir failed: {e}"))
}

/// Keep (or, with no key or version, forget) the key backup's decryption key for the native
/// push path, next to the copy of the room keys. `key_base64` is what
/// `getSessionBackupPrivateKey()` returns, base64; `public_key` the backup's
/// `auth_data.public_key`, to check the key against. Returns whether anything changed.
#[cfg(target_os = "android")]
#[tauri::command]
pub async fn kolpak_push_backup_key_set(
    app: tauri::AppHandle,
    user_id: String,
    device_id: String,
    version: Option<String>,
    key_base64: Option<String>,
    public_key: Option<String>,
) -> Result<bool, String> {
    let key_base64 = key_base64.map(Zeroizing::new);
    store_backup_key(
        &base_dir(&app)?,
        &user_id,
        &device_id,
        version.as_deref(),
        key_base64.as_deref().map(String::as_str),
        public_key.as_deref(),
    )
}

#[cfg(test)]
mod tests {
    use matrix_sdk::ruma::{room_id, user_id};
    use matrix_sdk_crypto::olm::InboundGroupSession as CryptoSession;
    use matrix_sdk_crypto::{EncryptionSettings, OlmMachine};
    use serde_json::json;

    use super::*;

    fn soon() -> std::time::Instant {
        std::time::Instant::now() + crate::push_fetch::PUSH_DEADLINE
    }

    fn temp_base(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("kolpak-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        base
    }

    #[test]
    fn the_key_goes_into_the_copy_folder() {
        assert_eq!(
            mirror_dir(Path::new("/data/app"), "@a:b.c", "DEV"),
            Path::new("/data/app/kolpak-push-keys/@a_b.c_DEV")
        );
    }

    #[test]
    fn keeps_a_backup_key_only_when_it_opens_the_backup() {
        let base = temp_base("backup-key-store");
        let (user, device) = ("@bob:example.org", "BOBPHONE");
        let key = BackupDecryptionKey::new();
        let public = key.megolm_v1_public_key().to_base64();
        let other = BackupDecryptionKey::new()
            .megolm_v1_public_key()
            .to_base64();
        let file = mirror_dir(&base, user, device).join(BACKUP_KEY_FILE);

        let refused = store_backup_key(
            &base,
            user,
            device,
            Some("1"),
            Some(&key.to_base64()),
            Some(&other),
        )
        .unwrap_err();
        assert!(refused.contains("does not open"), "{refused}");
        assert!(!file.exists());

        assert!(store_backup_key(
            &base,
            user,
            device,
            Some("1"),
            Some(&key.to_base64()),
            Some(&public)
        )
        .unwrap());
        // The same again changes nothing; padding on the public key does not matter.
        assert!(!store_backup_key(
            &base,
            user,
            device,
            Some("1"),
            Some(&key.to_base64()),
            Some(&format!("{public}="))
        )
        .unwrap());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let kept = read_backup_key(&mirror_dir(&base, user, device)).unwrap();
        assert_eq!(
            (kept.version.as_str(), kept.key.as_str()),
            ("1", key.to_base64().as_str())
        );

        // A new backup version, unchecked (no public key to hand): replaced.
        assert!(
            store_backup_key(&base, user, device, Some("2"), Some(&key.to_base64()), None).unwrap()
        );
        // No key any more: forgotten, once.
        assert!(store_backup_key(&base, user, device, None, None, None).unwrap());
        assert!(!file.exists());
        assert!(!store_backup_key(&base, user, device, Some("2"), None, None).unwrap());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_malformed_key_is_refused_without_echoing_it() {
        let base = temp_base("backup-key-bad");
        let error = store_backup_key(
            &base,
            "@bob:example.org",
            "BOBPHONE",
            Some("1"),
            Some("c2VjcmV0LWJ1dC10b28tc2hvcnQ"),
            None,
        )
        .unwrap_err();
        assert!(!error.contains("c2VjcmV0"), "{error}");
        assert!(!mirror_dir(&base, "@bob:example.org", "BOBPHONE")
            .join(BACKUP_KEY_FILE)
            .exists());
    }

    #[test]
    fn the_session_comes_from_the_encrypted_content() {
        let event = json!({
            "type": "m.room.encrypted",
            "content": { "algorithm": MEGOLM_V1, "session_id": "abc/def+g", "ciphertext": "x" },
        });
        assert_eq!(session_id_of(&event.to_string()).unwrap(), "abc/def+g");
        let olm = json!({ "content": { "algorithm": "m.olm.v1.curve25519-aes-sha2" } });
        assert!(session_id_of(&olm.to_string())
            .unwrap_err()
            .contains("not a Megolm event"));
        let bare = json!({ "content": { "algorithm": MEGOLM_V1 } });
        assert!(session_id_of(&bare.to_string()).is_err());
        assert!(session_id_of("not json").is_err());
    }

    /// Alice's session, an event she encrypted with it, and the session as a key backup holds
    /// it (encrypted to `backup`), as the server would answer for it.
    async fn backed_up_session(
        backup: &BackupDecryptionKey,
        body: &str,
    ) -> (String, String, String, Value) {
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
                &matrix_sdk::ruma::serde::Raw::new(&json!({ "msgtype": "m.text", "body": body }))
                    .unwrap()
                    .cast_unchecked(),
            )
            .await
            .unwrap();
        let export = alice.store().export_room_keys(|_| true).await.unwrap();
        let session_id = export[0].session_id.clone();
        let session = CryptoSession::from_export(&export[0]).unwrap();
        let data = backup
            .megolm_v1_public_key()
            .encrypt(session)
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
        (
            room.to_string(),
            session_id,
            event,
            serde_json::to_value(&data).unwrap(),
        )
    }

    /// What the server hands out, decrypted, checked and turned into a key the copy imports,
    /// after which the push path decrypts the event from the copy.
    #[tokio::test]
    async fn a_backed_up_session_decrypts_the_push() {
        let base = temp_base("backup-decrypt");
        let backup = BackupDecryptionKey::new();
        let (room, session_id, event, data) = backed_up_session(&backup, "из бэкапа").await;
        assert_eq!(session_id_of(&event).unwrap(), session_id);

        let keys_json = exported_key_json(&backup, &room, &session_id, data).unwrap();
        let keys: Vec<Value> = serde_json::from_str(&keys_json).unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0]["room_id"], room.as_str());
        assert_eq!(keys[0]["session_id"], session_id.as_str());
        assert_eq!(keys[0]["algorithm"], MEGOLM_V1);

        let (bob, dev) = ("@bob:example.org", "BOBPHONE");
        let added = crate::push_keys::import_exported_keys(&base, bob, dev, &keys_json)
            .await
            .unwrap();
        assert_eq!(added, 1);
        let (clear, via) = crate::push_keys::decrypt_any(&base, bob, dev, &room, &event)
            .await
            .unwrap();
        assert_eq!(via, "copy");
        let clear: Value = serde_json::from_str(&clear).unwrap();
        assert_eq!(clear["content"]["body"], "из бэкапа");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn refuses_what_does_not_belong() {
        let backup = BackupDecryptionKey::new();
        let (room, session_id, _, data) = backed_up_session(&backup, "one").await;
        let (_, other_session, _, other_data) = backed_up_session(&backup, "two").await;

        // Another session's key, under this session's name.
        let error = exported_key_json(&backup, &room, &session_id, other_data).unwrap_err();
        assert!(error.contains("another session"), "{error}");
        assert_ne!(session_id, other_session);

        // Encrypted to another backup key.
        let error = exported_key_json(
            &BackupDecryptionKey::new(),
            &room,
            &session_id,
            data.clone(),
        )
        .unwrap_err();
        assert!(error.contains("decrypting"), "{error}");

        // Not a backed-up key at all.
        let error =
            exported_key_json(&backup, &room, &session_id, json!({ "errcode": "x" })).unwrap_err();
        assert!(error.contains("not a backed-up key"), "{error}");
        let error = exported_key_json(&backup, "no room", &session_id, data).unwrap_err();
        assert!(error.contains("bad room id"), "{error}");
    }

    #[tokio::test]
    async fn fetching_needs_the_key_and_a_notification_device() {
        let base = temp_base("backup-fetch-needs");
        let backup = BackupDecryptionKey::new();
        let (room, _, event, _) = backed_up_session(&backup, "x").await;
        let (bob, dev) = ("@bob:example.org", "BOBPHONE");

        let error = fetch_key_from_backup(&base, bob, dev, &room, &event, soon())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("backup key"), "{error}");

        store_backup_key(&base, bob, dev, Some("1"), Some(&backup.to_base64()), None).unwrap();
        let error = fetch_key_from_backup(&base, bob, dev, &room, &event, soon())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("notification device"), "{error}");
        let _ = std::fs::remove_dir_all(&base);
    }

    // End-to-end against a real homeserver:
    // `KOLPAK_TEST_HOMESERVER=http://127.0.0.1:8008 KOLPAK_TEST_SERVER_NAME=localhost
    //  cargo test push_backup -- --ignored` (a Synapse with open registration).

    async fn call(
        homeserver: &str,
        method: tauri_plugin_http::reqwest::Method,
        path: &str,
        query: &[(&str, &str)],
        token: Option<&str>,
        body: Value,
    ) -> Value {
        let response = tauri_plugin_http::reqwest::Client::new()
            .request(
                method.clone(),
                format!("{homeserver}/_matrix/client/v3{path}"),
            )
            .query(query)
            .header("Content-Type", "application/json")
            .body(body.to_string());
        let response = match token {
            Some(token) => response.bearer_auth(token),
            None => response,
        }
        .send()
        .await
        .unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        assert!(status.is_success(), "{method} {path}: {status} {text}");
        serde_json::from_str(&text).unwrap()
    }

    /// Bob's key backup holds a session his phone never saw. A push for an event in it: the
    /// notification device's session fetches the one key from the backup, the backup key the
    /// app handed over opens it, and the copy then decrypts the event. A session the backup
    /// does not have is a clear error.
    #[tokio::test]
    #[ignore = "needs a homeserver with open registration"]
    async fn fetches_a_missing_key_from_the_backup() {
        use tauri_plugin_http::reqwest::Method;

        let homeserver = std::env::var("KOLPAK_TEST_HOMESERVER").unwrap();
        let tag = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let (bob_name, password) = (format!("pkb{tag}"), "pass-word-1");
        let registered = call(
            &homeserver,
            Method::POST,
            "/register",
            &[],
            None,
            json!({ "username": bob_name, "password": password, "auth": { "type": "m.login.dummy" } }),
        )
        .await;
        let bob_token = registered["access_token"].as_str().unwrap().to_owned();
        let bob_id = registered["user_id"].as_str().unwrap().to_owned();
        let base = temp_base(&format!("backup-e2e-{tag}"));

        // A backup version made with our own key, as Element or the app would.
        let backup = BackupDecryptionKey::new();
        let public = backup.megolm_v1_public_key().to_base64();
        let created = call(
            &homeserver,
            Method::POST,
            "/room_keys/version",
            &[],
            Some(&bob_token),
            json!({
                "algorithm": "m.megolm_backup.v1.curve25519-aes-sha2",
                "auth_data": { "public_key": public },
            }),
        )
        .await;
        let version = created["version"].as_str().unwrap().to_owned();

        // A session from another device of the conversation, backed up by some other device
        // of Bob's.
        let (room, session_id, event, data) =
            backed_up_session(&backup, "only in the backup").await;
        call(
            &homeserver,
            Method::PUT,
            &format!(
                "/room_keys/keys/{}/{}",
                segment(&room),
                segment(&session_id)
            ),
            &[("version", &version)],
            Some(&bob_token),
            data,
        )
        .await;

        // The phone: the app's backup key handed over, and its notification device.
        let dev = "BOBPHONE";
        assert!(store_backup_key(
            &base,
            &bob_id,
            dev,
            Some(&version),
            Some(&backup.to_base64()),
            Some(&public)
        )
        .unwrap());
        crate::notify_device::login(&base, &homeserver, &bob_id, Some(password), None)
            .await
            .unwrap();

        fetch_key_from_backup(&base, &bob_id, dev, &room, &event, soon())
            .await
            .unwrap();
        let (clear, via) = crate::push_keys::decrypt_any(&base, &bob_id, dev, &room, &event)
            .await
            .unwrap();
        assert_eq!(via, "copy");
        let clear: Value = serde_json::from_str(&clear).unwrap();
        assert_eq!(clear["content"]["body"], "only in the backup");

        // A session nobody backed up.
        let (_, _, other_event, _) = backed_up_session(&backup, "never backed up").await;
        let error = fetch_key_from_backup(&base, &bob_id, dev, &room, &other_event, soon())
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("does not have this session"),
            "{error}"
        );
        assert!(error.to_string().contains("M_NOT_FOUND"), "{error}");
        // "No such key" is not worth waiting for the network over.
        assert_eq!(error.kind, crate::push_journal::FailureKind::MissingKey);

        crate::notify_device::logout(&base, &bob_id).await.unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }
}
