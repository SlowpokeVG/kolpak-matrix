# C: Who consumes to-device messages when the webview and the push handler share one device?

Scope: read-only research for the "move all crypto to one native OlmMachine" spike. I modified no repository.

Sources:
- Kolpak tree `/home/user/kolpak-matrix` (HEAD 5765859).
- Sable clone `/home/user/sableclient/sable`: branch `pr1607` = b296ed8b9, plus `origin/dev`.
- matrix-js-sdk 42.3.0 in `node_modules/matrix-js-sdk/src`.
- Vendored crates in `~/.cargo/registry/src/index.crates.io-*`: `matrix-sdk{,-base,-common,-crypto,-sqlite}-0.18.0`.
- The local Synapse 1.166 venv: `.../scratchpad/synapse/venv/lib/python3.13/site-packages/synapse`.

**matrix-sdk-ui is not vendored.** It is not a Kolpak dependency (`src-tauri/Cargo.toml:79-92` lists only matrix-sdk with
`e2e-encryption,sqlite`, matrix-sdk-crypto and matrix-sdk-sqlite). To read it, I downloaded the published
`matrix-sdk-ui-0.18.0.crate` from static.crates.io into
`<scratchpad>/dl-msdkui/matrix-sdk-ui-0.18.0/`. I only read it and ran
nothing from it. I also fetched Synapse's `docs/changelogs/CHANGES-2024.md` into `.../scratchpad/dl-synchanges/` to
date the Simplified Sliding Sync (SSS) default.

Labels: **[F]** = fact, with the file:line that shows it. **[I]** = inference. **[M]** = from memory, not checked here.

---

## TL;DR

1. **[F] The server keeps one to-device inbox per device and deletes it by acknowledgement. Connections and sync
   flavours do not get their own copy.** Classic `/sync` deletes everything up to `since.to_device_key` on every
   request that has a `since` (Synapse `handlers/sync.py:762-771`). The SSS `to_device` extension deletes up to its
   own integer `since` (`handlers/sliding_sync/extensions.py:353-377`). Both use the same
   `delete_messages_for_device(user, device, …)`. A classic filter has no field that excludes to-device
   (`_generate_sync_entry_for_to_device` runs unconditionally, `sync.py:2585-2630`). Undelivered messages for a live
   device do not expire. They go only on acknowledgement or when the device is deleted (`handlers/device.py:913-935`).
2. **[F]/[I] With ONE OlmMachine instance, two consumers are safe for crypto. They are only untidy.** A consumer
   acknowledges only what it has already processed: js-sdk awaits `processSyncResponse` before its next request
   (`sync.ts:866-892`), and `receive_sync_changes` commits atomically (`machine/mod.rs:1728-1747`). So "deleted" always
   implies "already in the shared store". matrix-sdk-crypto stores Olm message hashes in SQLite and treats a second
   delivery as `ReplayedMessage`, not as a wedged session (`olm/account.rs:1186-1206`,
   `matrix-sdk-sqlite crypto_store.rs:639-640,1590`). Two things do break: (i) two OlmMachine instances over one store,
   and (ii) js-sdk-level consumers (verification UI, call keys), which miss events that the other path consumed.
3. **matrix-rust-sdk's answer:** a dedicated "encryption" sliding-sync connection with only the `to_device` and `e2ee`
   extensions. The room-list connection has neither. The to-device `since` token lives in the **crypto store**
   (`next_batch_token`) and is committed in the same transaction as the effects. In one process, an
   `EncryptionSyncPermit` mutex allows one encryption sync at a time. Across processes (the iOS NSE), the crypto-store
   lease lock does the same job. On Android (`SingleProcess`), the NotificationClient waits 200/400/800 ms for the
   running sync. If no sync is running, it takes the permit and runs 2 iterations itself.
4. **[F] Classic js-sdk cannot give up to-device ownership:** every classic `/sync` with `since` acknowledges. There
   are two ways around it: route the webview's `/sync` through native, or accept the webview as a second consumer
   (safe, see 2). **[F] Sliding sync can give it up.** Sable already wraps `mx.slidingSync`
   (`src/client/initMatrix.ts:281-337`), so dropping `extensions.to_device`/`e2ee` from the request is a few lines.
   js-sdk calls an extension's `onResponse` only for keys that are present in the response (`sliding-sync.ts:489-506`).
