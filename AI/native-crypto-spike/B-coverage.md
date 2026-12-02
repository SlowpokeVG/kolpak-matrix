# Spike B: does the surviving Rust engine cover matrix-js-sdk 42.3.0's use of OlmMachine?

Paths used below:
- `JS/`: `/home/user/kolpak-matrix/node_modules/matrix-js-sdk/src/rust-crypto/` (js-sdk 42.3.0; `src/` is present)
- `WASM.d.ts`: `/home/user/kolpak-matrix/node_modules/@matrix-org/matrix-sdk-crypto-wasm/pkg/matrix_sdk_crypto_wasm.d.ts` (18.4.0)
- `ENG/`: `/home/user/kolpak-matrix/src-tauri/src/matrix_crypto/`
- `PR`: Sable `b296ed8` (branch `pr1607`). `FINAL`: Sable `656e1a852~1`, the last commit before the TS side was deleted. `git -C /home/user/sableclient/sable show <rev>:<path>`
- `CRATE/`: `~/.cargo/registry/src/index.crates.io-*/matrix-sdk-crypto-0.18.0/src/`

Labels: **[F]** = fact checked in code or by running it. **[I]** = inference.

---

## 0. Key findings

1. **[F] The TS side never proxied OlmMachine.** PR #1607's `EngineCrypto` (`src/app/crypto/engineCrypto/EngineCrypto.ts`) has `implements CryptoBackend` (PR line 226-228). It replaced js-sdk's whole `RustCrypto` by monkey-patching `mx.cryptoBackend = engineCrypto` (PR `src/app/crypto/install.ts`). None of js-sdk's rust-crypto glue was used: not RoomEncryptor, OutgoingRequestProcessor, backup manager, PerSessionKeyBackupDownloader, verification.ts or CrossSigningIdentity. The Rust side, by contrast, *is* shaped as a wasm-OlmMachine proxy. `ENG/dispatch.rs:1-3`: "one Tauri command carries all ~57 wasm OlmMachine members… shapes mirror the wasm bindings". Results carry `className` tags "required: js-sdk dispatches on `instanceof`" (`ENG/requests.rs`, `ENG/devices.rs` `identity_json`).
2. **[F] The Rust engine in Kolpak is Sable's final pre-removal engine, unchanged.** The 12 module files are byte-identical to Sable `656e1a852~1`. Only `mod.rs` differs: push decryption was removed and equals Sable `origin/dev`. It builds and passes: `cargo test --lib matrix_crypto` gave 43 passed, 0 failed (5 m 41 s build, 11.4 s tests).
3. **[F] The TS shim grew from 1,262 to 2,499 lines in three weeks, then Sable deleted it.** Between 18 Aug and 8 Sep 2026 Sable landed 33 crypto fix commits on top of the PR: +6,605/−395 lines (`git diff --stat b296ed8b9 656e1a852~1`). Twelve of them concern verification. Then `656e1a852` "fix: restore Matrix SDK crypto" deleted 8,850 lines of TS. The commit gives no reason. Kolpak's own notes (`AI/HANDOFF.md:573`) already decided against porting it.
4. **[F] Version drift is close to nil.** The PR targeted js-sdk 42.1.0 with wasm 18.4.0 (lockfile). Kolpak uses 42.3.0 with 18.4.0. Between those js-sdk versions, `src/rust-crypto` changed only cosmetically, `crypto-api/` did not change at all, and the OlmMachine calls and signatures are the same.
5. **[F] Coverage:** about 91 engine methods exist. Every OlmMachine member that js-sdk 42.3.0 calls has an engine counterpart except `encryptStateEvent`, which is stubbed (`ENG/rooms.rs:358`). The engine has no way to push verification changes (`registerChangesCallback`), and has no wasm-store→SQLite migration. Several methods are covered only partly because the arguments or results have a different shape.
6. **[F] Biggest structural obstacle for a true proxy:** about 25 wasm APIs that js-sdk uses are synchronous. Most can be prefetched or rebuilt in JS. The verification objects (VerificationRequest, Sas, Qr) cannot: their sync methods change native state and return an OutgoingRequest. That code has to be replaced, not proxied.
7. **[F] IPC transport issue found.** `engine_invoke` returns `Result<String,String>`. Tauri serialises the String as a JSON string literal (`"…"`), so the response never takes the channel/fetch path. On Android every result is delivered with `webview.eval`, whatever its size, and is JSON-encoded twice or three times (tauri-2.11.5 `src/ipc/protocol.rs:374-388`; `scripts/ipc-protocol.js:20` shows Android never uses the custom protocol for requests). This should be fixed before measuring anything.

---

## 1. Q1 + Q2: inventory of what js-sdk 42.3.0 calls, mapped to the engine

