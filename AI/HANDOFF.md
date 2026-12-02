# Kolpak — handoff

For whoever (person or Claude session) picks this project up next. Read this first, then `FORK-NOTES.md`, `SPEC.md` and `DESIGN.md`.

## What this is

A custom Matrix client for the KLPQ / Podkolpakom community that puts Matrix chat, Mumble voice and the community's stream service in one lightweight cross-platform app. Repo: `klpq/kolpak-matrix`. Working name: **kolpak**.

## Where things stand

| Area | State |
|---|---|
| Feasibility | Assessed: straightforward on desktop; mobile voice in the background is the main risk |
| Stack | Chosen: Tauri 2, React + TypeScript forked from Sable, matrix-js-sdk, Mumble in Rust, HTML5 video with hls.js/mpegts.js, theming through Sable's CSS-variable themes |
| Fork | Read and web-built on 2026-11-25 (see `FORK-NOTES.md`). Sable already ships a Tauri 2 shell for desktop, Android and iOS |
| Branding | Drafted: logo, palette, type, components |
| Desktop UI | Drafted: main client view and theater mode |
| Mobile UI | Android: live bar + live panel + stacked theater built, not run on a device (see "Android log") |
| Android | Rebranded, Mumble voice native (AAudio, call mode), APK builds in CI; nothing verified on a phone yet |
| Code | Sable `v1.22.11` merged with history; builds and runs on Windows with two small fixes (see "Spike 1 log") |
| Service access | Matrix homeserver and two test accounts given in session on 2026-11-25; no Mumble or stream details yet |

Nothing of ours has been built or tested beyond launching the fork to its login screen. Sable's facts in `FORK-NOTES.md` were read from its code; the Mumble and stream claims in `SPEC.md` are still from memory and need checking when those spikes start.

## Files

```
AI/
  HANDOFF.md              this file
  FORK-NOTES.md           what Sable actually is, and what that changes
  SPEC.md                 technical specification, bridge API, plan, open inputs
  DESIGN.md               brand, tokens, layout measurements, components
  header-font-cyrillic.png  header font candidates set in Latin and Cyrillic
  logo.svg                the Guy, clean paths (no hand-drawn filter)
  mockups/
    Main.dc.html          brand sheet
    Client.dc.html        main client view
    Theater.dc.html       theater mode
```

Plan board: https://claude.ai/artifact/My7r8F3pvsPA9Lb4oyftj5 (private to the owner).

The mockup files are sources from the design canvas at https://claude.ai/artifact/2vCeh1gFAC6JWsTz2w59mK (private to the owner). They will not render on their own; read the inline styles for exact values, or open the canvas.

## Decisions already made (don't reopen without a reason)

1. **No Electron.** Tauri 2 with the system webview.
2. **Fork an existing Matrix client UI (Sable)** rather than write a timeline from scratch.
3. **Mumble is implemented natively in Rust** inside the Tauri core. Voice audio never passes through JavaScript.
4. **Mumble stays.** Voice is not being moved to Matrix calls.
5. **Layout**: space rail · room list · chat · collapsible live dock (stream on top, voice tree below) · inverted status bar along the bottom. Theater mode swaps the room list for a large player with chat on the right.
6. **Look**: black / paper grey / orange, hard edges, solid fills, no glow, no rounded corners except the app icon. Anton for headers, JetBrains Mono for everything else, marker font only for the "Podkolpakom" signature.
7. **The logo character is never altered** and always shown in full.
8. **Colour meanings**: orange = live / needs attention; green = voice and presence; blue = decoration.
9. **Themeable** via CSS custom properties and cascade layers, with a user CSS layer on top.
10. **Order of platforms**: desktop (Windows, macOS, Linux) → Android → iOS.

## Last design iteration

The owner asked for three changes to the main client mockup:

- Room title in the centre made smaller — done: header 52→46px, title Anton 22→16px, avatar 28→24px. **Not yet confirmed by the owner, and not visually checked after the change.**
- Space selection in the left sidebar — the space rail was already present; left as is. Unconfirmed whether that is what was meant.
- Layout closer to the earlier Matrix-style mockup — no further change made; unconfirmed.

## Known risks, in order

