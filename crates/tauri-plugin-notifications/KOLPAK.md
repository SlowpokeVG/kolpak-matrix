# Kolpak's copy of tauri-plugin-notifications

Taken from SableClient's fork, `https://github.com/SableClient/tauri-plugin-notifications`,
commit `92c96b300517c49024a48aaff863338e3bd63616` (the revision Sable 1.22.11 pins), MIT
licence (`LICENSE`). `src-tauri/Cargo.toml` points the git dependency here with a
`[patch]` entry, so the rest of the app is unchanged.

Kolpak's changes, all in `android/`:

- **Decrypt first, post once.** Upstream posted a native "Encrypted message" notification
  for every push (sound, pop-up), tried a native decryptor this app did not have, and handed
  the push to the webview, which updated the notification silently; so the pop-up always
  showed the placeholder. Now the app exports the `nativeDecryptPush` JNI symbol
  (`src-tauri/src/push_keys.rs`), backed by a copy of the webview's room keys that the
  webview keeps fresh (`src/kolpak/notifications/pushKeyMirror.ts`).
  `UnifiedPushNotifier.showFromPush` decrypts before posting and posts once, with the text;
  it returns `Shown.PLACEHOLDER` when the key is not in the copy, and the caller then offers
  the push to the webview (`offerToWebview`), which updates the notification in place.
- **Routing.** While the app is on screen (`NotificationPlugin.isAppOnScreen`: the activity
  is at least STARTED, picture in picture included) `EmbeddedPushService` and
  `UnifiedPushReceiver` give the push to the webview, which runs at full speed then and
  knows which room is open. In the background the native path posts (the webview barely
  runs there, which made notifications late). Activation pushes (`ack_token`) always go to
  the webview, which finishes the registration with them.
- **Stacking.** A room's notification keeps its last six messages (MessagingStyle), like
  other messengers, instead of showing only the newest; a redelivered event is not added
  twice and does not alert again. Images, files and voice messages say what they are.
- **The foreground-service notification** ("Background connection") uses the app's own
  notification icon and says what it is for.

- **Room names** for pushes without `room_name`: `KolpakRoomNames` reads the app's
  `kolpak-push-keys/room-names.json`.
- **Retries and the journal** (2026-12-02). `nativeDecryptPush(storeDir, userId, deviceId,
  roomId, eventJson, attempt)` returns a JSON reply (`{clear, via}` or `{error, kind}`;
  `PushPayloadDecryptor.parseReply`), and `nativePushNote(storeDir, userId, deviceId, eventId,
  text, closing)` adds a note to the app's push journal (`src-tauri/src/push_journal.rs`).
  `UnifiedPushNotifier` retries a placeholder 15 s, 1, 3, 8 and 18 min after the push, and as
  soon as the network is back when a try failed offline (`kind: "network"`); every try and
  why the tries stopped go into the journal, shown in Settings → Notifications.
- **Pushes with only an event id** (Firebase through Sygnal, pusher format
  `event_id_only`): `PushEventFetcher` (JNI `nativeFetchPushEvent`,
  `src-tauri/src/push_fetch.rs`) fetches the event with the notification device's token and
  `showFromPush` fills the push in before decrypting; retries fetch again if that failed.
- **Firebase (FCM) through Sygnal** (2026-12-02, AI/FCM-SETUP.md). In a gms build with
  google-services.json, provider `"fcm"` answers with the Firebase token (no Web Push keys)
  and retires the built-in distributor (`retireForFcm`: its service and notification stop,
  its topic is kept for a way back). `handleFcmMessage` turns Sygnal's flat data into the
  UnifiedPush shape (`MatrixPushPayload.fromFcmData`) and routes it like a UnifiedPush push.
  `is_fcm_available` (Kotlin only, granted in `build.rs` and `permissions/default.toml`) tells
  the webview whether Firebase works on the phone, which drives the "Auto" choice
  (src/app/features/settings/notifications/androidPushTransport.ts).

Search for `Kolpak` in `android/` for the exact places. The unit tests in `android/src/test`
were updated to match and pass (`./gradlew :tauri-plugin-notifications:testFossDebugUnitTest`
from `src-tauri/gen/android`; in a cloud session Robolectric needs
`-Drobolectric.dependency.repo.url=https://maven-central.storage-download.googleapis.com/maven2`
in `JAVA_TOOL_OPTIONS`, because Maven Central answers its proxy with 429).
