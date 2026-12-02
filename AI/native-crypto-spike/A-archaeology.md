# A: The history of Sable PR #1607 (native Rust OlmMachine behind matrix-js-sdk)

Sources: the Sable clone at `/home/user/sableclient/sable` (branch `pr1607` = b296ed8b9, `origin/dev` @ 3adfe1e6c), the
cargo checkout of `tauri-plugin-notifications` at `/root/.cargo/git/checkouts/tauri-plugin-notifications-7e74919cfa53208e/92c96b3`,
and the Kolpak tree. I did not use the GitHub API. Both PR bodies (#1607, #2074) contain only the empty PR template.
No commit in the engine's life has a message body (apart from `Signed-off-by`). So every "why" below is an
**inference** unless it is marked as a quote or a code comment.

## TL;DR

- **#1607 did not plug an IPC proxy into matrix-js-sdk's `RustCrypto`.** It skipped `RustCrypto` and
  `mx.initRustCrypto()` completely. In their place it put a hand-written TypeScript `CryptoBackend` (`EngineCrypto`,
  1,262 lines at merge and 2,499 at rollback), assigned into the private field `mx.cryptoBackend`. Every OlmMachine call
  went through one Tauri command, `engine_invoke(userId, deviceId, method, argsJson)`. All of these calls were async.
  Rust did no networking: JS drained `outgoingRequests`, sent them with `mx.http`, and then called `markRequestAsSent`.
- **It lasted 12 days on `dev` and nightly.** It was merged on 2026-08-28 15:13 (0936da235). It was rolled back on
  2026-09-09 19:53 by #2074, "fix: restore Matrix SDK crypto" (656e1a852 / merge 05fe8f2c5), which deleted ~8,850 lines.
  Between the two, 37 commits touched engine paths (+6,605/−395 lines). 12 of their subjects are about verification,
  and several are "match upstream" ports of js-sdk behaviour. **No tagged release ever shipped the engine-backed
  client:** v1.21.0 came out 08-17 and v1.22.0 on 09-17. Only Tauri nightly (`moe.sable.client.nightly`) and PR builds
  ran it.
- **No reason is stated anywhere for the rollback.** My inference: the cost of re-implementing `RustCrypto` in TS
  (verification state, send ordering and key-claim races, backup and secret gossip) never converged.
- **What was kept:** the Rust engine minus its push files, plus an *inverted* guard. If a native store exists for the
  session's device, the app refuses to start the wasm crypto. It offers a one-time export of room keys from the native
  store and then a local sign-out and fresh login. The push decrypt (`push.rs`, `jni_push.rs`, `pushDecrypt.ts`) was
  **deleted**, not kept.
- **Push:** a process-global registry let a push reuse the webview's own `OlmMachine` when the app was alive. When the
  app was cold, the push opened the same SQLite file and closed it afterwards. **There was never a store passphrase:**
  every path passed `None`/`null`, so the SQLite store was unencrypted at rest.
- **Migration both ways meant re-login on a new device with no automatic key migration.** Old history came back from
  server key backup or a password-encrypted key export file.

---

## 1. What #1607 changed

### Commit facts

- PR head b296ed8b9 "feat(crypto): drive matrix-js-sdk crypto from a Rust engine over IPC".
  - Author date 2026-08-18. Its parent is 243908ebe (dev on 08-28), so the PR was squashed and rebased into one
    commit. Earlier iterations are not visible.
- Merge 0936da235 "…from a Rust OlmMachine over IPC (#1607)", 2026-08-28 15:13 +0200.
  - The only difference from the PR head is +3 lines in `.github/workflows/tauri-build.yml`.
- Size: 80 files, +11,331/−292 (`git show --stat b296ed8`).
- It also bundled unrelated push features: a built-in UnifiedPush distributor, MSC4174 web push, `webPushSupport.ts`
  and `deliveryRoute.ts`.
  - Its changeset `.changeset/embedded-unifiedpush-distributor.md` reads: "Add a built-in UnifiedPush distributor …,
    support MSC4174 …, and decrypt push previews through the Rust crypto engine."
  - That sentence appears verbatim in the v1.22.0 CHANGELOG, although the push-decrypt half had already been removed
    before v1.22.0 shipped (see §3).

### TypeScript files (at b296ed8, line counts at merge → at rollback)

| File | Role |
|---|---|
| `src/app/crypto/engineCrypto/EngineCrypto.ts` (1,262 → 2,499) | `class EngineCrypto extends TypedEventEmitter implements CryptoBackend`: the full replacement for js-sdk's `RustCrypto` |
| `src/app/crypto/olmMachine/engineInvoke.ts` (20) | `engineInvoke(identity, method, args)` → `invoke('engine_invoke', {userId, deviceId, method, argsJson})` → `JSON.parse` |
| `src/app/crypto/engineCrypto/outgoing.ts` (75 → 92) | maps wasm `RequestType` numbers to HTTP endpoints; sends `body` verbatim with `json:false` (signed bodies must not be re-serialised) |
| `src/app/crypto/engineCrypto/eventBridge.ts` (38 → 57) | `listen()` on the `matrix-crypto://…` Tauri events, filtered by `account` |
| `src/app/crypto/verification/{request,state,verifier}.ts` (247/114/250 → 308/123/268) | `EngineVerificationRequest` / SAS / QR wrappers that implement js-sdk's `VerificationRequest` and `Verifier` interfaces |
| `src/app/crypto/install.ts` (142 → 182) | `rustEngineEnabled()` guard + `installRustCrypto()` |
| `src/app/crypto/pushDecrypt.ts` (70 → 80) | `decryptPushEventNatively()` → `engine_decrypt_push` |
| Added later: `coalescedRunner.ts` (41513d587), `perSessionBackupDownload.ts` (6c0e89982), `secretStorageAccess.ts` (417c65875), `LegacyKeyExport.tsx` (53f39ecd2) | |
| Modified: `src/client/initMatrix.ts`, `src/app/pages/client/ClientRoot.tsx`, ~20 notification-settings files, `src/sw.ts`, generated Tauri bindings | |

At the moment of rollback the non-test TS shim was about 3,810 lines, with a similar amount of tests.

### Rust files (`src-tauri/src/matrix_crypto/`, 3,805 lines at merge → 5,048 before rollback → 4,708 now)

- `mod.rs`: registry, store paths, `engine_open` / `engine_close` / `engine_wipe` / `engine_invoke`.
- `dispatch.rs`: the big `match method { … }`, falling back to `devices`, `cross_signing`, `backup`, `rooms`,
  `verification` and `bundles` (`::invoke`).
- `args.rs`, `requests.rs`, `events.rs`, `wasm_enums.rs`.
- `push.rs` (284) and `jni_push.rs` (50, Android only).
- `message_flow.rs`: added in 645c1cc09; `#![cfg(test)]` two-peer tests only.
- Cargo:
  - `matrix-sdk`, `matrix-sdk-crypto` (`qrcode`, `experimental-push-secrets`, and later
    `automatic-room-key-forwarding`) and `matrix-sdk-sqlite` (`crypto-store`, `bundled`), all at 0.18.
  - These sit behind feature `matrix-crypto`, which was **added to `default`** (`Cargo.toml` diff in 0936da235).
  - The comment "Optional so regular builds don't pay the matrix-rust-sdk compile cost" is contradicted by the
    default-on feature. The same holds in Kolpak today: `src-tauri/Cargo.toml:77` versus `:215`.

### Design: how matrix-js-sdk was made to use the native engine (facts from the code)

1. **It replaced the backend, not the OlmMachine.**
   - `installRustCrypto()` (b296ed8 `src/app/crypto/install.ts`) calls `engineOpen(...)`, then
     `new EngineCrypto(mx, identity)`, then `(mx as unknown as {cryptoBackend?: unknown}).cryptoBackend = engineCrypto`.
   - `initMatrix.ts` called `installRustCrypto(mx)` *instead of* `mx.initRustCrypto(...)` whenever `isTauri()` was true
     and no wasm IndexedDB store existed.
   - Neither tree contains any `new RustCrypto` or import of js-sdk's `rust-crypto` module. The only exception is
     `isVerificationEvent`, imported in the final version.
   - Because `initRustCrypto` was skipped, the SDK wiring had to be redone by hand:
     - `reEmitCryptoEvents` (`ReEmitter` over 17 `CryptoEvent`s) was there at merge.
     - `wireCryptoClientEvents` (`ClientEvent.Event`, `RoomMemberEvent.Membership`, `RoomStateEvent.Events`) only
       arrived in c983a143d. At merge, `EngineCrypto` had no `onLiveEventFromSync`, `onRoomMembership` or
       `onRoomStateEvent` (grep on b296ed8), so in-room verification and membership-driven session invalidation were
       not wired.
2. **The Rust side mirrors the *wasm* OlmMachine API, so the TS could be ported from js-sdk's rust-crypto.**
   - Method names are wasm's camelCase: `receiveSyncChanges`, `outgoingRequests`, `markRequestAsSent`,
     `decryptRoomEvent`, `shareRoomKey`, `getMissingSessions`, and so on. There are 94 method names today.
   - Results reuse wasm class shapes (`"className": "DecryptionError"`, `"PlainTextToDeviceEvent"`) and wasm numeric
     enums (`wasm_enums.rs`: `RequestType` 0–6, `ProcessedToDeviceEventType` 0–3, `EncryptionAlgorithm`).
   - An unknown method returns `Err("OlmMachine method not implemented by the Rust engine: …")` (`dispatch.rs`, at the
     end of `invoke`).
   - *Inference:* the folder name `olmMachine/` and the wasm-shaped JSON suggest an earlier "proxy the wasm
     OlmMachine" idea. The squashed history cannot confirm it, and the shipped design is a full re-implementation.
3. **Sync versus async.**
   - Every engine call is a Tauri `invoke`, so every one is a Promise.
   - The CryptoBackend and CryptoApi members that js-sdk expects to be **synchronous** were answered from TS-side state:
     `getVersion()` (literal `'Rust SDK (Sable engine over IPC)'`), `setDeviceIsolationMode`,
     `get/setTrustCrossSignedDevices`, `getVerificationRequestsToDeviceInProgress`,
     `findVerificationRequestDMInProgress`, `globalBlacklistUnverifiedDevices`, and others.
     - The two verification lookups read a TS `Map<flowId, EngineVerificationRequest>`.
     - `prepareToEncrypt`, `onSyncCompleted` and `stop` fired and forgot.
   - The verification objects say so explicitly: "The interface's getters are synchronous, so state is held as a
     refreshed snapshot" (`verification/request.ts`, 656e1a852~1, line 30). Each to-device or in-room verification event
     triggers `refresh()` → `getVerificationRequest` over IPC → `apply(state)`.
   - With wasm, those getters read live Rust state. Here they read a snapshot that can be stale. *Inference:* this is
     where most of the 12 verification fix commits came from.
4. **Requests flowed JS → Rust → JS (pull model).**
   - `#flushOutgoingRequests` calls `outgoingRequests`, sends each request with `mx.http.authedRequest` (verbatim body,
     `prefix:''`, `json:false`) and then calls `markRequestAsSent`.
   - Verification actions return their request instead of queueing it, so `#engineCall` sends those inline, in order
     ("the peer rejects a MAC that arrives before the accept").
   - Encryption at merge was `getMissingSessions`, flush, `shareRoomKey`, flush, `encryptRoomEvent`, with
     `event.makeEncrypted(..., '', '')`: empty sender keys, fixed later.
   - Later commits re-added the ordering and serialisation that js-sdk's `OutgoingRequestProcessor`, `KeyClaimManager`
     and `RoomEncryptor` provide: 5cf529e83, 41513d587, a9eaf5584, 02a0bee75, 2db28e329.
5. **Events flowed native → JS.**
   - `events.rs` spawns one tokio task per OlmMachine store stream: `room_keys_received_stream`,
     `room_keys_withheld_received_stream`, `identities_stream_raw` and `secrets_stream`.
   - Each task calls `app.emit("matrix-crypto://…", {account, payload})`. At merge only `room-keys-received` and
     `identities-updated` existed; `-withheld` and `secret-received` came in 74732e110.
   - JS filters on `account === "user|device"`.
   - At merge, a room-key event only emitted `CryptoEvent.KeysChanged`. Retrying events that were waiting for that key
     (`#eventsPendingKey`, `onRoomKeysUpdated`) arrived in 645c1cc09.
6. **wasm was still loaded.**
   - `RustSdkCryptoJs.initAsync()` ran in `installRustCrypto` so that `getBackupDecryptor` could use wasm's stateless
     `BackupDecryptionKey`.
   - `LocalTrust` was also taken from wasm.
7. **There was no runtime switch.** It was cargo feature `matrix-crypto` (default-on), with the TS side gated only on
   `isTauri()`. There was no setting or flag to fall back.

## 2. Timeline after the merge (engine-touching commits, in order; PR number = the merge that brought it in)

| Date | Commit (PR) | What it fixed or added |
|---|---|---|
| 08-28 | c983a143d (#1987) | SAS emoji timing and in-room verification; adds `wireCryptoClientEvents`, `onRoomMembership`, `onRoomStateEvent`, +177 Rust verification lines |
| 08-28 | 5cf529e83 (#1987) | one failed drain rejected the shared `#flushing` promise chain and blocked all later outgoing requests |
| 08-28 | 3e50715a0 (#1988) | `AppHandle<BrowserEngine>` so the CEF build compiles |
| 08-28 | 10c538c91 (#1989) | store directory name contained `|` (the account separator); invalid on Windows |
| 08-28 | 74732e110 (#1989) | "call the engine paths the webview left unwired": key-backup **upload**, cross-signing bootstrap/import/export to 4S, secret inbox and gossip, withheld/secret events, pending room keys. These existed in Rust but were never called from TS at merge |
| 08-28 | 53f39ecd2 (#1989) | export room keys from the legacy **wasm** store before the forced re-login (`LegacyKeyExport.tsx`) |
| 08-29 | 645c1cc09 (#1991) | "repair encrypted messaging, key backup and verification" (+1,440/−237): `DecryptionError` mapping, retry of events waiting for a key, backup enable/disable, `close_account_if`, global `OPEN_GUARD`, `engineClose` on stop |
| 08-30 | 41513d587 (#1998) | first send after startup took **up to 40 s**: drains and backup checks now coalesce (changeset text) |
| 08-30 | 13c99c213, 5d302cde4 (#2000) | cold-push diagnostics; plugin pinned to the cold-push foreground-service work |
| 08-30 | c76782e47 (#2001) | one unreadable backed-up key failed the whole backup import |
| 08-30 | b442ce496 (#2001) | "Sable isn't responding" on Android from the cold-push path (plugin bump) |
| 08-30 | c79163e5c (#2002) | an unparseable member id failed the whole `shareRoomKey`; reject unusable timeouts |
| 08-30 | 6f6154dc7 (#2002) | make open/release atomic across the push and webview paths (see §5) |
| 08-30 | 4097e090b (#2002) | match upstream: one unrecognised to-device event made the whole `receiveSyncChanges` batch return an error after the machine had already consumed it; enable `automatic-room-key-forwarding`; unknown devices |
| 08-30 | 0391e50db (#2002) | match upstream on backup completion, 4S writes and gossip errors |
| 08-30 | 4fb7eeb0e (#2002) | key forwarding had silently turned on **outgoing** room-key requests; now `set_room_key_requests_enabled(false)` (comment cites element-web#26524); real restore progress |
| 08-30 | a9eaf5584 (#2002) | retry outgoing requests; serialise key claims and per-room encryption |
| 08-30 | f1b531a11 (#2002) | validate the stored backup key; settle a cancelled SAS |
| 08-30 | f411d96fe (#2002) | port upstream js-sdk tests (requests, encryption, cross-signing) |
| 08-30 | 417c65875 (#2002) | stopped telling the engine "server has no fallback keys"; honour the caller's trust requirement; 4S access check |
| 08-30 | 6c0e89982 (#2002) | port js-sdk's per-session backup downloader; request missing secrets from own devices |
| 08-31 | 0e33c474b, 82f31ac92 (#2007) | surface push decrypt failures; send `version` when fetching a session key from backup |
| 09-01 | aec823797 (#2013) | devices shown as verified in Sable while other clients said unverified (local trust used instead of cross-signing) |
| 09-01 | 702bb747c (#2014) | Android main-thread deadlock in plugin mobile commands (pin) |
| 09-01 | 6ffb9a8eb, a901553d6 (#2015) | verification from an unverified session; cache the recovery key 4S setup just created |
| 09-01 | e47823002, a560c493a, e5865ac83 (#2016) | trace and recover verification requests the sync path missed; refresh device keys before verifying; clock skew |
| 09-01 | 49397486b (#2017), c7c7b3f2d (#2018) | verification diagnostics to Sentry; request that arrived before the prompt mounted |
| 09-02 | 0460b128f (#2023), 9688c696c (#2030), b98b7cb86 (#2031) | verification recovery; log to-device events the engine could not read; stale flows swallowing new requests |
| 09-06/07 | d747e4f25 (#2051) … b587664d0 (#2056) | push delivery and timeout work (`pushDecrypt.ts` gets a 2 s race) |
| 09-08 | 4dd969e9d (#2066) | decryption-error mapping and push diagnostics |
| 09-08 | 02a0bee75 (#2067) | "first encrypted message delay and key query ordering" (again) |
| 09-08 | 2db28e329 (#2068) | race between membership-driven `invalidateGroupSession` and an in-flight send (+635 lines incl. tests) |
| **09-09** | **656e1a852 (#2074)** | **rollback** (§3) |
| 09-10 | ca4b3d812 (#2086) | removes the orphaned `close_account_if` (only push.rs used it) |

The fragile areas, in order of churn: **verification** (snapshot state), **outgoing request ordering and send
latency**, **backup and secret storage parity**, **to-device error handling**, and Android push threading (ANRs).
Most fixes were re-creating behaviour js-sdk's `RustCrypto` already had. The commit subjects say "match upstream" and
"port upstream" outright.

## 3. The rollback

- **656e1a852** "fix: restore Matrix SDK crypto", 2026-09-09 17:55, merged as **05fe8f2c5 (#2074)** at 19:53.
  - The body is only `Signed-off-by`; the PR body is the empty template.
  - 59 files, +318/−8,850.
- **Deleted:**
  - TS: `EngineCrypto.ts` and every `engineCrypto/*` file with its tests, `verification/*`, `olmMachine/engineInvoke.ts`,
    `pushDecrypt.ts` and its test.
  - Rust: `push.rs`, `jni_push.rs`, and the `engine_decrypt_push` registration.
  - `UnifiedPushNotifications.ts` went back to SDK-only preview decryption: `whenDecrypted` +
    `mx.decryptEventIfNeeded`.
- **Added:**
  - `engine_store_exists` in `mod.rs`.
  - A rewritten `install.ts` (`NativeCryptoStoreError`, `ensureSdkCryptoCanStart`).
  - `initMatrix.ts` now always calls `mx.initRustCrypto` after the guard.
  - The `ClientRoot.tsx` screen text changed from "one-time upgrade" to "Sign in again…".
  - `LegacyKeyExport` now takes an `exporter` function.
  - New test `src/client/initMatrix.sdk.test.ts` checks that `engine_open` is never called on the normal path.
- **Stated reason: none.** I found none in the commit, the PR, the CHANGELOG, changesets, docs or code comments.
  `docs/`, `AGENTS.md` and `CLAUDE.md` never mention the engine.
- **Inferred reason** (inference, not stated):
  - After 12 days and 37 commits the core paths were still being fixed the day before: send latency and key-query
    ordering (02a0bee75), the membership/send race (2db28e329), verification (09-01 and 09-02).
  - The work had become a line-by-line re-port of js-sdk's `RustCrypto` onto an async snapshot boundary.
  - "Restore Matrix SDK crypto" suggests going back to the reference implementation rather than continuing to chase
    parity.
  - Balancing evidence: crypto fixes continued *after* the rollback on the wasm path, so not all of the trouble was
    the engine's:
    - #2078 preserve crypto stores; #2082 store left by another device; #2086 emoji verification; #2092 cross-signing
      reset.
    - #2115 / b3c4b21cf "stop device verification from silently reverting" adds a `StrandedCryptoStoreError` for a
      rebuilt store whose device id the server already holds keys for.
  - Context only: on 2026-10-16 Sable was renamed "Sable Legacy" (3adfe1e6c), with development moved to a rewrite.

## 4. What was kept, and what the guard means

**Kept** (Kolpak's copy is byte-identical to Sable `origin/dev` for every file in `matrix_crypto/` and for
`src/app/crypto/install.ts`; I checked with `diff`):

- The whole engine except push: `dispatch.rs` with all 94 methods, verification, backup, bundles and so on.
- It is still compiled by default and still registers `engine_invoke`, `engine_open`, `engine_close`, `engine_wipe`
  and `engine_store_exists`. In Kolpak: `src-tauri/src/lib.rs:511-520`, `Cargo.toml:215`.
- Production TS uses only five things:
  - `engineStoreExists` (guard)
  - `engineOpen` + `engineInvoke('exportRoomKeys')` + `engineClose` (the one-shot export in
    `src/app/crypto/install.ts:17-31`)
  - `engineWipe` (`wipeNativeCryptoStore`, called by `discardSessionStores` and logout; `src/client/initMatrix.ts:365-377, 962`)
- So ~4,700 lines of Rust survive mainly to serve one `exportRoomKeys` call for former nightly users.
- **Why it was kept is not stated.** *Inference:* the export needs a working OlmMachine on the SQLite store, and
  leaving the module in place was cheaper or safer than trimming it. It may also have been left open for a retry.

**Removed rather than kept:** all push decryption (`push.rs`, `jni_push.rs`, `pushDecrypt.ts`). There is no migration
code in either direction beyond the export.

**Guard semantics** (`src/app/crypto/install.ts:40-44`, called at `src/client/initMatrix.ts:544` before
`mx.initRustCrypto`):

- On Tauri, if `<app_local_data_dir>/matrix-crypto/<user|device sanitised>/matrix-sdk-crypto.sqlite3` exists for the
  session's (userId, deviceId), loading throws `NativeCryptoStoreError`. The paths are `mod.rs:114-150`.
- `ClientRoot.tsx` (Kolpak lines 275-280, 340-350, 505-540) then shows "Sign in again to continue using encrypted
  chats", a password-encrypted key export (`sable-keys.txt`), and a single **"Sign out and sign in again"** button.
  The Retry button is hidden.
- The button runs `discardSessionStores`: it deletes the IndexedDB stores, `engineWipe` deletes the native store
  directory, the session is removed, and the page reloads.
- **It does not call the server's logout.** There is no client, because loading failed, so *inference from code:* the
  old device stays in the account's device list.
- The user logs in again and gets a **new device id** with a fresh wasm store. History comes back from key backup or by
  importing the exported file (Settings → Devices → `LocalBackup.tsx` → `importRoomKeysAsJson`).
- Keys that existed only in the native store are lost if the user neither exports nor has backup. Backup *upload*
  was not wired until 74732e110, which reached dev via #1989 at 21:22 on 08-28.
- If the native store has already gone, the export throws "…no longer available on this installation."
- **Who is affected:** only Tauri builds that ran dev between 0936da235 and 05fe8f2c5. Nightly is a separate app id
  (`src-tauri/tauri.nightly.conf.json` → `moe.sable.client.nightly`, `tauri.pr.conf.json` → `.pr`), so stable installs
  and the web build never had a native store.
- *Inference:* re-using the same device id with a new wasm store was not an option, because a new store mints new
  identity keys the server would reject. b3c4b21cf later formalised exactly this as `StrandedCryptoStoreError`.

## 5. Push notifications on Android

### Could a push decrypt with the same machine the app used? Yes, when both were in one process.

- `mod.rs` keeps `static ENGINES: OnceLock<CryptoEngineState>`, "Process-global registry. Not Tauri-managed state: a
  push arriving while the app is cold has to reach the same machines without an AppHandle" (Kolpak `mod.rs:31-35`).
- **Warm path (webview alive):** `UnifiedPushNotifications.ts` → `decryptPushEventNatively` → `engine_decrypt_push` →
  `push::decrypt_push`.
  - `open_machine_for_push` returns the webview's registered `Arc<OlmMachine>` with `was_cold=false`, decrypts, and
    does not close it.
  - On `null` (late key, or a 2 s timeout added in d747e4f25) it fell back to the js-sdk path.
- **Cold path (no webview):** the plugin's `UnifiedPushNotifier.decryptedEvent()` calls
  `PushPayloadDecryptor.nativeDecryptPush(context.dataDir, userId, deviceId, roomId, eventJson)`.
  - That resolves to the JNI symbol `Java_app_tauri_notification_PushPayloadDecryptor_nativeDecryptPush` in `app_lib`
    (b296ed8 `jni_push.rs`).
  - Rust builds a current-thread tokio runtime and calls
    `decrypt_push(dataDir/matrix-crypto/<acct>, None, …)`, which opens the SQLite store, decrypts, and closes it again.
  - `userId` and `deviceId` come from the plugin's `UnifiedPushStateStore` (`pushUserId`/`pushDeviceId`, set from JS at
    registration).
  - The Kotlin comment says "Tauri resolves its app data dir to dataDir, not filesDir". The cold path relies on Kotlin
    `dataDir` and Rust `app_local_data_dir()` being the same directory.
- **Limitation (fact from the code):** the cold path decrypts only `content` carried *in the push payload*. It does no
  to-device sync, so if the room key had not been synced into the store yet, decryption fails ("Expected while the
  Megolm key is still in flight", in the plugin and in `pushDecrypt.ts`). A shared device and store did **not** solve
  late keys. Kolpak's own `src-tauri/src/notify_device.rs` header describes this gap and its encryption-sync approach.

### Concurrency (6f6154dc7 and its predecessors)

- Two pushes, or a push and the webview, could otherwise build two OlmMachines over one SQLite file. The original
  `push.rs` comment says this "wedges Olm sessions".
- 645c1cc09 added a global `OPEN_GUARD` and `close_account_if(account, &Arc)`, so a push only closes the machine it
  opened.
- 6f6154dc7 made check-open-register atomic under that guard (`open_machine_locked`) and made deregistration
  plus listener abort atomic.
- *Inference, remaining hazard:* `engine_open` always calls `close_account` and then re-opens (Kolpak `mod.rs:222-255`).
  If the webview starts while a cold push still holds its `Arc`, two machines briefly exist on one store.

### How was the store passphrase made available to the push path? It wasn't. There was no passphrase.

- `installRustCrypto(mx)` passed `passphrase: options.passphrase ?? null` with no options.
- `pushDecrypt.ts` passed `passphrase: null`, and `jni_push.rs` passes `None`.
- So `SqliteCryptoStore::open(path, None)` stored everything **unencrypted**. Only the Android app sandbox protected it.
- The "passphrase-protected" API was never exercised outside unit tests (`Some("pw")`).
- On iOS the store would go in the App Group `group.moe.sable.client` for a future notification extension, but no
  NSE target exists.

## 6. Migration

**Into the engine (#1607):** there was no data migration from IndexedDB to SQLite.

- `rustEngineEnabled()` (b296ed8 `install.ts`) threw `LegacyWasmCryptoStoreError` whenever
  `<prefix>::matrix-sdk-crypto` existed in IndexedDB. It also threw if `indexedDB.databases` was unavailable,
  "assume legacy rather than seize the device id".
- The UI said "Encrypted chat needs a one-time upgrade… Local encrypted-message keys from this installation must be
  restored from backup", with a "Sign out and upgrade" button.
- That button ran `discardSessionStores`: delete the IndexedDB stores, `engineWipe`, delete the session.
- The user then logged in again on a new device with a new native store.
- Six hours later, 53f39ecd2 added an export path: open the legacy store with `mx.initRustCrypto`, then
  `exportRoomKeysAsJson`, then an encrypted file. The user could import that file after re-login or restore from
  server backup.

**Back out (#2074):** the mirror image (§4). There was again no conversion, only an export from the native store,
a local sign-out and a new device.

## Relevance to Kolpak's spike (inferences, for the caller)

- The previous attempt failed at the **TS re-implementation of `RustCrypto`**, not at the Rust OlmMachine. Any retry
  that again swaps in a hand-written `CryptoBackend` inherits the same parity treadmill.
  - The alternative is to make js-sdk's own `RustCrypto` drive a proxy. But wasm's synchronous getters (verification
    state) do not fit async IPC.
- Kolpak today has the inverted guard. **Any native store for the app's own device id makes the app refuse to start.**
  - This must be removed or inverted before shipping native crypto.
  - Kolpak's `push_keys.rs` deliberately keeps its key mirror outside `matrix-crypto/` for this reason (header comment).
- Encryption at rest and sharing a secret with the push service were never solved in Sable; they would be new work.
- The cold-path late-key problem was never solved in Sable either.
- A switch from wasm to native for an existing device needs the Olm account (identity keys) carried over, or else a
  new device. Sable chose re-login both times.