5. **[F] Synapse serves SSS natively, on by default since 1.114.0 (2024-09-02).** Synapse ≥1.120.1 is advisable because
   of CVE-2024-53867. In 1.166 it is still served only at
   `/_matrix/client/unstable/org.matrix.simplified_msc3575/sync`. js-sdk 42.3.0 uses that endpoint and always enables
   to_device, e2ee, account_data, typing, receipts and sticky events. Sable uses it on an opt-in basis, gated on
   `/versions` advertising `org.matrix.simplified_msc3575`.
6. **[F] Sable's PR did nothing about ownership.** Its push path only decrypted from the shared store and passed
   `passphrase: None`. The webview's sync stayed the only to-device consumer. A push merely asked the webview's paused
   sliding sync to "drain" to-device, which works only if the webview's JS runs. So the PR did not solve "a key that
   arrived while asleep, in a cold process".
7. **[F] Android: one process.** No component declares `android:process`. The push service is START_STICKY, so a cold
   process has the push service and Rust but no webview. **[I] The shared machine must be a process-global Rust
   singleton.** Today `engine_open` closes and *replaces* the registered machine (`matrix_crypto/mod.rs:193`), and that
   must change.
8. **Recommendation:** native owns the device's crypto and its to-device stream. The details:
   - one refcounted OlmMachine;
   - a native "encryption sync" (SSS `to_device`-only connection, falling back to a classic no-rooms `/sync`) with the
     token in the crypto store;
   - one in-process permit;
   - the push handler runs it NotificationClient-style;
   - the webview either never consumes to-device (SSS) or is a permit-guarded second consumer (classic);
   - credentials and the store key are available natively (wrapped by Android Keystore).

   The hard part is not the sync. It is porting js-sdk's crypto to the native machine (EngineCrypto), which Sable
   rolled back.

**Side finding (bug, today, sliding mode):** Kolpak's presence `/sync` (classic, with `since`) runs next to sliding
sync on the same device and keeps polling after sliding sync pauses in the background. Since Sable ec5c32465 it
*drops* the to-device events it receives, but it still acknowledges them. See §6.

---

## 0. Ground truth: how a device's to-device messages are handed out

| | Classic `/sync` | SSS `to_device` extension |
|---|---|---|
| Position | `since.to_device_key`, part of the opaque classic token | plain integer `extensions.to_device.since`, independent of the connection `pos` |
| Deletion | on every request with `since`: everything ≤ `to_device_key` (`sync.py:762-771`) | on every request with `since`: everything ≤ since (`extensions.py:353-377`) |
| Can a request skip it? | No. There is no filter field, and the to-device section is always built (`sync.py:2369,2585-2630`) | Yes: omit the extension or send `enabled: false` (`extensions.py:341-343`) |
| Batch | 100 per response (store default) | `min(limit,100)` (`extensions.py:386-392`) |
| Scope | (user, device) | (user, device). **Not per `conn_id`** |

The `e2ee` extension (device lists, OTK counts) is different. Device-list changes are computed from the connection's
own `pos` (`extensions.py:422-428`), so each connection sees its own deltas, and nothing is consumed. OTK counts are
current state. So two connections can both enable `e2ee` without harm. Only `to_device` is a destructive queue.

Consequences:
- Any two consumers on the same device compete: two classic syncs, two SSS connections with `to_device`, or one of
  each. Each one acknowledges, and so deletes, what the other may not yet have fetched.
- **[F] Synapse keeps undelivered messages until they are acknowledged.** I found no age-based expiry for existing
  devices in `storage/databases/main/deviceinbox.py`. Only deleted devices are purged (`handlers/device.py:913-935`).
  So "asleep for hours" loses nothing server-side. It only queues.

### Why two consumers are survivable with one machine, and fatal with two machines

- **Acknowledgement implies processed.** js-sdk classic awaits `processSyncResponse` (which awaits
  `preprocessToDeviceMessages`) before it issues the next request (`sync.ts:866-892`). The native side passes the
  token into `receive_sync_changes`, and that call commits the changes and `next_batch_token` in one store
  transaction (`machine/mod.rs:1733-1745,1829`). So every message the server deletes has already been processed by
  *some* consumer. With a shared machine, "some consumer" means "the store".
  - Caveat [F]: js-sdk sets its sync token *before* processing (`sync.ts:880`). If processing throws, for example
    because an IPC call failed, those messages are acknowledged anyway. This was already true with the wasm backend.
- **Double delivery is detected.** Suppose consumer A fetched a batch and has not acknowledged it, and consumer B
  fetches the same batch. Decrypting the same Olm message twice ends in `SessionWedged`. Because the message hash is
  known, it is rewritten to `ReplayedMessage`, so no unwedging dummy is sent (`olm/account.rs:1200-1206`). The hashes
  persist in SQLite (`olm_hash` table, `matrix-sdk-sqlite crypto_store.rs:639-640,917-919`). A room key that arrives
  twice is a no-op. Only *plaintext* to-device events can surface twice, for example unencrypted verification
  requests.
