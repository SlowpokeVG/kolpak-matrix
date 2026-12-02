# Push notifications through Firebase (FCM) with Sygnal

For whoever runs the homeserver. No Android development is needed: you create a Firebase
project in a browser, run one Docker container next to the homeserver, add one block to the
reverse proxy and change two lines of the app's `config.json`. The templates are in
[`AI/fcm/`](fcm/).

Kolpak's Android app id is **`com.klpq.kolpak`**. The examples use `matrix.klpq.io` (the
homeserver in `config.json`); use the host your homeserver's client API answers on.

## What changes, in short

Today the Android app gets its pushes over UnifiedPush: the app keeps a connection of its own
open to a push server, which is the permanent **"Background connection"** notification, and it
costs battery. With Firebase Cloud Messaging (FCM) the phone's Google Play services, which
keep one connection for every app anyway, wake Kolpak when a message comes. This is how
Element delivers pushes.

- No "Background connection" notification, and no battery-optimisation exemption needed.
- Google learns little: the pushes are `event_id_only`. Firebase sees that a push for Kolpak
  went to this phone, with the room id, the event id, the unread count and the account's
  Matrix id (so the phone knows which account it is for), and nothing else: no sender, no room
  name, no text. The phone then fetches the event from **your** homeserver and decrypts it on
  the phone.
- Phones without Google Play services (de-Googled phones, Huawei) keep UnifiedPush.

## How it fits together

```
 Synapse ──POST /_matrix/push/v1/notify──▶ Sygnal (your server, Docker)
   │        (room id, event id, count)        │ FCM HTTP v1 API, with a service-account key
   │                                          ▼
   │                                   Firebase Cloud Messaging (Google)
   │                                          │
   │                                          ▼
   │                                   Google Play services on the phone ──▶ Kolpak
   │                                                                          │
   └◀──── GET /rooms/{room}/event/{event} (the app's "notification device") ◀──┘
          then decrypted on the phone and shown
```

