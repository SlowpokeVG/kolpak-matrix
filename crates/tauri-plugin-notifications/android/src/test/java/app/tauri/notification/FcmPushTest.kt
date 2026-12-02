package app.tauri.notification

import android.app.Activity
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.pm.ResolveInfo
import android.os.Looper
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import io.mockk.Runs
import io.mockk.every
import io.mockk.just
import io.mockk.mockk
import io.mockk.mockkObject
import io.mockk.slot
import io.mockk.spyk
import io.mockk.unmockkObject
import io.mockk.verify
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/**
 * Kolpak: push through Firebase and a Sygnal `gcm` app (AI/FCM-SETUP.md): the registration
 * answers with the Firebase token, and Sygnal's flat data messages are read like UnifiedPush
 * pushes.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class FcmPushTest {
    private lateinit var context: Context
    private lateinit var activity: Activity
    private lateinit var state: UnifiedPushStateStore
    private lateinit var plugin: NotificationPlugin
    private lateinit var notificationManager: NotificationManager
    private val realScheduler = UnifiedPushNotifier.retryScheduler

    @Before
    fun setup() {
        assumeTrue(BuildConfig.ENABLE_PUSH_NOTIFICATIONS)
        context = RuntimeEnvironment.getApplication()
        notificationManager = context.getSystemService(NotificationManager::class.java)
        UnifiedPushNotifier.retryScheduler = UnifiedPushNotifier.RetryScheduler { _, _ -> {} }
        shadowOf(context.packageManager).addResolveInfoForIntent(
            Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER).setPackage(context.packageName),
            ResolveInfo().apply {
                activityInfo = ActivityInfo().apply {
                    packageName = context.packageName
                    name = "TestLauncherActivity"
                }
            },
        )
        mockkObject(CachedKeyManager.Companion)
        every { CachedKeyManager.getInstance(any()) } returns mockk(relaxed = true) {
            every { getPublicKeySet(any()) } returns null
        }
        mockkObject(FcmBridge)
        activity = Robolectric.buildActivity(Activity::class.java).setup().get()
        state = UnifiedPushStateStore(activity)
        plugin = spyk(NotificationPlugin(activity))
        every { plugin.trigger(any(), any<JSObject>()) } just Runs
        val manager = mockk<TauriNotificationManager>()
        every { manager.areNotificationsEnabled() } returns true
        NotificationPlugin::class.java.getDeclaredField("manager").apply {
            isAccessible = true
            set(plugin, manager)
        }
    }

    @After
    fun teardown() {
        if (::plugin.isInitialized) plugin.onDestroy()
        NotificationPlugin.instance = null
        UnifiedPushNotifier.clearRetries()
        UnifiedPushNotifier.retryScheduler = realScheduler
        unmockkObject(FcmBridge)
        unmockkObject(CachedKeyManager.Companion)
    }

    /** What Sygnal (0.17, FCM HTTP v1) hands Firebase for an `event_id_only` pusher. */
    private fun sygnalData(
        roomId: String = "!room:example.org",
        eventId: String = "\$event",
        unread: String? = "2",
    ): Map<String, String> = buildMap {
        // The pusher's default_payload, merged in first.
        put("user_id", "@alice:example.org")
        put("event_id", eventId)
        put("room_id", roomId)
        put("prio", "high")
        if (unread != null) put("unread", unread)
    }

    private fun fcmAvailable(token: String = "fcm-token:APA91b") {
        every { FcmBridge.isConfigured(any()) } returns true
        every { FcmBridge.unavailableReason(any()) } returns null
        every { FcmBridge.fetchToken(any()) } answers {
            firstArg<(FcmTokenResult) -> Unit>().invoke(FcmTokenResult.Success(token))
        }
        every { FcmBridge.deleteToken(any()) } answers {
            firstArg<(FcmDeleteResult) -> Unit>().invoke(FcmDeleteResult.Deleted)
        }
    }

    private fun fcmUnavailable(reason: String = "this is a FOSS build, without Firebase") {
        every { FcmBridge.isConfigured(any()) } returns false
        every { FcmBridge.unavailableReason(any()) } returns reason
    }

    private fun registration(provider: String, gateway: String? = null): Invoke {
        val invoke = mockk<Invoke>(relaxed = true)
        every { invoke.parseArgs(RegisterPushArgs::class.java) } returns RegisterPushArgs().apply {
            this.provider = provider
            embeddedGatewayUrl = gateway
            userId = "@alice:example.org"
            deviceId = "DEVICE"
        }
        return invoke
    }

    private fun canonicalId(roomId: String) = UnifiedPushNotifier.roomNotificationId("@alice:example.org", roomId)

    private fun listenInTheWebview() {
        val listener = mockk<Invoke>(relaxed = true)
        every { listener.parseArgs(SetPushMessageListenerActiveArgs::class.java) } returns
            SetPushMessageListenerActiveArgs().apply { active = true }
        plugin.setPushMessageListenerActive(listener)
        NotificationPlugin.instance = plugin
        every { plugin.canDeliverPushToWebview() } returns true
    }

    // --- Sygnal's data map read as a UnifiedPush push ---

    @Test
    fun readsSygnalsFlatDataLikeAUnifiedPushPush() {
        val push = MatrixPushPayload.parse(JSONObject(sygnalData()).toString())!!

        assertEquals("!room:example.org", push.getString("room_id"))
        assertEquals("\$event", push.getString("event_id"))
        assertEquals("@alice:example.org", push.getString("user_id"))
        assertEquals(2, push.getJSONObject("counts").get("unread"))
        assertFalse(push.has("unread"))
        assertEquals("high", push.getString("prio"))
        // Nothing to show yet: the event is fetched by id.
        assertTrue(PushEventFetcher.isIdOnly(push))
    }

    @Test
    fun aZeroUnreadCountAndMissedCallsBecomeNumbers() {
        val data = sygnalData(unread = "0") + ("missed_calls" to "1") + ("prio" to "normal")
        val push = MatrixPushPayload.parse(JSONObject(data).toString())!!

        assertEquals(0, push.getJSONObject("counts").getInt("unread"))
        assertEquals(1, push.getJSONObject("counts").getInt("missed_calls"))
        assertFalse(push.has("missed_calls"))
        // Sygnal sends Matrix's "low" as FCM's "normal".
        assertEquals("low", push.getString("prio"))
    }

    @Test
    fun aFullPushKeepsItsFlattenedContentForTheFetcher() {
        val data = sygnalData() + mapOf(
            "type" to "m.room.encrypted",
            "sender" to "@bob:example.org",
            "content_algorithm" to "m.megolm.v1.aes-sha2",
            "content_ciphertext" to "AwgAEo...",
        )
        val push = MatrixPushPayload.parse(JSONObject(data).toString())!!

        assertEquals("m.room.encrypted", push.getString("type"))
        assertEquals("AwgAEo...", push.getString("content_ciphertext"))
        assertNull(push.optJSONObject("content"))
        assertTrue(PushEventFetcher.isIdOnly(push))
    }

    @Test
    fun unifiedPushPayloadsAreLeftAsTheyWere() {
        val raw = """{"notification":{"room_id":"!r:example.org","event_id":"${'$'}e","prio":"high",""" +
            """"counts":{"unread":3},"devices":[{"data":{"default_payload":{"user_id":"@alice:example.org"}}}]}}"""
        val push = MatrixPushPayload.parse(raw)!!

        assertEquals(3, push.getJSONObject("counts").getInt("unread"))
        assertEquals("@alice:example.org", push.getString("user_id"))
        assertEquals("high", push.getString("prio"))
    }

    @Test
    fun anUnreadableCountIsLeftAlone() {
        val push = MatrixPushPayload.parse(JSONObject(sygnalData(unread = "many")).toString())!!

        assertNull(push.optJSONObject("counts"))
        assertEquals("many", push.getString("unread"))
    }

    @Test
    fun theNormalisedFormReadsTheSameAgain() {
        val once = JSONObject(MatrixPushPayload.fromFcmData(sygnalData(unread = "0"))!!)
        val twice = MatrixPushPayload.parse(once.toString())!!

        assertEquals(once.keys().asSequence().toSet(), twice.keys().asSequence().toSet())
        assertEquals(0, twice.getJSONObject("counts").getInt("unread"))
        assertEquals("@alice:example.org", twice.getString("user_id"))
        assertEquals("high", twice.getString("prio"))
    }

    // --- Registration ---

    @Test
    fun registersWithTheFirebaseTokenAndNoWebPushKeys() {
        fcmAvailable()
        val invoke = registration("fcm")

        plugin.registerForPushNotifications(invoke)

        val result = slot<JSObject>()
        verify(exactly = 1) { invoke.resolve(capture(result)) }
        assertEquals("fcm-token:APA91b", result.captured.getString("deviceToken"))
        assertFalse(result.captured.has("p256dh"))
        assertFalse(result.captured.has("auth"))
        assertEquals("fcm", state.activeProvider)
        assertEquals("@alice:example.org", state.pushUserId)
        assertEquals("DEVICE", state.pushDeviceId)
    }

    @Test
    fun firebaseStopsTheBuiltInDistributorAndKeepsItsTopic() {
        fcmAvailable()
        val embedded = registration("embedded", gateway = "https://ntfy.sh")
        plugin.registerForPushNotifications(embedded)
        plugin.onEmbeddedPushReady(state.endpoint!!)
        val topic = state.embeddedTopic!!
        assertEquals("embedded", state.activeProvider)
        val app = shadowOf(RuntimeEnvironment.getApplication())
        while (app.nextStoppedService != null) Unit

        plugin.registerForPushNotifications(registration("fcm"))

        assertEquals("fcm", state.activeProvider)
        assertEquals(EmbeddedPushService::class.java.name, app.nextStoppedService?.component?.className)
        assertNull(state.endpoint)
        assertNull(state.distributor)
        assertEquals(topic, state.embeddedTopic)
        // The socket does not come back on its own: not after a reboot, not from its alarm.
        while (app.nextStartedService != null) Unit
        EmbeddedPushBootReceiver().onReceive(context, Intent(Intent.ACTION_BOOT_COMPLETED))
        EmbeddedPushAlarm.onAlarm(context)
        assertNull(app.nextStartedService)
    }

    @Test
    fun goingBackToTheBuiltInDistributorReusesItsEndpointAndDropsTheToken() {
        fcmAvailable()
        plugin.registerForPushNotifications(registration("embedded", gateway = "https://ntfy.sh"))
        val endpoint = state.endpoint!!
        plugin.onEmbeddedPushReady(endpoint)
        plugin.registerForPushNotifications(registration("fcm"))

        val back = registration("embedded", gateway = "https://ntfy.sh")
        plugin.registerForPushNotifications(back)
        plugin.onEmbeddedPushReady(state.endpoint!!)

        assertEquals("embedded", state.activeProvider)
        assertEquals(endpoint, state.endpoint)
        verify(exactly = 1) { back.resolve(any<JSObject>()) }
        verify(exactly = 1) { FcmBridge.deleteToken(any()) }
    }

    @Test
    fun anyOtherTransportTakingOverStopsTheBuiltInSocket() {
        plugin.registerForPushNotifications(registration("embedded", gateway = "https://ntfy.sh"))
        plugin.onEmbeddedPushReady(state.endpoint!!)
        val app = shadowOf(RuntimeEnvironment.getApplication())
        while (app.nextStoppedService != null) Unit
        val ntfy = android.content.ComponentName("io.heckel.ntfy", "PushReceiver")
        shadowOf(context.packageManager).apply {
            addReceiverIfNotPresent(ntfy).exported = true
            addIntentFilterForReceiver(ntfy, android.content.IntentFilter("org.unifiedpush.android.distributor.REGISTER"))
        }
        org.unifiedpush.android.connector.UnifiedPush.saveDistributor(context, "io.heckel.ntfy")

        val external = registration("unifiedpush")
        plugin.registerForPushNotifications(external)
        plugin.onUnifiedPushNewEndpoint("https://ntfy.sh/upexternal?up=1", "key", "auth", UnifiedPushStateStore.INSTANCE)

        verify(exactly = 1) { external.resolve(any<JSObject>()) }
        assertEquals("unifiedpush", state.activeProvider)
        assertEquals(EmbeddedPushService::class.java.name, app.nextStoppedService?.component?.className)
    }

    @Test
    fun rejectsAtOnceWhenFirebaseCannotDeliverHere() {
        fcmUnavailable()
        state.activeProvider = "embedded"
        val invoke = registration("fcm")

        plugin.registerForPushNotifications(invoke)

        verify(exactly = 1) {
            invoke.reject("${NotificationPlugin.FCM_UNAVAILABLE}: this is a FOSS build, without Firebase")
        }
        verify(exactly = 0) { FcmBridge.fetchToken(any()) }
        assertEquals("embedded", state.activeProvider)
        // The next registration is not blocked by this one.
        val next = registration("fcm")
        plugin.registerForPushNotifications(next)
        verify(exactly = 0) { next.reject("Push registration already in progress") }
    }

    @Test
    fun reportsWhetherFirebaseCanDeliverHere() {
        fcmUnavailable("Google Play services are not installed on this phone")
        val unavailable = mockk<Invoke>(relaxed = true)
        plugin.isFcmAvailable(unavailable)
        verify {
            unavailable.resolve(match<JSObject> {
                !it.getBoolean("available") &&
                    it.getString("reason") == "Google Play services are not installed on this phone"
            })
        }

        fcmAvailable()
        val available = mockk<Invoke>(relaxed = true)
        plugin.isFcmAvailable(available)
        verify { available.resolve(match<JSObject> { it.getBoolean("available") && !it.has("reason") }) }
    }

    @Test
    fun aRenewedTokenGoesToTheWebview() {
        state.activeProvider = "fcm"

        plugin.handleNewToken("renewed-token")
        shadowOf(Looper.getMainLooper()).idle()

        verify {
            plugin.trigger("push-token", match<JSObject> {
                it.getString("token") == "renewed-token" && it.getString("provider") == "fcm"
            })
        }
    }

    // --- Pushes ---

    @Test
    fun postsAnFcmPushNativelyWhileTheAppIsAway() {
        state.activeProvider = "fcm"

        NotificationPlugin.handleFcmMessage(context, sygnalData(roomId = "!away:example.org"))

        assertNotNull(shadowOf(notificationManager).getNotification(null, canonicalId("!away:example.org")))
    }

    @Test
    fun dropsPushesForATokenThisDeviceNoLongerUses() {
        state.activeProvider = "embedded"

        NotificationPlugin.handleFcmMessage(context, sygnalData(roomId = "!old:example.org"))

        assertTrue(shadowOf(notificationManager).allNotifications.isEmpty())
    }

    @Test
    fun aRoomReadElsewhereClearsItsNotification() {
        state.activeProvider = "fcm"
        val full = JSONObject()
            .put("user_id", "@alice:example.org")
            .put("notification", JSONObject()
                .put("room_id", "!read:example.org").put("event_id", "\$seen")
                .put("type", "m.room.message").put("content", JSONObject().put("body", "hi")))
        UnifiedPushNotifier.showFromPush(context, full.toString())
        assertNotNull(shadowOf(notificationManager).getNotification(null, canonicalId("!read:example.org")))

        NotificationPlugin.handleFcmMessage(context, sygnalData(roomId = "!read:example.org", unread = "0"))

        assertTrue(shadowOf(notificationManager).allNotifications.isEmpty())
    }

    @Test
    fun theWebviewTakesTheSameFormWhileTheAppIsOnScreen() {
        state.activeProvider = "fcm"
        listenInTheWebview()
        every { plugin.isAppOnScreen() } returns true

        NotificationPlugin.handleFcmMessage(context, sygnalData(roomId = "!open:example.org", unread = "0"))

        val event = slot<JSObject>()
        verify(exactly = 1) { plugin.trigger("push-message", capture(event)) }
        assertEquals("fcm", event.captured.getString("transport"))
        val message = JSONObject(event.captured.getString("message"))
        assertEquals("!open:example.org", message.getString("room_id"))
        assertEquals("@alice:example.org", message.getString("user_id"))
        assertEquals(0, message.getJSONObject("counts").getInt("unread"))
        assertTrue(shadowOf(notificationManager).allNotifications.isEmpty())
    }

    @Test
    fun firebasesWorkerThreadAsksTheMainThreadAboutTheWebview() {
        state.activeProvider = "fcm"
        listenInTheWebview()
        every { plugin.isAppOnScreen() } returns true

        val worker = Thread { NotificationPlugin.handleFcmMessage(context, sygnalData()) }
        worker.start()
        val deadline = System.currentTimeMillis() + 5_000
        while (worker.isAlive && System.currentTimeMillis() < deadline) {
            shadowOf(Looper.getMainLooper()).idle()
            worker.join(10)
        }

        assertFalse(worker.isAlive)
        verify(exactly = 1) { plugin.trigger("push-message", any<JSObject>()) }
        assertTrue(shadowOf(notificationManager).allNotifications.isEmpty())
    }
}
