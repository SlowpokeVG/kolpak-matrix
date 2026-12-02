package app.tauri.notification

import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.pm.ResolveInfo
import io.mockk.every
import io.mockk.mockkObject
import io.mockk.unmockkObject
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PushEventFetcherTest {

    private lateinit var context: Context
    private lateinit var notificationManager: NotificationManager

    @Before
    fun setup() {
        context = RuntimeEnvironment.getApplication()
        notificationManager = context.getSystemService(NotificationManager::class.java)
        // The notifier's tap intent needs a launcher activity to resolve.
        val launchIntent = Intent(Intent.ACTION_MAIN)
            .addCategory(Intent.CATEGORY_LAUNCHER)
            .setPackage(context.packageName)
        shadowOf(context.packageManager).addResolveInfoForIntent(
            launchIntent,
            ResolveInfo().apply {
                activityInfo = ActivityInfo().apply {
                    packageName = context.packageName
                    name = "TestLauncherActivity"
                }
            }
        )
    }

    /** What Sygnal hands FCM for an `event_id_only` pusher: ids, priority, counts, user id. */
    private fun idOnlyPush(): JSONObject = JSONObject()
        .put("event_id", "\$event")
        .put("room_id", "!room:example.org")
        .put("prio", "high")
        .put("unread", "2")
        .put("user_id", "@bob:example.org")

    /** What push_fetch.rs answers for that event. */
    private fun fetchedFields(): JSONObject = JSONObject()
        .put("event_id", "\$event")
        .put("room_id", "!room:example.org")
        .put("type", "m.room.message")
        .put("sender", "@alice:example.org")
        .put("sender_display_name", "Alice")
        .put("room_name", "Tea party")
        .put("content", JSONObject().put("msgtype", "m.text").put("body", "fetched by id"))
        .put("origin_server_ts", 1_700_000_000_000L)

    @Test
    fun knowsAPushThatOnlyNamesItsEvent() {
        assertTrue(PushEventFetcher.isIdOnly(idOnlyPush()))
        // Sygnal's FCM v1 flattens a full push's content into content_* strings: no content
        // object, so the event is fetched too.
        assertTrue(PushEventFetcher.isIdOnly(idOnlyPush().put("type", "m.room.message").put("content_body", "x")))
        assertFalse(PushEventFetcher.isIdOnly(idOnlyPush().put("content", JSONObject().put("body", "x"))))
        // A badge-only push names no event.
        assertFalse(PushEventFetcher.isIdOnly(JSONObject().put("unread", "0").put("prio", "high")))
        assertFalse(PushEventFetcher.isIdOnly(JSONObject().put("event_id", "\$e")))
    }

    @Test
    fun readsTheNativeAnswer() {
        val event = PushEventFetcher.parseAnswer(JSONObject().put("event", fetchedFields()).toString())
        assertTrue(event is PushEventFetcher.Fetched.Event)
        assertEquals("Alice", (event as PushEventFetcher.Fetched.Event).fields.getString("sender_display_name"))

        val failed = PushEventFetcher.parseAnswer(JSONObject().put("error", "M_NOT_FOUND: Event not found.").toString())
        assertEquals(PushEventFetcher.Fetched.Failed("M_NOT_FOUND: Event not found."), failed)
        assertTrue(PushEventFetcher.parseAnswer(null) is PushEventFetcher.Fetched.Failed)
        assertTrue(PushEventFetcher.parseAnswer("not json") is PushEventFetcher.Fetched.Failed)
        assertTrue(PushEventFetcher.parseAnswer("{}") is PushEventFetcher.Fetched.Failed)
    }

    @Test
    fun fillsInOnlyWhatThePushLacks() {
        val push = idOnlyPush().put("room_name", "Own name")
        val fields = fetchedFields().put("membership", JSONObject.NULL)
        PushEventFetcher.fillIn(push, fields)
        assertEquals("m.room.message", push.getString("type"))
        assertEquals("fetched by id", push.getJSONObject("content").getString("body"))
        assertEquals("@alice:example.org", push.getString("sender"))
        assertEquals("Alice", push.getString("sender_display_name"))
        // The push's own fields stay.
        assertEquals("Own name", push.getString("room_name"))
        assertEquals("@bob:example.org", push.getString("user_id"))
        assertEquals("2", push.getString("unread"))
        assertFalse(push.has("membership"))
    }

    @Test
    fun fetchFailsQuietlyWithoutTheNativeLibrary() {
        // No libapp_lib.so under Robolectric.
        assertNull(PushEventFetcher.fetch(context, "@bob:example.org", "!room:example.org", "\$event"))
        val failed = PushEventFetcher.fetchResult(context, "", "!room:example.org", "\$event")
        assertTrue(failed is PushEventFetcher.Fetched.Failed)
    }

    @Test
    fun fetchHandsTheAppDataDirToTheNativeSide() {
        mockkObject(PushEventFetcher)
        try {
            var storeDir: String? = null
            every { PushEventFetcher.nativeAnswer(any(), any(), any(), any()) } answers {
                storeDir = firstArg()
                JSONObject().put("event", fetchedFields()).toString()
            }
            val fields = PushEventFetcher.fetch(context, "@bob:example.org", "!room:example.org", "\$event")
            assertEquals("fetched by id", fields!!.getJSONObject("content").getString("body"))
            assertEquals(context.dataDir.absolutePath, storeDir)
        } finally {
            unmockkObject(PushEventFetcher)
        }
    }

    /** An id-only push filled in from the fetched event shows exactly like the full push. */
    @Test
    fun aFilledInPushShowsLikeAFullOne() {
        // The same message as a homeserver sends it in a full push.
        val fullPush = JSONObject()
            .put("event_id", "\$event")
            .put("room_id", "!room:example.org")
            .put("type", "m.room.message")
            .put("sender", "@alice:example.org")
            .put("sender_display_name", "Alice")
            .put("room_name", "Tea party")
            .put("content", JSONObject().put("msgtype", "m.text").put("body", "fetched by id"))
            .put("counts", JSONObject().put("unread", 2))
            .put("prio", "high")
        UnifiedPushNotifier.showFromPush(
            context,
            JSONObject().put("notification", fullPush).put("user_id", "@bob:example.org").toString(),
        )
        val id = UnifiedPushNotifier.roomNotificationId("@bob:example.org", "!room:example.org")
        val fromFull = shadowOf(notificationManager).getNotification(null, id)
        assertNotNull(fromFull)
        val fullTitle = fromFull!!.extras.getCharSequence(Notification.EXTRA_TITLE)
        val fullText = fromFull.extras.getCharSequence(Notification.EXTRA_TEXT)
        notificationManager.cancelAll()

        val idOnly = idOnlyPush()
        assertTrue(PushEventFetcher.isIdOnly(idOnly))
        PushEventFetcher.fillIn(idOnly, fetchedFields())
        UnifiedPushNotifier.showFromPush(context, idOnly.toString())
        val fromIdOnly = shadowOf(notificationManager).getNotification(null, id)
        assertNotNull(fromIdOnly)
        val title = fromIdOnly!!.extras.getCharSequence(Notification.EXTRA_TITLE).toString()
        val text = fromIdOnly.extras.getCharSequence(Notification.EXTRA_TEXT).toString()
        assertEquals(fullTitle.toString(), title)
        assertEquals(fullText.toString(), text)
        assertTrue(title, title.contains("Tea party"))
        assertTrue(text, text.contains("fetched by id"))
    }

    /** The notifier fetches an id-only push itself before showing it. */
    @Test
    fun showFromPushFetchesAnIdOnlyPush() {
        UnifiedPushStateStore(context).pushUserId = "@bob:example.org"
        mockkObject(PushEventFetcher)
        try {
            every { PushEventFetcher.nativeAnswer(any(), any(), any(), any()) } returns
                JSONObject().put("event", fetchedFields()).toString()
            val shown = UnifiedPushNotifier.showFromPush(context, idOnlyPush().toString())
            assertEquals(UnifiedPushNotifier.Shown.FINAL, shown)
            val id = UnifiedPushNotifier.roomNotificationId("@bob:example.org", "!room:example.org")
            val posted = shadowOf(notificationManager).getNotification(null, id)
            assertNotNull(posted)
            val text = posted!!.extras.getCharSequence(Notification.EXTRA_TEXT).toString()
            assertTrue(text, text.contains("fetched by id"))
        } finally {
            unmockkObject(PushEventFetcher)
            UnifiedPushNotifier.clearRetries()
        }
    }

    /** When the fetch fails the push still shows, as "New message", and is retried. */
    @Test
    fun anIdOnlyPushWhoseFetchFailsStillShows() {
        UnifiedPushStateStore(context).pushUserId = "@bob:example.org"
        mockkObject(PushEventFetcher)
        try {
            every { PushEventFetcher.nativeAnswer(any(), any(), any(), any()) } returns
                JSONObject().put("error", "no answer from matrix.example.org").toString()
            val shown = UnifiedPushNotifier.showFromPush(context, idOnlyPush().toString())
            // The webview gets a go, and the retries fetch again.
            assertEquals(UnifiedPushNotifier.Shown.PLACEHOLDER, shown)
            val id = UnifiedPushNotifier.roomNotificationId("@bob:example.org", "!room:example.org")
            val posted = shadowOf(notificationManager).getNotification(null, id)
            assertNotNull(posted)
            val text = posted!!.extras.getCharSequence(Notification.EXTRA_TEXT).toString()
            assertTrue(text, text.contains("New message"))
        } finally {
            unmockkObject(PushEventFetcher)
            UnifiedPushNotifier.clearRetries()
        }
    }
}