Status: **C** = covered, **P** = partial (shape or semantics differ; the proxy must translate), **M** = missing.
"sync" = the wasm member is synchronous; see section 4.

### 1.1 Sync processing and outgoing requests
| wasm member (js-sdk call site) | Engine (method → file) | Status / notes |
|---|---|---|
| `receiveSyncChanges(toDevice, DeviceLists, Map, Set?)` (rust-crypto.ts:1712) | `receiveSyncChanges` → dispatch.rs:222 | P. Arguments come as JSON fields, not wasm objects. Results are `ProcessedToDeviceEvent` snapshots with `className`, `type` and `encryptionInfo.isSenderVerified` as a boolean (wasm has a method). |
| `outgoingRequests()` (OutgoingRequestsManager.ts:128; index.ts:228) | `outgoingRequests` → requests.rs `outgoing_requests` | P. Plain JSON with `className`. js-sdk checks `instanceof KeysUploadRequest` etc. (OutgoingRequestProcessor.ts:66-98), so the proxy must rebuild real wasm request objects. The request classes have public constructors (WASM.d.ts). |
| `markRequestAsSent(id, type, resp)` (OutgoingRequestProcessor.ts:111) | `markRequestAsSent` → requests.rs `mark_request_sent` | C |
| `updateTrackedUsers` (RoomEncryptor.ts:108, 214) | dispatch.rs:435 | C |
| `markAllTrackedUsersAsDirty` (rust-crypto.ts:1909) | dispatch.rs:450 | C |
| `trackedUsers()` (rust-crypto.ts:506, 557) | devices.rs:300 | C. Returns the whole set on every call; see section 5. |
| `getMissingSessions(users)` (KeyClaimManager.ts:79) | rooms.rs:264 | C |
| `queryKeysForUsers(users)` **sync** (rust-crypto.ts:352, 520, 1668, 2242) | devices.rs:299 | P. Async over IPC. The native call is stateless (it makes up a txn id and stores no details: CRATE/identities/manager.rs:804-817), so JS can build the request itself. |

### 1.2 Encrypt and decrypt
| wasm member | Engine | Status / notes |
|---|---|---|
| `decryptRoomEvent(evt, RoomId, DecryptionSettings)` (rust-crypto.ts:2332) | dispatch.rs:334 | P. A failure comes back as a *value* `{className:"DecryptionError",code,description,maybeWithheld}`. js-sdk needs a thrown `instanceof MegolmDecryptionError` (rust-crypto.ts:2349), a class with a private constructor. `forwarder` arrives as a string; `res.forwarder?.toString()` still works. |
| `encryptRoomEvent` (RoomEncryptor.ts:332) | dispatch.rs:382 | C |
| `encryptStateEvent` (RoomEncryptor.ts:324) | rooms.rs:358 | **M**. Returns an error because the crate feature `experimental-encrypted-state-events` is off. It is only reached if `enableEncryptedStateEvents` is set; Kolpak does not set it. |
| `getRoomEventEncryptionInfo` (rust-crypto.ts:2491) | rooms.rs:301 | P. Returns `shieldStateLax/Strict` snapshots; js-sdk calls `shieldState(strict)`. Enum ordinals match WASM.d.ts. |
| `getRoomSettings` / `setRoomSettings` (rust-crypto.ts:448, 458, 1869; libolm_migration.ts:398) | rooms.rs:191/212 | P. `encryptStateEvents` is always false. |
| `shareRoomKey(RoomId, users, EncryptionSettings)` (RoomEncryptor.ts:291) | rooms.rs:228 | P. EncryptionSettings has `bigint` fields (they break `JSON.stringify`) and an opaque `CollectStrategy`, which needs mapping through `.eq()`. Results are ToDeviceRequest JSON. |
| `invalidateGroupSession` (RoomEncryptor.ts:309) | rooms.rs:289 | C |
| `identityKeys` **sync getter** (RoomEncryptor.ts:338-339; rust-crypto.ts:468) | `identityKeys` dispatch.rs:213; also in `engine_open`'s `EngineInfo` (mod.rs) | C if prefetched at open |
| `deviceCreationTimeMs` **sync getter** (rust-crypto.ts:2394) | dispatch.rs:220 | C if prefetched; not in EngineInfo yet |

