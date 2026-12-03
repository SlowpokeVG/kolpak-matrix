# Spike: all of Kolpak's encryption in native Rust (2026-12-02)

> **Decided not to do (2026-12-03).** The owner chose to keep js-sdk's wasm crypto and polish the push path Kolpak inherited from Sable (local key copy, notification device, key backup fallback, retries, push journal) instead, and not to use Firebase/Sygnal either. Phase 0 below was done, minus its Firebase part (AI/HANDOFF.md, 2026-12-02 and 2026-12-03). The rest is kept as a record in case the question comes back.

The question: instead of copying room keys to the push service and running a second "Kolpak notifications" device (AI/HANDOFF.md, 2026-11-26..28), move the whole client's end-to-end encryption from matrix-js-sdk's wasm OlmMachine in the webview to one native OlmMachine (matrix-sdk-crypto 0.18 on SQLite), so a push decrypts with the app's own device and store, the way Element X does.

Four research tracks ran in parallel; their full reports, with file:line evidence, are in `AI/native-crypto-spike/`:
- `A-archaeology.md`: what upstream Sable's PR #1607 did and how it ended;
- `B-coverage.md`: what the surviving Rust engine covers of what js-sdk 42.3.0 calls, version drift, IPC volume, effort;
- `C-sync-push.md`: who consumes to-device messages when the webview and the push handler share one device;
- `D-migration.md`: moving existing users' wasm stores to native, risks, rollback; with a working proof of concept in `AI/native-crypto-spike/poc/`.

## Verdict

Feasible, and less scary than Sable's rollback suggests, but a real project: roughly **6–8 agent-weeks** of implementation and tests, plus testing on the owner's phone, delivered in phases with a go/no-go gate after a prototype. Most of the risk sits in two places: device verification and the cut-over of existing users. The things that killed Sable's attempt are known and avoidable.

## What already exists

- **The Rust engine survives intact.** `src-tauri/src/matrix_crypto/` (4,708 lines) is byte-for-byte Sable's last engine, minus its push files. It builds, and its 43 tests pass. It wraps one OlmMachine per account on SQLite and exposes ~91 methods through `engine_invoke(method, argsJson)`, shaped like the wasm OlmMachine (results tagged with class names). Every OlmMachine member js-sdk 42.3.0 calls has a counterpart except `encryptStateEvent` (stubbed). (B §1–2)
- **Version drift is nil.** Sable targeted js-sdk 42.1.0 with wasm 18.4.0; Kolpak has 42.3.0 with 18.4.0, and rust-crypto's use of the OlmMachine did not change in between. (B §2)
- **The OlmMachine registry is already process-global** (`engines()`), so the push service and the webview's IPC calls can reach the same machine in Android's single app process. (C §4)

## Why Sable rolled back (inferred; no reason was ever written down)

- PR #1607 did **not** proxy the OlmMachine under js-sdk's RustCrypto. It replaced RustCrypto wholesale with a hand-written TypeScript backend (`EngineCrypto`, assigned to the private `mx.cryptoBackend`), re-implementing about 7.4k lines of js-sdk glue in 2.5k. (A §1, B §0)
- In 12 days after the merge, 37 commits touched it; 12 were verification fixes, the rest send ordering, backup and secrets parity, to-device errors and Android push freezes. Core send-path fixes were still landing the day before `656e1a852` "fix: restore Matrix SDK crypto". It never reached a tagged release. (A §2–3)
- The push side only decrypted from the shared store and asked a paused webview to drain; it never fetched a key that arrived while the app was asleep in a cold process. Stores had no passphrase. (A §5, C §3)
- There was no migration: users signed out and back in on a new device and restored history from backup. (A §6, D §3)

The lesson: re-implementing js-sdk's crypto layer is the treadmill. Keep js-sdk's own RustCrypto and swap only the machine under it.

## Recommended architecture