- **Two OlmMachine instances over one store are the real danger.** Each instance caches the Account and Olm sessions
  in memory, which risks one-time-key reuse and forked ratchets. matrix-sdk guards against this with the crypto-store
  lease lock plus a generation counter that forces a reload (`matrix-sdk-0.18.0/src/encryption/mod.rs:1800-1946`;
  `matrix-sdk-common cross_process_lock.rs:15-38`). Within one process, the rule is simply "one instance".
- **[F] matrix-sdk-crypto serializes calls on one instance.** `receive_sync_changes` takes a `StoreTransaction`,
  which holds the cache write lock (`store/mod.rs:585-587,427-429`). So concurrent calls from the webview path and the
  push path queue up instead of interleaving.

---

## 1. The options, and how matrix-rust-sdk solves it

### How matrix-rust-sdk does it (matrix-sdk-ui 0.18.0, read from the downloaded crate)

- **EncryptionSyncService** (`encryption_sync_service.rs`):
  - It is a sliding sync with id `"encryption"`, no lists and no rooms, with `with_to_device_extension(enabled)` and
    `with_e2ee_extension(enabled)` (`:78-87`).
  - Code comment: "Make sure to use the same `conn_id` and caching store identifier, whichever process is running
    this sliding sync. There must be at most one sliding sync instance that enables the e2ee and to-device
    extensions."
  - `.share_pos()` is commented out with "TODO: This is racy, needs cross-process lock". So the connection `pos` is
    not shared, but the to-device token is.
  - Use requires an owned `EncryptionSyncPermit` guard: "at most a single `EncryptionSyncService` running at any time
    in the entire app" (`:40-51`).
  - In multi-process mode, each iteration spin-takes the crypto-store lock for up to 60 s (`next_sync_with_lock`).
  - `run_fixed_iterations` tries the lock once. If it is busy, it sleeps one lease and tries again, and gives up if
    "the main process is running" (`:120-200`).
- **The token lives in the crypto store** (vendored matrix-sdk 0.18.0):
  - When `to_device` is enabled, every request restores `to_device.since` from
    `olm_machine.store().next_batch_token()` (`sliding_sync/mod.rs:445-523`, `sliding_sync/cache.rs:160-197`).
  - The response's `to_device.next_batch` goes into `EncryptionSyncChanges.next_batch_token`
    (`matrix-sdk-base response_processors/e2ee/to_device.rs:30-45`) and is committed with the changes. Whichever
    process runs next continues exactly where the last one stopped.
- **RoomListService** builds its connection with account_data, receipts and typing only. Its comment says: "The e2ee
  extensions aren't enabled in this sliding sync instance … So it's fine to enable position sharing"
  (`room_list_service/mod.rs:162-207`).
- **NotificationClient** (`notification_client.rs`):
  - `NotificationProcessSetup::MultipleProcesses` is "the case on iOS (NSE)"; it uses the cross-process lock.
  - `SingleProcess { sync_service }` is "the case on Android, where a notification will wake up the main app
    process" (`:59-80`).
  - `retry_decryption` (`:221-330`): if it gets the permit (`sync_service.try_get_encryption_sync_permit()`,
    `sync_service.rs:689-696`), it runs `EncryptionSyncService::new(.., Some((3 s poll, 4 s network)))` for **2
    iterations**: "the first iteration allows to get SS events as well as send e2ee requests; the second one let the
    SS homeserver forward events triggered by the sending of e2ee requests". Then it decrypts again.
  - If the app's sync service holds the permit, it waits 200, 400 and 800 ms and retries the decryption while the
    key is missing, then gives up.

So Element X never has two to-device consumers. There is one owner at a time, and the token travels with the store.

### (a) The push handler never syncs; it only decrypts from the shared store

What it buys over today's key copy (`push_keys.rs` + `pushKeyMirror.ts`) [I]:
- Zero lag. A key is decryptable natively the moment the webview's sync has processed it: no export/import, no 4 s
  debounce or 10-min timer, and no full export of tens of thousands of keys that never finishes before the app hides
  (HANDOFF 2026-11-26 suspected exactly that).
- Correct trust: the store knows devices, so it does not need the copy's `TrustRequirement::Untrusted`.
- Withheld notices (`m.room_key.withheld`) are visible, so the push path can say why it cannot decrypt.
- Keys restored from backup or imported are visible at once.
- One store to wipe, no duplicate key database, no export CPU.