### 1.3 Room-key history sharing (MSC4268)
| wasm member | Engine | Status |
|---|---|---|
| `buildRoomKeyBundle` (rust-crypto.ts:1657) | bundles.rs:141 | P. wasm returns `EncryptedAttachment{encryptedData: Uint8Array}`; the engine returns base64. |
| `shareRoomKeyBundleData(user, room, url, info, CollectStrategy)` (rust-crypto.ts:1675) | bundles.rs:142 | P. The strategy is passed as a string. |
| `getReceivedRoomKeyBundleData` (rust-crypto.ts:355) / `receiveRoomKeyBundle(data, bytes)` (rust-crypto.ts:396) | bundles.rs:117/118 | P. `receiveRoomKeyBundle` takes roomId + inviterId + base64 instead of the wasm object and bytes. |
| `store/clearRoomPendingKeyBundle`, `getAllRoomsPendingKeyBundles`, `getPendingKeyBundleDetailsForRoom` (rust-crypto.ts:405, 415, 1765, 1969; index.ts:260, 271) | bundles.rs:83-115 | C |
| `hasDownloadedAllRoomKeys` / `setHasDownloadedAllRoomKeys` (rust-crypto.ts:1651-1653) | bundles.rs:120/129 | C |

### 1.4 Key backup
| wasm member | Engine | Status |
|---|---|---|
| `isBackupEnabled`, `enableBackupV1`, `disableBackup` (backup.ts:108, 393, 416) | backup.rs:125, 105, 117 | C |
| `verifyBackup(info)` → `SignatureVerification.trusted()` (backup.ts:133) | backup.rs:130 | P. `trusted` is a boolean, not a method. |
| `getBackupKeys()` → `BackupKeys{decryptionKey: BackupDecryptionKey, backupVersion}` (backup.ts:135, 708; PerSessionKeyBackupDownloader.ts:243; rust-crypto.ts:987, 1306, 1482) | backup.rs:80 | P. Gives `decryptionKeyBase64`; the proxy rebuilds the key in-process with `BackupDecryptionKey.fromBase64`, so wasm stays loaded. |
| `saveBackupDecryptionKey(BackupDecryptionKey, v)` (backup.ts:240) | backup.rs:92 | P. Takes base64. |
| `backupRoomKeys()` → `KeysBackupRequest` (backup.ts:453) | backup.rs:155 | P. JSON; must be rebuilt as a wasm class. |
| `roomKeyCounts()` (backup.ts:485) | backup.rs:146 | C |
| `importBackedUpRoomKeys(Map<RoomId,Map>, progressCb, v)` (backup.ts:293) | backup.rs:173 | P. Takes a flat JSON array. The progress callback cannot cross IPC; the engine ignores it. |
| `importExportedRoomKeys(json, progressCb)` (backup.ts:266) | backup.rs:191 | P. No progress reported. |
| `exportRoomKeys(predicate)` (rust-crypto.ts:485, 490; Kolpak `src/kolpak/notifications/pushKeyMirror.ts:47`) | backup.rs:201 | P. The predicate is ignored and every key is exported. Kolpak's push mirror relies on the predicate. |

### 1.5 Cross-signing
| wasm member | Engine | Status |
|---|---|---|
| `crossSigningStatus` (CrossSigningIdentity.ts:51; rust-crypto.ts:826, 1058) | dispatch.rs:426 | C |
| `bootstrapCrossSigning(reset)` → 3 requests (CrossSigningIdentity.ts:142) | cross_signing.rs:35 | P. JSON; must be rebuilt as `KeysUploadRequest`, `UploadSigningKeysRequest` and `SignatureUploadRequest`. |
| `exportCrossSigningKeys` (CrossSigningIdentity.ts:177; rust-crypto.ts:947) | cross_signing.rs:36 | C. Keeps wasm's mixed casing. |
| `importCrossSigningKeys(m, s, u)` (CrossSigningIdentity.ts:95) | cross_signing.rs:37 | C. Named arguments instead of positional. |
| `sign(json)` → `Signatures.asJSON()` (rust-crypto.ts:1448) | devices.rs:312 | P. Returns `{json}`. |

### 1.6 Secrets: gossip, inbox and QR-login bundle
| wasm member | Engine | Status |
|---|---|---|
| `getSecretsFromInbox` / `deleteSecretsFromInbox` (rust-crypto.ts:2159, 2169) | dispatch.rs:402/416 | C |
| `pushSecretToVerifiedDevices` (rust-crypto.ts:2287) | cross_signing.rs:41 | C |
| `exportSecretsBundle` / `importSecretsBundle` (rust-crypto.ts:1529, 1536) | cross_signing.rs:38/39 | P. Plain JSON instead of a `SecretsBundle` object (`to_json` / `from_json`). |
| `registerReceiveSecretCallback` (index.ts:213) | events.rs `SECRET_RECEIVED` | C. Only the name is sent, and js-sdk re-reads the inbox anyway. |
| (not used by js-sdk 42.3) `requestMissingSecretsIfNeeded` | cross_signing.rs:42 | n/a |