1. **OlmMachine proxy under js-sdk's own RustCrypto** (B "Option B"). Construct `new RustCrypto(logger, proxyMachine, http, …)` with a `ProxyOlmMachine` that forwards ~55 async members over IPC. js-sdk keeps its own backup loop, key claiming, request ordering and UTD handling, so behaviour stays upstream. The work is in the edges:
   - ~25 synchronous wasm APIs: prefetch getters (identity keys, ids, creation time) at open; build `KeysQueryRequest` in JS. (B §3)
   - Wrapper classes and `instanceof` shims for wasm types with private constructors (identities, Sas, Qr, MegolmDecryptionError). Risky; cover with contract tests against recorded engine JSON. (B §5, B3)
   - **Verification**: its sync methods mutate native state, so it needs its own port (Sable's `verification/*`, ~700 lines) driven by native change streams forwarded as events instead of a 5 s poll. The riskiest single item. (B6)
   - Transport: `engine_invoke` returns a String, so on Android every result goes through `webview.eval`, double-encoded, at any size (a 30 MB `exportRoomKeys`!). Return JSON values; add batch calls for decrypt bursts and identity fan-out. (B §4)
2. **Native owns the device's to-device stream** (C §5). The server keeps one to-device inbox per device and deletes it on acknowledgement; classic `/sync` cannot skip it. With **one shared OlmMachine**, a second consumer is safe (acknowledged ⇒ already committed; replays are detected by stored Olm hashes); two machines on one store are not.
   - A native "encryption sync": a Simplified Sliding Sync connection with only `to_device`+`e2ee` when the server advertises it (Synapse ≥1.114, advisable ≥1.120.1), else a classic no-rooms `/sync` (today's `notify_device.rs` pointed at the app's device), with its token committed in the crypto store.
   - The webview: in sliding mode drop `to_device`/`e2ee` from its connection (Element X's split); in classic mode (Kolpak's default) let it stay a second consumer behind an in-process permit.
   - Native re-emits decrypted to-device events the webview needs (verification, secrets, MatrixRTC keys).
3. **Push, NotificationClient-style** (C §5): decrypt from the store; if the key is missing, take the permit and run 1–2 encryption-sync iterations (3–5 s poll), send outgoing requests, decrypt again; if the foreground loop holds the permit, wait 200/400/800 ms. Retries re-run the sync, not just the decrypt. Last resort: fetch that one session from key backup.
   - Native needs credentials without JS: homeserver, token (and refresh, if tokens expire), in a Keystore-wrapped file the webview updates on login, refresh and logout.
4. **Then retire** the key copy and the notification device (keep the device as a fallback during rollout).

## Migration of existing users

- **Keeping the same device is possible** (D §1). The wasm store is unencrypted (`initRustCrypto` gets no storage key), and its values are base64 JSON of the same pickle types matrix-sdk-crypto 0.18 uses, on the same vodozemac 0.10.0. A proof of concept read a real wasm 18.4.0 store (fake-indexeddb, plain IndexedDB API in JS) and rebuilt a native SQLite store with **identical identity keys**, cross-signing keys, backup key, Olm and Megolm sessions, devices and tracked users. The own-device record must be copied or matrix-sdk-sqlite panics. Read in JS, write in Rust; Chromium's on-disk IndexedDB is not readable from native. It depends on undocumented internals, so pin to the known schema (version 107) and fall back otherwise.
- **Fallback: a new device** (D §2): password once (the server only allows `m.login.password`), secrets bundle import (self-verified), batched room-key copy (50k keys: ~5–6 s natively here, an estimated 15–40 s on a phone; the wasm export is the slow part), log the old device out. Contacts see a new trusted device, no warnings; copied keys lose provenance (grey shields).
- **Rollback to wasm** on day one: a new wasm device from the secrets bundle plus a paged native key export; the room-key file stays as a last resort.

## Plan and estimates

Sizes: S ≤ 1 day, M 2–4 days, L 1–2 weeks of agent work, with my review and local Synapse tests; phone testing by the owner on top.

**Phase 0: worth doing whatever is decided (about 1 week)**
- Notification hardening from the 2026-12-01 discussion: fresh connections and retries with backoff at push time, the full error chain, failed retries recorded, a push journal in Settings. The native path needs the same. (M)
- Exclude crypto stores from Android Auto Backup and device transfer: a restored store on a new phone is a cloned device. Applies to today's wasm store too. (S)
- Presence `/sync` in sliding mode acknowledges and drops to-device messages in the background; stop it with sliding sync or process them. (S) Not active on the owner's phone (classic sync), but a real key-loss bug. (C §6)

**Phase 1: prototype and gate (about 2 weeks)**
- Fixes in the engine: the store-exists check uses `is_file()` on what is a directory, so today's guard never fires (D §4.3); `engine_open` must get-or-open instead of replacing the machine (C §4); JSON return type and batch calls (B §4). (S each)
- `ProxyOlmMachine` for everything except verification, init wiring, callbacks, contract tests. (M + M)
- A per-account `wasm | native` flag, dev builds only, on a fresh test account (new device, no migration yet).
- **Gate:** sends and receives in encrypted rooms with Element on the local Synapse, history and backup restore, key sharing with new devices; IPC timings measured on the phone (1 KB / 100 KB round trips, a timeline page, an initial sync). Go/no-go here.

**Phase 2: verification (1–2 weeks)**
- Port the verification layer onto native change streams; SAS and QR both ways with Element; cross-signing and secret gossip. (L)

**Phase 3: migration (about 2 weeks)**
- JS IndexedDB reader pinned to schema 107, native adopt command with a staging directory and atomic commit, orchestrator with progress, new-device fallback, rollback path, crash tests at each phase on the local Synapse. (M × 4, L tests)

**Phase 4: native encryption sync and push (1–1.5 weeks)**
- Encryption sync (SSS with classic fallback), the permit, NotificationClient logic and backup fallback in the push path, Keystore-wrapped credentials, then retire the copy and the second device. (M–L)

Ship as an opt-in per account first, with rollback ready, then make it the default.

## Risks, in order

1. Two live copies of one Olm account (migration bug or the broken guard): silent corruption. Fix the guard first; one flag decides which copy is live.
2. Verification parity: half of Sable's post-merge fixes.
3. The cut-over window: to-device messages consumed by the wrong copy; crash between commit and deleting the wasm store.
4. IndexedDB reader drift on a wasm bump: the allow-list plus golden tests plus the new-device fallback.
5. IPC bursts on Android until batching lands; unknown real latency until Phase 1 measures it.
6. Maintenance: the proxy leans on js-sdk internals (`RustCrypto` private entry points for verification), so each js-sdk bump needs a check. Upstream Sable will not carry this for us.

## Open questions

- Does the webview's JS run in the background on the owner's phone? The push-key status block reports it ("In the background the app last ran …"). If classic sync keeps running hidden, keys mostly reach the store already and the native encryption sync matters less.
- The owner's homeserver version (sliding sync availability) and whether its access tokens expire (native refresh needed or not): check `/_matrix/client/versions` and the login response.
- Real IPC latency on the phone (Phase 1).
