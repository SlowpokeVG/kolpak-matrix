package app.tauri.notification

import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.pm.ResolveInfo
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.NetworkInfo
import io.mockk.every
import io.mockk.mockkObject
import io.mockk.unmockkObject
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowNetwork
import org.robolectric.shadows.ShadowNetworkCapabilities
import org.robolectric.shadows.ShadowNetworkInfo

/** Kolpak: the native retries after "Encrypted message", and what they tell the push journal. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PushRetryTest {

    /** Runs the retries when the test says so instead of minutes later. */
    private class FakeScheduler : UnifiedPushNotifier.RetryScheduler {
        class Task(val delayMs: Long, val task: Runnable) {
            var cancelled = false
            var ran = false
        }

        val tasks = mutableListOf<Task>()

        override fun schedule(delayMs: Long, task: Runnable): () -> Unit {
            val entry = Task(delayMs, task)
            tasks += entry
            return { entry.cancelled = true }
        }

        fun pending() = tasks.filter { !it.cancelled && !it.ran }

        /** Runs the oldest pending task; returns its delay. */
        fun runNext(): Long = run(pending().first())

        /** Runs the pending task with this delay. */
        fun runAfter(delayMs: Long): Long = run(pending().first { it.delayMs == delayMs })

        private fun run(task: Task): Long {
            task.ran = true
            task.task.run()
            return task.delayMs
        }
    }

    private lateinit var context: Context
    private lateinit var notificationManager: NotificationManager
    private lateinit var connectivity: ConnectivityManager
    private val scheduler = FakeScheduler()
    private val realScheduler = UnifiedPushNotifier.retryScheduler

    /** What the app's decryptor answers next, and the attempts and journal notes it got. */
    private var answer: PushDecryptResult = PushDecryptResult.Failure(PushOutcome.DECRYPT_FAILED)
    private val attempts = mutableListOf<Int>()
    private val notes = mutableListOf<Pair<String, Boolean>>()

    private val noKey = PushDecryptResult.Failure(PushOutcome.DECRYPT_FAILED, error = "no key")
    private val noAnswer = PushDecryptResult.Failure(
        PushOutcome.DECRYPT_FAILED_NETWORK,
        network = true,
        error = "sync: error sending request",
    )

    private fun decrypted(body: String) = PushDecryptResult.Success(
        """{"type":"m.room.message","content":{"msgtype":"m.text","body":"$body"}}""",
        "device",
    )

    @Before
    fun setup() {
        context = RuntimeEnvironment.getApplication()
        notificationManager = context.getSystemService(NotificationManager::class.java)
        connectivity = context.getSystemService(ConnectivityManager::class.java)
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
        UnifiedPushStateStore(context).apply {
            pushUserId = "@alice:example.org"
            pushDeviceId = "DEVICE"
            showEncryptedContent = true
        }
        PushDiagnostics.drain(context)
        UnifiedPushNotifier.retryScheduler = scheduler
        mockkObject(PushPayloadDecryptor)
        every { PushPayloadDecryptor.decrypt(any(), any(), any(), any(), any(), any()) } answers {
            attempts += arg<Int>(5)
            answer
        }
        every { PushPayloadDecryptor.note(any(), any(), any(), any(), any(), any()) } answers {
            notes += arg<String>(4) to arg<Boolean>(5)
        }
    }

    @After
    fun tearDown() {
        UnifiedPushNotifier.clearRetries()
        UnifiedPushNotifier.retryScheduler = realScheduler
        unmockkObject(PushPayloadDecryptor)
    }

    private fun encryptedPush(roomId: String, eventId: String): String {
        val notification = JSONObject()
            .put("room_id", roomId)
            .put("event_id", eventId)
            .put("room_name", "Room 1")
            .put("sender_display_name", "Alice")
            .put("sender", "@alice:example.org")
            .put("type", "m.room.encrypted")
            .put("content", JSONObject().put("algorithm", "m.megolm.v1.aes-sha2").put("ciphertext", "AAAA"))
        return JSONObject()
            .put("notification", notification)
            .put("user_id", "@alice:example.org")
            .toString()
    }

    private fun postedText(roomId: String): String? =
        shadowOf(notificationManager)
            .getNotification(null, UnifiedPushNotifier.roomNotificationId("@alice:example.org", roomId))
            ?.extras?.getString(Notification.EXTRA_TEXT)

    private fun goOffline() {
        shadowOf(connectivity).setActiveNetworkInfo(null)
    }

    private fun goOnline() {
        shadowOf(connectivity).setActiveNetworkInfo(
            ShadowNetworkInfo.newInstance(
                NetworkInfo.DetailedState.CONNECTED,
                ConnectivityManager.TYPE_WIFI,
                0,
                true,
                NetworkInfo.State.CONNECTED,
            )
        )
        val capabilities = ShadowNetworkCapabilities.newInstance()
        shadowOf(capabilities).addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
        shadowOf(connectivity).setNetworkCapabilities(connectivity.activeNetwork, capabilities)
    }

    @Test
    fun retriesFollowTheScheduleAndStopAtTheCap() {
        answer = noKey
        val raw = encryptedPush("!slow:example.org", "\$slow")
        assertEquals(UnifiedPushNotifier.Shown.PLACEHOLDER, UnifiedPushNotifier.showFromPush(context, raw))

        val delays = mutableListOf<Long>()
        while (scheduler.pending().isNotEmpty()) delays += scheduler.runNext()

        assertEquals(listOf(15_000L, 45_000L, 120_000L, 300_000L, 600_000L), delays)
        // The push and five retries, each numbered for the journal.
        assertEquals(listOf(0, 1, 2, 3, 4, 5), attempts)
        assertEquals(listOf("gave up after 5 retries" to true), notes)
        val counts = PushDiagnostics.drain(context).counts
        assertEquals(1, counts["DECRYPT_FAILED"])
        assertEquals(5, counts["RETRY_FAILED"])
        assertEquals(1, counts["RETRY_GAVE_UP"])
        assertTrue(postedText("!slow:example.org")!!.contains("Encrypted message"))
    }

    @Test
    fun aRetryThatDecryptsPutsTheTextInAndStops() {
        answer = noKey
        UnifiedPushNotifier.showFromPush(context, encryptedPush("!late:example.org", "\$late"))
        scheduler.runNext()
        answer = decrypted("late text")
        assertEquals(45_000L, scheduler.runNext())

        assertTrue(postedText("!late:example.org")!!.contains("late text"))
        assertEquals(listOf(0, 1, 2), attempts)
        assertTrue(scheduler.pending().isEmpty())
        assertTrue(notes.isEmpty())
        val counts = PushDiagnostics.drain(context).counts
        assertEquals(1, counts["RETRY_FAILED"])
        assertEquals(1, counts["RETRY_DECRYPTED"])
    }

    @Test
    fun offlineTheNextRetryRunsWhenTheNetworkIsBack() {
        goOffline()
        answer = noAnswer
        UnifiedPushNotifier.showFromPush(context, encryptedPush("!net:example.org", "\$net"))

        assertEquals(listOf("offline: retrying as soon as the network is back" to false), notes)
        assertEquals(1, PushDiagnostics.drain(context).counts["DECRYPT_FAILED_NETWORK"])
        val callback = shadowOf(connectivity).networkCallbacks.single()
        val backstop = scheduler.pending().single()
        assertEquals(15_000L, backstop.delayMs)

        // A network shows up, but this app cannot use it yet: no retry is spent on it.
        callback.onAvailable(ShadowNetwork.newInstance(7))
        scheduler.runAfter(UnifiedPushNotifier.NETWORK_SETTLE_MS)
        assertEquals(listOf(0), attempts)
        assertFalse(backstop.cancelled)

        // Back for real: the retry goes at once and the scheduled one is called off.
        goOnline()
        answer = decrypted("after the tunnel")
        callback.onAvailable(ShadowNetwork.newInstance(8))
        scheduler.runAfter(UnifiedPushNotifier.NETWORK_SETTLE_MS)

        assertEquals(listOf(0, 1), attempts)
        assertTrue(backstop.cancelled)
        assertTrue(postedText("!net:example.org")!!.contains("after the tunnel"))
        assertEquals("the network is back: retry 1 now" to false, notes.last())
        // Nobody waits for the network any more.
        assertTrue(shadowOf(connectivity).networkCallbacks.isEmpty())
        assertTrue(scheduler.pending().isEmpty())
        val counts = PushDiagnostics.drain(context).counts
        assertEquals(1, counts["RETRY_ON_NETWORK"])
        assertEquals(1, counts["RETRY_DECRYPTED"])
    }

    @Test
    fun theScheduleStaysTheBackstopWhileOfflineAndTheWaitIsNotedOnce() {
        goOffline()
        answer = noAnswer
        UnifiedPushNotifier.showFromPush(context, encryptedPush("!spell:example.org", "\$spell"))
        // No network for a while: the scheduled retries still run, and fail.
        assertEquals(15_000L, scheduler.runNext())
        assertEquals(45_000L, scheduler.runNext())

        assertEquals(listOf(0, 1, 2), attempts)
        assertEquals(listOf("offline: retrying as soon as the network is back" to false), notes)
        assertEquals(1, shadowOf(connectivity).networkCallbacks.size)
        assertEquals(2, PushDiagnostics.drain(context).counts["RETRY_FAILED_NETWORK"])
    }

    @Test
    fun aNetworkFailureWhileOnlineKeepsToTheSchedule() {
        goOnline()
        answer = noAnswer
        UnifiedPushNotifier.showFromPush(context, encryptedPush("!online:example.org", "\$online"))
        assertTrue(shadowOf(connectivity).networkCallbacks.isEmpty())
        assertTrue(notes.isEmpty())
        assertEquals(15_000L, scheduler.pending().single().delayMs)

        // This retry fails offline: from now on the network is watched.
        goOffline()
        scheduler.runNext()
        assertEquals(1, shadowOf(connectivity).networkCallbacks.size)
        assertEquals(45_000L, scheduler.pending().single().delayMs)
        assertEquals(1, PushDiagnostics.drain(context).counts["RETRY_FAILED_NETWORK"])
    }

    @Test
    fun retriesStopWhenTheNotificationIsGoneAndSayWhy() {
        answer = noKey
        UnifiedPushNotifier.showFromPush(context, encryptedPush("!gone:example.org", "\$gone"))
        notificationManager.cancel(UnifiedPushNotifier.roomNotificationId("@alice:example.org", "!gone:example.org"))
        scheduler.runNext()

        // No try for a notification nobody sees.
        assertEquals(listOf(0), attempts)
        assertEquals(listOf("the notification is gone (read or dismissed)" to true), notes)
        assertTrue(scheduler.pending().isEmpty())
        assertEquals(1, PushDiagnostics.drain(context).counts["RETRY_ABANDONED"])
    }

    @Test
    fun aRedeliveredPushKeepsItsRetries() {
        answer = noKey
        val raw = encryptedPush("!twice:example.org", "\$twice")
        UnifiedPushNotifier.showFromPush(context, raw)
        UnifiedPushNotifier.showFromPush(context, raw)
        assertEquals(1, scheduler.pending().size)
    }

    @Test
    fun theAppsReplyIsRead() {
        assertEquals(
            PushDecryptResult.Success("""{"type":"m.room.message"}""", "device"),
            PushPayloadDecryptor.parseReply("""{"clear":"{\"type\":\"m.room.message\"}","via":"device"}"""),
        )
        assertEquals(
            PushDecryptResult.Failure(PushOutcome.DECRYPT_FAILED_NETWORK, network = true, error = "sync: timed out"),
            PushPayloadDecryptor.parseReply("""{"error":"sync: timed out","kind":"network"}"""),
        )
        assertEquals(
            PushDecryptResult.Failure(PushOutcome.DECRYPT_FAILED, network = false, error = "no key"),
            PushPayloadDecryptor.parseReply("""{"error":"no key","kind":"missing_key"}"""),
        )
        // A library from before the JSON answer returned the clear event itself.
        val clear = """{"type":"m.room.message","content":{"body":"hi"}}"""
        assertEquals(PushDecryptResult.Success(clear), PushPayloadDecryptor.parseReply(clear))
        assertEquals(PushDecryptResult.Failure(PushOutcome.DECRYPT_FAILED), PushPayloadDecryptor.parseReply(null))
        assertEquals(PushDecryptResult.Failure(PushOutcome.DECRYPT_FAILED), PushPayloadDecryptor.parseReply("not json"))
    }
}