### 1.7 Verification
| wasm member | Engine | Status |
|---|---|---|
| `getVerificationRequest(u, flow)` **sync** (rust-crypto.ts:1920) | verification.rs:340 | P. Async snapshot. |
| `getVerificationRequests(u)` **sync** (rust-crypto.ts:1124, 1146) | verification.rs:350 | P. Async snapshot. |
| `receiveVerificationEvent` (rust-crypto.ts:2246) | dispatch.rs:321 | C |
| `VerificationRequest`: `flowId, roomId, otherUserId, otherDeviceId, weStarted(), isSelfVerification(), phase(), isPassive(), timeRemainingMillis(), theirSupportedMethods, cancelInfo, isDone(), isCancelled(), getVerification()`, all **sync** (verification.ts:86-464) | `verificationRequest.state` / `request_state` (verification.rs:291-332) | P. Snapshot only. |
| `VerificationRequest.acceptWithMethods()`, `.cancel()`: **sync, return an OutgoingRequest** (verification.ts:286, 317) | `verificationRequest.accept` / `.cancel` (verification.rs:469/475) | P. Async. |
| `startSas()`, `generateQrCode()`, `scanQrCode()`, async (verification.ts:364, 437, 389) | verification.rs:478/488/499 | C |
| `Sas`: `accept()` **sync→req**, `emoji()`, `decimals()`, `cancelWithCode()` **sync→req**, `cancel()` **sync→req**, `confirm()` async (verification.ts:546, 694-735) | `sas.accept/confirm/cancel/emoji/decimals/state` (verification.rs:525-554) | P |
| `Qr`: `state()`, `hasBeenScanned()`, `confirmScanning()` **sync→req**, `toBytes()` (verification.ts:584-657, 441) | `qr.state/confirm/reciprocate/cancel` (verification.rs:556-561) | P |
| `registerChangesCallback` on VerificationRequest, Sas and Qr (verification.ts:86, 493, 775) | none | **M**. The native crate has `changes()` streams (CRATE/verification/requests.rs:883, sas/mod.rs:744, qrcode.rs:684) that the engine does not forward. PR/FINAL polled instead: refresh after each verification event, plus a 5 s sweep (FINAL `VERIFICATION_SWEEP_INTERVAL_MS`). |
| Identity: `verificationRequestContent()` **sync**, `requestVerification(room, evt, methods)` **sync** (rust-crypto.ts:1174, 1185); own `requestVerification()` async (1255) | `userIdentity.verificationRequestContent`, `userIdentity.requestVerificationDm`, `userIdentity.requestVerification` (verification.rs:381-431) | P |
| `Device.requestVerification()` **sync → [req, ToDeviceRequest]** (rust-crypto.ts:1288) | `device.requestVerification` (verification.rs:367) | P |

### 1.8 Device and identity queries
| wasm member | Engine | Status |
|---|---|---|
| `getDevice(u, d, timeout?)` → `Device` (rust-crypto.ts:660, 683, 705, 1278, 1567; CrossSigningIdentity.ts:108; verification.ts:166) | devices.rs:296 | P. A full snapshot covering `keys, signatures, algorithms, displayName, isVerified/isCrossSigningTrusted/isCrossSignedByOwner/isLocallyTrusted/isBlacklisted/isDehydrated` (device-converter.ts uses these), but as plain fields, not methods. |
| `getUserDevices(u, 1)` → `UserDevices.devices()` (rust-crypto.ts:610) | devices.rs:297 | P |
| `getIdentity(u)` → `Own/OtherUserIdentity` (rust-crypto.ts:526, 728-779, 1162, 2275) | devices.rs:298 | P. Every field is present, including `identityNeedsUserApproval`, `wasPreviouslyVerified` and the key JSON. js-sdk uses `instanceof OtherUserIdentity / OwnUserIdentity` (rust-crypto.ts:736, 754); both classes have private constructors. |
| `device.verify()`, `device.setLocalTrust()`; `identity.verify()`, `pinCurrentMasterKey()`, `withdrawVerification()`; `encryptToDeviceMessages` path | devices.rs:320-325 | C |

### 1.9 Dehydrated devices
| wasm member | Engine | Status |
|---|---|---|
| `dehydratedDevices()` **sync** accessor; `.get/save/deleteDehydratedDeviceKey` (DehydratedDeviceManager.ts:87, 142, 192) | bundles.rs:144-168 | C, with a JS facade |
| `.create()` → `DehydratedDevice.keysForUpload(name, key)` (DehydratedDeviceManager.ts:307-309) | `dehydratedDevices.create` is a no-op; `keysForUpload` creates and uploads in one step (bundles.rs:169-170, 333) | P |
| `.rehydrate(key, id, data)` → `RehydratedDevice.receiveEvents()` (DehydratedDeviceManager.ts:254-286) | bundles.rs:172-173 (global registry keyed by account) | P |