What it does **not** buy: the stated weakness stays exactly as it is. A key for a session started while the app
slept is still in the device's server inbox, and nobody fetches it until the webview's sync runs. Sable's PR is (a),
plus "ask the webview to drain" (§3), and it had the same hole whenever the webview's JS did not run. Cost: the whole
crypto port (§5), for what is mostly a better copy. **Not worth doing on its own.**

### (b) A native "encryption sync" owns to-device; the webview's sync never processes it

- **Classic js-sdk: not possible on the same device.** Every classic `/sync` with `since` deletes to-device up to
  its position, and no filter can exclude it (§0). Stripping `to_device` from the response in JS would only *lose*
  messages: they would be acknowledged without being processed.
- Two workarounds:
  1. **Route the webview's `/sync` through native.** js-sdk issues it through `client.http.authedRequest(GET,
     "/sync")` (`sync.ts:940-946`), so a custom `fetchFn` or loopback proxy can intercept it. Native performs the
     request, feeds `to_device`/`device_lists`/OTK counts plus `next_batch` to the machine under the permit, and
     returns the body with `to_device.events` replaced by the already-decrypted events, which EngineCrypto passes
     through. That gives one processor, exactly once, and native finishes processing even if the webview's JS
     freezes mid-request. Cost: whole sync bodies cross IPC or the loopback.
  2. **Stop the webview's sync while native owns to-device.** js-sdk's `stopClient()` also stops crypto (HANDOFF
     2026-11-28). With EngineCrypto that only flips a flag, but a cleaner way is to gate the `/sync` request the way
     Sable gates SSS (`waitForResume` + AbortError, `initMatrix.ts:294-300`).
- **Sliding sync: possible and cheap, and it is Element X's design.**
  - The webview's connection drops `extensions.to_device` and `extensions.e2ee` in `installSlidingSyncRequestPatch`.
  - js-sdk then never calls `ExtensionToDevice.onResponse` (dispatch only for keys present, `sliding-sync.ts:489-506`).
    `ExtensionE2EE.onRequest` would still call `markAllTrackedUsersAsDirty` on pos-less requests; that is harmless
    with a native machine, or it can be skipped.
  - A native connection `conn_id: "encryption"` with only `to_device` + `e2ee` owns the stream. Its token is restored
    from and committed to the crypto store, as matrix-sdk 0.18 already does. Kolpak already depends on matrix-sdk 0.18
    with `e2e-encryption` and `sqlite`, so its `SlidingSync` builder and token logic are available. Alternatively, it
    can be hand-rolled the way `notify_device.rs` is.
  - Native must then also run while the app is in the foreground (verification, key gossip, OTK upload, device lists).
    It must also re-emit decrypted to-device events to the webview, because js-sdk's `processToDeviceMessages` feeds
    `ClientEvent.ToDeviceEvent` (MatrixRTC keys, verification) [I].

### (c) The push handler syncs with the shared since-token under a lock and hands the result to the shared machine

- **Literally sharing js-sdk's classic token: not coherent.** The classic token also positions rooms. js-sdk keeps it
  in `SyncApi` and its store (`store.getSyncToken()/setSyncToken`, `sync.ts:861,880`), and there is no API to inject
  an externally fetched response into a running loop. If native advanced it, the webview would silently skip
  timeline, state and account data.
- **Sharing only the to-device position: coherent.** The native consumer keeps its *own* chain (an SSS `to_device`
  integer, or a classic token from a no-rooms filtered sync, as `notify_device.rs:250-336` does) in the crypto store.
  The webview's sync keeps its own room chain and remains a second to-device consumer. By §0 this is safe with one
  machine. A token stored by native may lag the webview's acknowledgements by hours, and that is fine: the server
  skips deleted rows and returns only what is still queued.
- **Locking:** an in-process permit around "request → `receive_sync_changes` → outgoing requests". The webview
  cannot be trusted to release it promptly, because its JS may freeze while it holds a lease. So native should wait
  briefly (Element X: about 1.4 s) and then proceed anyway. That is safe because of the replay detection.
- **Do not mix token kinds in `next_batch_token`.** EngineCrypto must not pass js-sdk's classic token as
  `nextBatchToken` (Kolpak's `dispatch.rs:295-298` accepts one) if native uses an SSS integer there.

### (d) Keep a second notification device next to the shared one

- It never contends: it has its own inbox, and that is why `notify_device.rs` exists (HANDOFF 2026-11-28).
- It keeps both of today's weaknesses. Senders must encrypt for it, and it must sync at push time, which can fail.
- With a shared native device plus (b) or (c), it adds nothing except a second device the user sees and one more
  device every sender encrypts for. **Keep it only as a transitional fallback** until the shared path is proven.

---

## 2. Simplified Sliding Sync (MSC4186): Synapse, js-sdk, Sable

**Synapse**
- [F] Synapse 1.114.0 (2024-09-02): "Enable native sliding sync support (MSC3575 and MSC4186) by default" (#17648).
  1.114.0rc1 added the `/versions` flag `org.matrix.simplified_msc3575` (#17571) (`CHANGES-2024.md:486-496, 552-556`).
  Before that it was experimental behind `msc3575_enabled`.
- [F] CVE-2024-53867: "The Sliding Sync feature on Synapse versions between 1.113.0rc1 and 1.120.0 can leak partial
  room state changes" (`CHANGES-2024.md:96-100`). So ≥1.120.1 is advisable.
- [F] In 1.166: `msc3575_enabled` defaults to `True` (`config/experimental.py:121-124`).
- [F] The endpoint is still registered only at the unstable prefix (`rest/client/sync.py:854-856`:
  `"/org.matrix.simplified_msc3575/sync$", releases=[], v1=False, unstable=True`).
- [F] The `/versions` handler moved into `synapse_rust.abi3.so`, whose feature table contains
  `org.matrix.simplified_msc3575`.
- [F] Extensions: `to_device` ("MSC3885", `extensions.py:325-397`), `e2ee` ("MSC3884", `:399-447`).

**matrix-js-sdk 42.3.0**
- [F] `MatrixClient.slidingSync()` POSTs to `/_matrix/client/unstable/org.matrix.simplified_msc3575/sync`
  (`client.ts:8718-8719`).
- [F] `SlidingSyncSdk` always registers `to_device`, `account_data`, `typing`, `receipts` and `sticky events`, and
  adds `e2ee` when crypto callbacks exist (`sliding-sync-sdk.ts:415-423`). There is no switch per extension.
- [F] `ExtensionToDevice` keeps `nextBatch` **in memory only** (`:131-168`). After a reload it starts without `since`,
  and the server re-sends what was not acknowledged.
- [F] `ExtensionE2EE` marks all tracked users dirty on a pos-less request (`:88-102`).

**Sable / Kolpak**
- [F] Sliding sync is opt-in per session (`Session.slidingSyncOptIn`, Settings → General) and is used only when
  `/versions` advertises `org.matrix.simplified_msc3575`. Anything short of confirmation falls back to classic
  (`initMatrix.ts:693-731,797-818`).
- [F] Endpoint: js-sdk's. Each client gets its own random `conn_id` "sable-xxxxxxxx" (`initMatrix.ts:241-244,301-303`).
- [F] Extensions: js-sdk's full set. Sable scopes `typing` to active rooms (`scopeTypingExtension`) and also reads the
  `receipts`/`account_data` extension responses itself (`slidingSync.ts:921-930`).
- [F] `useSyncOrchestrator` pauses sliding sync 3 s after the app hides (`useSyncOrchestrator.ts:13,90`). A push
  calls `requestPushDrain()`, which runs at most 5 empty polls or 120 s (`slidingSync.ts:53-56,1052-1083`;
  `UnifiedPushNotifications.ts:554,1336`).
- [F] In sliding mode a separate classic presence-only `/sync` runs as well (`initMatrix.ts:822-826`,
  `presenceSync.ts:95-127`). See §6.
- [F] Default transport is classic. Classic sync is not paused in the background by anything.

---

## 3. What Sable's PR did about this

PR #1607: commit b296ed8b9 (authored 2026-08-18), merged as 0936da235 (2026-08-28), rolled back by 656e1a852
"fix: restore Matrix SDK crypto" (2026-09-09).

- **[F] Push path = option (a).**
  - `push.rs` (as of 6f6154dc7) `open_machine_for_push` returns the webview's registered machine, or opens the store
    if the process is cold. `decrypt_push_event` calls `decrypt_room_event`. `release_after_push` closes only a
    machine the push itself opened.
  - There is no network and no to-device handling.
  - `jni_push.rs` builds a current-thread tokio runtime and calls `decrypt_push(&store, None, …)`. **Passphrase
    `None`**. That matched the webview, which called `installRustCrypto(mx)` without options, so `engineOpen` got
    `passphrase: null` (PR `install.ts`).
- **[F] TS wiring = the webview stays the only to-device consumer.**
  - `EngineCrypto` implements js-sdk's sync callbacks over IPC: `preprocessToDeviceMessages`, `processKeyCounts` and
    `processDeviceLists` all go to native `receiveSyncChanges`, *without* a `nextBatchToken` (PR
    `EngineCrypto.ts:283-299,395-445`).
  - To get keys at push time, Sable resumed the paused sliding sync for a push drain: `resumeForPush` in 309a1dfb0
    (2026-08-23), later "keep draining until the payload arrives" (10737b103) and "bound the drain" (3995aa380).
    That needs a live webview whose JS runs.
- **[F] 6f6154dc7 "make opening and releasing the engine atomic across the push and webview paths"** added
  `OPEN_GUARD` around the push's open and `close_account_if` by `Arc::ptr_eq`, so a cold push never evicts the
  webview's machine.
  - **[I] It did not stop the reverse.** `open_machine_locked` still calls `engines().close_account(&account)` and
    registers a *new* instance (Kolpak `matrix_crypto/mod.rs:193`, `engine_open` `:223-252`). A push holding the old
    `Arc` and the webview's new instance coexist for the length of the push. That is harmless for decrypt-only, and
    unacceptable once the push path writes (syncs).
- **[F] ec5c32465 (2026-08-28) "stop presence sync from consuming to-device events"** removed the presence sync's
  to-device *processing*. It did not remove its acknowledging (§6).
- **[F] Nothing in the PR or its follow-ups** added a native sync, a to-device token in the store, or a cross-path
  sync lock. The question "who consumes" was never addressed. Sable instead kept making the webview's drain more
  reliable.

---

## 4. Android specifics

**One process.**
- [F] No `android:process` appears in the app manifest (`src-tauri/gen/android/app/src/main/AndroidManifest.xml`),
  the plugin manifest (`crates/tauri-plugin-notifications/android/src/main/AndroidManifest.xml`), or the merged
  release manifest (0 matches each).
- `EmbeddedPushService` (FGS `remoteMessaging`) returns `START_STICKY` (`EmbeddedPushService.kt:127`). After a kill,
  Android restarts the process for the service with no activity and no webview.
- The JNI push entry runs on the push executor thread and blocks on `tauri::async_runtime::block_on`, the same global
  runtime that Tauri commands use (`push_keys.rs:517-545`). A process-global Rust registry is therefore reachable from
  both paths. Kolpak's `engines()` is already a `OnceLock` static "so a push arriving while the app is cold has to
  reach the same machines without an AppHandle" (`matrix_crypto/mod.rs:31-38`).
- [M] The WebView's JS runs in a separate renderer process (multiprocess WebView on Android 8+). So "same process"
  covers Kotlin, Rust and the OlmMachine, but not the JS, which can be frozen or killed on its own schedule. That is
  one more reason for native to own the to-device stream.

**Cold start: opening the shared store.**
- [F] Today `engine_open` takes `passphrase` from JS (`matrix_crypto/mod.rs:223-241`). `nativeDecryptPush` has no
  passphrase parameter (`PushPayloadDecryptor.kt:23-29`), and Sable's cold path passed `None`.
- [F] Today's stores are all unencrypted at the app level: the webview's wasm store
  (`initRustCrypto({ cryptoDatabasePrefix })` with no storage key, `initMatrix.ts:545`), the key copy and the
  notification device. They rely on app-private storage and Android file-based encryption.
- Choices:
  1. **No passphrase**, for parity with today. This is simplest, and the cold path needs nothing.
  2. **A random 32-byte passphrase wrapped by an Android Keystore AES-GCM key.**
     - [I] Keystore is a fit if the key is generated *without* `setUserAuthenticationRequired` and *without*
       `setUnlockedDeviceRequired(true)`. Pushes arrive with the screen locked.
     - Have Kotlin unwrap it and pass it into the JNI call (or a one-time `nativeSetStoreKey`). Rust then caches it in
       a process-global `OnceLock`, so the webview path uses the same value.
     - Avoid Rust `FindClass` on the push thread: the system class loader there cannot see app classes [M].
     - The plugin already relies on Keystore for UnifiedPush WebPush keys (`CachedKeyManager.kt` wraps
       `DefaultKeyManager`).
  - In both cases, exclude the store, and the wrapped key, from Auto Backup and device-to-device transfer. The
    manifest sets no `allowBackup`/`dataExtractionRules`. A crypto store restored onto a second phone is a cloned
    device, which means wedged Olm sessions [I].
  - If unwrapping ever fails, the store is lost, so the app re-logs in on a new device and restores from backup.
- **Credentials are needed natively too, which is new for the shared device.** A push-time sync on the app's device
  needs its homeserver URL and access token. The app supports refresh tokens and OIDC
  (`initMatrix.ts:421,453,461,914-923`; `oidcTokenRefresher.ts`). If tokens are short-lived (MAS), native must be
  able to refresh, and the refresh-token rotation must have a single owner, or native and webview invalidate each
  other. matrix-sdk has a cross-process OAuth refresh lock for this (`matrix-sdk-0.18.0/src/authentication/oauth/cross_process.rs`).
  Today the notification device avoids the problem by having its own token (`notify_device.rs:46-58`).

**Locks needed in one process** [I]:
1. **Registry, one instance:** get-or-open with a refcount. Never close or replace an instance someone holds.
   `engine_open` must reuse the registered machine.
2. **Encryption-sync permit:** a `tokio::sync::Mutex`, like `EncryptionSyncPermit`. It covers every to-device consumer
   from request to commit: native foreground loop, push-time iterations, and the webview's `/sync` if it is routed or
   gated. The webview holds it through IPC with a lease (seconds). Native waits briefly, then proceeds anyway (safe,
   §0).
3. **Outgoing-request drainer:** one sender of `outgoing_requests` + `mark_request_sent`, so key uploads, claims and
   to-device sends are not duplicated. Sable needed "coalesce outgoing request drains" (41513d587). Native should own
   the drain; the webview only "kicks" it.
4. **Token store and refresh lock**, as above.
5. **Lifecycle lock:** logout or wipe takes (1) and (2), stops the native loop, writes a "logged out" marker that the
   push path checks, then deletes the store. A cold push must never re-create a wiped store.

The matrix-sdk cross-process lock and generation counter are not needed while everything stays in one process. They
become necessary if the push service ever moves to `android:process=":push"`.

---

## 5. Recommendation: "a push after hours asleep decrypts with the app's own device"

**Design: native owns the device's crypto and its to-device stream; the webview is a client of it.**

1. **One native OlmMachine for the app's device**, refcounted, with EngineCrypto in the webview over IPC (Sable's PR
   shape). Prerequisite and main cost: porting js-sdk's crypto. Sable's TS shim grew from 1,262 to 2,499 lines before
   it was deleted (spike B). There is also no wasm-store→SQLite account migration, so the switch means a new device:
   re-login, cross-sign, export and import room keys (`push_keys` already does that export).
2. **Native EncryptionSync (Rust)**, the only code that writes the to-device token. The token lives in the crypto
   store and is committed through `receive_sync_changes(next_batch_token)`.
   - Transport: an SSS connection `conn_id:"encryption"` with `to_device` (and `e2ee`) only, when `/versions`
     advertises `org.matrix.simplified_msc3575`.
   - Otherwise a classic `/sync` with `{"room":{"rooms":[]},"presence":{"types":[]},"account_data":{"types":[]}}` and
     its own token chain. That is `notify_device.rs:41-43,250-336` pointed at the app's device.
   - Drain the backlog in batches of 100, then make one acknowledging request.
3. **Push in background or cold, NotificationClient logic:**
   - decrypt from the store;
   - if the key is missing and the permit is free, run 1–2 iterations (poll ≤3–5 s), send outgoing requests (OTK
     top-up), and decrypt again;
   - if a live foreground loop holds the permit, wait 200/400/800 ms for it;
   - the existing retries (15 s, 1, 3, 8, 18 min; `UnifiedPushNotifier.scheduleDecryptRetry`) must **re-run the
     sync**, not just re-decrypt;
   - last resort: fetch that one session from key backup
     (`GET /room_keys/keys/{room}/{session}?version=`, decrypt with the stored backup key; `backup.rs` already
     imports backed-up keys). This helps only if another of the user's devices received the key and backed it up [I].
4. **The webview's sync:**
   - **SSS:** drop `to_device`/`e2ee` from its request; native runs the encryption loop continuously while the app is
     in the foreground. This is single-owner, exactly Element X.
   - **Classic** (Kolpak's default): either route `/sync` through native (single owner) or let the webview stay a
     permit-guarded second consumer (simpler; safe by §0).
   - In both cases, native re-emits the decrypted to-device events it consumed (verification, `m.secret.*` outcomes,
     MatrixRTC keys) to the webview. They are queued while no webview exists.
5. **Native credentials**: homeserver, user, device, access and refresh token. They live in a Keystore-wrapped file
   and are updated by the webview on login, refresh and logout. Native owns the refresh. **Store key**: none, or a
   Keystore-wrapped random key, as in §4.
6. Remove the key copy and the notification device once this works. Keep the notification device as a fallback while
   rolling out.

**Failure modes, and what covers each**

| Failure | Coverage |
|---|---|
| The homeserver is unreachable at push time, even though ntfy delivered the push | Retries re-sync; the placeholder stays until success or until the app opens |
| The key is sent but not yet delivered (federation lag of to-device EDUs relative to PDUs) | Short long-poll (3–5 s), then retries |
| The key was never sent to this device (unknown device, sender excludes unverified devices, session predates the join) | Backup fallback only if another own device has it; otherwise UTD, same as Element X |
| OTKs exhausted while asleep | The fallback key covers new Olm sessions; the push-time sync uploads OTKs (needs a token) |
| Access token expired; refresh contention | Native refresh plus a lock; if refresh fails, nothing can sync, and you get a placeholder |
| Two OlmMachine instances (a bug) | OTK reuse or forked ratchets, then wedged sessions; prevented by the registry rule |
| The webview consumes concurrently (classic) | Duplicate delivery is replay-detected; plaintext events may surface twice |
| The webview's JS freezes holding the permit | Lease timeout; native proceeds |
| The process is killed mid-batch | Atomic commit; the unacknowledged batch is redelivered (benign) |
| js-sdk's processing throws after it advanced the token (`sync.ts:880`) | Those to-device events are lost. This exists today; it argues for native-only ownership |
| Logout or wipe while a push is in flight | Lifecycle lock plus the logged-out marker |
| The server lacks SSS | Classic fallback, which works on any homeserver |
| The store is restored by backup or device transfer onto another phone | Exclude it from backup |

**What it needs from the server**
- Minimum, for the classic transport: nothing new. A `/sync` that delivers to-device and keeps it until it is
  acknowledged. Synapse does this indefinitely for existing devices (§0).
- For the SSS transport: MSC4186 at `/_matrix/client/unstable/org.matrix.simplified_msc3575/sync` with the
  `to_device` and `e2ee` extensions, advertised in `/versions`. That means Synapse ≥1.114.0, recommended ≥1.120.1.
  [M] conduwuit/Tuwunel also implement SSS; not checked.
- Pushes that carry the encrypted event (not `event_id_only`). Otherwise native must fetch the event with the token.
  The native path parses the content from the push today.
- Key backup (`/room_keys`) for the last-resort fallback.
- Long-lived access tokens, or a refresh flow native can run.
- **Unknown:** the owner's homeserver software and version, and whether its tokens expire. Check
  `/_matrix/client/versions` and the login response.

**One open question decides how urgent the native sync is:** does the webview's JS run in the background at all? The
2026-11-27 heartbeat diagnostics in `push_keys` status exist to answer it. If classic sync keeps running hidden, keys
already reach the store while the app is "asleep", and (a) would cover most cases. If it does not run (frozen
renderer or killed process), only a native to-device consumer helps.

---

## 6. Side findings (found on the way)

1. **[F]+[I] The presence sync acknowledges and discards to-device messages (sliding mode only).**
   - In sliding mode Kolpak runs `PresenceSyncManager`: a classic `GET /sync` with a presence-only filter, `since`
     set to its own token, and a 30 s long-poll every 20 s (`presenceSync.ts:95-127`, `initMatrix.ts:822-826`).
   - Synapse returns to-device in that response and deletes it on the next poll's `since` (§0). Since Sable
     ec5c32465, the manager ignores those events.
   - In the foreground, sliding sync usually fetches first, because it polls continuously and presence waits 20 s.
     But `useSyncOrchestrator` pauses only sliding sync after 3 s hidden. Presence keeps polling while JS runs, and
     nothing pauses it (`sendPresence` defaults to `true`, `settings.ts:408`).
   - So in the background, the presence sync can consume and drop room keys and Olm session messages. Result: UTDs in
     the app, and keys the push copy can never get.
   - Fix: stop presence in the background, or stop it whenever sliding sync is paused, or process to-device in it
     again. Note that SSS has no presence extension, which is why Sable added this sync. Check what sync kind the
     owner's phone reports.
2. **[F] `engine_open` replaces the registered machine** (`matrix_crypto/mod.rs:193`). See §3 and §4. It must become
   get-or-open before any push path writes.
3. **[F] js-sdk's sliding `to_device` token is not persisted** (`sliding-sync-sdk.ts:132-166`). Every webview reload
   restarts from no `since`. That is harmless, but it means the webview can never "hand over" a token.
4. **[F] `notify_device` keeps its since token in `session.json`** (`write_session` after the store commit) as well as
   in the store's `next_batch_token`. A crash between the two replays a batch, which is benign.
