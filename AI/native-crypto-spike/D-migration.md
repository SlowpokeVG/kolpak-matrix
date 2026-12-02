# Spike D: moving existing users from wasm crypto to the native engine

Scope: how a Kolpak user whose end-to-end encryption now lives in matrix-sdk-crypto-wasm 18.4.0 on IndexedDB (inside the Android System WebView) gets to a native `OlmMachine` (matrix-sdk-crypto 0.18 on matrix-sdk-sqlite 0.18) driven over Tauri IPC. This covers the switch, the rollback and the risks. It does not cover building the TS-side engine adapter (Sable's `EngineCrypto`), which is assumed to exist.

Markers: **[F]** is a fact with file:line evidence or a result I ran. **[I]** is an inference. **[E]** is an estimate.
Effort scale (Claude agents implementing with tests): **S** is up to 1 day, **M** is 2 to 5 days, **L** is 1 to 3 weeks.

---

## 0. Verdict in brief

1. **Keeping the same device is feasible, but only through an unofficial path.** Neither matrix-js-sdk nor the wasm `OlmMachine` can export the Olm account (identity keys) or the Olm sessions. Kolpak's wasm store is **unencrypted**, though: `initRustCrypto` gets no `storageKey`/`storagePassword`. So JS in the webview can read every IndexedDB object store with the plain IndexedDB API. Every value is base64 of the JSON of the same serde "pickle" types that matrix-sdk-crypto 0.18 uses natively. I built a proof of concept with the real wasm 18.4.0 package on fake-indexeddb. It copied the account, an Olm session, Megolm sessions, the private cross-signing identity, the backup key and version, devices and tracked users into a matrix-sdk-sqlite 0.18 store. The native `OlmMachine` then opened that store with **identical identity keys**, all 3 cross-signing private keys, the backup key and all sessions [F, section 1.4]. Reading Chromium's IndexedDB files from native code is not realistic [section 1.6].
2. **The new-device path is the official, fully supported fallback.** It needs the account password (the server only offers `m.login.password`), the cross-signing keys cached or the recovery key, and a key copy. Natively, importing 50,000 room keys took **about 5 to 6 s** on this 4-vCPU x86 container [F, measured]. I estimate 15 to 40 s on a phone [E]. The slow half is exporting from wasm, not importing natively. Other people see a new, cross-signed (so trusted) device and the old one disappears. Nobody gets a key-change warning.
3. **Sable's PR #1607 had no migration.** If a wasm store existed, it showed "Sign out and upgrade". That deleted the local stores (keys included) without logging the device out on the server, and told users to restore from backup [F]. The rollback did the same in reverse: refuse wasm if a native store exists, offer a room-key file export, then sign out [F]. Stable Sable releases never shipped the engine without the rollback: v1.22.0 contains both commits. Only nightly/dev users from Aug 18 to Sep 9, 2026 ran native [F].
4. **Blocking bug: Kolpak's guard cannot see a real native store.** `SqliteCryptoStore::open(path)` treats `path` as a directory. Kolpak passes `<dir>/matrix-sdk-crypto.sqlite3`, so the database ends up at `<dir>/matrix-sdk-crypto.sqlite3/matrix-sdk-crypto.sqlite3`. `store_exists_at` then checks `is_file()` on what is actually a directory and returns `false` [F, verified]. Any migration that relies on "the native store exists, so wasm must not start" has to fix this first. Sable's rollback code has the same bug.
5. **Rollback to wasm is possible.** One way keeps the device and is mostly official: vodozemac `Account::to_libolm_pickle` feeds wasm `Migration.migrateBaseData`, room keys go through `importExportedRoomKeys`, and Olm sessions are lost. The other way is a new device: secrets bundle plus key export. The existing room-key-file escape hatch stays.
6. **Desktop:** the engine already compiles and registers on every Tauri target. Migrate Android first. A desktop on wasm and a phone on native are just two devices of one account, which is the normal Element Web plus Element X situation.
7. **Plan:** about **M to L** for the migration itself, excluding the engine adapter. The riskiest steps are (a) both copies of one Olm account running at once, (b) format drift in the IndexedDB reader, and (c) losing to-device messages at the cut-over.

---

## 1. Can the existing device move to native SQLite, keeping device id and identity keys?

### 1.1 Where the wasm store is and how it is protected

- **[F] Store name.** `getSessionStoreName` (src/app/state/sessions.ts:95-109) gives `rustCryptoPrefix = sync${userId}`, or `matrix-js-sdk` for old `fallbackSdkStores` sessions (sessions.ts:48-52, 96-100). After a store mismatch there is also a per-device prefix `sync${userId}:${deviceId}` (sessions.ts:107; used at src/client/initMatrix.ts:625). The real databases are `${prefix}::matrix-sdk-crypto` and `${prefix}::matrix-sdk-crypto-meta` (initMatrix.ts:347-356; matrix-sdk-indexeddb 0.18 `crypto_store/mod.rs:353, 478-479`).
- **[F] No passphrase or key.** Kolpak calls `mx.initRustCrypto({ cryptoDatabasePrefix })` and nothing else (initMatrix.ts:544-545). js-sdk then calls `StoreHandle.open(storePrefix, storePassphrase=undefined)` (node_modules/matrix-js-sdk/src/rust-crypto/index.ts:121-128, client.ts:2023-2031). The docs say that "If both this and `storagePassword` are unspecified, the store will be unencrypted" (client.ts:1974-1976).
- **[F] Value format when unencrypted.** Values are `MaybeEncrypted::Unencrypted(base64(serde_json(value)))` and keys are plain strings (matrix-sdk-indexeddb 0.18 `serializer/safe_encode/types.rs:146-154, 171-177, 207-221`). An older "legacy" format, plain JS objects, is still accepted on read (types.rs:225-270), so a reader must handle both.
- **[F] Schema.** The DB version is 107, the same `EXPECTED_SCHEMA_VERSION` as matrix-sdk-indexeddb 0.18 (`migrations/mod.rs:324`). The PoC opened a store written by wasm 18.4.0 and got `db.version == 107` with these object stores: `backup_keys, core, devices, gossip_requests, identities, inbound_group_sessions3, lease_locks, olm_hashes, outbound_group_sessions, received_room_key_bundles, room_key_backups_fully_downloaded, room_settings, rooms_pending_key_bundle, secrets_inbox2, session, tracked_users, withheld_sessions`. These names match the 0.18 source (`crypto_store/mod.rs:72-128`). The wasm binary is built from matrix-rust-sdk git rev `fd95d90` (paths inside `matrix_sdk_crypto_wasm_bg.wasm`) and vodozemac 0.10.0. Native 0.18 also uses vodozemac 0.10.0 (`matrix-sdk-crypto-0.18.0/Cargo.toml:266-269`).
- **[F] Security side note.** The private identity keys, cross-signing seeds and room keys therefore sit in **plaintext** in the WebView's IndexedDB files, in app-private storage. The native stores are also opened without a passphrase today: `engineOpen({ ..., passphrase: null })` at src/app/crypto/install.ts:21; the push mirror and the notification device use `SqliteCryptoStore::open(.., None)` at src-tauri/src/push_keys.rs:85 and notify_device.rs:164. So this is not a regression either way.

### 1.2 Every official export path (wasm/js-sdk side)

| Item | js-sdk `CryptoApi` | wasm `OlmMachine` (typings line) | Can it leave wasm? |
|---|---|---|---|
| Olm account (identity keys, one-time and fallback keys) | none | none. `identityKeys` gives public keys only. No pickle export [F: no `pickle`/`exportAccount` member in `matrix_sdk_crypto_wasm.d.ts` besides migration inputs] | **No** |
| Olm sessions | none | none | **No** |
| Room keys (inbound group sessions) | `exportRoomKeys` / `exportRoomKeysAsJson` (crypto-api/index.ts:153,164) | `exportRoomKeys(predicate)` (d.ts:2125) | Yes, but in the *export* format. That drops `sender_data`, forwarder data and `backed_up` (see 2.4) |
| Cross-signing private keys | `exportSecretsBundle?()` (crypto-api/index.ts:726; rust-crypto.ts:1535-1540) | `exportCrossSigningKeys()` (d.ts:2113), `exportSecretsBundle()` (d.ts:2140). Fails unless all 3 keys are present | Yes |
| Backup decryption key and version | `getSessionBackupPrivateKey()` (crypto-api/index.ts:557; rust-crypto.ts:1305), also inside the secrets bundle | `getBackupKeys()` | Yes |
| Device lists, user identities (pinning, previously-verified), tracked users, room settings | no export (device info can be queried) | `getUserDevices`, `getIdentity`, `trackedUsers()`, `getRoomSettings` (read-only views) | Only as public views. The native side can rebuild them from the server, but local pinning/verification-violation state would be lost |
| Dehydrated device | `startDehydration` (crypto-api/index.ts:715) | `dehydratedDevices().create()` (d.ts:1990; DehydratedDevices.create at d.ts:690) | **Not useful.** It creates a *new*, separate device and does not clone the current account [F: vodozemac `to_dehydrated_device` requires "a newly-created account that does not have any Olm sessions", account/mod.rs:498-508] |
| `Migration`, `BaseMigrationData`, `StoreHandle` | (js-sdk libolm migration, libolm_migration.ts:127-341) | `Migration.migrateBaseData/migrateOlmSessions/migrateMegolmSessions` (d.ts:1762-1832), `BaseMigrationData.pickledAccount` (d.ts:179-252) | **Import only**, libolm pickles into an IndexedDB store. There is no export counterpart. This is how Element Web moved users from libolm to Rust crypto while keeping their devices, by reading the old IndexedDB from JS (libolm_migration.ts). That is a precedent for the approach in 1.4, in the other direction |

**[F] Conclusion:** with official APIs alone you cannot keep the device. Room keys and secrets can move; the Olm account and Olm sessions cannot.

### 1.3 The native side's import paths (matrix-sdk-crypto 0.18 / matrix-sdk-sqlite 0.18)

All of these are public:
- `Account::from_pickle(PickledAccount)` (olm/account.rs:766-784) and `PickledAccount` with serde fields `user_id, device_id, pickle, shared, dehydrated, uploaded_signed_key_count, creation_local_time, fallback_key_creation_timestamp` (account.rs:378-399).
- `OlmMachine::with_store(user, device, store, custom_account: Option<vodozemac::olm::Account>)` (machine/mod.rs:309-341). This is a second way to inject an account into an empty store.
- `Session::from_pickle(our_device_keys, PickledSession)` (olm/session.rs:291-310). `InboundGroupSession::from_pickle` (group_sessions/inbound.rs:473). `PrivateCrossSigningIdentity::from_pickle` (olm/signing/mod.rs:626).
- `CryptoStore::save_pending_changes(PendingChanges{account})` and `save_changes(Changes{sessions, inbound_group_sessions, private_identity, backup_decryption_key, backup_version, devices, identities, room_settings, …})` (store/types.rs:59-103; trait in store/traits.rs), plus `save_tracked_users` (traits.rs:248).
- Official higher-level imports: `import_secrets_bundle` (store/mod.rs:1064-1098), `import_cross_signing_keys` (machine/mod.rs:2794), `import_room_keys(keys, from_backup_version, progress)` (store/mod.rs:1443-1462), `import_exported_room_keys` (store/mod.rs:1491-1497), `BackupMachine::import_backed_up_room_keys` (backups/mod.rs:606). Kolpak's engine already dispatches `importSecretsBundle`, `importCrossSigningKeys`, `importExportedRoomKeys`, `importBackedUpRoomKeys`, `saveBackupDecryptionKey`, `exportRoomKeys` and `exportSecretsBundle` (src-tauri/src/matrix_crypto/cross_signing.rs, backup.rs:174-211).
- There is **no** store-to-store migration helper (no IndexedDB-to-SQLite tool) in 0.18 [F: none in `matrix-sdk-crypto-0.18.0/src`; matrix-sdk-indexeddb is wasm-only].

### 1.4 Proof of concept: wasm IndexedDB to native SQLite, same device [F, run in this session]

Files (scratch only; nothing in the repos was changed):
- `<scratchpad>/poc/dump.cjs` and `<scratchpad>/poc/dump2.cjs`. These use Node with Kolpak's own `@matrix-org/matrix-sdk-crypto-wasm` 18.4.0 and `fake-indexeddb`. They create `OlmMachine.initialize(user, device, "sync@bob:example.org", undefined)`, which is the same naming and the same "no passphrase" as Kolpak. They give Bob an Olm session with Alice by claiming her one-time key, import 3 room keys, bootstrap cross-signing locally and save a backup key with version "7". They then **close the machine and read the database back with plain `indexedDB.open()` / `getAll()`**, decoding `JSON.parse(atob(value))`.
- `<scratchpad>/bench/src/bin/adopt2.rs`. This is a native Rust program against matrix-sdk-crypto 0.18 and matrix-sdk-sqlite 0.18. It deserializes those JSON values into `PickledAccount`, `PickledSession`, `PickledInboundGroupSession`, `PickledCrossSigningIdentity`, `BackupDecryptionKey` and `DeviceData`. It writes them with `save_pending_changes` / `save_changes` / `save_tracked_users`, reopens the store and builds `OlmMachine::with_store`.

Result:
```
identity keys equal: true
cross-signing private keys present: master=true self=true user=true
backup key public part equal: true (version Some("7"))
olm sessions with alice: 1; megolm sessions found: 3/3; tracked users: 1
```
Things the PoC found:
- **Own device must be copied.** The first attempt without the `devices` store panicked inside matrix-sdk-sqlite: "We should be able to find our own device." (`crypto_store.rs:1576`, reached from `get_sessions`). The migration must copy `devices`, or at least synthesize the own `DeviceData` (`DeviceData::from_account`, identities/device.rs:974), before Olm sessions are usable.
- Megolm pickles keep `sender_data`, `forwarder_data`, `imported`, `backed_up`, `shared_history` and `history_visibility` (fields seen in the decoded pickle). So unlike a key export, shields and backup state survive.
- Sizes: account pickle about 16 KB JSON, Olm session about 1.5 KB, Megolm session pickle about 1.2 KB, versus about 0.55 KB per exported key. 50k Megolm sessions are therefore about 60 MB of JSON, roughly 30 IPC batches of 2000.
- Not exercised but the same mechanism (serde types): `identities` (`UserIdentityData`, which holds pinned master keys and previously-verified flags), `olm_hashes`, `room_settings`, `withheld_sessions`, `secrets_inbox2`, `received_room_key_bundles`, `rooms_pending_key_bundle`, `room_key_backups_fully_downloaded`, `outbound_group_sessions`, and `core:HAS_MIGRATED_VERIFICATION_LATCH` (a custom value).
- Caveat [I]: fake-indexeddb in Node is not the Android WebView. The stored values are produced by the same wasm code, though, and the IndexedDB API is standard, so the risk is in volume and timing, not in format.

### 1.5 What a keep-device migration must carry

| wasm object store (key) | Native target | Needed? |
|---|---|---|
| `core:account` | `save_pending_changes(PendingChanges{account})` | **Required** (identity, one-time keys, fallback key, `shared`, counts) |
| `devices` (at least own device) | `Changes.devices.new` | **Required** for the own device (PoC); others keep local trust and Olm wedging index |
| `session` | `Changes.sessions` via `Session::from_pickle(account.device_keys(), …)` | Strongly recommended. Without them peers' Olm sessions to us break until unwedged, and room keys sent meanwhile can be lost |
| `inbound_group_sessions3` (`pickled_session`) | `Changes.inbound_group_sessions` | **Required** (history) |
| `core:private_identity` | `Changes.private_identity` | Required if cross-signing keys are cached |
| `backup_keys:recovery_key_v1`, `backup_version_v1` | `Changes.backup_decryption_key/backup_version` | Required if backup is used |
| `identities`, `tracked_users` | `Changes.identities`, `save_tracked_users` | Recommended (keeps TOFU pinning and verification-violation state; otherwise re-queried) |
| `room_settings`, `withheld_sessions`, `olm_hashes`, `secrets_inbox2`, MSC4268 stores, `core:dehydration_pickle_key`, `core:HAS_MIGRATED_VERIFICATION_LATCH` | matching `Changes` fields / custom values | Nice to have |
| `outbound_group_sessions` | `Changes.outbound_group_sessions` | Can drop (a new Megolm session on next send) |
| `gossip_requests`, `lease_locks`, `core:next_batch_token` | none | Drop (room-key requests are disabled in Kolpak's engine, mod.rs:203; js-sdk keeps its own sync token) |

### 1.6 Reading the WebView's IndexedDB from native code: no

[F/I] On Android the WebView keeps IndexedDB under the app's `app_webview/…/IndexedDB/<origin>.indexeddb.leveldb`. The format is Chromium's internal LevelDB layout: Chromium's own IDB key encoding, values in V8 structured-clone serialization, optional compression and external blob files. This is a private implementation detail that can change with any WebView update, and the WebView auto-updates separately from the app. Chromium also holds the LevelDB lock while the WebView runs. Desktop is different again: WebView2 and CEF are Chromium variants with their own profile paths, and WKWebView and WebKitGTK use WebKit's own SQLite-based IndexedDB with WebKit serialization. You would need one parser per engine and version. JS inside the webview gets the same data through a stable, standard API with no parsing at all (1.4). **Do the reading in JS and the writing in Rust.**

### 1.7 Answer to Q1

- **[F]** Same device id and identity keys **can** be kept: read the unencrypted IndexedDB from JS, hand the pickles over Tauri IPC, write them with matrix-sdk-crypto 0.18's public store API. It works with the shipped wasm 18.4.0 (schema 107) and native 0.18 (both on vodozemac 0.10.0).
- **[I]** The weakness is that it depends on undocumented internals (object store names, `MaybeEncrypted` encoding, pickle serde shapes). It has to be pinned to a known schema version and refuse anything else, falling back to the new-device path. The same approach would stop working if Kolpak ever passed a `storageKey`. The JS side would hold the key anyway, but would then need matrix-sdk-store-encryption's ChaCha20/HMAC scheme reimplemented.
- **[F]** Under the same device id, rotating to new identity keys is not an option. Peers refuse an ed25519 change for a known device (`SignatureError::SigningKeyChanged`, identities/device.rs:885-897), and Kolpak already documents that the server keeps the old published keys (initMatrix.ts:401-402, `StrandedCryptoStoreError`).

---

## 2. If the device is not kept: the new-device path

### 2.1 Steps

1. **Pre-flight on the running wasm device** [F APIs exist]: `getCrossSigningStatus()` (are private keys cached?), `getSessionBackupPrivateKey()`, backup enabled and up to date. If the cross-signing keys are missing, ask for the recovery key (4S) first, because `exportSecretsBundle` fails without all three keys (native store/mod.rs:1015-1031; wasm d.ts:2127-2140). Offer the existing encrypted key-file export as insurance (`LegacyKeyExport`, src/app/pages/client/LegacyKeyExport.tsx).
2. **Sign in a new device with the password.** The owner's server has no `m.login.token`, so `requestLoginToken` fails. Kolpak already has exactly this code for its notification device: password `/login` from native code (src-tauri/src/notify_device.rs:404-420, `kolpak_notify_login`; TS fallback at src/kolpak/notifications/notifyDevice.ts:64-87). No user-interactive auth is needed for `/login`.
3. **Open the native store for the new device** (`engine_open`), upload device keys and one-time keys (outgoing requests).
4. **Self-verify:** export the secrets bundle from wasm (`mx.getCrypto().exportSecretsBundle()`) and import it natively (`importSecretsBundle`, which marks the own identity verified and stores the backup key: store/mod.rs:1064-1098). Then sign the new device with the self-signing key: from the native side, or from the still-running wasm device with `crossSignDevice(newDeviceId)`, the way Kolpak already verifies its notification device (notifyDevice.ts:31-55).
5. **Copy room keys** in batches of 2000. Reuse the push-key mirror pattern: `olmMachine.exportRoomKeys(predicate)` with a "not copied yet" predicate (src/kolpak/notifications/pushKeyMirror.ts:32, 115-145) into native `importExportedRoomKeys`. Alternatively, if server-side backup is complete, the native device can download everything with `importBackedUpRoomKeys` (backup.rs:174-186) and skip the wasm export.
6. **Overlap, then final delta.** Keep the old device syncing until senders have seen the new device. Then stop the wasm client and run one last delta export.
7. **Switch the session** in localStorage to the new device id and token. Start a fresh sync store, because to-device and device-list streams are per device.
8. **Log the old device out** with `POST /logout` using **its own** access token. That deletes the device and its keys and needs no password (user-interactive auth is only needed for `DELETE /devices/{id}`). Note [F]: Kolpak's current "sign out" helpers only delete local stores and do **not** log out on the server (`discardSessionStores`, initMatrix.ts:365-370, used by `signOutForCryptoRecovery`, ClientRoot.tsx:340-350), so they leave ghost devices behind.
9. Delete the old wasm IndexedDB stores.

### 2.2 What the user must do

- Enter the account password once.
- Enter the recovery key, if the phone does not have the cross-signing keys cached.
- Wait for the copy (progress bar).
- Optionally save a key file first.

Nothing is needed from other people.

### 2.3 How long the native import takes [F measured, E for phones]

Benchmark: `<scratchpad>/bench/src/main.rs`. It is a release build against matrix-sdk-crypto 0.18 and matrix-sdk-sqlite 0.18 (bundled SQLite), on 4 vCPU x86_64. It imports `ExportedRoomKey` JSON the way the Tauri command does: parse JSON, then `import_exported_room_keys`.

| keys | store passphrase | batch | JSON size | import | re-import (all duplicates) | export | DB on disk (with WAL) |
|---|---|---|---|---|---|---|---|
| 20,000 | none | 2000 | 10.8 MB | 1.83 s | 1.77 s | 0.31 s | 28 MB |
| 20,000 | yes | 2000 | 10.8 MB | 2.01 s | 2.13 s | 0.50 s | 39 MB |
| 50,000 | none | 2000 | 27.1 MB | 5.44 s | 5.19 s | 0.74 s | n/a |
| 50,000 | yes | 2000 | 27.1 MB | 5.96 s | 5.85 s | 1.27 s | n/a |
| 50,000 | yes | 50,000 | 27.1 MB | 4.90 s | 5.81 s | 1.19 s | n/a |

- [E] On a mid-range phone, expect roughly 3 to 6 times slower: **about 15 to 40 s for 50k keys natively**. Store encryption costs about 10%.
- [I] The bottleneck is the wasm export and the IPC transfer. Kolpak's own notes say a full wasm export "every few minutes may never finish on a phone" after an Element key import, which is why the mirror copies in batches of 2000 (commit c909aec; pushKeyMirror.ts:21-24).
- [F] The owner's phone already measures real numbers: the push-key mirror records `ms` per copy (push_keys.rs:100-108), shown under Settings, Notifications, "Message text in notifications". **Check those numbers before committing to either path.**
- [F] Each import does one store lookup per key and then one write transaction (store/mod.rs:1499-1537). Re-importing duplicates costs about the same as importing, so a final delta export should filter with a predicate instead of re-sending everything.

### 2.4 Side effects of the key-export route

- **[F] Imported keys lose provenance.** `TryFrom<&ExportedRoomKey>` sets `sender_data: SenderData::default()` and `imported: true` (group_sessions/inbound.rs:804-842). Decrypted history then shows `DeviceLinkProblem::InsecureSource` (machine/mod.rs:3087-3100), the grey "authenticity cannot be guaranteed" shield, on every old message.
- **[F] Re-uploading to backup.** Exported keys arrive with `backed_up = false` unless imported with `from_backup_version` (store/mod.rs:1443-1530). The native backup loop would re-upload them in batches of 100 (backups/mod.rs:135, 529): about 500 requests for 50k keys. Mitigation: import with the current backup version, but only if the backup really is complete.
- The keep-device path (1.4) avoids both problems, because the pickles carry `sender_data` and `backed_up`.

### 2.5 What changes for other people

- **[F/I] New device.** A new device appears in the account. Because it is signed by the self-signing key, contacts who verified the user treat it as trusted, and contacts who did not verify the user see no per-device warning anyway. The user's own other clients (for example Element) list a new verified session. They may briefly show a "new login" prompt if signing lags behind the login [I].
- **[F] Old device.** It disappears after `/logout`. [I] matrix-sdk-crypto senders rotate their outbound Megolm sessions in shared rooms when a recipient device is deleted, which costs a little extra to-device traffic and is harmless.
- **Per-device verification.** Anyone who verified the old *device* individually (legacy device verification, not cross-signing) would need to do it again. This is rare.
- **[F] The Kolpak notification device keeps working.** It was cross-signed with the user's self-signing key (`crossSignDevice`), not by the old device, so its signature stays valid. The push-key mirror is per (user, device) (push_keys.rs:52-56, `mirror_dir`), so it must be re-seeded for the new device id, or retired once the main store is native.

### 2.6 Messages that arrive during the switch

- [I] Senders encrypt room keys for every device they know when they send.
  - Before the new device exists, keys go to the old device: covered by the copy.
  - Once senders process `device_lists.changed`, keys go to both devices.
  - In the window after the old device stops syncing but before senders have noticed the new device, keys go only to the old device. Those are lost unless the old device was still syncing (hence the overlap and the final delta in steps 6 and 7) or they are in server-side backup.
- Server backup only helps if some device uploaded the keys, normally the receiving device itself. Keep the overlap a few minutes long and let the old device's backup loop finish before `/logout`.
- An optional extra net is device dehydration (MSC3814). It needs server support that is unknown for the owner's homeserver, so do not rely on it.

---

## 3. What Sable's PR #1607 did about migration, and what happened at rollback

Source: `/home/user/sableclient/sable`, branch `pr1607` at `b296ed8b9` (Aug 18, 2026), with later history on `origin/dev`.

- **[F] No data migration.** In `src/app/crypto/install.ts` at b296ed8: `rustEngineEnabled()` checks whether `${prefix}::matrix-sdk-crypto` exists. If it does, it throws `LegacyWasmCryptoStoreError`: "Sign out and sign in again to continue. Local encrypted-message keys from this installation will need to be restored from backup." When `indexedDB.databases` is missing it *assumes* a legacy store. `ClientRoot.tsx` (b296ed8:427-505) showed "Encrypted chat needs a one-time upgrade… Sign out and upgrade". The handler (b296ed8 ClientRoot.tsx:349-359) calls `discardSessionStores` (which deletes the wasm IndexedDB, keys included), removes the session and reloads. **There is no key export and no server-side logout**, so the old device stayed on the server as a ghost and keys not in backup were gone. New sign-ins went straight to native (`installRustCrypto`, with `passphrase: null` by default).
- **[F] Bug tail.** Aug 18 to Sep 8 brought a stream of engine fixes on dev: verification reverting or being swallowed, backup restore, a first encrypted send taking up to 40 s (#1998), key-query ordering, a membership/send race, and atomic engine open across the push and webview paths (`git log b296ed8b9..origin/dev`, e.g. 6f6154dc7, a9eaf5584, 1aeca2d02, b98b7cb86).
- **[F] Rollback.** `656e1a852` "fix: restore Matrix SDK crypto" (#2074, Sep 9) deleted `EngineCrypto.ts` (2499 lines), the verification and push code and many tests. It kept the Rust engine and replaced the guard with today's `NativeCryptoStoreError`: if a native store exists, refuse wasm and offer `exportRoomKeys` through the engine into an encrypted key file, then "Sign out and sign in again" (same file in Kolpak: src/app/crypto/install.ts:9-44; UI at ClientRoot.tsx:505-529 and LegacyKeyExport.tsx). `37c0b9920` (#2078, Sep 10) removed an older "wipe all stores on mismatch and reload" path (another data-loss trap) in favour of preserving stores. `44f427842` (#2082) added the per-device prefix fallback.
- **[F] Who was affected.** `git tag --contains b296ed8b9` and `--contains 656e1a852` both start at `v1.22.0` (Sep 17). So no stable release had the engine without the rollback; only nightly/dev builds from Aug 18 to Sep 9 did. The 1.22.0 changelog still credits #1607 with "decrypt push previews through the Rust crypto engine". Kolpak's history starts Sep 10 (after the rollback) and uses its own app id `com.klpq.kolpak` (src-tauri/tauri.conf.json:5). **No Kolpak install ever had a native store**, so Kolpak's guard has never been exercised.
- **[I] What rollback users actually got.** Because of the bug in 4.3, the post-rollback guard most likely did not fire for real native stores. On those nightly users' devices wasm would start with a fresh account on an existing device id, which is the "stranded" situation Kolpak's later `StrandedCryptoStoreError` describes. Either way, the recovery action (`discardSessionStores`) again did not log the device out on the server.

---

## 4. Failure modes, data-loss risks and rollback

### 4.1 During the switch (keep-device path)

| Risk | Consequence | Mitigation |
|---|---|---|
| **Both copies of one Olm account run** (wasm restarts after the snapshot, an old build without the guard, a crash before the wasm store is deleted) | One-time key reuse and diverging Olm ratchets. To-device messages are consumed by whichever copy syncs first, so the other misses room keys. This kind of corruption is silent and hard to repair | Stop the client before the snapshot; a working guard (4.3); an explicit per-session "backend = native" flag in session storage; delete the wasm IndexedDB right after the first successful native start; never ship a build that can open the wasm store once the flag is set |
| Crash mid-copy | Partial native store | Write to a **staging directory**, verify, then rename into place atomically (close the store and checkpoint WAL first). Until the rename, wasm is still the truth and the copy can be retried |
| Partial or wrong copy (reader bug, schema drift) | Missing room keys, broken Olm sessions | Check that native identity keys equal the server's published keys (Kolpak already has `fetchPublishedDeviceKey`, initMatrix.ts:588); check that per-store counts match (`roomKeyCounts()` against `inbound_group_session_counts`); allow-list `db.version`, refuse unknown versions and fall back to the new-device path |
| To-device messages processed by wasm after the snapshot | Lost room keys | Stop sync, then snapshot. js-sdk's sync token is separate and is kept, so native resumes from the persisted token. Older timeline events may be re-delivered (harmless) |
| User has no backup and the switch fails | History loss | Pre-flight: require backup enabled and in sync, or a saved key file, before starting |

### 4.2 Day to day on native

- **SQLite corruption.** [I] It is rare with WAL and bundled SQLite. Chromium IndexedDB on LevelDB has its own corruption history. The recovery is identical either way: new device plus backup restore. Keep server-side key backup on and nag if it is off.
- **Two machines on one store.** In-process, the `ENGINES` registry keeps one `OlmMachine` per account (src-tauri/src/matrix_crypto/mod.rs:31-77). Sable needed a fix to make open and release atomic across push and webview (6f6154dc7). If push decryption ever moves to a separate process (for example an Android service in another process or an iOS extension), that is a new corruption vector.
- **Losing the store passphrase.** It is not an issue today (no passphrase). If one is added, keep the key in the Android Keystore *without* user-authentication binding, or a lock-screen change can make the store unopenable, which means the device is lost (new device plus backup).
- **App data cleared or app uninstalled.** Both stores are lost, exactly as today.
- **Android Auto Backup.** [F] The manifest sets no `android:allowBackup` / `dataExtractionRules` (src-tauri/gen/android/app/src/main/AndroidManifest.xml), so the platform default (backup on) applies. [I] Restoring to a new phone could clone the crypto store and session (this applies to today's WebView IndexedDB too). Exclude the crypto directories, or turn backup off, as part of this work.
- **Engine parity bugs.** These are the biggest real risk, judging by Sable's three weeks of fixes. That belongs to the engine workstream, but it is why the migration needs a rollback.

### 4.3 Blocking bug in today's guard [F, verified]

- `open_machine_locked` passes `store_db_path(dir) = dir/"matrix-sdk-crypto.sqlite3"` to `SqliteCryptoStore::open` (src-tauri/src/matrix_crypto/mod.rs:122-124, 190, 195).
- `SqliteCryptoStore::open(path)` calls `create_dir_all(path)` and opens `path/matrix-sdk-crypto.sqlite3` (matrix-sdk-sqlite-0.18.0/src/crypto_store.rs:146-166; lib.rs:222-226).
- So the real database is `dir/matrix-sdk-crypto.sqlite3/matrix-sdk-crypto.sqlite3`, and `store_exists_at` (mod.rs:144-150) tests `metadata(dir/matrix-sdk-crypto.sqlite3).is_file()`. That is a directory, so the result is `false`. `ensureSdkCryptoCanStart` (install.ts:40-44) therefore never fires for a store created by `engine_open`.
- Verified: the benchmark printed `is_file=false is_dir=true contents=["matrix-sdk-crypto.sqlite3", "…-wal", "…-shm"]` for the path passed to `open`.
- The unit test `store_exists_only_accepts_the_crypto_database_file` (mod.rs:331-341) writes a placeholder *file* at that path, so it passes without catching this. Sable `origin/dev` has the identical code.
- Fix (S): open the store on `dir` and check `dir/matrix-sdk-crypto.sqlite3`, or keep the layout and test `is_dir()` plus the inner file. Then test against a real `SqliteCryptoStore`.

### 4.4 Rollback plan: native back to wasm

- **R2, new wasm device (official, always available while native can open its store)** (M). Password login for a fresh device, then native `exportSecretsBundle` into js-sdk `importSecretsBundle` (crypto-api/index.ts:732), native `exportRoomKeys` (batched; today's dispatch returns everything in one string, backup.rs:201-211, so add a paged variant) into js-sdk `importRoomKeysAsJson`, cross-sign, then `/logout` the native device. This has the same shield and backup side effects as 2.4.
- **R1, keep the device (mostly official)** (M to L).
  - Native: vodozemac `Account::to_libolm_pickle(pickle_key)` (vodozemac-0.10.0/src/olm/account/mod.rs:471-475; it keeps identity, one-time and fallback keys, account/mod.rs:745-788), plus cross-signing seeds (`export_cross_signing_keys`, store/mod.rs:943) and backup key and version.
  - wasm: `Migration.migrateBaseData(BaseMigrationData{pickledAccount, privateCrossSigning*, backupRecoveryKey, backupVersion, userId, deviceId}, pickleKey, StoreHandle.open(prefix))` (d.ts:179-252, 1762-1786) before `initRustCrypto`. This is the same entry point js-sdk used for the libolm migration (libolm_migration.ts:159-230).
  - Room keys go through `importExportedRoomKeys`. vodozemac 0.10 has no `to_libolm_pickle` for Megolm or Olm sessions (only `from_libolm_pickle`, inbound_group_session.rs:435, session/mod.rs:353), so `migrateMegolmSessions` cannot be fed.
  - **Olm sessions are lost**. Peers re-establish them by unwedging, and keys sent in the gap come from backup.
  - Alternative: write the IndexedDB object stores directly from JS, the inverse of 1.4. That keeps everything but is unofficial.
- **Last resort (exists today).** `NativeCryptoStoreError.exportRoomKeys` into an encrypted key file (install.ts:9-35, LegacyKeyExport.tsx), then sign in again and import the file. Keep this path and fix the guard so it can actually be reached.
- Operationally: ship native as a per-account opt-in, keep the wasm path in the app for several releases, and gate everything on the backend flag in session storage rather than on file existence.

---

## 5. Desktop (Windows, Linux, macOS)

- **[F] The engine is already built and registered on all Tauri targets.** `default = ["wry", "updater", "matrix-crypto", "geolocation"]` (src-tauri/Cargo.toml:215) and `engine_*` are registered under `#[cfg(feature = "matrix-crypto")]` with no OS gate (src-tauri/src/lib.rs:511-520). The store goes in `app_local_data_dir()/matrix-crypto/<account>` (mod.rs:112-142). The push mirror and the notification device are Android-only (lib.rs:17-20, 542-560).
- **[I] Android first, desktop optional.** The native engine's main payoffs (decrypting while the WebView is frozen, no wasm memory and CPU in a suspended WebView) are Android problems. Desktop WebViews keep running.
- **The wasm backend never goes away.** Kolpak also ships a web build (docs/Dockerfile, docs/Caddyfile), which must stay on wasm, so the TS side has to keep both backends (RustCrypto and the engine adapter) indefinitely anyway. Desktop can switch later with the same migration code; the JS reader works in WebView2, CEF, WKWebView and WebKitGTK because it uses the standard IndexedDB API.
- **[F/I] Mixing is fine.** Each install is its own device with its own Olm account and store. Desktop on wasm with the phone on native is like Element Web next to Element X: different implementations of the same lineage, sharing only server-side state (cross-signing, 4S, key backup) in spec formats. The only hard rule: **never copy a crypto store between installs** (profile sync, manual app-data copy, Android backup restore), because that creates a cloned device.

---

## 6. Migration plan

Prerequisite (not sized here): the TS engine adapter reaches parity, behind a per-account flag.

| # | Step | Size | Notes |
|---|---|---|---|
| 1 | Fix the native store layout and existence check (4.3), with tests on a real `SqliteCryptoStore` | S | Blocks everything else |
| 2 | Per-session `cryptoBackend: "wasm" \| "native"` flag in session storage; the guard keys off the flag (and the store) | S | The single source of truth for "which copy is live" |
| 3 | Android backup exclusion for crypto stores (`dataExtractionRules`) | S | Also benefits today's wasm setup |
| 4 | Pre-flight screen: backup on and complete, cross-signing keys cached (else recovery key), optional key-file export | S | Reuse LegacyKeyExport |
| 5 | **JS IndexedDB reader**: find the right DB (3 candidate prefixes, match `core:account` user and device), allow-list `db.version` (107), decode `MaybeEncrypted` and legacy values, stream object stores with cursors in batches; tests with real wasm 18.4.0 on fake-indexeddb (as in the PoC) | M | Pin to the wasm version; bumping the wasm package requires re-validating the reader |
| 6 | **Native adopt command** (`engine_adopt_begin/append/commit`): staging dir, `from_pickle` per type, own device first, batched `save_changes`, tracked users and custom values, then verification (identity equals server-published keys, counts), checkpoint, atomic rename | M | Golden-JSON fixtures produced by step 5's tests |
| 7 | Orchestrator: stop client and sync, snapshot, transfer with progress, verify, commit, flip the flag, reload, delete wasm IndexedDB after the first good native start | M | |
| 8 | Fallback new-device path (2.1): native password login (reuse notify_device.rs), secrets bundle, key copy (reuse pushKeyMirror batching, paged native import), cross-sign, overlap and final delta, `/logout` the old device | M | Also the path when the reader refuses the store |
| 9 | Rollback R2 (new wasm device), plus a paged native `exportRoomKeys`; R1 optional | M (R1: +M to L) | |
| 10 | End-to-end tests against a local Synapse (Kolpak already runs Synapse-backed tests for the notification device, commit bfde975): a wasm device exchanges messages, migrates, then decrypts old and new messages; peers see no key change; rollback works; a crash at each phase recovers | L | |
| 11 | Retire or adjust the push-key mirror and the notification device once the main store is native (push can decrypt from the main store, Element X style) | S to M | Optional follow-up |

**Total:** about M to L for the migration, excluding the engine adapter.

**Recommendation:** make keep-device (steps 5 to 7) the primary path because it needs no password, keeps shields and backup state, and nothing changes for contacts. Make new-device (step 8) the automatic fallback.

**Riskiest steps:**
1. **Two live copies of one account** (step 2 plus the guard fix). This is the worst failure, because it corrupts silently.
2. **Reader format drift** (step 5). It depends on matrix-sdk-indexeddb internals, so mitigate with the version allow-list, golden tests and the fallback.
3. **The cut-over window** (step 7): to-device messages consumed by the wrong copy, or a crash between rename and deleting the IndexedDB.
4. Outside this report, but the real reason Sable rolled back: **engine parity** (verification, backup, send latency). Ship native as an opt-in with rollback (step 9) ready on day one.

---

## Appendix: reproducing the PoC and benchmark

- Benchmark: `cd <scratchpad>/bench && CARGO_TARGET_DIR=../bench-target cargo build --release --offline && TMPDIR=.. ../bench-target/release/keybench 50000`
- Keep-device PoC: `cd <scratchpad>/poc && NODE_PATH=/home/user/kolpak-matrix/node_modules node dump2.cjs`, then `<scratchpad>/bench-target/release/adopt2 dump2.json`. `keys.json` is produced by the `mkkeys` binary.
- Nothing in `/home/user/kolpak-matrix` or `/home/user/sableclient/sable` was modified.