### 1.10 Lifecycle, callbacks and other
| wasm member | Engine | Status |
|---|---|---|
| `OlmMachine.initFromStore(UserId, DeviceId, StoreHandle, logger, caCerts)` (index.ts:162) | `engine_open` (mod.rs) on SQLite with an optional passphrase | P. No `caCertsPem` (X.509 identity trust). |
| `userId`, `deviceId` **sync getters** (CrossSigningIdentity.ts:109-110; rust-crypto.ts:1967, 2012; verification.ts:462) | known to the caller | C |
| `roomKeyRequestsEnabled = false` setter (index.ts:184) | always false at open (mod.rs `set_room_key_requests_enabled(false)`) | C, implicitly |
| `close()` **sync** (rust-crypto.ts:278) | `engine_close` command | C, fire-and-forget |
| `registerRoomKeyUpdatedCallback` (index.ts:197) | events.rs `ROOM_KEYS_RECEIVED` | C. Async delivery; `senderKey` arrives as base64 where wasm has `.toBase64()`. |
| `registerRoomKeysWithheldCallback` (index.ts:200) | events.rs `ROOM_KEYS_WITHHELD` | C. Only roomId and sessionId, which is all js-sdk reads (rust-crypto.ts:2069-2090). |
| `registerUserIdentityUpdatedCallback` / `registerDevicesUpdatedCallback` (index.ts:203, 206) | events.rs `IDENTITIES_UPDATED` (one event: `{identities, devices}`) | C. Deleted devices are not reported (only `new` and `changed`). |
| libolm → rust migration (`Migration.*`, libolm_migration.ts) | none | n/a for Kolpak |
| **wasm IndexedDB store → native SQLite** | none | **M**. No API exports the Olm account. PR/FINAL forced a re-login with key restore (PR install.ts `LegacyWasmCryptoStoreError`). |

Not called by js-sdk 42.3 (so not needed): `getVerification` at OlmMachine level, `importRoomKeys`, `encrypt/decryptExportedRoomKeys`, `roomKeyForwardingEnabled`, `displayName`, `initialize`.

**How callbacks reach JS [F]:** `engine_open` spawns one tokio task per native stream (`room_keys_received_stream`, `room_keys_withheld_received_stream`, `identities_stream_raw`, `secrets_stream`; ENG/events.rs). Each task calls `app.emit(event, {account, payload})`. JS subscribes with `listen()` and filters on `account` (FINAL `engineCrypto/eventBridge.ts`). The tasks are aborted in `close_account` (mod.rs). Unlike wasm, where the callbacks fire inside `receiveSyncChanges`, delivery is asynchronous and its order relative to the `invoke` response is not guaranteed. **[I]** js-sdk tolerates that: it adds an event to the pending list before decrypting (rust-crypto.ts:2311-2318). The room-key stream is a broadcast channel that can lag and drop updates (events.rs logs a warning).

---

## 2. Q3: version drift and build status

- **[F] PR target:** Sable `package.json` at `pr1607` has `"matrix-js-sdk": "42.1.0"` and `"@matrix-org/matrix-sdk-crypto-wasm": "^18.3.1"`. The lockfile pins **18.4.0**, and js-sdk 42.1.0 itself needs `^18.4.0`. FINAL (`656e1a852~1`) uses the same versions.
- **[F] Kolpak:** js-sdk 42.3.0 and wasm 18.4.0 (`pnpm-lock.yaml:1335, 4268`). The wasm package is identical.
- **[F] js-sdk 42.1.0 → 42.3.0, `src/rust-crypto/` diff:** I fetched the 42.1.0 tarball into the scratchpad and diffed. Only cosmetic changes: dropped `!` assertions and casts in rust-crypto.ts:2332-2336, 2380, libolm_migration.ts:490 and PerSessionKeyBackupDownloader.ts:397; `initRustCrypto` arguments moved into an exported `InitRustCryptoArgs` interface (index.ts:33-161); a narrower `decryptSessions` type (backup.ts:902). **No OlmMachine method was added, removed or re-signed.** `src/crypto-api/` is identical and `src/common-crypto/` differs only by a message string. **Revival is not blocked by drift.**
- **[F] Engine dependencies:** `matrix-sdk`, `matrix-sdk-crypto` and `matrix-sdk-sqlite` are all 0.18 (features `qrcode`, `automatic-room-key-forwarding`, `experimental-push-secrets`; `bundled` SQLite), behind the default-on feature `matrix-crypto` (`src-tauri/Cargo.toml:79-92, 215, 225`). The app reports "Rust SDK 0.18.0, Vodozemac 0.10.0" (`AI/HANDOFF.md:156`).
- **[F] `cargo test --lib matrix_crypto` in `src-tauri`:** compiles and gives **43 passed, 0 failed, 116 filtered** (log: `<scratchpad>/cargo-test.log`). The only warning is the future-incompatibility one for `proc-macro-error2`. The tests include two-peer encrypt/decrypt flows through `dispatch::invoke` (message_flow.rs), SAS emoji timing, backup shapes and the enum ordinals.