[Sygnal](https://github.com/element-hq/sygnal) is the reference Matrix push gateway, maintained
by Element. The homeserver hands every push for the phone to it (the address comes from the
app), and Sygnal passes it on to Firebase with your project's key. The key never leaves your
server.

## What you need

- A Google account, for the Firebase console. A personal account is simplest (see
  "Troubleshooting" for Google Workspace accounts).
- Docker with `docker compose` on the homeserver (or any server the homeserver can reach).
- The reverse proxy that already serves the homeserver over HTTPS (nginx or Caddy below).
- A Kolpak Android build made with the Firebase file from step 2. Builds without it are the
  "FOSS" kind and cannot use Firebase; the GitHub workflow makes the Firebase kind by itself
  once the repository has the file, as a secret or committed (step 2).

## 1. Firebase: a project and the Android app

1. Open the [Firebase console](https://console.firebase.google.com/) and create a new project,
   for example "Kolpak". Google Analytics is not needed: switch it off.
2. On the project's overview page click the **Android** icon (or **Add app**, then Android).
3. **Android package name:** `com.klpq.kolpak`, exactly. **App nickname:** anything, say
   "Kolpak". If a field for a SHA-1 certificate shows up, leave it empty: FCM does not use it.
   Click **Register app**.
4. Click **Download google-services.json** and keep the file for step 2. Skip the remaining
   "add the Firebase SDK" steps: the app already contains it.
5. Note the **Project ID**: the gear next to "Project Overview" → **Project settings** →
   **General** → "Project ID" (something like `kolpak-1a2b3`). Sygnal needs it in step 4.
6. Same settings page, **Cloud Messaging** tab: "Firebase Cloud Messaging API (V1)" should say
   *Enabled* (it is on by default for new projects). The old "legacy" API was shut down by
   Google in 2024 and is not needed.

To download `google-services.json` again later: Project settings → General → "Your apps" →
the Kolpak Android app → `google-services.json`.

## 2. The app build: `google-services.json`

The file goes into the repository at:

```
src-tauri/gen/android/app/google-services.json
```

and the Android build must be made **without** `SABLE_FOSS=1`. With the file there and that
variable unset, the build applies Google's Firebase plugin and includes Kolpak's Firebase
receiver (`src-tauri/gen/android/app/build.gradle.kts`, last lines). With `SABLE_FOSS=1` the
file is ignored and the app has no Firebase: the FOSS build, UnifiedPush only.

**The GitHub workflow** (`.github/workflows/build.yml`, Android job, step "Choose the push
flavour") chooses by itself: with a repository secret **`GOOGLE_SERVICES_JSON`** it writes the
secret to `src-tauri/gen/android/app/google-services.json` and builds the Firebase kind; with
the file committed there it uses that; with neither (and in pull requests from forks, which get
no secrets) it sets `SABLE_FOSS=1` and builds the FOSS kind, as before. To add the secret:
GitHub → the repository → Settings → Secrets and variables → Actions → **New repository
secret**, name `GOOGLE_SERVICES_JSON`, value either the file's whole text or its base64
(`base64 -w0 google-services.json`). The step checks that the file is for `com.klpq.kolpak`
and stops the build with a clear message otherwise; the log line "Firebase build (FCM) for
project kolpak-1a2b3" says which project went in. One side effect: the web part of a build
without `SABLE_FOSS=1` also turns on location sharing (`vite.config.ts`,
`SABLE_GEOLOCATION_ENABLED`), whose Android plugin uses Google Play services too.

**Is it safe to commit?** It holds no secret: its contents (project id, app id, an API key)
are public identifiers that end up inside every APK anyway, and Firebase's documentation calls
them public. Firebase does advise keeping it out of *public* open-source repositories, so that
people building their own copy do not send pushes through your project. So:

- private repository: commit it (the workflow then needs no secret);
- public repository: keep it out of git and use the secret.

Optional hardening: the API key in the file can be restricted in the Google Cloud console
(APIs & Services → Credentials → "Android key (auto created by Firebase)") to the Android app
`com.klpq.kolpak` with the SHA-1 of Kolpak's release signing key. If you do, check afterwards
that the app still registers for push.

## 3. Firebase: a key for Sygnal (it stays on the server)

Sygnal signs its requests to Firebase with a service-account key.

1. Firebase console → Project settings → **Service accounts** → **Generate new private key**
   → **Generate key**. A JSON file downloads.
2. Copy it to the server, into the folder you will use in step 4, named
   `service-account.json`, readable only by you (and root, which runs the container):

   ```sh
   scp ~/Downloads/kolpak-*-firebase-adminsdk-*.json server:/opt/kolpak-push/service-account.json
   ssh server chmod 600 /opt/kolpak-push/service-account.json
   ```

3. Delete the downloaded copy from your computer.

This file **is** a secret: whoever has it can send notifications to every Kolpak install and
manage your Firebase project. Never commit it, never paste it anywhere, never put it into the
app. If it leaks: Google Cloud console → IAM & Admin → Service accounts → the account → Keys →
delete that key, and generate a new one as above.

A narrower key, if you prefer one: Google Cloud console (same project) → IAM & Admin →
Service accounts → **Create service account**, give it the role **Firebase Cloud Messaging API
Admin** (`roles/firebasecloudmessaging.admin`; not "Firebase Cloud Messaging Admin", which
cannot send), then on the new account → Keys → Add key → Create new key → JSON. That key can
only send pushes.

## 4. Run Sygnal

On the server, make a folder (here `/opt/kolpak-push`) with three files:

| File | From | Secret? |
| --- | --- | --- |
| `docker-compose.yml` | [`AI/fcm/docker-compose.yml`](fcm/docker-compose.yml), unchanged | no |
| `sygnal.yaml` | [`AI/fcm/sygnal.yaml`](fcm/sygnal.yaml), with your Project ID in `project_id` | no |
| `service-account.json` | step 3 | **yes** |

The part of `sygnal.yaml` that matters (every key checked against Sygnal 0.17.0's source):

```yaml
apps:
  com.klpq.kolpak:                 # must equal nativePushAppID in config.json (step 6)
    type: gcm                      # Firebase Cloud Messaging
    api_version: v1                # the HTTP v1 API (the only one Google still runs)
    project_id: kolpak-1a2b3       # your Project ID from step 1
    service_account_file: /sygnal/service-account.json
```

Start it and watch it come up:

```sh
cd /opt/kolpak-push
docker compose up -d
docker compose logs -f sygnal
```

A good start looks like this (Ctrl-C leaves the log; Sygnal keeps running):

```
INFO  sygnal.sygnal Importing pushkin module: sygnal.gcmpushkin
INFO  sygnal.sygnal Creating pushkin: GcmPushkin
INFO  sygnal.sygnal Configured with app IDs: dict_keys(['com.klpq.kolpak'])
INFO  sygnal.sygnal Starting listening on 0.0.0.0 port 5000
```

A line "The following configuration fields are not understood" means a typo in `sygnal.yaml`.
Then, on the server:

```sh
curl -i http://127.0.0.1:5000/health        # HTTP/1.1 200 OK, empty body
```

The container listens on the server's `127.0.0.1:5000` only; the reverse proxy is its only way
in. It restarts by itself after a reboot (`restart: unless-stopped`). To update it later, change
the image tag in `docker-compose.yml` and run `docker compose up -d` again.

## 5. The reverse proxy

The homeserver must reach Sygnal at **`https://matrix.klpq.io/_matrix/push/v1/notify`**:
HTTPS and exactly this path (the app refuses any other). Using the homeserver's own host saves
a new certificate; Synapse has nothing at that path. A separate host such as
`push.klpq.io` works too, with its own DNS name and certificate.

- **nginx:** paste [`AI/fcm/nginx-push-gateway.conf`](fcm/nginx-push-gateway.conf) into the
  `server { ... }` block that serves `matrix.klpq.io`, then `nginx -t && systemctl reload nginx`.
  It is an exact-match `location =`, which wins over the existing `/_matrix` block.
- **Caddy:** add `reverse_proxy /_matrix/push/v1/notify 127.0.0.1:5000` to the site block for
  `matrix.klpq.io`, see [`AI/fcm/Caddyfile.push-gateway`](fcm/Caddyfile.push-gateway), then
  reload Caddy. Caddy tries the longer path before `/_matrix/*`.
- If the proxy itself runs in Docker, `127.0.0.1` is the proxy's own container: put Sygnal on
  the proxy's Docker network instead (commented in `docker-compose.yml`) and use `sygnal:5000`.

Check from anywhere:

```sh
curl -i https://matrix.klpq.io/_matrix/push/v1/notify
```

**`405 Method Not Allowed`** is right: that is Sygnal saying it only takes POST. A `404` means
the proxy does not pass the path on; no answer at all means the proxy or Sygnal is down.

**Synapse and private addresses.** Synapse will not send pushes to private IP addresses
(`ip_range_blacklist` in `homeserver.yaml`, which by default covers 10.x, 172.16–31.x,
192.168.x, 127.x and so on). If, on the homeserver machine, `matrix.klpq.io` resolves to such
an address (an `/etc/hosts` entry, split DNS, a Docker network alias), pushes silently stop at
Synapse: its log says `Blocked ... from DNS resolution` and `Failed to push data to ...`. Either
let the name resolve to the public address there, or add that one address to
`ip_range_whitelist` in `homeserver.yaml`.

## 6. `config.json`

In the repository's `config.json` add:

```json
"pushNotificationDetails": {
  "pushNotifyUrl": "https://matrix.klpq.io/_matrix/push/v1/notify",
  "nativePushAppID": "com.klpq.kolpak"
}
```

- `pushNotifyUrl`: the address from step 5. The app checks it is `https://…/_matrix/push/v1/notify`.
- `nativePushAppID`: exactly the key under `apps:` in `sygnal.yaml`.

`config.json` is built into the app, so this takes a new Android build (together with step 2).
Browsers are not affected: web push would need `webPushAppID` and a `webpush` app in Sygnal,
which this guide does not set up.

These two keys are what turns Firebase on: a Firebase build whose `config.json` has both moves
every phone with Google Play services and the background push transport on **Auto** (the
default) to Firebase by itself, at its next start (see "What users see"). So check Sygnal first
(step 7, the first check, needs no phone) and only then ship the build with these keys.

## 7. Check that it works

**Sygnal can talk to Firebase** (no phone needed). On the server, with
[`AI/fcm/test-push.sh`](fcm/test-push.sh) (bash and curl only) and a made-up push key:

```sh
./test-push.sh https://matrix.klpq.io/_matrix/push/v1/notify not-a-real-token
```

The script prints the answer and what it means. For a made-up key the good outcomes are
`HTTP 502` with `INVALID_ARGUMENT` ("not a valid FCM registration token") in
`docker compose logs sygnal`, or `HTTP 200` with the key in `"rejected"` and no "unknown app
ID" in that log: either way Sygnal reached Firebase and Firebase accepted its key. `HTTP 500`
means the service-account file or the project id is wrong.

**The phone has registered.** Install the Firebase build and sign in (or just open it, if it
updated an existing install). With background notifications on and the transport on **Auto**,
the default, the app registers with Firebase by itself; **Native** in Settings → Notifications →
Transport Mode forces it. "Delivery Route" there then reads "matrix.klpq.io → Google
(Firebase)", and the "Background connection" notification is gone. The app has registered a
pusher with the homeserver. To see it, ask Synapse (admin API, with an admin's access token):

```sh
curl -s -H "Authorization: Bearer $ADMIN_TOKEN" \
  "https://matrix.klpq.io/_synapse/admin/v1/users/@you:klpq.io/pushers"
```

or its database: `SELECT app_id, pushkey, data FROM pushers WHERE user_name =
'@you:klpq.io' AND kind = 'http';`. The Firebase pusher has `app_id` `com.klpq.kolpak`, a
long `pushkey` (the phone's Firebase token, with a colon in it) and `data` with your
`pushNotifyUrl`, `"format": "event_id_only"` and `"default_payload": {"user_id":
"@you:klpq.io"}` (Sygnal hands that to the phone with every push, so it knows the account).
The phone's old UnifiedPush pusher (`app_id` `moe.sable.up`, a `pushkey` starting
`https://ntfy.sh/`) is gone.

**One real push, by hand.** With that pushkey, and optionally a real message of yours (room id
from room settings → Advanced, event id from "View source" on the message):

```sh
USER_ID=@you:klpq.io ./test-push.sh https://matrix.klpq.io/_matrix/push/v1/notify \
  'THE-PUSHKEY' '!roomid:klpq.io' '$eventid'
```

`HTTP 200` with `"rejected": []`: Firebase took it, and the phone shows a notification within
seconds, with the real message when you gave its ids.

**The whole way.** Lock the phone, send yourself a message from another account and watch
`docker compose logs -f sygnal`: one `Handled request: ... "POST /_matrix/push/v1/notify ..." 200`
from the homeserver and a `Sending (attempt 0) => [...] room:..., event:...` line per push,
and the notification on the phone.

## What users see

- **No more "Background connection" notification** on phones with Google Play services, and no
  need to exempt Kolpak from battery optimisation.
- Notifications come even when Kolpak is closed or Android has stopped it in the background.
  (Not after **Force stop** in Android's app settings: Android then holds all pushes until the
  app is opened once.)
- The text still comes from your homeserver, decrypted on the phone. For that the phone uses
  Kolpak's **notification device** (Settings → Notifications → "Notification device"): with it
  off, a Firebase push can only say "New message".
- Phones without Google Play services keep **UnifiedPush**, as now: the built-in distributor
  with its "Background connection" notification, or a distributor app such as ntfy.
- Nobody has to do anything: with the transport on **Auto** (the default) each phone with
  Google Play services moves to Firebase by itself the first time the Firebase build starts.
  The app registers the Firebase pusher, takes the UnifiedPush one off the homeserver and stops
  its own connection. Should Firebase fail on a phone (Google Play services that cannot reach
  Google, say), that phone stays on UnifiedPush and tries again at the next start; should a
  phone lose Google Play services later, it moves back to UnifiedPush. Settings →
  Notifications → Transport Mode still offers **UnifiedPush** and **Native** (Firebase) to
  pin one. Nothing changes for the desktop and web versions.

## Troubleshooting

| What you see | What it means |
| --- | --- |
| Sygnal stops at start: "Must configure `project_id` when using FCM api v1" | `project_id` missing in `sygnal.yaml`. |
| "`service_account_file` must be valid: …" | The key file is missing, unreadable or not the JSON from step 3 (check the volume line in `docker-compose.yml`). |
| "dictionary doesn't specify a version" | The `log:` section of `sygnal.yaml` was removed or broken. |
| "Got notification for unknown app ID com.klpq.kolpak" | `apps:` in `sygnal.yaml` and `nativePushAppID` in `config.json` differ. |
| "403 from server! Sender ID mismatch!" | The app was built with another project's `google-services.json`, or the service account may not send (wrong role). |
| "401 from server!" | Firebase refused the key: deleted or disabled. Generate a new one (step 3). |
| A pushkey in `"rejected"`, "Reg IDs … get 404 response; assuming unregistered" | The phone's token is no longer valid (app reinstalled, data cleared). Synapse drops that pusher; the app registers again when opened. |
| "Quota exceeded, will retry" | Firebase rate limit; Sygnal retries by itself. |
| Nothing in Sygnal's log when a message comes | The homeserver does not call it: no pusher (step 7), the proxy path (step 5) or Synapse's private-address rule (step 5). Synapse's own log has "Failed to push data to …". |
| Pushes arrive but say "New message" | The notification device is off or cannot reach the homeserver; for encrypted rooms, the room key may not be on the phone yet. |
| The phone keeps "Background connection" and "Delivery Route" names ntfy.sh | It is not using Firebase: a FOSS build (the workflow had no `GOOGLE_SERVICES_JSON`: its log says "FOSS build"), no `pushNotificationDetails` in that build's `config.json`, the transport pinned to UnifiedPush, or Firebase failed on this phone (it retries at the next start). Transport Mode → Native shows the reason. |
| Settings say "Native push (FCM) is unavailable: …" | The reason follows: a FOSS build, a build without `google-services.json`, or a phone without (working) Google Play services. On **Auto** such a phone uses UnifiedPush. |
| "Service account key creation is disabled" in the Firebase console | A Google Workspace organisation created after May 2024 blocks keys by default (policy `iam.managed.disableServiceAccountKeyCreation`). An organisation admin can allow it for this project, or use a personal Google account for the Firebase project. |

Sygnal's own notes: [troubleshooting](https://github.com/element-hq/sygnal/blob/main/docs/troubleshooting.md),
[for application developers](https://github.com/element-hq/sygnal/blob/main/docs/applications.md).

## For whoever builds the app

How the app side of this route works (search for `Kolpak` in the files named):

1. **Build.** `google-services.json` in `src-tauri/gen/android/app/` and `SABLE_FOSS` not `1`:
   the `gms` flavour of `crates/tauri-plugin-notifications` brings Firebase Messaging,
   `TauriFirebaseMessagingService` and the real `FcmBridge`; the workflow chooses as in step 2.
   The FOSS flavour's `FcmBridge` always says Firebase is unavailable.
2. **Can Firebase deliver here?** `FcmBridge.unavailableReason`: null when Firebase is
   configured (a default `FirebaseApp`, which exists when the build had the file) and Google
   Play services work on the phone (`GoogleApiAvailabilityLight`), otherwise why not. The
   webview asks through the plugin command `is_fcm_available` (`NotificationPlugin.isFcmAvailable`;
   Tauri hands it straight to the Android plugin, `build.rs` and `permissions/default.toml` of
   the plugin only grant it).
3. **Choice of transport.** `src/app/features/settings/notifications/androidPushTransport.ts`:
   on **Auto**, Firebase when `pushNotificationDetails.nativePushAppID` and a valid
   `pushNotifyUrl` are set and FCM can deliver, UnifiedPush otherwise. Nothing registers before
   the plugin has answered. `NotificationTransportRuntimeFeature.tsx` applies the choice at every
   start and remembers what it registered (`backgroundPushProvider`, per device); when the
   answer changes it moves the phone: to Firebase by registering Firebase first and then taking
   the UnifiedPush pushers off (`moveToNativePush`; if Firebase fails nothing has changed and
   UnifiedPush stays until the next start), back by taking the Firebase pusher off and deleting
   the token, then registering UnifiedPush (`moveToUnifiedPush`). The settings' own switch
   (`SystemNotification.tsx`, `activateAndroidAuto`) also tries Firebase first and falls back
   to UnifiedPush. The manual modes, and switching between modes
   (`switchBackgroundPushTransport`: old pusher off and native unregistration, then the new
   one), work as before.
4. **Registration.** `NotificationPlugin.proceedPushRegistration` with `provider: "fcm"`: when
   FCM can deliver, the Firebase token (`getFirebaseToken` → `FcmBridge.fetchToken`), answered
   as `{ deviceToken }` without `p256dh`/`auth`, so `enableNativePush` takes its `gcm` branch.
   With the token the plugin retires the transport before it (`retireForFcm`): the built-in
   distributor's service stops, and with it the "Background connection" notification (its topic
   is kept, so going back reuses the same endpoint; its replay state is not), an installed
   distributor drops our registration, and neither the boot receiver nor the reconnect alarm
   starts the socket again. Without a Firebase configuration it uses the embedded FCM
   distributor (Web Push, see the end of this guide) when the build has it, and otherwise
   rejects at once with "Native push (FCM) is unavailable: <reason>". When another transport
   takes over later, the plugin deletes the Firebase token.
5. **Pusher.** `enableNativePush` registers `kind: "http"`, `app_id: nativePushAppID`,
   `pushkey: <token>`, `data: { url: pushNotifyUrl, format: "event_id_only", default_payload:
   { user_id } }`, then takes off the pusher of a token Firebase has replaced. Sygnal merges
   `default_payload` into the FCM data at the top level (`sygnal/gcmpushkin.py`, `_build_data`;
   it must be an object, or Sygnal rejects the pushkey), so `user_id` arrives next to the ids and
   `MatrixPushPayload.parse` reads it (`showFromPush` decrypts only for `pushUserId`). A token
   that Firebase renews while the app runs (`onNewToken` → event `push-token` with
   `provider: "fcm"`) is registered again at once.
6. **The push.** `TauriFirebaseMessagingService.onMessageReceived` →
   `NotificationPlugin.handleFcmMessage`, on Firebase's worker thread; dropped unless FCM is the
   active transport. `MatrixPushPayload.fromFcmData` turns Sygnal's flat map of strings
   (`event_id`, `room_id`, `prio` "high" or "normal", `unread`, `missed_calls`, `user_id`, and for
   a full push `type`, `sender`, `room_name`... and the content as `content_*` strings) into the
   shape of a UnifiedPush push: the counts back under `counts` as numbers, "normal" back to
   Matrix's "low", the `content_*` strings left alone (no `content` object, so the event is
   fetched). From there as for UnifiedPush (`UnifiedPushReceiver`): while the app is on screen
   the webview takes it (the same `push-message` event, `transport: "fcm"`); otherwise
   `UnifiedPushNotifier.showFromPush` posts it, within the call, and offers it to the webview
   only after an "Encrypted message". A zero unread count clears the room's notification
   (Sygnal 0.17.0 leaves a zero count out; its later versions send `"0"`).
7. **Event-id-only pushes.** Without a `content` object (`PushEventFetcher.isIdOnly`)
   `UnifiedPushNotifier.showFromPush` fetches the event natively before the encrypted/plain
   decision: `PushEventFetcher.fetch(context, userId, roomId, eventId)` →
   `PushEventFetcher.fillIn(notification, fields)` (native side: `src-tauri/src/push_fetch.rs`).
   It needs the notification device signed in.
8. **Time.** `onMessageReceived` has a short window (Firebase's sample: handle it within
   10 seconds). The fetch gives up after 8 s; decrypting after it (copy, notification device,
   key backup) should fit the rest, or longer work goes to WorkManager.
9. **Not covered.** A token that Firebase renews while the app is closed reaches the homeserver
   only at the next start (nothing native registers pushers); FCM refuses the old token
   meanwhile, and Synapse drops that pusher. Firebase renews tokens rarely (a reinstall, cleared
   app data, a restore to another phone), and those all end with the app being opened.

An alternative that needs no Firebase project at all exists: keep the embedded FCM distributor
(Web Push through FCM; a gms build without `google-services.json`, with the transport on
**Native**) and give Sygnal a `webpush` app (`vapid_private_key`, `vapid_contact_email`) with
`webPushAppID` and `vapidPublicKey` in `config.json`. Its pushes are encrypted end to end to
the phone. This guide covers the `gcm` route only.