1. **Mobile background voice** (Android foreground service, iOS audio session). Spike 4 is a go/no-go; if it fails, mobile ships chat + streams with voice desktop-only.
2. **The fork.** Confirmed AGPL-3.0, so Kolpak is AGPL too. The styling question is settled (theme on top of Sable's variables, see `FORK-NOTES.md`). ~~What remains is the cost of tracking a fast-moving upstream~~ — as of 2026-10-16 upstream is "Sable Legacy" and unmaintained (see the Spike 1 log); the fork is ours to maintain alone.
3. **Stream playback across webviews.** MSE on iOS, codecs on Linux WebKitGTK, CORS on the status API. The stream service's actual protocols are still unknown.
4. **Mumble server version** decides which UDP packet format to implement.
5. **Cyrillic in the header font.** Confirmed: Anton and Permanent Marker have no Cyrillic glyphs. Proposed fix in `DESIGN.md` §2.4 (Oswald 700 as the Cyrillic fallback); needs the owner's eye.
6. **Global push-to-talk under Wayland.**
7. **Distribution**: code signing (Windows, macOS), update hosting, app stores for mobile.

## Blocked on the owner

- Matrix: homeserver URL, two test accounts, a test space.
- Mumble: ~~host, port, version~~ (received and probed 2026-11-25, see SPEC §5.1); still needed: test channel, password/cert policy.
- Streams: ~~protocols, example URL, channel list, status API~~ (read from the station site and the live API on 2026-11-25, see SPEC §6).
- App display name and bundle ID (suggested `com.klpq.kolpak`); public or private repo.
- Confirmation of the last design iteration; community slang for UI copy; UI language(s).
- Whether the repo is public (AGPL requires source for anything distributed).
- Header font choice for Cyrillic (see `header-font-cyrillic.png`).
- GitHub: cloud sessions cannot push to `klpq/kolpak-matrix` until the Claude GitHub App is installed for the org. Working from a local machine avoids this.

## Next steps

1. **Check the dev machine**: Node 24, pnpm 11, Rust 1.97.1, Visual Studio Build Tools (C++ workload), WebView2.
2. **Spike 1** — fork and run (commands in `FORK-NOTES.md`):
   1. ~~Read Sable's licence and build setup~~ done 2026-11-25; fork with history.
   2. Merge Sable `v1.22.11` into this repo; `pnpm install`; `pnpm tauri dev` on Windows, unmodified.
   3. Log in to the test homeserver, sync, send a message. Record build size and idle memory.
   4. Rebrand: name, identifier, icon, homeserver preset, and every Sable-owned endpoint and key in `config.json` / `tauri.conf.json` (the updater key above all).
   5. Repeat on the other desktop OSes and Android.
3. **Spike 2** — Mumble on desktop in Rust: control connection and channel tree first (no audio), then receive audio, then transmit. Test against the community server alongside the official client.
4. **Spike 3** — stream player in the dock with voice connected.
5. Apply the design: Kolpak theme over `--sable-*` variables → layout shell → dock → status bar → theater.
6. Spikes 4 and 5 (mobile) once desktop is usable daily.

Write down what each spike actually found (versions, sizes, what broke) in this file as it happens, and correct `SPEC.md` where reality differs.

## Spike 1 log

### 2026-11-25 — merge, install, first `tauri dev` (Windows 11, local machine)

**Merge.** `upstream` remote added (`SableClient/Sable`). Tag `v1.22.11` is commit `98416a9` (2026-09-30), not the `3adfe1e` on `dev` that `FORK-NOTES.md` was read from; the tag was used. Local branch `sable-base` points at the tag. Merged into `main` with `--allow-unrelated-histories` as `7fd70f17b`; 7,321 commits of history; the only conflict was `README.md` (kept ours). Not pushed. `AI/` is still untracked.

The merge brought in Sable's `CLAUDE.md` / `AGENTS.md` / `COPILOT.md` / `.cursorrules`. They are written for people contributing to Sable and will be picked up as project instructions by any agent opened in this repo. Decide whether to replace them with our own.

**Machine as found.**

| Tool | Wanted | Found |
|---|---|---|
| Node | ^24.18 | 22.23.2 (`D:\Program Files\nodejs`) |
| pnpm | 11.18.0 | not installed; `corepack enable` fails with EPERM (needs an elevated shell to write into `D:\Program Files\nodejs`) |
| Rust | 1.97.1 | 1.99.1 stable; rustup installed 1.97.1 on its own from `rust-toolchain.toml` |
| MSVC | C++ workload | Visual Studio Build Tools 2026 (18.7) with VC tools |
| WebView2 | any | 158.0.4370.33 |
| git identity | — | no `user.name` / `user.email` configured; the merge commit was made with `-c` overrides matching the initial commit's author |

**Install.** `corepack pnpm install` works without `corepack enable`: 54 s, lockfile unchanged, including the `tauri-plugin-app-icon-api` GitHub tarball that failed in the cloud workspace. Node 22 did **not** block the install despite `engineStrict: true` and `devEngines` asking for ^24.18; Vite 8 dev server also starts on Node 22. Node 24 is still the supported version and should be installed.

`pnpm tauri dev` runs `pnpm dev` as its `beforeDevCommand`, so a real `pnpm` must be on `PATH` (`corepack pnpm tauri dev` alone is not enough). For this run a shim directory was made with `corepack enable --install-directory <dir> pnpm` and prepended to `PATH`. The permanent fix is one `corepack enable` from an elevated shell.

**Upstream is frozen.** The last commit on `upstream/dev` (`3adfe1e`, 2026-10-16) renames the project to "Sable Legacy" and its README says it is no longer actively maintained; development moved to a rewrite, "Sable v2", at `git.sable.moe/SableClient/Sable-next`. `v1.22.11` is the newest tag and `dev` is one README commit ahead of it. This reverses the "upstream moves fast" risk: there will be few or no upstream merges to track, and no upstream fixes either. Sable v2 has not been looked at (licence, stack, whether it is the Electron app found on this machine). **Decision #2 (fork Sable) should be re-confirmed by the owner with this in mind.**

**`v1.22.11` does not compile for Windows as tagged.** Commit `6ccd623` (release day) pinned `tauri-codegen = "2.7.0"` for Android asset ordering. On Windows targets 2.7.0 generates a call to `tauri::image::default_window_icon_from_app_icon_resource()`, which `tauri` 2.11.5 does not have (`error[E0425]` at `src/lib.rs:535`). Fix applied in `src-tauri/Cargo.toml`: `tauri-codegen = "~2.6.3"` in both `[build-dependencies]` and `[dev-dependencies]` (the line `tauri-macros`/`tauri-build` 2.6.3 expect). Side effect: `src-tauri/tests/asset_reproducibility.rs` relies on 2.7 behaviour and has not been run.

**Never run a plain `pnpm tauri dev` on this machine while the identifier is `moe.sable.client`** (it no longer is; see the rebrand entry below, but this applies again to any checkout of the unmodified merge commit). An installed Sable (Electron build, `%LOCALAPPDATA%\Programs\Sable`) is in daily use here. Its live profile (login tokens, secret store, sessions) is `%APPDATA%\moe.sable.client`, which is also the Tauri build's app-data folder, and in debug builds on Windows the app re-registers the `sable:` and `moe.sable.app:` URL handlers to the debug exe. The second launch attempt did exactly that; the handlers were put back by hand (`HKCU\Software\Classes\{sable,moe.sable.app}\shell\open\command`) and the installed profile was confirmed untouched. Leftovers from that run: `%LOCALAPPDATA%\moe.sable.client` (WebView2 data and logs of the dev build, safe to delete) and a `DefaultIcon` value under both handler keys pointing at the debug exe.

**Dev identity.** `src-tauri/tauri.kolpak-dev.conf.json` (new, ours) sets `productName` "Kolpak Dev", identifier `com.klpq.kolpak.dev` and the single deep-link scheme `kolpak-dev`. Run with:

```
pnpm tauri dev --config src-tauri/tauri.kolpak-dev.conf.json
```

For that to work `src-tauri/build.rs` had to change: upstream emits `cargo:rustc-env=TAURI_CONFIG={"productName": ...}`, which replaces the config the CLI passes and silently drops every `--config` override from the compiled context. It now merges `productName` into the incoming `TAURI_CONFIG`. Consequences of the dev scheme: SSO/OIDC login redirects (`moe.sable.app:/login`) will not come back to the dev build; password login is unaffected. The window title still says "Sable" (`productName` comes from the root `config.json`).

**Result.** `pnpm tauri dev` builds and runs on Windows 11. First full Rust build about 8 minutes (804 crates); an incremental rebuild of the `sable` crate 30–100 s. The window opens on the login screen (`v1.22.11-dev (7fd70f1)`, default homeserver `matrix.org`); the login page was checked at `http://localhost:8080` in a browser, the native window itself was not looked at. Data lands in `%LOCALAPPDATA%\com.klpq.kolpak.dev`.

Measured, debug build, sitting on the login screen: `sable.exe` 52 MB + six WebView2 processes 552 MB (a Vite dev page with unbundled modules, so not comparable to the SPEC §11 target; measure again on a release build). `src-tauri/target` is 15 GB after the debug build. Not measured: release build size, logged-in idle memory.

Expected noise in the log: the updater check fails (`update endpoint did not respond with a successful status code`, Sable's release endpoint), "Frontend show() not received within 5s — force-showing window" on first load, and React `forwardRef` warnings.

**Working tree after this session (nothing committed beyond the merge):** `src-tauri/Cargo.toml` and `src-tauri/build.rs` (the two fixes), `src-tauri/Cargo.lock` (codegen downgrade, package version), `src/app/generated/tauri/*.ts` (regenerated timestamp only), new `src-tauri/tauri.kolpak-dev.conf.json`, and `AI/` still untracked.

**Login, sync, send: working (same day).** The owner logged in to the first test account by hand in the Kolpak Dev window (one 403 on the first attempt, then success). Sync ran, the room the account had been invited to loaded with its timeline and 14-member list, and a test message sent from the composer came back with a server event ID. The homeserver and accounts were given in the session and are deliberately not written here.

Memory, debug build on the Vite dev server, logged in with one room open: `sable.exe` 61 MB + seven WebView2 processes about 700 MB working set (about 520 MB private). For scale, the installed Sable (Electron) on the same machine was at about 1.5 GB across eight processes, though with seven accounts. Still not a number to hold against SPEC §11; repeat on a release build.

**Driving the dev window from a script.** Screen control cannot be used on the dev build: the access grant resolves "Sable" to the installed Electron app, and the debug exe is not a Start-menu app. What works is starting the dev build with `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333 --remote-debugging-address=127.0.0.1` set, then talking Chrome DevTools Protocol to the page whose URL starts with `http://localhost:8080` (Node 22's built-in `WebSocket` is enough; `Runtime.evaluate` to read the DOM, `Input.insertText` and `Input.dispatchKeyEvent` to type). The composer is `.ProseMirror[role=textbox]`. The port exposes the logged-in session to anything on the machine while the app runs, so use it for test accounts only.

**E2EE: the build decrypts; the test account is not set up.** In the test room some messages show "Unable to decrypt message" on the test account. Checked from inside the running app on 2026-11-25:

- The room is encrypted (`m.megolm.v1.aes-sha2`). The app's crypto engine reports "Rust SDK 0.18.0, Vodozemac 0.10.0" and decrypts every message from three of the five people who wrote, and its own messages were read by others. So decryption in this build works.
- All failures come from two senders, one Megolm session each, with reason `MEGOLM_UNKNOWN_INBOUND_SESSION_ID`: their clients never sent this device the room key. Nothing arrived to decrypt with; it is not a failure of our decrypt path.
- The test account has no cross-signing identity, no secret storage and no key backup; its one device is only locally trusted. Both failing senders have a Sable device, and the owner (one of them) was writing from the installed Sable. **Likely cause, not proven:** that client only shares room keys with devices cross-signed by their owner (the "exclude insecure devices" behaviour), so an account without cross-signing gets nothing. The senders whose messages decrypt were on clients that share with all devices.
- Kolpak itself shares with all devices: no device-isolation mode is set in the frontend, and the native engine's default strategy is `AllDevices` (`src-tauri/src/matrix_crypto/rooms.rs`).

Update, same day: the owner ran Settings → Devices → Device Verification → "Setup Device Verification" on the test account. Read back from the app afterwards: cross-signing ready, the device signed by its owner, secret storage ready, key backup version 1 active. So the setup flow works in this build. The recovery key is in `.secrets/test-account-1.txt`, which is gitignored (`.secrets/` in `.gitignore`). **Still open:** neither of the two senders had posted since the setup when this was written, so the theory is not confirmed yet.

To confirm: have one of the two senders post a new message and see whether it decrypts. Old messages will stay unreadable unless the sender's client re-shares the key. If the theory holds, Kolpak should prompt new users to set up verification right after first login, or they will see the same thing in the community's encrypted rooms.

### 2026-11-25 — rebrand, first pass (desktop)

The owner confirmed the name "Kolpak" and bundle ID `com.klpq.kolpak`. Verified in the running app: window title, custom title bar, document title, welcome page and login page say Kolpak; the test session survived; the installed Sable's link handlers and profile were not touched. 88 tests around auth, deep links, bug report and client pages pass (two test files had their scheme fixtures renamed).

Changed:

- `src-tauri/tauri.conf.json`: `productName` Kolpak, identifier `com.klpq.kolpak`, deep-link schemes `kolpak` and `io.klpq`, Sable's updater endpoint and public key removed (`endpoints: []`, `pubkey: ""`), `createUpdaterArtifacts: false`.
- `config.json`: `productName`, `homeserverList` reduced to the community homeserver (this puts the homeserver name in a committed file, which SPEC §4 requires anyway; the owner should confirm before the repo goes public), Sable's push gateway and VAPID key removed, featured communities emptied, Sable's GIF proxy and API keys removed.
- `src/app/pages/auth/SSOTauri.ts`: SSO scheme `kolpak:`, OIDC scheme `io.klpq:` with client URI `https://klpq.io`. **Assumption to confirm:** that `klpq.io` is the community's domain. The OIDC private-use scheme has to be the reverse-DNS of the client URI's host.
- Visible names and links in about 25 UI files: login, About (keeps a visible "Based on Sable (AGPL-3.0)" credit and a link to upstream), welcome page, splash, title bar, settings sentences, push display names, bug-report target (`klpq/kolpak-matrix` instead of Sable's tracker), privacy links, `index.html`, `public/manifest.json`.
- Icons: `src-tauri/icons/kolpak-icon.svg` (the Guy on a paper rounded square, built from `AI/logo.svg` per DESIGN §2.1) and `kolpak-icon-maskable.svg`; desktop bundle icons, `public/favicon.png`, `public/res/svg/logo*.svg` and the PWA PNG sets regenerated with `tauri icon`.

Now that the identifier is ours, a plain `pnpm tauri dev` no longer collides with the installed Sable. Still prefer the dev identity so that dev data stays apart from a future installed Kolpak, and build without the updater until there is a signing key and a release host:

```
pnpm tauri:wry dev --no-updater --config src-tauri/tauri.kolpak-dev.conf.json
```

(`tauri:wry` is Sable's wrapper `scripts/tauri.js`; `--no-updater` drops the Cargo feature and hides the update UI.)

Still Sable's, on purpose or pending a decision:

- **App web origin.** `getAppOrigin()` in `src/app/utils/platform.ts` returns `https://app.sable.moe` inside Tauri, so links the app generates for sharing point at Sable's hosted web app. Needs a Kolpak web origin or a different link scheme.
- **Updater.** Off. Needs a Tauri signing key (generated and kept by the owner, never in the repo) and somewhere to host releases.
- **Push.** No gateway configured, so web and mobile push are unavailable until Kolpak has its own Sygnal or UnifiedPush setup. Desktop notifications come from sync and are unaffected.
- **GIFs.** No provider keys, so GIF search returns nothing. SPEC §4 has this as TBD.
- **Theme catalog.** `themeCatalogBaseUrl` still points at `SableClient/themes` on GitHub (a public repo, no key). Works; move or disable when Kolpak has its own.
- **Internal names left alone:** the crate and binary (`sable.exe`), `package.json` name, `sable-media:` scheme, `--sable-*` CSS variables, notification action IDs, localStorage keys.
- **Smaller leftovers:** unread/highlight favicon SVGs (`public/res/svg/unread.svg`, `highlight.svg`), `public/full_res_sable*.png`, the "Sable Default" ringtone name, two permission messages in `src/app/hooks/commands/profile.ts` that mention `app.sable.moe`, `gifs.sable.moe` in `src/app/utils/klipy.ts`, `Cargo.toml` `repository`, packaging scripts and `.github/` workflows.
- **Mobile, untouched:** `sable://share` (paired with native share-extension code), `Info.plist`, `ios-project.yml`, the `moe.sable.client.*` identifiers in `tauri.pr/nightly/local.ios.conf.json`, and Sable's alternate launcher icons under `src-tauri/icons/{ios,app-icons}`. (The Android project was rebranded on 2026-11-26, see "Android log".)

**Not done yet in Spike 1:** release build size and memory; the open rebrand items above; E2EE check; other OSes and Android.

## Design log

### 2026-11-25 — Kolpak theme, first pass

Step 5 of "Next steps" was started ahead of the Mumble and stream spikes because those are blocked on server details. The Kolpak look now applies to the whole inherited UI as a built-in theme; no layout has changed yet.

- `src/kolpak/theme/kolpak-theme.css`: the DESIGN §2.3 tokens as `--kolpak-*` variables, mapped onto all of Sable's `--sable-*` variables under `.dark-theme.kolpak-theme`; then the rules variables cannot express, scoped to `.kolpak-theme`: radius 0, no shadows or blur, orange focus outline, and the header face on the folds Text heading, label and button sizes.
- `src/kolpak/theme/kolpakTheme.css.ts`: zeroes the folds radius variables through its theme contract.
- `src/kolpak/theme/index.ts`: bundles the fonts (new dependencies `@fontsource/anton`, `@fontsource-variable/oswald`, `@fontsource-variable/jetbrains-mono`) and exports the theme ID.
- Touch points in Sable's files: `src/index.tsx` (one import), `src/app/hooks/useTheme.ts` (registers `KolpakTheme`, listed first), `src/app/pages/ThemeManager.tsx` (login screens always use Kolpak instead of following the system theme), `src/app/theme/legacyToCatalogMap.ts` (`kolpak-theme` counts as built in; without this Sable shows its "Update your theme selection" migration dialog), and `config.json` → `settingsDefaults` (Kolpak is the default theme, system-theme following off). Light and Dark remain selectable, and user themes and tweaks still load on top.

Checked in the running app and by screenshot: chat view, member list, settings, a dialog and the login page. Typecheck, lint and the theme, hooks, settings and state tests pass (one ThemeManager test was rewritten for the login-screen change).

Choices made here that the design does not settle, for the owner to confirm:

- **Header font:** the stack is `Anton, Oswald, Impact`, i.e. the DESIGN §2.4 proposal (Anton for Latin, Oswald 700 for Cyrillic). Both are bundled, so switching to Oswald throughout is a one-line change.
- **Which surface is which:** Sable's "background" (room list, side panels, space rail) is `--panel`, "surface" (chat column) is `--black`. The design wants the space rail black; that needs the layout pass.
- **Warning and error colours:** both orange. The palette has no red or yellow and DESIGN §8.3 leaves error states undefined.
- **Modal overlay:** opaque black, following "no transparency". It hides the page behind dialogs completely. (2026-11-28: changed to black at 62% at the owner's request, so the messages stay visible behind sheets.)
- **Links:** orange.

Known gaps against DESIGN, all for the layout and component pass: selected rows are a shade lighter instead of an inverted paper block; the "new messages" divider is green where the design reserves green for voice and presence; user names keep Sable's per-user colours and fallback avatars keep pastel fills; toggles and checkboxes are only squared off, not redrawn; base text size is Sable's (16px) rather than the 14px in the mockups. The header selectors use folds' generated class names, which are stable for the pinned folds 2.7.1 and must be re-checked if folds changes.

### 2026-11-25 — layout pass 1: status bar, space rail, selection, type scale

Verified by screenshot in the running app; typecheck, lint, format and 656 tests pass (three new ones for the status bar).

- **Status bar** (DESIGN §3.5): `src/kolpak/layout/StatusBar.tsx` and `status-bar.css`, mounted from `src/app/pages/client/ClientLayout.tsx` under the whole client on desktop, hidden on mobile. 34px, paper ground, ink bold 13px. It shows a 24-hour clock and takes `streams` and `voice` props; with neither service built yet it renders "streams --" and "voice --". This is the first component written the SPEC §8 way: plain CSS in `@layer components`, with fallbacks to the active theme's colours outside the Kolpak theme.
- **Space rail** (§3.1): black with a 2px panel rule; the active item is marked by a 4×32 orange bar.
- **Selection** (§2.3): the selected room-list row is an inverted block, paper fill with bold ink text.
- **Type scale** (§2.4): `kolpakFontSize` in `src/kolpak/theme/kolpakTheme.css.ts` overrides the folds size variables: 14px body, 13px secondary, 12px meta, 11px badges, 15px section labels, 15–17px buttons.
- **Unread divider**: the "New Messages" marker in `src/app/features/room/RoomTimeline.tsx` uses the primary colour instead of success, so it is orange under Kolpak and green stays for voice and presence. This also changes it in Sable's own Light and Dark themes.

Hooks added to Sable's components so the theme has stable selectors (generated class names differ between dev and production builds): class `kolpak-space-rail` in `Sidebar.tsx`, `kolpak-rail-item` / `kolpak-rail-item-bottom` plus `data-active` in `SidebarItem.tsx`, `kolpak-nav-item` in `NavItem.tsx`. Each is a one- or two-line change.

Still open in the layout: active space tile as a paper block; two-letter Anton initials on space tiles; wordmark and "jump to" box at the top of the room list; ROOMS / PEOPLE sections as plain text rows with orange count blocks; own-avatar footer; room header at 46px; message spacing (Sable's default is looser than the mockup's 14px, and is a user setting); composer with the orange cursor; the live dock; theater mode. User names and fallback avatars still use Sable's colours.

### 2026-11-25 — layout pass 2: room list, live status bar

Verified in the running app by screenshot and by clicking through. Typecheck, lint and format pass.

- **Wordmark** (DESIGN §2.2): `src/kolpak/layout/Wordmark.tsx` replaces the "Home" title in the Home room list. "KLPQ" in Rubik Spray Paint, "Podkolpakom" in Permanent Marker, both bundled. The signature is 12px rather than the mockup's 13px so it fits beside the header's menu button.
- **"jump to" box** (§3.2): `JumpTo.tsx`, rendered under the header by `PageNavHeaderWithMenu` (Home and Direct lists). It opens Sable's existing room search and shows its shortcut. Space lists use a different header and do not have the box yet.
- **Rows** (§3.2): rooms are plain text at 30px with no icon, regular when read, bold when unread, muted colour when muted; section labels are muted. People rows keep their avatars. Unread counts are orange blocks, and `showUnreadCounts` defaults to on (`config.json` → `settingsDefaults`).
- **Status bar is live:** `ClientStatusBar.tsx` feeds it from the stream stats API through `src/kolpak/streams`. It lists every channel the API knows, on-air ones first with a dot and viewer count. Details of the API are in SPEC §6.
- **Cascade layers:** Kolpak component CSS now declares `@layer sable-reset, folds, reset, tokens, base, components, theme, user;`. Sable's two layers must be named first and in that order. Omitting them lets Sable's `button` reset beat our components (whichever stylesheet loads first fixes the order); naming them the other way round breaks folds' own buttons. Both mistakes were made and seen here.

New hooks in Sable's files: `data-kolpak-row`, `data-muted`, `data-collapsed` and class `kolpak-nav-avatar` in `RoomNavItem.tsx`; class `kolpak-unread-badge` in `UnreadBadge.tsx`; class `kolpak-nav-category` in `NavCategoryHeader.tsx`; `title` accepts a node in `PageNavHeaderWithMenu.tsx`; `streamStatsUrl` in the client config type.

**Tests.** The whole suite was run for the first time: 3,164 tests. It found five tests still expecting the word "Sable" after the rebrand (fixed), and 13 failures in `src/app/utils/mediaCache.test.ts` and `mediaTransport.test.ts` with `object.stream is not a function`. Those files and the code they test are untouched by us; the likely cause is this machine's Node 22 where the repo wants 24. Not confirmed. Everything else passes.

**Inputs received from the owner today:** the stream service source (`klpq/klpq-angular`) and the Mumble address `mumble.klpq.io:64738`. Both spikes are unblocked: SPEC §5.1 has the server version, SPEC §6 the stream API. Still unknown for Mumble: test channel, and whether a server password or registered certificates are in use.

Still open in the room list: the box on space lists; the four Home actions (Create Room and so on) that the mockup does not show; PEOPLE rows with the presence square instead of avatars; the own-avatar footer with a 2px rule; column width 222px.

### 2026-11-25 — check against the design canvas, and the stream player

**Design check.** Compared the running app with the "The client" artboard of the design canvas and fixed what differed most:

- Room header: 46px, 24px room avatar, name and topic on one line (hooks `kolpak-room-header` and `kolpak-room-header__titles` in `RoomViewHeader.tsx`).
- Composer: an outlined box with no fill, placeholder "message <room>", orange caret (class `kolpak-composer` and the placeholder in `RoomInput.tsx`).
- Home tab: the Guy on a paper square with 9px corners instead of a house icon (`HomeTab.tsx`).
- Voice tree at 13px with 1px guides per level; status bar latency as "32ms".
- The dock is open by default; closing it still persists.
- 24-hour clock is the default for new installs (`config.json` → `settingsDefaults.hour24Clock`). Existing installs keep the stored setting; this machine still shows 12-hour times until it is switched in Settings → General.

Left different on purpose, for the owner to decide:

- **Name colours.** The mockup shows plain names; the app keeps the colours people pick for themselves in Sable (profile colours and power-level tag colours). Turning them off removes a feature the community may use.
- **Timestamp position.** Sable's layout puts the time at the right edge; the mockup has it after the name. Changing it means editing Sable's message layout.
- **The four Home actions** (Create Room, Join with Address, Explore Spaces, Message Search) above ROOMS are not in the mockup; they are kept because they are the only way to those functions from the list.
- **Room-list footer.** Sable's own (avatar and three buttons) instead of the mockup's name and "on air" state line.

**Stream player** (`src/kolpak/streams/StreamDock.tsx`, `player.ts`, `streamStore.ts`). The stream half of the live dock: ON AIR (or OFF AIR) tag, a channel picker that reads as the bold channel name, a 16:9 black picture with a 2px orange frame while live, and viewers · uptime · bitrate · streamer under it. FLV is played with mpegts.js (the service's FLV comes over `wss://`), HLS with hls.js or natively on macOS and iOS; each library is loaded only when first used. mpegts.js is set to chase the live edge (at most 3 s behind). Nothing plays until the picture is clicked; volume is remembered. Clicking a live channel in the status bar picks it and opens the dock. The dock's channel defaults to the busiest live one and remembers the user's pick.

Verified in the app against the live service: channel `stream` played at 1920×1080 within about 3 seconds of the click, stats filled in. Then paused again.

Not built yet: theater mode (the same player, big, with chat beside it), the format switch, DASH, picture-in-picture beyond what the native controls offer, and the ON AIR row in the timeline.

### 2026-11-25 — theater mode

Built against the "Theater mode" artboard (DESIGN §4). WATCH in the dock (or the dock's player) opens it; EXIT THEATER closes it.

- **Layout** (`src/kolpak/theater/Theater.tsx`, mounted from `ClientLayout.tsx`): the space rail and the status bar stay; the room list, the room and the dock give way to the stream column and a 320px chat column. The routes stay mounted, only hidden, so the room and its scroll position are as they were on the way back.
- **Header** (52px): ON AIR / OFF AIR, the streamer in Anton 22, viewers · uptime · bitrate, a FLV / HLS / DASH switch (the active one a paper block; formats the channel does not offer are greyed; DASH is always greyed because it is not played), EXIT THEATER.
- **Picture** fills the column, no frame. **Channels** as chips: live with the orange dot and viewers, the selected one a paper block, offline muted "name --". **Voice line** (`theater/VoiceStrip.tsx`), one 48px row: "in voice" with a green square on the left; on the right the channel you are in as a button, then the mic and deafen buttons at 32px (`VoiceButtons size="small"`). The channel button opens the channel list upwards (indented by depth, user counts, yours inverted); picking one moves you there, Escape or a click elsewhere closes it. No list of people: the dock has the full tree. When not in voice: "not in voice" and JOIN VOICE. If the server refuses a move (a channel you may not enter), its reason shows in orange on the line for 5 s.
- **One player** (`src/kolpak/streams/sharedPlayer.ts`): a single `<video>` that both the dock and theater host. Switching views moves the element instead of reloading; checked live, playback carried on from 14.6 s to 16.1 s across the switch, same element. When no view hosts it any more (the dock closed), playback stops. Picking another channel or format while something plays switches to it; a channel going off air stops it.
- **Chat column** (`TheaterChat.tsx`): not Sable's timeline but a compact view of one room, `HH:MM name text` at 13px, names green while that person talks in voice and orange for the streamer, images and files as `[image]` / `[file]`, replies without their quoted fallback, a plain text composer. It starts on the room that was open and has a switch-room list. Checked live: 21 lines of the test room shown, Cyrillic intact.

**Images in the theater chat** (asked for by the owner): images show under their line through Sable's own image component, so encrypted and authenticated media, spoilers and the full-size viewer behave as in the timeline (checked live: five images in the test room loaded). Images are posted with the attach button, by pasting, or by dropping onto the message field; `chatImages.ts` uses Sable's encrypt, upload and image-message helpers, so posts carry size, blurhash and a thumbnail like posts from the main composer. Posting was not tried live, to keep test images out of the community room.

Not done from the design: the hamburger at the bottom of the space rail that brings back the room list (that needs a button in Sable's rail), "general 3 unread" in the status bar, GIF and emoji pickers in the theater composer, the ON AIR row in the timeline, and which Matrix room belongs to which stream (theater uses the open room; SPEC §4 has the open question). Sending from the theater composer was not tried, so as not to post into the community room.

### 2026-11-25 — "дать пососать" in the message menu

Asked for by the owner: the menu on someone else's message (Sable's message options menu, so the desktop pop-out and the mobile sheet alike) has "дать пососать", placed after "Reply in Thread". It sends what typing `/me дал пососать <name>` would: an `m.emote` whose name is a real mention (a `matrix.to` link in `formatted_body` and `m.mentions.user_ids`), so it shows as a pill and pings them. The name is the room display name, else the ID's local part, HTML-escaped in the formatted body. A message in a thread gets its reply in that thread. Hidden on our own messages, redacted ones, and in rooms we may not post in; a failed send keeps the menu open with "не отправилось. ещё раз?".

Code: `src/kolpak/chat/givePososat.ts` (content, the check, the send) and `PososatItem.tsx`; Sable's `Options.tsx` gains one import and one line. Tests: content shape, escaping, naming, when it is offered. Checked live by the owner, who sent two from the running app; they render as emotes with a mention pill.

### 2026-11-25 — CI: build on main

The inherited workflows were Sable's: they ran on a `dev` branch and on tags, deployed to Sable's Cloudflare account through OpenTofu, uploaded to Sable's Sentry, and published releases to Sable's AUR, Flathub and Homebrew channels. On our pull requests into `main` they failed for want of Sable's variables and keys (the `TF_HTTP_*` / `TF_VAR_*` / `SENTRY_*` "missing required GitHub Environment variables" error is the Cloudflare deploy), and nothing built the app.

Now: `.github/workflows/build.yml` builds the desktop app on every push to `main` and on pull requests into it, for Windows, Linux and macOS (`pnpm tauri:wry build --no-updater`), and attaches the installers to the run for 14 days. On `main` a last job then publishes a GitHub release, "Kolpak build N" (tag `build-N`, N = the workflow's run number), with all the installers, marked latest and with generated notes since the previous one; a re-run replaces the files on that release. Pull requests only build. No code signing or auto-updater yet, so Windows SmartScreen and macOS Gatekeeper warn on first start. The quality, Rust and CodeQL checks run on `main` (the Rust ones also when `crates/` changes). Sable's deploy, release, changeset, Docker, PR-comment-build and Nix workflows and their helper actions are gone. Linux needs the ALSA headers for the voice audio (`libasound2-dev`), now in the Rust job and in `mise.tauri.toml`. `AI/` is left out of formatting and Knip (the mockups must stay byte for byte).

Still red, untouched: the Playwright end-to-end tests on pull requests (not investigated; likely they expect Sable's text and look). Their push trigger still names `dev`, so they never run on `main`. Locally on Windows, `fmt:check` also flags `CLAUDE.md`, `COPILOT.md` and `.github/copilot-instructions.md`: they are symlinks to `AGENTS.md` that Windows checks out as one-line files; CI on Linux sees real links.

## Spike 2 log (Mumble)

### 2026-11-25 — control connection, channel tree, dock, settings

This entry is the control channel only; sending voice came later the same day, see the next entry.

**Crate.** `crates/kolpak-mumble`, a standalone Rust crate with no Tauri in it: prost message structs written by hand against upstream `Mumble.proto` (no `protoc` at build time), framing, the server state model, TLS, and an async client that emits events. 19 unit tests, including a whole session against an in-memory server; clippy clean with warnings as errors. Build and test it alone with `CARGO_TARGET_DIR=src-tauri/target/kolpak-mumble cargo test` from the crate folder (the shared target dir keeps build output away from Vite's watcher). `cargo run --example tree -- <host>` prints a server's channel tree.

**Server facts** (`mumble.klpq.io:64738`, probed and then connected to): version 1.5.634 on Linux; self-signed "Murmur Autogenerated Certificate v2" over TLS 1.3; no server password; no client certificate required, so we join as an unregistered user; bandwidth cap 558 kbit/s; 12 channels. Control-channel ping measured at 32–37 ms.

**TLS.** The server's certificate cannot pass a web-PKI check, so the client pins it: the SHA-256 fingerprint is reported on first connect, stored (currently in `localStorage`, key `kolpak:mumble:pin:<host>:<port>`), and required to match afterwards; a changed certificate is a hard error with both fingerprints in the message. The handshake signature is still verified. Moving the pin to OS secure storage and showing a first-use prompt are still to do (SPEC §5.1).

**Bridge.** `src-tauri/src/mumble.rs` (desktop only) with commands `mumble_connect`, `mumble_disconnect`, `mumble_join_channel`, `mumble_set_self`, `mumble_get_state` and events `mumble://state`, `mumble://snapshot`, `mumble://stats`, `mumble://text`. Differences from the SPEC §5.5 sketch, now reflected there: one `mumble://snapshot` event with the whole tree instead of separate channel and user events with diffs (the tree is a dozen channels), and `mumble_get_state` so a reloaded webview can catch up. The typegen plugin maps the crate's snapshot type through `MumbleSnapshot` in `tauri.conf.json`.

**Frontend** (`src/kolpak/voice`): an event-fed store outside React and outside the Matrix stores; the VOICE half of the live dock (DESIGN §3.4) with the channel tree as a foldable outline, click a channel to move there, current channel as the inverted block, users under their channel with "(muted)" / "(deafened)", mic and deafen buttons, LEAVE; the status bar's voice entry shows channel, head count and ping and toggles the dock (open state persists). Mute and deafen follow Mumble's rules (deafening mutes, unmuting undeafens) and the buttons show what the server echoes back, never a local guess.

**Settings → Voice** (`VoiceSettingsPage.tsx`, registered as a new settings section, desktop app only): server, port, name (default: the Matrix localpart), join on startup, transmit mode (push to talk / voice activity / always on) and a push-to-talk key captured by pressing it. Stored per device in `localStorage` under `kolpak:voice:settings`, not in Sable's synced settings. **The transmit mode and the push-to-talk key are saved but do nothing yet**: there is no audio, and the key is not registered as a global hotkey. The page says so.

Checked live against the community server from the running app: join, the tree, moving between channels, mute, deafen, unmute-while-deafened, leave, and the certificate pin. We join muted and deafened because nothing is sent or played; the user can switch the icons off, which changes what others see but still sends and plays nothing.

A trap hit on the way: `VoiceSettings.tsx` next to `voiceSettings.ts` differ only in case, which TypeScript rejects and which blanked the running app through a failed hot reload. The page file is `VoiceSettingsPage.tsx`.

Next for Spike 2: UDP voice channel with the 1.5 protobuf packet format and OCB2-AES128, then receive (jitter buffer, Opus decode, playback via `cpal`), then capture and transmit, which is where the transmit mode and a global push-to-talk hotkey get wired in. Talking indicators (green names) arrive with receive.

### 2026-11-25 — sending voice, audio settings

The owner asked for working mute and deafen, then for audio settings and real transmission. Both are in. **Receiving and playing voice is still not built.**

**How voice is sent.** Microphone (`cpal`) → mono → 48 kHz → 20 ms frames → transmit gate → Opus at 40 kbit/s → a 1.5-format voice packet (one header byte `0`, then the protobuf `Audio` message with `target = 0`, a frame number counted in 10 ms units, and `is_terminator` on the last frame of a stretch) → wrapped in a `UDPTunnel` control message on the existing TLS connection. Tunnelling through TCP is the fallback path the protocol provides for clients whose UDP is blocked; using it first avoided building the OCB2-encrypted UDP channel before anything could be heard. The UDP channel is still wanted for latency and is the next transport step. Packet format checked against upstream `MumbleUDP.proto` and `MumbleProtocol.cpp`.

**Opus without a C toolchain.** This machine has no `cmake`, which the usual `opus` crate needs to build libopus. The crate uses `unsafe-libopus` 0.2 instead, libopus machine-translated to Rust: nothing to install, and nothing extra to cross-compile for Android and iOS later. It was last released in 2024; if that becomes a problem, `opus` 0.4 (needs cmake) and `ropus` are the alternatives looked at.

**In the crate** (`crates/kolpak-mumble`, feature `audio`, on by default): `voice.rs` (packets), `gate.rs` (push to talk, voice activity with a 300 ms hangover, always on; pure logic), `audio.rs` (device list, capture thread, resampler, encoder, `pump_voice`). 34 tests, clippy clean. `cargo run --example talk -- <host> [seconds]` sends the microphone for a few seconds; `-- devices` lists inputs. The resampler is linear interpolation, used only when the device is not already at 48 kHz.

**In the app.** The microphone opens when the server lets us in and closes on disconnect. It is gated by what the server says about us (self-mute, self-deafen, admin mute, suppression), by the transmit mode, and in push-to-talk mode by the key. New commands `mumble_set_transmit`, `mumble_ptt`, `audio_list_input_devices`; new events `audio://levels` and `audio://capture`. Mute and deafen follow Mumble's rules (deafening mutes, unmuting undeafens) and the UI shows the server's echo.

**Settings → Voice** now also has: microphone picker, a live input level meter that turns green while being sent, and a voice-activity threshold slider with its mark on the meter. Transmit mode and the push-to-talk key now take effect.

Verified live from the app against the community server: join, microphone opens, mute, deafen, unmute, the talking light while sending and off when muted, switching modes. Verified from the CLI: 200 frames in 4 s accepted by the server.

**Not verified: that anyone heard it.** Both tests ran in the empty Root channel, and the default input here (a SteelSeries Sonar virtual microphone) read as silence, level 0.000. A person in the channel, or the bot that transcribes Mumble into the Matrix room, has to confirm audible speech. If the level meter stays flat, pick the real microphone in Settings → Voice.

**Limits to know about:**

- **Push to talk only works while a Kolpak window has focus.** It is a key listener in the webview, not a system-wide hotkey. The global-shortcut plugin is in the app but not wired to this.
- **We still join muted and deafened**, because nothing is played back. Unmuting undeafens, which shows others a "hearing" icon although we cannot hear.
- No noise suppression, echo cancellation or automatic gain yet (SPEC §5.3).
- The certificate pin and the voice settings are in `localStorage`, not OS secure storage.

Next for Spike 2: receive and play (decode, jitter buffer, mix, output device), talking indicators for others, then the UDP channel and a global push-to-talk hotkey.

### 2026-11-25 — hearing others, the UDP channel, and the limits list

The owner asked for receive, then for "all limits" from the previous entry to be fixed. Four of the five are done; echo cancellation is not.

**Receive and playback** (`crates/kolpak-mumble/src/playback.rs`). The connection hands incoming voice packets to the caller on a separate unbounded channel, so a slow consumer cannot stall control traffic. Each speaker gets an Opus decoder and a buffer with a fixed 60 ms cushion before it starts playing and a 400 ms cap so delay cannot build up; a mixer sums the speakers, applies the output volume and clamps; a `cpal` output stream plays it, resampling when the device is not at 48 kHz. Deliberately simple: no adaptive jitter buffer, no loss concealment. Talking state comes from packets and the terminator flag, with a 350 ms timeout.

**We now join hearing, with the microphone closed** (`join_muted`), instead of muted and deafened. Deafening stops playback and drops incoming packets.

**UDP voice channel** (`crypt.rs`, `udp.rs`). OCB2 with AES-128, written against upstream's `CryptStateOCB2.cpp` including its replay window, late and lost accounting and both XEX* mitigations; it passes the two reference vectors and the every-length round trip from upstream's `TestCrypt.cpp`. The client pings over UDP every 5 s; while replies arrive, voice goes over UDP, and after 12 s without one it falls back to the tunnel through the control connection. The server's nonce resync requests are answered. A socket error on the UDP side never drops the connection.

**Noise suppression.** RNNoise through `nnnoiseless` (pure Rust) on the microphone, before the level meter and the gate, so steady room noise does not hold voice activity open. On by default, with a switch in Settings → Voice.

**System-wide push to talk, Windows only.** A registered global hotkey would swallow the key in every other app, so instead the native side reads the key's state (`GetAsyncKeyState`) every 10 ms while in push-to-talk mode. It works from any app and leaves the key alone. On other platforms there is no implementation and the webview's focused-window listener is still the only source; under Wayland this will need the portal.

**Settings → Voice** gained: output device, output volume (0–200%), output level meter, the noise suppression switch, and a line saying which path voice is using. People who are speaking are green in the dock's tree.

**Verified against the community server:**

- Two CLI clients in the Root channel: one sent 299 frames, the other received 299 voice packets, all decoded, attributed to the right sender, with the listener reporting the UDP transport. This also closes the earlier gap: sent voice does reach other clients.
- In the app: join hearing with the microphone closed, both devices open, voice path UDP.
- 57 crate tests, 5 bridge tests, the frontend suites, clippy with warnings as errors, typecheck: all pass.

**Not verified:** anyone speaking and being heard through the speakers in the app. During every observation window the people in the channel happened to be silent, and the default microphone here read as silence. The decode path is covered by a test that runs real Opus packets through the mixer.

**Still open:**

- **Echo cancellation.** Not built. It needs the played signal as a reference for the capture path and a real AEC implementation; none of the pure-Rust options was evaluated. Headset users do not need it; speaker users will echo.
- Automatic gain control.
- Adaptive jitter buffer and packet-loss concealment.
- Push to talk system-wide on macOS and Linux.
- ~~Per-user volume and local mute.~~ Done, see the next entry.
- The certificate pin and the voice settings are still in `localStorage`.

### 2026-11-25 — per-person volume and "mute for me"

Click someone else's name in the dock's voice tree: a panel opens on its own line under them (the full width of the tree, not indented, so it fits at any depth) with a volume slider, 0–200% in 5% steps, MUTE FOR ME and RESET. Only what this app plays changes; nothing goes to the server. Rows show what was set: "40%", or the name struck through with "off". Escape, a click elsewhere, or the name again closes it.

- **Stored by Mumble name**, compared without case (`src/kolpak/voice/peopleSettings.ts`, localStorage `kolpak:voice:people`), so it survives reconnects; sessions change every time. Entries back at 100% and unmuted are forgotten.
- **Applied in the native mixer** (`Mixer::set_session_gains` in `playback.rs`): a gain per session, 0 for muted. A muted speaker's buffer still drains, so unmuting resumes live instead of late. The bridge keeps the set (`mumble_set_user_gains`) and gives it to every new mixer; a new connection clears it.
- **Resent from the voice store** whenever the people on the server or the settings change, never at the level meters' rate. Each change is logged as `mumble: per-person volume [session=gain, …]`.
- The slider is styled as the house slider (`.kolpak-range`: a 2px line, paper up to the knob, square knob) for reuse elsewhere.

Checked live: joining voice sent the saved 40% for one person by their new session; MUTE FOR ME sent 0; RESET emptied the set. The first version of the panel sat inside the indented row and pushed the tree sideways (the owner caught it); now it measures exactly the tree's width. Not heard by ear: nobody was speaking during the check. Mixer tests cover the gain, the clamp, draining while muted and forgetting people who leave.

A testing trap: `window.__TAURI_INTERNALS__.invoke` is read-only, so wrapping it to record IPC calls silently does nothing. Use the log line instead.

## Android log

### 2026-11-26 — the Android app: rebrand, Mumble voice, the phone layout, Element keys

The owner asked for the Android app on Sable's Android project with all of Kolpak's features, and for the certificate and password to come over from Element automatically if possible. Built in a cloud session (Linux, no phone, no emulator). **Built, not run**: nothing below has been on a device yet.

**Rebrand of the Android project** (`src-tauri/gen/android`):

- Package and application ID `com.klpq.kolpak` (was `moe.sable.client`). Kotlin sources moved to `app/src/main/java/com/klpq/kolpak/` and `buildSrc/.../com/klpq/kolpak/`; the JNI function names in `src-tauri/src/mobile.rs` follow (`Java_com_klpq_kolpak_MainActivity_*`). Tauri generates `generated/` there from the identifier on every build.
- App name Kolpak, deep-link schemes `kolpak` and `io.klpq` in the manifest, splash background `#0B0B0C`.
- `app/google-services.json` deleted: it was Sable's Firebase project, and with a package that no longer matches it the Google services plugin would fail the build. Builds use the FOSS push flavour (`SABLE_FOSS=1`, UnifiedPush); there is still no push gateway (see the rebrand entry).
- Launcher icons: the Guy on the paper tile (legacy and round), an adaptive icon (the Guy on `#EDEBE4`, kept whole inside the safe circle), a monochrome silhouette for themed icons, and the notification icon. Rendered from `AI/logo.svg` and `src-tauri/icons/kolpak-icon.svg` by `scripts/icons/render-android-icons.mjs` (Playwright's Chromium) into `src-tauri/icons/android`, which `gen/android/.../res` links to.
- Sable's nine alternate launcher icons (pride variants of Sable's logo) are gone from the Android project and from `app-icons.json`; with none left, Settings → Appearance hides the app icon picker by itself. The generator step (`generate:app-icons:android`) is no longer in `tauri.android.conf.json`, which also removes the GitHub-tarball dependency from Android builds. The sources in `src-tauri/icons/app-icons` stay because the picker's previews import them.
- **minSdk 28 (Android 9)**, was 24. Voice opens AAudio streams with the voice-communication preset and usage, which exist from API 28; Android links native libraries eagerly, so a lower minSdk would crash at start on Android 8. Set in `tauri.android.conf.json` (`bundle.android.minSdkVersion`, which also picks the NDK clang target) and in `app/build.gradle.kts`.
- `proguard-rules.pro` keeps the static `*Native` methods of `MainActivity`, which only Rust calls through JNI.

**Mumble voice on Android.** The whole Rust side now builds for Android: `mod mumble` and its commands are `cfg(any(desktop, target_os = "android"))` in `lib.rs`.

- `crates/kolpak-mumble/src/android_audio.rs`: on Android the microphone and the speaker use AAudio directly (the `ndk` crate cpal already uses, with `api-level-28`), not cpal. cpal opens streams without an input preset or usage, which on a phone means no echo cancellation. **Call mode** (default): input preset `VoiceCommunication`, output usage `VoiceCommunication`, content type speech, so the phone's echo canceller, noise suppressor and gain control work. **Media mode**: preset `VoiceRecognition`, usage `Media`, for headphone users (no echo cancellation; Bluetooth headphones stay on A2DP). Streams open at 48 kHz mono when the device takes it, else at what AAudio picks (the existing resamplers handle it). A stream AAudio disconnects (headset in or out, Bluetooth coming or going) is closed and reopened by its thread. The device lists return one "system" entry on Android: cpal's list needs a JNI context Tauri does not set up, and routing is the system's.
- `Processor::new` and `Renderer::new` were pulled out of the cpal openers so both paths share them; desktop behaviour is unchanged. 62 crate tests pass on Linux; `cargo check --target aarch64-linux-android` is clean.
- `src-tauri/src/mumble.rs`: joining starts an Android **voice session** before any stream opens, leaving (or the connection dropping) ends it. New command `mumble_set_call_audio { enabled }`: switches call/media mode and, while connected, reopens both streams in the new mode (no-op on desktop). `leave_voice()` disconnects from outside the webview.
- `src-tauri/src/mobile.rs`: `start_voice_session(call_mode)` / `stop_voice_session()` call `MainActivity.startVoiceSessionNative` / `stopVoiceSessionNative`. These come from Tokio threads, where JNI `FindClass` cannot see app classes on Android, so MainActivity's class is cached as a global reference in `nativeInitStatusBar` (which runs on the UI thread) and used for the calls. Sable's existing JNI helpers still look the class up by name; they work because they are called from sync commands.
- `VoiceService.kt` (new): a foreground service while connected (type microphone when the permission is granted, media playback otherwise), with a "Kolpak voice / Connected to Mumble" notification, a **Leave** button (calls `nativeLeaveVoice` → `mumble::leave_voice`), a partial wake lock (12 h) and a low-latency Wi-Fi lock, so voice keeps going with the screen off. **Swiping the app away leaves voice** (`onTaskRemoved`): a session nobody can see or end is worse than none. Whether Tauri survives the activity being recreated while the process lives was not looked into; this sidesteps it.
- `VoiceAudio.kt` (new): call mode puts the audio system in `MODE_IN_COMMUNICATION` and routes Bluetooth headset → wired/USB headset → loudspeaker, never the earpiece; re-routes when devices come and go (`setCommunicationDevice` on Android 12+, speakerphone/SCO switches on 9–11). Leaving restores the previous mode.
- Microphone permission: the webview asks with `getUserMedia` before joining (Tauri's WebChromeClient turns that into Android's RECORD_AUDIO prompt). Refused → we join listening only and Settings → Voice says how to allow it.

**The phone layout** (`src/kolpak/mobile`, mounted from `ClientLayout.tsx` on the Mobile screen size in the Android app; the desktop layout is untouched):

- **Live bar**, 40px along the bottom of the client: the first live stream with viewers (+N more) or "off air"; the voice channel, head count and ping; in voice the mic and deafen squares and, in push-to-talk mode, a TALK button to hold. Hidden while something editable has focus, so it never sits on the keyboard. It is the home of the voice runtime on a phone and runs "join voice on startup".
- **Live panel**: tapping the bar opens it over the client: the stream dock (player, channel, stats, WATCH), the voice dock (tree, join, leave, per-person volume) and a big HOLD TO TALK button. Back or ✕ closes it.
- **Theater on a phone** (`<Theater stacked />`): over the whole client, picture at 16:9 on top with the channels and the voice line, the room chat under it; back leaves it. The panel steps aside while theater is open so the shared player has one host.
- `TalkButton.tsx`: hold to send, pointer captured so sliding off does not cut it; released on lift, cancel, or the app going to the background. Says MIC OFF while self-muted.
- Settings → Voice now shows on Android. There: a **Call audio** switch (call/media mode, above), no device pickers, and the push-to-talk key row replaced by a pointer to the TALK button. Voice-activity is still the default transmit mode.
- Platform checks: `src/kolpak/voice/platform.ts` (`voiceSupported()` = desktop app or Android app) replaces `isDesktopTauri()` in the voice store. The desktop dock and status bar keep their own desktop checks.

**Element: what can and cannot come over.** Android keeps each app's data private to it, and Element offers no way for another app to read its login or keys, so nothing can be lifted out of Element automatically. The password cannot come over at all: Element does not keep it. What does work, from best to last:

1. Log in to Kolpak with the password, then verify the new session from Element (Element shows the new login; compare emoji or scan the QR). Verified, Element hands over the cross-signing and key-backup secrets and the history decrypts from the server-side key backup. Nothing to build; Sable does this.
2. Or enter the Element **Security Key** (recovery key) when Kolpak asks to verify. Same result without the other device.
3. Or export the keys from Element (Settings → Security & Privacy → Cryptography → Export E2E room keys, with a passphrase) and **share the file to Kolpak**: new in `src/kolpak/keys` — a single shared file that starts `-----BEGIN MEGOLM SESSION DATA-----` opens "Import message keys" (passphrase, then Sable's own import) instead of the room picker; "Send the file to a room instead" falls back to the normal share. Hooked into `ShareTargetFeature.tsx`; Sable's `ImportKeys` is now exported for it. Settings → Devices → Import Messages Data still works as before.

**Builds.** `pnpm tauri android build --apk --target aarch64 -- --no-default-features --features wry,matrix-crypto,geolocation` with `SABLE_FOSS=1`. In this session the whole build went through: Rust core for aarch64 (`libapp_lib.so` 44 MB), Kotlin, R8, and a release APK of 41 MB (arm64 only, minSdk 28, signed with a throwaway test key). Checked in the APK: package `com.klpq.kolpak`, label Kolpak, `VoiceService` with type microphone|mediaPlayback, schemes `kolpak` and `io.klpq`, and R8 kept every method Rust calls (`startVoiceSessionNative`, `stopVoiceSessionNative`, `nativeLeaveVoice`, Sable's `*Native`). Gradle could not get its dependencies at first: the cloud session's proxy answered Maven Central with 429. A Gradle init script in `~/.gradle/init.d` of that session (not in the repo) pointed Maven Central at Google's mirror (`maven-central.storage-download.googleapis.com/maven2`); GitHub's runners do not need it. Typecheck, lint, format and 425 frontend tests in the touched areas pass. Desktop: `cargo clippy --no-default-features --features wry,matrix-crypto -- -D warnings` on Linux passes, so the shared Rust changes did not break the desktop build there (Windows and macOS not built).

**CI.** `.github/workflows/build.yml` gains an `android` job (arm64 APK, FOSS push flavour, version code 2000000 + run number so each build updates the last) and the release waits for it and attaches `Kolpak-build-N-android-arm64.apk`. Signing: see the next entry. Only arm64 is built; 32-bit ARM (`armv7`) would roughly double the Rust build time.

**Not verified (needs a phone):**

- Anything at run time: start-up, login, sync, the layout at phone sizes, the share-to-import flow, the notification and its Leave button.
- Voice: that AAudio opens with these presets on real devices, the echo canceller, routing to speaker / wired / Bluetooth (SCO) and re-routing, voice with the screen off for 30 minutes (SPEC §12 spike 4), push to talk by touch.
- Desktop on Windows and macOS after the shared changes (`mumble.rs`, `lib.rs`, the crate's audio openers); Linux passes clippy.

**Still Sable's on Android:** `CallForegroundService` ("Call in progress / Sable is using your microphone", for Element Call, which Kolpak hides), the `Theme.sable` style name, the `sable://share` deep link, notification action IDs.

### 2026-11-26 — first run on a phone, Mumble links, the release key

**It runs.** The owner installed the test APK on a phone (Android, Samsung-style navigation bar): logged in, the room timeline renders in the Kolpak theme, and voice joined "gay room 3" at 152 ms with HOLD TO TALK, the mic and deafen squares in the live bar. Nothing else from the "Not verified" list above was reported on yet.

**Mumble links join through Kolpak.** The community bot posts "Mumble activity · join" with a link to a web page that carries the Mumble URL in its fragment (`https://matrix-memes.klpq.io/join-mumble.html#mumble%3A%2F%2Fmumble.klpq.io%3A64738`); tapping it opened the browser. Now any link whose href is a `mumble://` URL, or an http(s) URL whose fragment decodes to one, joins with Kolpak's voice: connect to that server unless already on it, then move to the channel in the URL's path if there is one (matched by name from the root down, case-insensitive). `src/kolpak/voice/mumbleLinks.ts` parses (tests in `mumbleLinks.test.ts`), `useMumbleLinks.ts` is one capture-phase click listener on the document, mounted through the voice runtime on desktop and phone (DOM test in `useMumbleLinks.test.tsx`); `voiceStore.joinMumbleLink` does the joining. Desktop opens the dock; the phone opens the live panel only when joining fails. Ctrl/Shift/middle clicks still open the link normally. Not done: registering the `mumble:` scheme with Android, so that the join link on the web page (in a browser) would open Kolpak too; it would compete with Mumla if installed.

**Release key in the repository.** The owner asked for the signing key to be generated now and accepted that it will not be private (the repo was public at the time; the owner intends to make it private). `src-tauri/gen/android/signing/kolpak-release.jks` (PKCS12, RSA 4096, alias `kolpak`, valid to 2054) and `kolpak-release.properties` (alias, password, path) are committed; `.gitignore` excepts that one `.jks`. `app/build.gradle.kts` uses `gen/android/keystore.properties` when it exists, else the committed one, so local release builds and CI sign alike and each build updates the last. CI writes `keystore.properties` only when the `ANDROID_KEY_*` secrets are set; the throwaway-key fallback is gone. Anyone who can read the repository (and its history, even after it goes private) can sign APKs that phones accept as Kolpak updates. The test APK from the first entry was signed with a different throwaway key, so it has to be uninstalled once before builds with this key install.

### 2026-11-26 — owner's first-day list: GIFs, notification text, "reconnecting", simple mode, PiP

**GIFs: no key.** Search fails ("Failed to search GIFs") because the rebrand removed Sable's GIF keys and proxy from `config.json` (their accounts). The code works; it needs `gifs.provider` and that provider's key in `config.json` (`klipyApiKey`, `giphyApiKey` or `tenorApiKey`). Without `gifs.proxyUrl` a picked GIF is uploaded to the homeserver like any image instead of going out as a proxied `mxc://` link. Waiting on the owner for a key.

**Notifications said "Encrypted message".** Sable's defaults keep message text out of notifications (`showMessageContentInNotifications` and `showMessageContentInEncryptedNotifications` both false). `config.json` → `settingsDefaults` now turns both on for new installs; an existing install keeps what it has stored: Settings → Notifications → Show Message Content and Show Encrypted Message Content. Notifications only come while the app runs (no push gateway yet), and there it can decrypt.

**"Connection Lost! Reconnecting..." on every open.** Read from matrix-js-sdk 42.3 (`lib/sync.js`): a sync request that fails waits 2–7 s before its first `/versions` check and 5–10 s more if that fails; Sable's banner waits 8 s after a resume. The poll that died in the background fails just after resume, but Sable's visibility nudge runs before that, when `retryImmediately()` has nothing to retry, so the backoff ran out its course and the banner showed. `src/app/hooks/useNetworkRecovery.ts` now also nudges when sync enters Reconnecting or Error while the page is visible, once per transition (two tests added). Not seen on the phone yet.

**Simple mode** (`src/kolpak/simple`; Settings → General → Kolpak → Simple mode, per device, off by default; since 2026-11-28 "Shlomo mode", on by default and split into parts, see below). The owner asked for an everyday mode: one server, few settings, careful room picking, one room open by default, a nicer chat font, more like Telegram.

- System sans-serif (Roboto on Android) for text and titles, no capitals, 16 px body; code stays monospaced. Folds' rounded corners come back (the Kolpak theme's hard-edge rule is scoped to `html:not(.kolpak-simple)`); colours stay Kolpak's. `simple.css` and `simpleTheme.css.ts`, keyed on `html.kolpak-simple`, because the theme manager resets `<body>`'s classes.
- Turning it on sets four of Sable's settings: bubble layout, your messages on the right, hide join/leave and name/avatar changes. The previous values are kept and put back when it is turned off.
- Room list: every room with its avatar, 64 px rows, the last message ("You: …", "name: …", Photo, File: …) and its time on the right, sorted by latest activity; the Create Room / Join with Address / Explore / Message Search block is hidden (`Home.tsx`, `RoomNavItem.tsx` → `SimpleRoomText`).
- **Main room**: opens when the app starts on the plain home list (not when a notification or link opened a room). Picked in the same settings card; by default the busiest room you are in (most joined members, never a space or a DM). On a phone the room is pushed, so back leads to the list (`SimpleMainRoom.tsx`, `mainRoom.ts`).
- Settings shows only General, Appearance, Notifications, Voice, Devices and About; General hides Calls, Sync and Diagnostics.
- Tests: preview text and time, main-room choice, stored-state sanitising.

**Picture in picture for the stream.** A PIP button next to WATCH in the dock (and so in the phone's live panel) and next to EXIT THEATER, shown while the stream plays. Desktop and browsers use the `<video>`'s own `requestPictureInPicture()` (WebView2, CEF, WKWebView; WebKitGTK has none, so no button there). Android's WebView has no such API: `kolpak_enter_pip` → `MainActivity.enterPipNative` puts the whole activity into Android's PiP window at the video's aspect ratio (clamped to what Android accepts); `onPictureInPictureModeChanged` → `nativePipChanged` → `kolpak://pip`; while active `PipStage` borrows the shared video into a full-screen black stage (`borrowPlayer` in `sharedPlayer.ts`) and hands it back afterwards. Closing the PiP window (the activity is left stopped) stops the stream; expanding it returns to the app as it was.

**PiP, second try (same day).** On the phone the PiP window showed a frozen picture of the live panel. Cause: entering picture in picture pauses the activity, and the generated `WryActivity.onPause` calls `mWebView.onPause()`, so the page stops producing frames. `MainActivity.onPause` now resumes the webview again when `isInPictureInPictureMode`, and pauses it after a dismissal. The stage also goes up the moment PIP is pressed (so the window animates into the video), is rendered through a portal into `<body>`, and comes down if Android has not reported the window within 2.5 s.

**Bindings trap.** `tauri-typegen` turns a literal event name in `app.emit("…")` into a listener function named after it; `"kolpak://pip"` produced `onKolpak://pip`, which broke `tsc` in commit `98515a9`. Emit through a `const` (as `mumble.rs` does); fixed in the next commit.

### 2026-11-26 — notifications, the background connection, read receipts

GIFs stay without a key for now (owner's call).

**How notifications reach the phone.** The FOSS build has no Firebase, so Sable's notifications plugin is its own UnifiedPush distributor: the homeserver pushes to the public UnifiedPush Matrix gateway (`matrix.gateway.unifiedpush.org`), which forwards to a topic on the public `ntfy.sh`, which the app holds a websocket to from `EmbeddedPushService`, a foreground service. That service is the "Background connection" notification. Both public services are Sable's defaults (`UP_PUBLIC_GATEWAY`, `DEFAULT_EMBEDDED_GATEWAY` in `UnifiedPushNotifications.ts`); a self-hosted gateway and ntfy would go in `config.json` (`pushTransport.unifiedPushGatewayUrl`, `unifiedPushEmbeddedServerUrl`).

**"Encrypted message" in the pop-up, the text in the shade.** Both push paths (full event and event-id-only) posted a baseline "Encrypted message" with sound first and filled in the decrypted text silently after; the heads-up pop-up shows the first post. Now each path waits up to 1.5 s (`QUICK_PREVIEW_MS`) for the decrypted text before the first post, and only falls back to the old baseline-then-fill-in when decryption takes longer (a room key still on its way). Eight of Sable's tests described the old order and were updated; one new test for the event-id-only path.

**"Background connection".** Android requires a foreground service to show a notification; it cannot be removed from the app's side, but the user can switch its channel (`embedded-push`) off and the service keeps running. Settings → Notifications → "Hide “Background connection”" opens that channel's Android settings page (`kolpak_open_background_connection_settings` → `MainActivity.openBackgroundConnectionSettingsNative`). While in voice there is still the separate voice notification with Leave.

**Read receipts under messages** (`src/kolpak/receipts`), as Element shows them: up to three 16 px avatars and "+N" under the last message each person has read; tapping opens Sable's read-receipts list. One computation per room, shared by all messages, recomputed (batched 50 ms) on receipts, timeline changes, local-echo updates and redactions. A receipt on something not drawn as a message (a reaction, an edit, a join) is shown under the message before it. Sable's "… is following the conversation" line in the room view is gone (its placeholder keeps the spacing; the thread drawer still has it). Hidden when Sable's "hide read receipts" is on. Tests for the mapping; Sable's Message test mock gained the room methods this reads.

**"Encrypted message" again, the real cause (same day).** The owner still saw it with the build that had the JS fix. The pop-up comes from native code, not from the webview: for every push `EmbeddedPushService` (and `UnifiedPushReceiver` with an external distributor) first called `UnifiedPushNotifier.showFromPush`, which posts "Encrypted message" with sound and then tries to decrypt natively through a `nativeDecryptPush` JNI symbol the app is supposed to export. Sable 1.22.11 does not export it (nothing in `src-tauri/src`, not in `libapp_lib.so`), and could not use it anyway: this version keeps its room keys in the webview's wasm crypto store (`ensureSdkCryptoCanStart` refuses a native store). Only then did the push go to the webview, whose silent update fixed the shade but not the pop-up.

Fix: the plugin is now vendored as `crates/tauri-plugin-notifications` (Sable's fork at the pinned commit, MIT; `[patch]` in `src-tauri/Cargo.toml`; changes listed in its `KOLPAK.md`). Pushes go to the webview first when its listener is attached and its activity alive (`NotificationPlugin.canDeliverPushToWebview`), and the native placeholder is posted only when no webview takes it (app process without an activity, or a failed hand-off). The webview path is the one with the 1.5 s quick decrypt. The foreground-service notification now uses the app's icon and says what it is for. `oxfmt` ignores the vendored folder.

Also fixed in passing: `crates/kolpak-mumble/Cargo.toml` failed `fmt:check` (a long line from the Android commit), and `knip` flagged `scripts/icons/render-android-icons.mjs` as unused; it is now `pnpm generate:android-icons` and imports `@playwright/test` (set `CHROMIUM_PATH` to use another Chromium). Still flagged by `knip` and not ours: five `.github/scripts/*.mjs` left from Sable's removed release workflows.

### 2026-11-26 — notifications decrypted natively, without waiting for the webview

The owner, on the build with webview-first pushes: "Encrypted message" still pops up, and notifications come late, but only while the app is in the background. Both had one cause: in the background Android hardly runs the webview, so a push handed to it waits, and the quick decrypt (1.5 s) runs out and posts the placeholder.

**The fix: decrypt in native code.** The room keys live in the webview's crypto store (wasm, IndexedDB), which nothing native can read, so the webview now keeps a copy of them for the push path:

- `src/kolpak/notifications/pushKeyMirror.ts` (mounted by `PushKeyMirror` in `ClientNonUIFeatures`, Android only) exports `exportRoomKeysAsJson()` into the command `kolpak_push_keys_import` 20 s after start, each time the app goes to the background (at most every 30 s), 4 s after new room keys arrive by to-device (`m.room_key`, `m.forwarded_room_key`, `m.room_key_bundle`), and every 10 min. Logout removes the copy (`kolpak_push_keys_wipe`, from `wipeNativeCryptoStore` in `initMatrix.ts`).
- `src-tauri/src/push_keys.rs` keeps the copy in its own SQLite crypto store at `<app data>/kolpak-push-keys/<account>/` — deliberately not under `matrix-crypto/`, because the app refuses to start the webview's crypto while a native engine store exists there. It holds Megolm room keys only (no identity or cross-signing secrets), is never uploaded or used to send, and is not passphrase-protected (app-private storage, like the webview's own store). It exports `Java_app_tauri_notification_PushPayloadDecryptor_nativeDecryptPush`, the JNI symbol the plugin was already looking for; it decrypts with `TrustRequirement::Untrusted`, since the copy knows no devices. A Rust test (`decrypts_a_push_with_the_copied_keys`, runs on desktop) goes through the whole trip: Alice encrypts, the keys are exported and copied, and the push event built the way `UnifiedPushNotifier` builds it decrypts, also from a freshly opened store.
- The vendored plugin (`crates/tauri-plugin-notifications`, see its `KOLPAK.md`): `showFromPush` decrypts first and posts once with the text; only when the key is missing does it post "Encrypted message" and offer the push to the webview, which updates it in place without a second sound. While the app is on screen the webview takes pushes as before. A room's notification now stacks its last six messages instead of replacing them.

What still shows "Encrypted message": a message in a Megolm session that reached the phone while the app was in the background (new session after 100 messages or a week, or someone new in the room), until the app is opened once. Fixing that would need the native side to receive to-device keys itself (a native sync), which is a much bigger piece.

Checks: Rust test above, `cargo check` for aarch64-linux-android clean, the plugin's 206 Robolectric tests pass (`UnifiedPushNotifierTest` and `EmbeddedPushServiceTest` updated for the new order), `tsc`, `oxlint` (also fixed a leftover `console.log` in `scripts/icons/render-android-icons.mjs`), `oxfmt`, and vitest for the notification code (new `pushKeyMirror.test.ts`).

### 2026-11-26 — "Jump to Unread" in rooms where the bot edits its message all day

The owner: "Jump to Unread" throws you to an odd place and is slow. Reproduced against a local Synapse (`pip install matrix-synapse`, a seeding script, the web build driven by Playwright at phone size): a bot posts "Mumble activity" and edits it hundreds of times, then posts one new message.

What happened, step by step:
- The app's first sync loads one event per room, so the read receipt (before the edits) is not loaded and `getRoomUnreadInfo` (`src/app/utils/timeline.ts`) showed "Jump to Unread" + "Mark as Read" whenever the boundary is not in the live timeline, without asking whether anything is unread. It was decided once at mount and never again.
- With the boundary not in the live timeline, `tryAutoMarkAsRead` never marks the room read, so the chips stayed even at the bottom.
- The jump goes to the receipt (in the past, before all the edits) through `/context`, and getting back down pages forward through the hidden edits.
- Opening the room showed a nearly empty screen: matrix-js-sdk keeps edits of a message it has not loaded out of the timeline ("unknown relations"), so a page of 60 edits adds nothing, and pagination stopped after each such page (`fetched <= 0`).

Fixes:
- `liveReadBoundary` (`src/app/utils/room/unread.ts`): when the receipt is not loaded, and the account's rules notify for every message (default `.m.rule.message`/`.m.rule.encrypted`, or the room set to all messages), compare the server's main-timeline notification count with the unread events in the loaded live timeline that the server counts (messages and encrypted events from others; not notices, not edits). If all of them are loaded and there are at most 10, the boundary goes just before the first unread message (or nowhere, when nothing is unread or the first unread is the oldest loaded): no chips, and the room marks itself read at the bottom. With more unread messages the jump stays as it was and lands on the divider.
- `RoomTimeline` asks again as the timeline fills in while the boundary is not in the live timeline, and only ever settles it.
- `useTimelineSync` pagination keeps going through pages that added nothing while there is more (same budget of 1 + 3 pages per call, 5 viewport fills).

Checked in the browser: notice after 400 edits, one text after 400 edits, three texts after 400 edits: no chips, read receipt sent, history visible above. 150 real unread messages behind 300 edits: the chip stays and jumps exactly to the "New messages" divider. Unit tests: `src/app/utils/room/liveReadBoundary.test.ts`. Also fixed `edgeToEdgeInsets.test.ts`, which still looked for `MainActivity.kt` under `moe/sable/client` after the Android rebrand. `mediaCache.test.ts` and `mediaTransport.test.ts` fail in this container before and after these changes (a `Blob` from jsdom vs Node's; the container has Node 22, the project asks for 24).

### 2026-11-26 — push text still "Encrypted message": a status screen, incremental copy, room names

On the build with native decryption the owner got the notification on time (so the native path posts), but "Encrypted message" even in the shade. Checked, without the phone: the JNI symbol is exported and R8 kept `PushPayloadDecryptor` and `nativeDecryptPush`; Tauri's `app_local_data_dir` and the plugin's `context.dataDir` are both `activity.dataDir` (`tauri-2.11.5/src/path/android.rs`, `PathPlugin.getDataDir`); app commands need no capability entries (no app manifest in `build.rs`); and a key exported and an event encrypted by matrix-sdk-crypto-wasm (what the webview runs; Node script on the repo's wasm package) decrypt in the native copy (ignored test `decrypts_with_a_wasm_export`, `KOLPAK_WASM_CHECK=<dir>`). So the failure is on the phone, and this build makes it visible:

- **Settings → Notifications → "Message text in notifications"** (`src/kolpak/notifications/PushKeysTile.tsx`, Android): keys in the copy, the last copy (new keys, ms, or its error), the last push (decrypted, or the error from matrix-sdk-crypto), "Copy now", and "Check", which decrypts the newest encrypted message from someone else exactly as a push would be. State in `<data>/kolpak-push-keys/<account>/status.json`, commands `kolpak_push_keys_status`/`_check`.
- **Only new keys are copied** (`kolpak_push_keys_known` lists the copy's session ids; the webview exports through the wasm `OlmMachine.exportRoomKeys(predicate)`, read from RustCrypto's private `olmMachine`, falling back to a full export), in batches of 2000. A suspect: after the Element key import the account may hold tens of thousands of keys, and a full export every few minutes on a phone may never have finished before the app went to the background.
- **Room names**: the owner's homeserver leaves `room_name` out of pushes (the title was the sender). The webview writes `{roomId: name}` to `<data>/kolpak-push-keys/room-names.json` with each copy; the plugin reads it (`KolpakRoomNames.kt`).

### 2026-11-26 — simple mode: one list of chats, and the main room really opens

The owner: on start simple mode showed Home with "No rooms" (all their rooms are in the space "mydak") instead of the main room, and asked for one list of all chats without the column of spaces, with one of them open by default. Reproduced on the local Synapse (a space with two rooms, a DM, three members in the main room) with the web build at phone size.

- **Why the main room never opened.** `SimpleMainRoom`'s effect depended on `useRoomNavigate()`'s function, which changes while the first sync fills in spaces and direct chats (`roomToParentsAtom`, `mDirectAtom`); the change cleared the polling timer, and the re-run returned at once because the once-per-start flag was already set. The effect now depends on the client only, keeps `navigate` in a ref, and sets the flag only when it opened the room or gave up. Regression test `src/kolpak/simple/SimpleMainRoom.test.tsx` (changes `mDirectAtom` mid-wait; fails on the old code).
- **One list.** In simple mode `useHomeRooms(…, includeDirects)` gives Home every joined room, those in spaces and the direct chats too, latest activity first; `HomeRouteRoomProvider` opens any of them under `/home/` (direct chats flagged as direct), and the main room opens there as well, so back always leads to that list.
- **No column of spaces on a phone** in simple mode (`SidebarNav` renders nothing at mobile size); the bottom bar (Messages, Inbox, Navigate, Account) stays, and Navigate still reaches spaces and explore. Desktop keeps the rail: settings and the account live there.

Checked in the browser: restart opens "TT main chat" under `/home/`; back shows the DM, the main chat and the space's other room in one list with no rail; the DM and the space room open from it with the composer.

### 2026-11-27 — keys of new sessions that arrive while the app sleeps

Overnight the owner got six "Encrypted message" pushes; the status screen said "Can't find the room key to decrypt the event", and opening the app at 06:52 copied "8 new" keys. So the senders had started new Megolm sessions (people or devices joining and leaving, the bot restarting) while the app was in the background, and the keys reached neither the webview nor the copy until the app opened. Why the webview got nothing in the background is not known yet: either Android killed the process overnight and the push service came back without a webview (then nobody can take the push), or the webview lives but hardly runs (Sable's `useSyncOrchestrator` pauses sliding sync 3 s after the app hides, resuming only for a call or a push drain; Chrome throttles hidden pages' timers). wry only calls `WebView.onPause()`, which does not stop JS; nothing calls `pauseTimers()`.

This build helps either way and shows which it is:
- **Native retries** (`UnifiedPushNotifier.scheduleDecryptRetry`/`retryDecrypt`): after a placeholder, decrypt again from the copy 15 s, 1, 3, 8 and 18 min after the push; on success the message's text is replaced in the room's notification quietly (only if that message is still shown and still Kolpak's own). Two Robolectric tests.
- **Immediate copy in the background**: a room key arriving while the app is hidden is copied at once, not after a timer Chrome may hold for a minute.
- **Signs of life** (`kolpak_push_keys_app_report`, shown in the status block): the sync kind (classic, or sliding, which pauses in the background), the last time the app ran while hidden (a heartbeat each minute and on hiding), and the last push the app itself received.

### 2026-11-28 — battery fixes, and a notification device instead of moving the crypto

Done overnight with the owner's go-ahead (no confirmations possible), following `AI/PERF-REVIEW.md`.

**Battery, quick wins** (each its own commit, tests added where behaviour changed):
- Voice: the microphone opens only while not muted/deafened (`sync_capture` in `mumble.rs`), and with the push-to-talk key up frames skip the suppressor and the encoder (`audio.rs`); the speaker closes while deafened and after 60 s with nobody talking, reopening on the next packet (`sync_playback`, `playback_idle`); Wi-Fi's low-latency lock follows the microphone (`VoiceService.setTransmitting` via `setVoiceTransmitNative`); levels are sent only while the voice settings show the meters (`mumble_watch_levels`), the talking light always; the Windows PTT poll slows to 250 ms when PTT is off or unbound. The 12 h wake lock stays (it keeps the Mumble pings going with the screen off).
- Read receipts skip edits, reactions and redactions (`latestReceiptTarget`), and `isWindowFocused()` is false while the page is hidden, so the app in the background does not mark rooms read.
- Push service: ping 3 min instead of 30 s (ntfy sends keepalives every 45 s), replay since the newest message seen instead of 12 h, no 2-minute wake-lock retries while offline, no wake lock left held on an early return in `connect()`.
- Frontend: the call view's per-frame loop only with a call embed; the stream clock only when live and visible; the 2 s visibility recheck only on the phone (it guards missed events there; a Sable test covers that); the stall check paused while hidden; the devtools poll web-only; the system bar sampled once per burst of DOM changes.
- The call foreground service stops through the application context (it threw once the activity was gone) and on `onTaskRemoved`; media-cache eviction scans at most once a minute per directory.

**Notifications: a notification device, not native crypto for the whole client.** Sable's PR #1607 (fetched from `SableClient/sable`, `refs/pull/1607/head`, commit b296ed8) replaced matrix-js-sdk's crypto backend with an `EngineCrypto` class over IPC (about 2,200 lines of TypeScript on top of the Rust engine), forced a re-login with key restore, and was rolled back within three weeks. Porting it would rewrite the main client's encryption in one go. Instead `src-tauri/src/notify_device.rs` signs in a second device of the account, "Kolpak notifications", with its own Olm account and SQLite store under `<data>/kolpak-notify/<user>/`. Senders share room keys with every device of the account, so it receives them in its own to-device inbox. When a push cannot be decrypted with the copy of the app's keys (`push_keys::decrypt_any`), the device runs a short sync of to-device messages, device lists and key counts only (filter: no rooms, presence or account data), feeds it to its `OlmMachine` (`receive_sync_changes`), uploads keys when asked (`requests::outgoing_requests`/`mark_request_sent` reused from the engine), and tries again: at once, then once more with a 3 s timeout. That is Element X's encryption sync, on a store nobody else uses, so it cannot corrupt the webview's crypto, and the main encryption is untouched.
- Settings → Notifications → "Notification device": Turn on signs it in with a login token from this session (`mx.requestLoginToken()`), or asks for the password when the server does not give one; then this session cross-signs it (`crossSignDevice`, waiting for it to appear in the device list). Turn off and signing out of the account sign it out on the server and delete its store.
- The status block says whether the last push was decrypted by the copy or by the device.
- Tests: two end-to-end Rust tests against a local Synapse (`KOLPAK_TEST_HOMESERVER=http://127.0.0.1:8008 KOLPAK_TEST_SERVER_NAME=localhost cargo test notify_device -- --ignored`): a real matrix-sdk client (Alice) sends an encrypted message, the device fetches the key and decrypts it as a push would carry it — for a new conversation and for one whose Megolm session started before the device existed — and through the push service's chain. Vitest for the sign-in flow.
- HTTPS from the push service uses tauri-plugin-http's reqwest 0.12 with bundled webpki roots, so a cold process (no app UI) needs no TLS initialization.
- Review fixes before the build: the device drains a to-device backlog (Synapse hands out 100 a sync; up to 10 rounds; third end-to-end test with 150 messages queued ahead of the key), the app gives it a light sync with every key copy (`kolpak_notify_sync`), and its HTTP timeout is 25 s (it runs on the push service's thread). Voice: a failed microphone open is not retried on every state change for 10 s, and `VoiceService` forgets "transmitting" when a session ends.
- Not done: stopping the webview's classic sync in the background. js-sdk can only stop sync with `stopClient()`, which also stops the crypto backend; to be designed separately once the diagnostics show whether the WebView runs in the background at all.

### 2026-11-28 — Shlomo mode, two tabs, one place for the tab bar

The owner, once notifications worked: merge Navigate and Inbox into a Settings tab together with the account buttons, for simple mode; make simple mode the default; split it into separate settings under one switch and call it "Shlomo mode"; and the bottom bar jumps between tabs, keep it everywhere where the Inbox has it.

- **Shlomo mode** (`src/kolpak/simple/simpleMode.ts`, same storage key `kolpak:simple`, per device): a master switch (`enabled`) and seven parts (`parts`), each with a toggle under Settings → General → Kolpak: `look` (system font, rounded corners, bubbles, no join/leave lines), `roomPreviews` (room rows with avatar, last message, time), `oneList` (every chat on Home, newest first, opened under `/home/`), `noSpaceRail` (no column of spaces on a phone), `twoTabs`, `fewerSettings`, `openMainRoom` (with the main-room picker). Everything is on when nothing is stored, so a fresh install starts in it; someone who had switched simple mode off keeps it off. `useShlomo(part)` is master && part; every site that read `useSimpleMode().enabled` now asks for its part.
- **The look's Sable settings** (bubbles, right bubbles, hide membership and nick/avatar events) are applied and restored by `ShlomoLookSync` (mounted in `ClientLayout`), not by the switch's handler, so they also apply on a default-on start and when the master switch flips. `before` is present exactly while the look is applied; an existing simple-mode user already has it, so nothing is applied twice.
- **CSS split**: `kolpak-simple` on `<html>` is the look only (fonts, `simpleTheme.css.ts` radii and type scale, the square-corner exemption in `kolpak-theme.css`); the room-row rules moved to `kolpak-simple-rows` (`roomPreviews`).
- **Two tabs** (`twoTabs`, phone only): the bar shows Messages and Settings (`ShlomoSettingsTab`: a gear, lit on the account page, the inbox, search and settings, carrying the inbox's count). The account page (`ProfileMobile`) is titled "Settings" then and starts with Inbox (with the count) and "Search rooms and people" (the Navigate page), followed by the profile, presence, account switcher, "Open settings" and Logout as before. With the part off the four tabs come back.
- **The bar in one place**: Home, Direct and spaces passed it to `PageRoot` as `bottomNav`, which put it inside the drawer's list panel, above `MobileLiveBar`; Inbox, Navigate and the account page got it from `MobileFriendlyBottomNav` after `ClientLayout`, below the live bar. Now only `MobileFriendlyBottomNav` renders it, on the room lists too (exact `/home/`, `/direct/`, `/<space>/`; not explore, create, bug report, settings or rooms). Opening a room from a list now behaves as it did from the Inbox: the bar goes when the room route commits.
- `SimpleMainRoom` opens the main room under `/home/` only with `oneList`; without it, where the room lives (`useRoomNavigate`, through a ref).
- Checked in the browser at phone size against the local Synapse with fresh storage: the mode is on, the look applied (`before` saved), the main room opened; the bar sits at the same height on Home, Settings and Inbox with Messages and Settings; the Settings page shows Inbox and Search on top; General shows the switch and the seven parts. Tests: `src/kolpak/simple/shlomo.test.tsx` (look applied and restored with the part and the master switch, left alone when switched off; where the bar shows), `simple.test.ts` (defaults and sanitizing), `SimpleMainRoom.test.tsx`.

### 2026-11-28 — no tab bar, sheets that dim, the composer's rows, media in notifications

The owner on the phone build: the Settings tab could live in the ⋮ menu at the top and the bar at the bottom go; sheets (the ⋮ menu, the composer's attach sheet) blacked out the messages behind them; a multi-line draft had a strange indent; notifications of files and stickers showed file names.

- **No tab bar** (part `noTabs`, "No bar at the bottom", replaces `twoTabs`; phone only): `UserQuickToolsProvider` renders nothing, and the room lists' ⋮ menu (`NavMenu` on Home and Direct, `SpaceMenu`) ends with `ShlomoMenuRows`: Inbox with its count, "Search rooms and people" (Navigate), the account (avatar and name, opening the account page with presence, other accounts, profile and logout) and Settings. The ⋮ button carries a green dot while the inbox has something (`ShlomoMenuDot`, in `PageNavHeaderWithMenu` and the space header). The account page and the Inbox get a back arrow to the chat list (`ShlomoBackButton`). `ShlomoSettingsTab` and the hub rows on the account page are gone; with the part off the four tabs come back.
- **Sheets**: the Kolpak theme made `--sable-overlay` opaque black ("no transparency"), and every sheet and dialog sits on that overlay. It is now `--kolpak-black` at 62%, so the room shows dimmed behind.
- **Composer** (`Editor.css.ts`): in the multi-line layout the buttons before the text kept their own column down the left, indenting every line while they sat at the bottom. Now the text takes a full-width row and both button groups share the row under it.
- **Media in notifications**: `mediaPreviewLabel` (`src/app/utils/notificationStyle.ts`, used by every JS notification path through `resolveNotificationPreviewText`) and the native `UnifiedPushNotifier.previewText` say Image, GIF (an `image/gif`, or mautrix's `fi.mau.gif`/`fi.mau.loop`), Sticker, Video, Audio, Voice message, File or Location, with a caption after a colon when there is one (MSC2530: a body next to a different `filename`). Natively stickers used to show their body and files "File: name"; the JS path showed the body (the file name) for every kind. The room list's own preview line (`roomPreview.ts`) is unchanged; the owner wants to go over previews separately.
- Checked at phone size against the local Synapse: no bar on the list, in a room or on the Inbox; the ⋮ sheet holds the rows over the dimmed list; Inbox and the account page open from it and their back arrows return to the list; a three-line draft spans the field with ⊕, emoji and send under it. Tests: `notificationStyle.test.ts`, the notifier's Robolectric test, `shlomo.test.tsx` (`useShlomoMenu`).

### 2026-11-28 — the message field like Telegram's

The owner showed Telegram's field: the text grows upwards in the middle while the buttons stay on its last line. Sable already has that as Settings → General → Editor → "Always Inline Editor" (`alwaysInlineEditor`, which never switches to the multi-line layout). The Shlomo look now sets it along with its other four settings and restores it when the look goes off; a `before` snapshot from before this change (no `alwaysInlineEditor` in it) gets the setting applied once and its old value added, so existing installs pick it up. With it on, the voice recorder sits in the same row (timer, stop) instead of a row of its own. The full-width multi-line layout from the entry above stays for anyone with the setting off. Checked at phone size: two lines grow upwards between ⊕ and emoji/send; holding the mic records and attaches the message. Test: `shlomo.test.tsx` (fresh install, off, and the old snapshot).

### 2026-11-28 — stream: mini player, automatic picture in picture, reconnecting

The owner on the phone: a stream could not be watched while going back to the chat (closing the live panel stopped it); it should go on in picture in picture, closing that should stop it, minimising the app should enter it by itself; and after the connection dropped and came back the last frame stayed until the stream was closed and opened again.

- **Mini player** (`src/kolpak/streams/MiniPlayer.tsx`, mounted in `ClientLayout` on a phone): `usePlayerHost`'s "no view holds the video any more" now hands the video to the mini player (`snapshot.mini`) where one is offered (`offerMiniPlayer`), instead of stopping. It floats over the chat at a corner (under the header or over the composer), can be dragged to another corner, opens the live panel on a tap and stops the stream with ×; a view mounting again takes the video back. It mounts `useStreamView`, so a channel going off air still stops the player. The PIP button on a phone now floats the stream this way (closes the panel and theater).
- **Picture in picture by itself**: `useAutoPipReport` (in `PipStage`) tells `MainActivity.setStreamPlayingNative` (command `kolpak_stream_playing`) whether a stream plays or is reconnecting, and its shape. Android 12+ gets `setAutoEnterEnabled` in the window's parameters; older versions enter in `onUserLeaveHint`. Closing the window stops the stream, as before (`dismissed`).
- **Reconnecting** (`sharedPlayer.ts`): a player error, or a picture that has not moved for 10 s while playing (20 s while loading), drops the player and loads the same source again after 1, 2, 4… up to 15 s, for as long as the stream is wanted; the browser's `online` event retries at once. Hidden pages and videos paused with their own controls are not judged. The picture says "lost the signal. reconnecting." meanwhile; `error` is left for a format the webview cannot play at all.
- Tests: `sharedPlayer.test.ts` (error and frozen picture reload, `online`, the mini handoff and the desktop stop), `MiniPlayer.test.tsx` (video inside, tap, ×, drag to a corner). Not seen on a phone yet: the mini player only mounts in the mobile app, and the browser checks cannot show it.

### 2026-11-29 — videos: real previews, GIF-like videos, playing while downloading

The owner: the grey box with a stretched play icon on videos and the stream looked odd; could a video play before it has downloaded (as an option); and could MP4 "GIFs" be told apart from videos, Telegram-style, to loop them by themselves.

- **Previews** (`src/app/utils/videoFrame.ts`). The grey box is Android WebView's default poster, drawn for any `<video>` without a `poster` while it is not playing. `Video` (and the stream's shared video) now always has one (`BLANK_POSTER`, transparent), the upload card gets a frame of the file (`frameOfVideoFile`), and a loaded-but-unplayed video in the timeline seeks to 0.1 s, which clears the "show poster" state so the element shows its own frame. Sent thumbnails were black on Android: `getVideoMsgContent` drew the frame at `loadeddata` right after play()/pause(); it now seeks a little in and waits for the frame (`settleOnVideoFrame`, trying later points if the frame is black). The stream's idle picture shows a still (`src/kolpak/streams/peek.ts`): the stats API has no thumbnails, so it tunes in muted in a hidden player, takes the first frame and hangs up, at most every 3 minutes per source and only while the picture is on screen and the channel live.
- **GIF-like videos** (`src/kolpak/media/gifVideo.ts`, `src/app/utils/mp4Probe.ts`). `mp4Probe` reads MP4/MOV boxes (the head, then just `moov` if it is at the end) for the track kinds and the length. Sending: a video with no sound track and at most 60 s gets mautrix's flags (`fi.mau.gif`, `fi.mau.loop`, `fi.mau.autoplay`, `fi.mau.hide_controls`, `fi.mau.no_audio`). Showing: flagged videos, and unflagged MP4s up to 8 MB / 60 s once they come near the screen and their probe says silent, play muted in a loop without controls, with a GIF badge, and only while near the screen (`useNearViewport`). A video started with Watch now plays at once.
- **Playing while downloading** (`src-tauri/src/network/media_protocol/stream.rs`, command `prepare_loopback_stream`). Synapse does not answer byte ranges, so the file still downloads from start to end, but in the background: the loopback server serves the player's ranges as soon as those bytes are in and waits for the rest (`copy_growing`). Encrypted files decrypt on the way (AES-CTR runs as a stream, `StreamDecryptor`), and the SHA-256 is checked at the end; a mismatch deletes the file (it may already have played a little). A download nobody has read for 30 s stops and its file is deleted. A finished one becomes an ordinary temp-cache entry. The loopback server also answers CORS preflights now (the probe's Range fetch). An already cached file, a missing Content-Length or a missing loopback server use the old whole-file path.
- **Settings** → General → Videos (`VideoSettingsCard`, per device in `kolpak:video`): "Play while downloading" (the app only) and "Short silent videos as GIFs", both on by default.
- Tests: `mp4Probe.test.ts` (ffmpeg-made fixtures in `src/app/utils/__fixtures__`: silent with moov first and last, and with sound), `gifVideo.test.ts`, `VideoContent.test.tsx` (stream command per setting, Watch plays, flagged and probed GIFs, sound keeps controls, big ones wait), Rust `stream.rs` and `loopback.rs` (a growing file served as it arrives, a failed one ends the reader, the preflight), `crypto.rs` (streamed decryption equals whole-file decryption; a flipped byte fails), and an ignored end-to-end test against the local Synapse (`KOLPAK_TEST_HOMESERVER=http://127.0.0.1:8008 cargo test streams_a_file -- --ignored`: a 3 MB file, plain and encrypted, a range from the middle and the whole file, byte for byte; passes). In the browser at phone size: the upload cards show frames; a silent clip sent from Kolpak loops with the GIF badge, a clip with sound shows its frame and controls; with GIF mode off both show real (not black) thumbnails under Watch. Not seen on a phone yet: the stream still and streaming (the app only).

### 2026-12-02 — spike: all encryption in native Rust

After another "Encrypted message" (the notification device's push-time sync failed with a network error), the owner asked to scout the big option: moving the whole client's crypto to one native OlmMachine so pushes decrypt with the app's own device. Four subagents researched it in parallel; the summary, verdict and phased plan are in `AI/NATIVE-CRYPTO-SPIKE.md`, the full reports and a proof of concept in `AI/native-crypto-spike/`. In short: feasible in about 6–8 agent-weeks in phases, via an OlmMachine proxy under js-sdk's own RustCrypto (not Sable's hand-written backend, which is what Sable rolled back), a native encryption sync owning to-device messages, and a keep-device migration that reads the unencrypted wasm IndexedDB in JS and writes the same pickles natively (shown to work). Bugs found on the way: the native store guard checks `is_file()` on a directory, `engine_open` replaces the open machine, `engine_invoke` results go through `webview.eval` double-encoded, and in sliding mode the presence `/sync` drops to-device messages in the background. Nothing was implemented yet; the owner decides.

### 2026-12-02 — phase 0: notifications that hold up, and Firebase ready

The first phase of the plan in `AI/NATIVE-CRYPTO-SPIKE.md`, done with three subagents and integrated here. The owner's server answered `/versions` with `org.matrix.simplified_msc3575` (sliding sync available) and password logins get non-expiring tokens (no refresh_token requested), which settles two of the spike's open questions. The owner noticed that the message the notification device failed on did not notify in Element either: most likely the room key reached none of the account's devices at push time (a key arriving after its message, which the new retries cover).

- **Push-time network** (`notify_device.rs`): connections are reused only within one burst (a dropped keep-alive failed the next push with "error sending request"; the pool's idle timer stops while Android sleeps, so the client is replaced by wall-clock age), requests that got no answer are retried (0.5, 1.5, 3 s; 5xx; short 429s) within a 20 s budget per push (`push_keys::PUSH_BUDGET`), a failed sync step no longer ends the attempt, and errors carry their cause chain without query strings.
- **Key backup as a third source** (`push_backup.rs`): the webview hands over the backup key (`backupKeyMirror.ts`, checked against the backup's public key, stored next to the key copy); when the copy and the notification device have no key, one `GET /room_keys/keys/{room}/{session}` fetches it, the derived session id is checked, and it is imported into the copy. Its failures say network or "no such key".
- **Push journal** (`push_journal.rs`, Settings → Notifications → "Notification log", with Copy): the last 50 encrypted pushes, every attempt and step (copy, device, backup) with errors, durations and notes (offline, given up, notification gone). JNI: `nativeDecryptPush(…, attempt)` returns `{clear, via}` or `{error, kind}`; `nativePushNote` adds notes.
- **Retries** (`UnifiedPushNotifier`): failures are recorded; a try that failed offline runs again as soon as the network is back (ConnectivityManager callback), the 15 s … 18 min schedule stays the backstop.
- **Pushes with only an event id** (`push_fetch.rs`, `PushEventFetcher`): fetched with the notification device's token before decrypting (sender name, room name; invites through the room summary); retries fetch again.
- **Firebase delivery, app side** (`AI/FCM-SETUP.md`, `AI/fcm/`): in a gms build with google-services.json, provider "fcm" registers the Firebase token (it used to come out as a Web Push endpoint through UnifiedPush's FCM distributor, which a Sygnal `gcm` app cannot use), the pusher carries `default_payload: {user_id}`, Sygnal's flat FCM data is parsed (`MatrixPushPayload.fromFcmData`), "Auto" picks Firebase when config.json names the gateway and Google Play services work, the embedded distributor (and its permanent notification) is retired then, and CI builds gms when a `GOOGLE_SERVICES_JSON` secret exists. Waiting on the owner: the Firebase project, Sygnal behind the proxy, then `pushNotificationDetails` in config.json. Local APKs stay FOSS (`SABLE_FOSS=1`) until google-services.json is in `src-tauri/gen/android/app/`.
- **Also**: app data excluded from Android backup and device transfer (`data_extraction_rules.xml`, `backup_rules.xml`); the sliding-mode presence `/sync` processes the to-device messages it acknowledges; the native engine opens its store at the directory (the guard now sees it), reuses an open machine, and `engine_invoke` returns JSON values (`Value` mapped to `unknown` for tauri-typegen in tauri.conf.json); the "Background connection" tile hides under Firebase.
- Tests: Rust unit tests for retries (a local server that drops the first connection, refused port, 429/503, a hanging server), the journal and the backup step; ignored end-to-end tests against the local Synapse for the backup (a session only in the backup decrypts) and id-only fetches (`push_fetch::tests::fetches_an_invite_before_joining` fails when run in parallel with the others, passes alone); Kotlin 244 tests in both flavours (`FcmPushTest`, `PushRetryTest`, `PushEventFetcherTest`); vitest for the tiles, mirrors and transport choice. Not seen on a phone yet.

## Starting a new Claude session on this

Open the session in a local clone of this repo and say something like:

> Read AI/HANDOFF.md, AI/FORK-NOTES.md, AI/SPEC.md and AI/DESIGN.md. We are starting Spike 1. Here are the service details: …

Give it the homeserver URL and test account in the session, not in committed files.