---

## 3. Q4: sync vs async

### 3.1 wasm APIs used by js-sdk that are synchronous
| Group | Members | Can a proxy keep them sync? |
|---|---|---|
| Static OlmMachine getters | `userId`, `deviceId`, `identityKeys`, `deviceCreationTimeMs` | Yes. Prefetch at `engine_open`; `EngineInfo` already returns the identity keys, and `deviceCreationTimeMs` would be added. [F/I] |
| Setters and teardown | `roomKeyRequestsEnabled=`, `close()` | Yes. No-op or fire-and-forget. [I] |
| Request builder | `queryKeysForUsers()` (4 call sites) | Yes. Build `new KeysQueryRequest(randomId, body)` in JS, because the native one is out-of-band and stateless (manager.rs:808-816). [F] |
| Accessors | `dehydratedDevices()` | Yes, a JS facade. |
| Callback registration | `register*Callback` (5) | Yes. Wired to Tauri `listen`. |
| Getters on returned objects | Device / UserDevices / identities / ProcessedToDeviceEvent / EncryptionInfo / SignatureVerification / BackupKeys / CrossSigningStatus / Signatures / StoredRoomKeyBundleData | Yes. Answered from the snapshot the async call returned; the engine already sends complete snapshots. [F] |
| Verification lookups | `getVerificationRequest`, `getVerificationRequests` (inside the sync CryptoApi methods `getVerificationRequestsToDeviceInProgress` and `findVerificationRequestDMInProgress`, and the sync `onIncomingKeyVerificationRequest`) | Only with a JS-side mirror of live requests. [I] |
| Verification state changes | `VerificationRequest.acceptWithMethods/cancel`, `Sas.accept/cancel/cancelWithCode`, `Qr.confirmScanning`, `OtherUserIdentity.requestVerification/verificationRequestContent`, `Device.requestVerification` | **No.** Each changes native state and returns the request to send synchronously. The js-sdk code has to be replaced. [F] |
| `instanceof` targets with private constructors | `OwnUserIdentity`, `OtherUserIdentity`, `MegolmDecryptionError`, `Sas`, `Qr` | Only with hacks: `Object.create(Class.prototype)` plus own-property shadows, or `Symbol.hasInstance`. Any prototype getter left unshadowed reads a null wasm pointer and throws. [I] |

### 3.2 How PR/FINAL handled it [F]
Because they replaced `CryptoBackend`, most sync problems never came up: the public CryptoApi is async. For the rest:
- **Live-request mirror:** `#verificationRequests = new Map<flowId, EngineVerificationRequest>()` (PR line 245) answers the sync `getVerificationRequestsToDeviceInProgress` / `findVerificationRequestDMInProgress` (FINAL lines 1986-2003). It is filled on create and on incoming requests, plus a 5 s sweep in `onSyncCompleted` (FINAL 989-1018).
- **Snapshot objects:** `EngineVerificationRequest` (`verification/request.ts`) and the verifiers (`verification/verifier.ts`) cache an `EngineVerificationState` snapshot (`verification/state.ts`). Sync getters read it; `refresh()` re-fetches `verificationRequest.state` after every verification to-device or room event (PR 402-413; FINAL `onKeyVerificationEvent` 683-718).
- **Requests returned by actions:** `#engineCall` sends any OutgoingRequest that an action returns (PR 309-332).
- **Caching:** `deviceCreationTimeMs` (FINAL 1259), backup info and version (commit `41513d587`). `identityKeys` was **not** cached: there is one IPC call per encrypted send (FINAL 1498).
- **Wasm kept in-process** for `BackupDecryptionKey` (backup decryption, key matching) and `LocalTrust` (FINAL 1305, 2140-2208). The wasm module therefore still had to be initialised (PR install.ts `initAsync`).

---

## 4. Q5: hot paths and IPC volume

**Transport facts [F] (Tauri 2.11.5):**
- On Android, requests go through `window.ipc.postMessage`, because the custom protocol cannot read request bodies (`scripts/ipc-protocol.js:19-20`).
- Responses that are JSON objects or arrays use a channel: under 8 KiB with `eval`, larger with an extra fetch (`src/ipc/channel.rs:37, 156-178`). Anything else uses `webview.eval` (`protocol.rs:374-388`).
- `engine_invoke` returns `String`, so **every** engine result uses the `eval` path on Android, at any size.
- Arguments are double-encoded (`argsJson` is a string inside the invoke JSON), and results are double-encoded. Fields that are themselves JSON strings (`event`, `rawEvent`, `body`) are encoded three times.
- I found no measured per-call latency in the repo or docs. The 0.3–2 ms figure in the brief is unverified here.

Estimates assume js-sdk's own RustCrypto drives a proxy (option B). Payload sizes are **[I]**, from typical Matrix event sizes.

| Path | IPC calls | Payloads | Verdict |
|---|---|---|---|
| Idle incremental sync (classic; Synapse sends key counts every time) | 1× `receiveSyncChanges` (processKeyCounts, sync.ts:1583) + 1× `outgoingRequests` (onSyncCompleted) = **2** | ~200 B each way | Negligible (<5 ms) |
| Busy sync (to-device + device_lists + requests) | up to 3× `receiveSyncChanges` (sync.ts:1195, 1574, 1583) + `outgoingRequests` + k× `markRequestAsSent` + 1 extra loop (OutgoingRequestsManager.ts:165) = **4–10** | to-device batches of 1–50 KB; a `/keys/query` response passed to `markRequestAsSent` can be **0.1–2 MB** when joining big rooms | Fine for the call count; large bodies cost a postMessage copy |
| New room keys arrive (backup enabled) | `backupRoomKeys` → HTTP → `markRequestAsSent` → `backupRoomKeys` (→null) ± `roomKeyCounts` = **3–4** per batch | KeysBackupRequest up to ~100s of KB | Fine |
| Timeline page of N encrypted events | **N× `decryptRoomEvent`**, fired concurrently by js-sdk; 0 for shields (Kolpak UI never calls `getEncryptionInfoForEvent`) | ~1.5 KB in and ~1.5–2 KB out per event, each response an `eval` | N=50: 50 evals on the UI thread, ≈15–100 ms. **Batch.** |
| Sliding-sync start (list `timeline_limit` 1, active room 50: `src/client/slidingSync.ts:42, 64`) | one `decryptRoomEvent` per encrypted room preview + 50 for the open room; hundreds at cold start | as above | **Batch** (coalesce per tick into `decryptRoomEvents`) |
| Send one message, warm session | `outgoingRequests` + `getMissingSessions` + `shareRoomKey` (→[]) + `encryptRoomEvent` ≈ **4** (identityKeys cached) | ~1–3 KB each | Fine (~2–8 ms) |
| Send with a new or rotated session to D devices | + `shareRoomKey` returning about D×1.3 KB of ToDeviceRequests + k× `markRequestAsSent` + key claim + backup upload ≈ **8–15** | 100 devices → ~130 KB response through `eval` | Acceptable once the transport is fixed |
| Devices settings page | `trackedUsers` + `getUserDevices` + D× `getDevice` (react-query cached) | `trackedUsers` returns **every tracked user ID** (~30 B each; 2,000 users ≈ 60 KB) on each `getUserDeviceInfo` / `userHasCrossSigningKeys` | Add `isUserTracked`, or cache |
| Identity update burst (keys/query after joining a 1,000-member room) | `IDENTITIES_UPDATED` event → js-sdk `onUserIdentityUpdated` per user → `getIdentity` per user (rust-crypto.ts:2100-2120) = **up to ~1,000** | 1–2 KB each | **Batch**, or put the trust status in the event |
| Member-list trust badges | not used by Kolpak today (0 call sites of `getUserVerificationStatus` in `src/`) | n/a | Would need a batched `getIdentities` |
| `exportRoomKeys` (Kolpak's `NativeCryptoStoreError`, `src/app/crypto/install.ts:23`; push mirror) | 1 | ~650 B per session: 50k sessions ≈ **30+ MB in one `eval`** | **Risky today** |

**Judgement [I]:**
- The sync loop and sending do not need batching.
- Decrypt bursts and identity fan-out do.
- First fix the transport: return `serde_json::Value` or `tauri::ipc::Response` instead of `String`, so big results use the fetch path and the extra encoding goes away. Then add `decryptRoomEvents`, `getIdentities` and `isUserTracked` (each S on the Rust side).
- Unmeasured offset: native vodozemac with SQLite is probably faster per decrypt than wasm with IndexedDB in an Android WebView. Measure before assuming IPC is a net loss.

---

## 5. Q6: effort to revive (Claude agents writing code and tests)

S ≤ 1 day, M 2–4 days, L 1–2 weeks. Two possible shapes.

### Option A: restore Sable's FINAL `EngineCrypto` (a CryptoBackend replacement)
FINAL has 3,810 lines of TS and 4,644 lines of tests in 35 files. They compile against the same js-sdk API, since the drift is nil.

| # | Work item | Size |
|---|---|---|
| A1 | Restore `engineCrypto/*`, `verification/*`, `olmMachine/engineInvoke.ts`; fix imports and generated bindings; get the 35 test files green | S–M |
| A2 | Rewire Kolpak init: today `src/app/crypto/install.ts` does the reverse (it forces an export *out of* a native store). Also update `initMatrix.ts`, logout wipe and Kolpak's crypto-store ownership guard | M |
| A3 | Move existing users off the wasm IndexedDB store: export room keys from the wasm machine, log in a new device, import natively, re-verify with the recovery key | M–L, **high UX risk** |
| A4 | Kolpak push path: `pushKeyMirror.ts:47` reads RustCrypto's private `olmMachine`. Repoint it (or read the native store directly and drop the copy) | M |
| A5 | Prove parity with RustCrypto. FINAL re-implements about 7.4k lines of js-sdk glue in 2.5k lines. Sable's 33 fixes (outgoing-request ordering, claim/encrypt serialisation, backup upload/download, gossip, about 12 for verification) show where it diverges | **L, highest risk**; Sable gave up after 3 weeks |
| A6 | Gaps: dehydration unsupported (FINAL 2489), no encrypted state events, verification by 5 s polling | M |

Total ≈ 3–5 agent-weeks plus device testing. You inherit a fork of js-sdk's crypto layer that Kolpak must maintain by hand.

### Option B: OlmMachine proxy under js-sdk's own RustCrypto (the shape the Rust engine was built for)
| # | Work item | Size |
|---|---|---|
| B1 | Transport: `engine_invoke` returns `Value` or `Response`; batch methods (`decryptRoomEvents`, `getIdentities`, `isUserTracked`); add `deviceCreationTimeMs` to `EngineInfo` | S |
| B2 | `ProxyOlmMachine`: about 55 async members with argument and result translation (bigint, `CollectStrategy.eq`, `Map<RoomId,…>`, Uint8Array↔base64, BackupDecryptionKey/DehydratedDeviceKey↔base64, predicate → session-id list, progress → events) | M |
| B3 | Wrapper objects: rebuild request classes with their public constructors; `instanceof` shims for Own/OtherUserIdentity, MegolmDecryptionError (thrown), Sas, Qr; snapshot-backed Device, UserDevices, EncryptionInfo, etc. Contract tests against recorded engine JSON | M, **risky** (prototype getters must be shadowed) |
| B4 | Sync shims: prefetched getters; `KeysQueryRequest` built in JS; facade for `dehydratedDevices()` | S |
| B5 | Callbacks: Tauri events → `register*Callback`; add deleted devices | S |
| B6 | **Verification:** subclass RustCrypto and override `makeVerificationRequest` plus 6 entry points (TS-`private`, so overridable at runtime: rust-crypto.ts:1124-1292, 1919-1937). Port PR's `verification/request.ts`, `verifier.ts` and `state.ts` (~700 LOC and ~600 LOC of tests). Forward the native `changes()` streams as events instead of polling | **L, riskiest** |
| B7 | Init: copy `MatrixClient.initRustCrypto`'s wiring (client.ts:1989+: cryptoBackend, `onRoomMembership`, `onRoomStateEvent`, `onLiveEventFromSync`, reEmitter) with `new RustCrypto(logger, proxy, http, …)` | S |
| B8 | Engine gaps: enable `experimental-encrypted-state-events`; split dehydration `create`/`keysForUpload`; filtered `exportRoomKeys`; import progress events; `caCertsPem` if wanted | S–M |
| B9 | Store migration (same as A3) and push mirror (same as A4) | M–L |
| B10 | Tests: Rust unit and integration tests already exist (43). Add TS contract tests per member, an end-to-end run against the local Synapse already used in `AI/HANDOFF.md` (SAS with Element, backup restore, history sharing), and an Android perf trace | L |

Total ≈ 3–5 agent-weeks. Most of the crypto *behaviour* stays upstream js-sdk code: backup loop, key claiming, request ordering, UTD classification. The risk sits in B3, B6 and migration. B6 still depends on js-sdk internals, so every js-sdk bump needs a re-check.

### Riskiest items, in order
1. Moving users off the wasm store: a new device identity and a forced re-verification.
2. Verification without push notifications: half of Sable's post-merge fixes.
3. Behavioural parity if Option A is chosen.
4. `instanceof` shims on wasm classes with private constructors (Option B).
5. IPC bursts on Android (decrypt and identity fan-out) until batching lands.
6. Large payloads through `eval` (exportRoomKeys, keys/query, history bundles) until the return type changes.

---

## 6. Open questions / not verified
- Real per-call IPC latency on a Kolpak Android build. Measure `engine_invoke` round trips with 1 KB and 100 KB payloads.
- Why Sable restored js-sdk crypto: `656e1a852` has no message body. The git history only shows many fixes in verification, send ordering and backup.
- Whether native `identities_stream_raw` fires as often as wasm's per-user callback during initial sync.
