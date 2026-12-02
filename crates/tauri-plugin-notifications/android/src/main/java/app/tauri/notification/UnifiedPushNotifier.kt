package app.tauri.notification

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.media.AudioAttributes
import android.media.RingtoneManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Build
import androidx.annotation.VisibleForTesting
import androidx.core.app.NotificationCompat
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.Person
import androidx.core.app.RemoteInput
import app.tauri.Logger
import com.fasterxml.jackson.databind.ObjectMapper
import org.json.JSONObject
import kotlin.math.abs

object UnifiedPushNotifier {
    // Kept in sync with the channel ids the app creates in UnifiedPushNotifications.ts.
    private const val MESSAGES_CHANNEL_ID = "messages.v2"
    private const val INVITES_CHANNEL_ID = "invites"
    private const val CALLS_CHANNEL_ID = "calls"
    private const val ACTION_TYPE_ID = "sable-message"
    private const val CALL_ACTION_TYPE_ID = "sable-call"
    private const val GROUP_KEY = "matrix_messages"

    private const val RTC_NOTIFICATION_TYPE = "m.rtc.notification"
    private const val RTC_NOTIFICATION_TYPE_UNSTABLE = "org.matrix.msc4075.rtc.notification"
    private const val ANSWER_ACTION = "sable-call-answer"
    private const val DECLINE_ACTION = "sable-call-decline"
    private const val DEFAULT_RING_LIFETIME_MS = 30_000L
    private const val MAX_RING_LIFETIME_MS = 120_000L

    /** What [showFromPush] did with a push. */
    enum class Shown {
        /** Nothing to show (a control message, or the room was read elsewhere). */
        NONE,

        /** The notification is up and says all it is going to say. */
        FINAL,

        /** Up, but as "Encrypted message": the webview may be able to say more. */
        PLACEHOLDER,
    }

    fun showFromPushInBackground(context: Context, rawMessage: String) {
        val app = context.applicationContext
        Thread {
            runCatching { showFromPush(app, rawMessage) }
                .onSuccess { if (it == Shown.PLACEHOLDER) offerToWebview(rawMessage) }
                .onFailure { Logger.error(Logger.tags(TAG), "Cold push rendering failed", it as? Exception) }
        }.start()
    }

    /**
     * Kolpak: after a placeholder, give the webview a go, if one is listening. It may hold a
     * room key the native copy does not have yet, and posts under the same id, so the
     * notification is updated in place without alerting again.
     */
    fun offerToWebview(rawMessage: String) {
        android.os.Handler(android.os.Looper.getMainLooper()).post {
            runCatching {
                NotificationPlugin.instance
                    ?.takeIf { it.canDeliverPushToWebview() }
                    ?.onUnifiedPushMessage(rawMessage, UnifiedPushStateStore.INSTANCE)
            }
        }
    }

    /**
     * Kolpak: decrypts first, then posts once, so the pop-up already has the text. The keys
     * come from the app's native copy of the webview's room keys (src-tauri/src/push_keys.rs),
     * so this does not wait for the webview, which hardly runs while the app is in the
     * background. When the key is not in the copy the notification says "Encrypted message"
     * and the caller can offer the push to the webview ([Shown.PLACEHOLDER]).
     */
    fun showFromPush(context: Context, rawMessage: String): Shown {
        val notification = MatrixPushPayload.parse(rawMessage) ?: return Shown.NONE
        val roomId = notification.optString("room_id")
        if (roomId.isEmpty()) return Shown.NONE
        val userId = notification.optString("user_id")
        val manager = context.getSystemService(NotificationManager::class.java)
        val id = if (userId.isNotEmpty()) roomNotificationId(userId, roomId) else fallbackNotificationId(roomId)
        if (notification.optJSONObject("counts")?.optInt("unread", -1) == 0) {
            manager.cancel(id)
            return Shown.NONE
        }
        // Kolpak: a push through Firebase and Sygnal (pusher format "event_id_only") carries
        // only the event's id. The event is fetched natively (PushEventFetcher,
        // src-tauri/src/push_fetch.rs, with the notification device's token) and the push goes
        // on as a full one; retries work on the filled-in push. If the fetch fails, the
        // notification says "New message" and the retries fetch again.
        var retryPayload = rawMessage
        var fetchFailed = false
        if (PushEventFetcher.isIdOnly(notification) && userId.isNotEmpty() &&
            userId == UnifiedPushStateStore(context).pushUserId
        ) {
            val fields = PushEventFetcher.fetch(context, userId, roomId, notification.optString("event_id"))
            if (fields != null) {
                PushEventFetcher.fillIn(notification, fields)
                retryPayload = notification.toString()
            } else {
                fetchFailed = true
            }
        }
        val encrypted = notification.optString("type") == "m.room.encrypted"
        if (!encrypted) {
            if (isRing(notification)) {
                postIncomingCall(context, notification, notification)
                return Shown.FINAL
            }
            post(context, notification, null)
            if (fetchFailed) {
                scheduleDecryptRetry(context, rawMessage, network = true)
                return Shown.PLACEHOLDER
            }
            return Shown.FINAL
        }

        val state = UnifiedPushStateStore(context)
        if (!state.showEncryptedContent) {
            PushDiagnostics.record(context, PushOutcome.HIDDEN_BY_SETTING)
            post(context, notification, ENCRYPTED_PLACEHOLDER)
            return Shown.FINAL
        }
        val decryption = if (userId.isNotEmpty() && userId == state.pushUserId) {
            decryptedEvent(context, notification, attempt = 0)
                .also { PushDiagnostics.record(context, it.outcome) }
        } else {
            null
        }
        val clear = decryption?.event
        // The setting may have changed while decrypting.
        if (clear == null || !state.showEncryptedContent) {
            post(context, notification, ENCRYPTED_PLACEHOLDER)
            if (!state.showEncryptedContent) return Shown.FINAL
            if (decryption != null) scheduleDecryptRetry(context, retryPayload, decryption.network)
            return Shown.PLACEHOLDER
        }
        if (isRing(clear)) {
            postIncomingCall(context, notification, clear)
            return Shown.FINAL
        }
        val text = previewText(clear)
        if (text == null) PushDiagnostics.record(context, PushOutcome.EMPTY_BODY)
        post(context, notification, text ?: "New message")
        return Shown.FINAL
    }

    /**
     * Kolpak: when the key is missing, try again a few times as the app's copy of the keys
     * catches up (the app copies a room key the moment it gets one, see
     * src/kolpak/notifications/pushKeyMirror.ts) and the notification device fetches it, and
     * put the text in the notification quietly. Delays add up: 15 s, 1 min, 3 min, 8 min,
     * 18 min after the push. When a try failed because the homeserver did not answer and the
     * phone is offline, the next one runs as soon as the network is back, the schedule
     * staying the backstop; never more tries than the schedule has. Every try goes into the
     * app's push journal (src-tauri/src/push_journal.rs), and so does why the tries stopped.
     */
    private val RETRY_DELAYS_MS = longArrayOf(15_000, 45_000, 120_000, 300_000, 600_000)

    /** After the network is back, a moment for its routes and DNS to settle. */
    internal const val NETWORK_SETTLE_MS = 2_000L

    /** Runs a task after a delay; the function it returns cancels it. Tests replace it. */
    internal fun interface RetryScheduler {
        fun schedule(delayMs: Long, task: Runnable): () -> Unit
    }

    private val retryExecutor by lazy {
        Executors.newSingleThreadScheduledExecutor { runnable ->
            Thread(runnable, "kolpak-push-retry").apply { isDaemon = true }
        }
    }

    @VisibleForTesting
    internal var retryScheduler = RetryScheduler { delayMs, task ->
        val future = retryExecutor.schedule(task, delayMs, TimeUnit.MILLISECONDS)
        val cancel: () -> Unit = { future.cancel(false) }
        cancel
    }

    /** A push that showed "Encrypted message", being retried. */
    private class PendingRetry(val app: Context, val rawMessage: String, val eventId: String) {
        /** Retries started so far; the next one is number [attempt] + 1. */
        var attempt = 0
        var cancelScheduled: (() -> Unit)? = null
        /** The last try got no answer and the phone was offline: try when the network is back. */
        var waitingForNetwork = false
        var cancelEarly: (() -> Unit)? = null
        var running = false
        /** The journal was told it waits for the network (once until the network is back). */
        var notedOffline = false
    }

    /** What a retry came to. */
    internal sealed interface RetryResult {
        /** The text is in the notification (or it was a call: nothing to put in). */
        object Decrypted : RetryResult

        /** Nothing more to do, and why, for the journal. */
        data class Stopped(val reason: String) : RetryResult

        /** Still no key: try again later. [network]: the homeserver did not answer. */
        data class Failed(val network: Boolean) : RetryResult
    }

    private val retryLock = Any()
    private val pendingRetries = HashMap<String, PendingRetry>()
    private var watchedConnectivity: ConnectivityManager? = null

    private val networkCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) = networkBack()

        override fun onBlockedStatusChanged(network: Network, blocked: Boolean) {
            if (!blocked) networkBack()
        }
    }

    private fun scheduleDecryptRetry(context: Context, rawMessage: String, network: Boolean) {
        val eventId = MatrixPushPayload.parse(rawMessage)?.optString("event_id").orEmpty()
        if (eventId.isEmpty()) return
        val retry = synchronized(retryLock) {
            // The same push again (a redelivery) keeps the retries it has.
            if (pendingRetries.containsKey(eventId)) return
            PendingRetry(context.applicationContext, rawMessage, eventId)
                .also { pendingRetries[eventId] = it }
        }
        planNextRetry(retry, network)
    }

    /** After a failed try: the next one on the schedule, or early when the network returns. */
    private fun planNextRetry(retry: PendingRetry, network: Boolean) {
        val offline = network && !isOnline(retry.app)
        var noteOffline = false
        val gaveUp = synchronized(retryLock) {
            if (pendingRetries[retry.eventId] !== retry) return
            if (retry.attempt >= RETRY_DELAYS_MS.size) {
                pendingRetries.remove(retry.eventId)
                updateNetworkWatchLocked(retry.app)
                true
            } else {
                retry.cancelScheduled = retryScheduler.schedule(RETRY_DELAYS_MS[retry.attempt]) {
                    runRetry(retry, early = false)
                }
                retry.waitingForNetwork = offline
                noteOffline = offline && !retry.notedOffline
                if (offline) retry.notedOffline = true
                updateNetworkWatchLocked(retry.app)
                false
            }
        }
        if (gaveUp) {
            PushDiagnostics.record(retry.app, PushOutcome.RETRY_GAVE_UP)
            journalNote(retry, "gave up after ${RETRY_DELAYS_MS.size} retries", closing = true)
        } else if (noteOffline) {
            journalNote(retry, "offline: retrying as soon as the network is back", closing = false)
        }
    }

    private fun runRetry(retry: PendingRetry, early: Boolean) {
        val attempt = synchronized(retryLock) {
            if (pendingRetries[retry.eventId] !== retry || retry.running) return
            if (early) {
                retry.cancelEarly = null
                // Not back after all: keep waiting; the schedule stays.
                if (!isOnline(retry.app)) {
                    retry.waitingForNetwork = true
                    return
                }
            }
            retry.cancelScheduled?.invoke()
            retry.cancelScheduled = null
            retry.cancelEarly?.invoke()
            retry.cancelEarly = null
            retry.waitingForNetwork = false
            // Back online: a later offline spell is worth a note of its own.
            if (early) retry.notedOffline = false
            retry.running = true
            retry.attempt += 1
            retry.attempt
        }
        if (early) {
            PushDiagnostics.record(retry.app, PushOutcome.RETRY_ON_NETWORK)
            journalNote(retry, "the network is back: retry $attempt now", closing = false)
        }
        val result = try {
            retryDecrypt(retry.app, retry.rawMessage, attempt)
        } catch (error: Exception) {
            RetryResult.Stopped("retry $attempt failed: ${error.javaClass.simpleName}")
        }
        synchronized(retryLock) { retry.running = false }
        when (result) {
            is RetryResult.Failed -> planNextRetry(retry, result.network)
            is RetryResult.Stopped -> finishRetry(retry, result.reason)
            RetryResult.Decrypted -> finishRetry(retry, null)
        }
    }

    private fun finishRetry(retry: PendingRetry, reason: String?) {
        synchronized(retryLock) {
            if (pendingRetries[retry.eventId] === retry) pendingRetries.remove(retry.eventId)
            retry.cancelScheduled?.invoke()
            retry.cancelScheduled = null
            retry.cancelEarly?.invoke()
            retry.cancelEarly = null
            retry.waitingForNetwork = false
            updateNetworkWatchLocked(retry.app)
        }
        if (reason != null) journalNote(retry, reason, closing = true)
    }

    /** The default network is back: the retries waiting for it go now, after a moment. */
    private fun networkBack() {
        synchronized(retryLock) {
            for (retry in pendingRetries.values) {
                if (!retry.waitingForNetwork || retry.cancelEarly != null || retry.running) continue
                retry.waitingForNetwork = false
                retry.cancelEarly = retryScheduler.schedule(NETWORK_SETTLE_MS) {
                    runRetry(retry, early = true)
                }
            }
        }
    }

    /** Under [retryLock]: watch the default network while a retry waits for it, only then. */
    private fun updateNetworkWatchLocked(context: Context) {
        val waiting = pendingRetries.values.any { it.waitingForNetwork || it.cancelEarly != null }
        val watched = watchedConnectivity
        if (waiting && watched == null) {
            val manager = context.getSystemService(ConnectivityManager::class.java) ?: return
            try {
                manager.registerDefaultNetworkCallback(networkCallback)
                watchedConnectivity = manager
            } catch (error: RuntimeException) {
                Logger.warn(Logger.tags(TAG), "Cannot watch the network for push retries: ${error.message}")
            }
        } else if (!waiting && watched != null) {
            runCatching { watched.unregisterNetworkCallback(networkCallback) }
            watchedConnectivity = null
        }
    }

    /** Has a default network with internet that this app may use. */
    internal fun isOnline(context: Context): Boolean {
        val manager = context.getSystemService(ConnectivityManager::class.java) ?: return true
        val network = manager.activeNetwork ?: return false
        val capabilities = manager.getNetworkCapabilities(network) ?: return true
        return capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
    }

    private fun journalNote(retry: PendingRetry, text: String, closing: Boolean) {
        val state = UnifiedPushStateStore(retry.app)
        val userId = state.pushUserId ?: return
        val deviceId = state.pushDeviceId ?: return
        PushPayloadDecryptor.note(retry.app, userId, deviceId, retry.eventId, text, closing)
    }

    /** Forget every retry (tests). */
    @VisibleForTesting
    internal fun clearRetries() {
        synchronized(retryLock) {
            for (retry in pendingRetries.values) {
                retry.cancelScheduled?.invoke()
                retry.cancelEarly?.invoke()
            }
            pendingRetries.clear()
            runCatching { watchedConnectivity?.unregisterNetworkCallback(networkCallback) }
            watchedConnectivity = null
        }
    }

    /** Stopped, and noted so in the diagnostics. */
    private fun stopped(context: Context, reason: String): RetryResult {
        PushDiagnostics.record(context, PushOutcome.RETRY_ABANDONED)
        return RetryResult.Stopped(reason)
    }

    /** One retry, number [attempt]: decrypted, still not, or nothing more to do (and why). */
    internal fun retryDecrypt(context: Context, rawMessage: String, attempt: Int): RetryResult {
        val notification = MatrixPushPayload.parse(rawMessage)
            ?: return stopped(context, "the push could not be read")
        val roomId = notification.optString("room_id")
        val userId = notification.optString("user_id")
        val eventId = notification.optString("event_id")
        if (roomId.isEmpty() || userId.isEmpty() || eventId.isEmpty()) {
            return stopped(context, "the push names no room, account or event")
        }
        val state = UnifiedPushStateStore(context)
        if (!state.showEncryptedContent) return stopped(context, "message text in notifications was turned off")
        if (userId != state.pushUserId) return stopped(context, "another account gets the pushes now")
        val notifId = roomNotificationId(userId, roomId)
        val manager = context.getSystemService(NotificationManager::class.java)
            ?: return stopped(context, "no notification manager")
        // Read, dismissed, or replaced by the app's own notification: leave it.
        val active = manager.activeNotifications.firstOrNull { it.id == notifId && it.tag == null }
            ?: return stopped(context, "the notification is gone (read or dismissed)")
        val style = NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(active.notification)
            ?: return stopped(context, "the app replaced the notification")
        val index = style.messages.indexOfFirst { it.extras.getString(EVENT_ID_EXTRA) == eventId }
        if (index < 0) return stopped(context, "the message is no longer in the notification")

        // Kolpak: a push that came with only the event's id and whose fetch failed: fetch again.
        if (PushEventFetcher.isIdOnly(notification)) {
            val fields = PushEventFetcher.fetch(context, userId, roomId, eventId)
            if (fields == null) {
                PushDiagnostics.record(context, PushOutcome.RETRY_FAILED_NETWORK)
                return RetryResult.Failed(network = true)
            }
            PushEventFetcher.fillIn(notification, fields)
        }
        val clear = if (notification.optString("type") == "m.room.encrypted") {
            val decryption = decryptedEvent(context, notification, attempt)
            decryption.event ?: run {
                PushDiagnostics.record(
                    context,
                    if (decryption.network) PushOutcome.RETRY_FAILED_NETWORK else PushOutcome.RETRY_FAILED,
                )
                return RetryResult.Failed(decryption.network)
            }
        } else {
            notification
        }
        PushDiagnostics.record(context, PushOutcome.RETRY_DECRYPTED)
        if (isRing(clear)) return RetryResult.Decrypted
        val text = previewText(clear) ?: "New message"
        val old = style.messages[index]
        style.messages[index] = NotificationCompat.MessagingStyle.Message(text, old.timestamp, old.person)
            .also { it.extras.putAll(old.extras) }
        val builder = NotificationCompat.Builder(context, active.notification)
            .setStyle(style)
            .setOnlyAlertOnce(true)
            .setSilent(true)
        if (index == style.messages.lastIndex) {
            builder.setContentText(buildBody(notification.optString("sender_display_name"), text))
        }
        NotificationManagerCompat.from(context).notify(notifId, builder.build())
        return RetryResult.Decrypted
    }

    /** One line for a decrypted event: the message, or what kind of thing was sent. */
    internal fun previewText(event: JSONObject): String? {
        if (event.optString("type") == "m.sticker") return "Sticker"
        val content = event.optJSONObject("content") ?: return null
        val body = withoutReplyFallback(content.optString("body")).takeIf { it.isNotBlank() }
        // Media say what they are, not their body (usually the file name); a caption (MSC2530:
        // a body next to a different `filename`) follows. Mirrors mediaPreviewLabel in
        // src/app/utils/notificationStyle.ts.
        val info = content.optJSONObject("info")
        val animated = info?.optBoolean("fi.mau.gif") == true || info?.optBoolean("fi.mau.loop") == true
        val kind = when (content.optString("msgtype")) {
            "m.image" -> if (info?.optString("mimetype") == "image/gif" || animated) "GIF" else "Image"
            "m.video" -> if (animated) "GIF" else "Video"
            "m.audio" -> if (content.has("org.matrix.msc3245.voice")) "Voice message" else "Audio"
            "m.file" -> "File"
            "m.location" -> "Location"
            "m.emote" -> return body?.let { "* $it" }
            else -> return body
        }
        val filename = content.optString("filename").trim()
        val caption = body?.trim()?.takeIf { filename.isNotEmpty() && it != filename }
        return if (caption != null) "$kind: $caption" else kind
    }

    /** Older clients start a reply's body with the quoted message ("> <@a:b> text"); drop it. */
    internal fun withoutReplyFallback(body: String): String {
        if (!body.startsWith("> ")) return body
        val lines = body.lines()
        val rest = lines.dropWhile { it.startsWith(">") }
        if (rest.size == lines.size || rest.firstOrNull()?.isNotEmpty() == true) return body
        return rest.drop(1).joinToString("\n").ifBlank { body }
    }

    internal fun isRing(event: JSONObject): Boolean {
        val type = event.optString("type")
        if (type != RTC_NOTIFICATION_TYPE && type != RTC_NOTIFICATION_TYPE_UNSTABLE) return false
        return event.optJSONObject("content")?.optString("notification_type") == "ring"
    }

    private const val ENCRYPTED_PLACEHOLDER = "Encrypted message"

    /** Messages kept in a room's notification, newest last. */
    private const val MAX_STACKED_MESSAGES = 6
    private const val EVENT_ID_EXTRA = "kolpak.event_id"

    private fun post(
        context: Context,
        notification: JSONObject,
        preview: String?,
    ) {
        val roomId = notification.optString("room_id")
        val eventId = notification.optString("event_id")
        val sender = notification.optString("sender_display_name")
        val isInvite = notification.optString("type") == "m.room.member" &&
            notification.optJSONObject("content")?.optString("membership") == "invite"
        val roomName = notification.optString("room_name")
            .ifEmpty { KolpakRoomNames.lookup(context, roomId) }
        val title = if (isInvite) {
            "New Invitation"
        } else {
            roomName.ifEmpty { sender.ifEmpty { "New message" } }
        }
        val text = if (isInvite) null else preview ?: messageText(context, notification)
        val body = if (isInvite) buildInviteBody(sender, roomName) else buildBody(sender, text.orEmpty())
        val channelId = if (isInvite) INVITES_CHANNEL_ID else MESSAGES_CHANNEL_ID

        val userId = notification.optString("user_id")

        ensureChannels(context)

        val iconId = context.resources
            .getIdentifier("notification_icon", "drawable", context.packageName)
            .takeIf { it != 0 } ?: android.R.drawable.ic_dialog_info

        // Notification identity must match the warm path so the JS side can
        // enrich or clear this entry: untagged Android key (null, id) with
        // id = Math.abs(hashCode(userId + '\u0000' + roomId)). Without a user
        // id in the payload the warm identity cannot be reproduced; fall
        // back to the room/event key (stable same-room updates, but no warm
        // clear/enrich match).
        val notifId = if (userId.isNotEmpty() && roomId.isNotEmpty()) {
            roomNotificationId(userId, roomId)
        } else {
            Logger.warn(
                Logger.tags(TAG),
                "Push payload has no user_id; cold notification will not match warm identity"
            )
            fallbackNotificationId(roomId.ifEmpty { eventId })
        }

        val intent = buildPushIntent(context, notifId, roomId, eventId, userId)

        val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            PendingIntent.FLAG_CANCEL_CURRENT or PendingIntent.FLAG_MUTABLE
        } else {
            PendingIntent.FLAG_CANCEL_CURRENT
        }

        val builder = NotificationCompat.Builder(context, channelId)
            .setSmallIcon(iconId)
            .setContentTitle(title)
            .setContentText(body)
            .setAutoCancel(true)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setGroup(GROUP_KEY)
            .setContentIntent(
                PendingIntent.getActivity(context, notifId, intent, flags)
            )

        // Same style as the warm path, so JS enrichment updates it in place.
        if (isInvite) {
            builder.setStyle(NotificationCompat.BigTextStyle().bigText(body))
        } else {
            // Kolpak: a new message in a room joins the ones already in its notification, as
            // in other messengers, instead of replacing them.
            val style = stackedStyle(context, notifId, roomName)
            val repeat = eventId.isNotEmpty() &&
                style.messages.any { it.extras.getString(EVENT_ID_EXTRA) == eventId }
            // The same push again (a redelivery) must not ring twice.
            if (repeat) {
                builder.setOnlyAlertOnce(true)
            } else {
                style.addMessage(
                    NotificationCompat.MessagingStyle.Message(
                        text.orEmpty(),
                        System.currentTimeMillis(),
                        sender.takeIf { it.isNotEmpty() }?.let { Person.Builder().setName(it).build() }
                    ).also { it.extras.putString(EVENT_ID_EXTRA, eventId) }
                )
            }
            while (style.messages.size > MAX_STACKED_MESSAGES) style.messages.removeAt(0)
            builder.setStyle(style)
        }

        if (!isInvite) {
            addReplyAction(context, builder, notifId, roomId, eventId, userId, flags)
        }

        NotificationManagerCompat.from(context).notify(notifId, builder.build())
    }

    private fun stackedStyle(context: Context, notifId: Int, roomName: String): NotificationCompat.MessagingStyle {
        val existing = runCatching {
            context.getSystemService(NotificationManager::class.java)
                ?.activeNotifications
                ?.firstOrNull { it.id == notifId && it.tag == null }
                ?.let { NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(it.notification) }
        }.getOrNull()
        return (existing ?: NotificationCompat.MessagingStyle(Person.Builder().setName(SELF_PERSON_NAME).build()))
            .also { style ->
                if (roomName.isNotEmpty()) {
                    style.conversationTitle = roomName
                    style.isGroupConversation = true
                }
            }
    }

    private fun postIncomingCall(context: Context, notification: JSONObject, event: JSONObject) {
        ensureChannels(context)

        val roomId = notification.optString("room_id")
        val userId = notification.optString("user_id")
        val eventId = event.optString("event_id").ifEmpty { notification.optString("event_id") }
        val caller = notification.optString("sender_display_name")
            .ifEmpty { notification.optString("room_name") }
            .ifEmpty { notification.optString("sender") }
            .ifEmpty { "Unknown caller" }

        val notifId = callNotificationId(userId, roomId)
        val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            PendingIntent.FLAG_CANCEL_CURRENT or PendingIntent.FLAG_MUTABLE
        } else {
            PendingIntent.FLAG_CANCEL_CURRENT
        }
        fun pending(action: String) = PendingIntent.getActivity(
            context,
            notifId + action.hashCode(),
            buildPushIntent(context, notifId, roomId, eventId, userId, action, CALL_ACTION_TYPE_ID),
            flags,
        )

        val iconId = context.resources
            .getIdentifier("notification_icon", "drawable", context.packageName)
            .takeIf { it != 0 } ?: android.R.drawable.ic_dialog_info
        val fullScreen = pending(DEFAULT_PRESS_ACTION)

        val builder = NotificationCompat.Builder(context, CALLS_CHANNEL_ID)
            .setSmallIcon(iconId)
            .setCategory(NotificationCompat.CATEGORY_CALL)
            .setPriority(NotificationCompat.PRIORITY_MAX)
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .setOngoing(true)
            .setAutoCancel(false)
            .setStyle(
                NotificationCompat.CallStyle.forIncomingCall(
                    Person.Builder().setName(caller).setImportant(true).build(),
                    pending(DECLINE_ACTION),
                    pending(ANSWER_ACTION),
                )
            )
            .setContentIntent(fullScreen)
            .setFullScreenIntent(fullScreen, true)
            .setTimeoutAfter(ringLifetimeMs(event))

        NotificationManagerCompat.from(context).notify(notifId, builder.build())
    }

    /** Clamped: a broken sender clock must not ring forever. */
    private fun ringLifetimeMs(event: JSONObject): Long {
        val lifetime = event.optJSONObject("content")?.optLong("lifetime", 0L) ?: 0L
        if (lifetime <= 0L) return DEFAULT_RING_LIFETIME_MS
        return lifetime.coerceAtMost(MAX_RING_LIFETIME_MS)
    }

    /** Distinct from [roomNotificationId]: a call and a conversation coexist. */
    internal fun callNotificationId(userId: String, roomId: String): Int =
        roomNotificationId(userId, roomId + '\u0000' + "call")

    private fun addReplyAction(
        context: Context,
        builder: NotificationCompat.Builder,
        notifId: Int,
        roomId: String,
        eventId: String,
        userId: String,
        flags: Int
    ) {
        val storage = NotificationStorage(context, ObjectMapper())
        val actions = storage.getActionGroup(ACTION_TYPE_ID)
        for (action in actions) {
            if (action == null) continue
            val actionIntent = buildPushIntent(context, notifId, roomId, eventId, userId, action.id)
            val actionPendingIntent = PendingIntent.getActivity(
                context, notifId + action.id.hashCode(), actionIntent, flags
            )
            val actionBuilder = NotificationCompat.Action.Builder(
                R.drawable.ic_transparent, action.title, actionPendingIntent
            )
            if (action.input == true) {
                actionBuilder.addRemoteInput(
                    RemoteInput.Builder(REMOTE_INPUT_KEY).setLabel(action.title).build()
                )
            }
            builder.addAction(actionBuilder.build())
        }
    }

    /**
     * Stable, nonnegative notification id matching the warm-path (deployed
     * Sable JS) identity for a room:
     * `Math.abs(hashCode(userId + '\u0000' + roomId))`. The JS hash is a 32-bit
     * wrap-around hash over UTF-16 code units, exactly what
     * [String.hashCode] computes, and JS `Math.abs` corresponds to
     * [kotlin.math.abs] here. [Int.MIN_VALUE] has no positive counterpart
     * (the JS result 2^31 cannot cross the bridge as an Int), so it is
     * mapped safely to 0.
     */
    internal fun roomNotificationId(userId: String, roomId: String): Int {
        val hash = userId + '\u0000' + roomId
        return hash.hashCode().let { if (it == Int.MIN_VALUE) 0 else abs(it) }
    }

    /**
     * Stable, nonnegative id for a room-or-event key. Used only when the
     * push payload carries no user id; this identity deliberately differs
     * from the warm-path one.
     */
    internal fun fallbackNotificationId(roomOrEventKey: String): Int =
        roomOrEventKey.hashCode() and Int.MAX_VALUE

    /**
     * Builds an intent carrying the push payload so that
     * [NotificationPlugin.onIntent] can extract it via
     * [TauriNotificationManager.handleNotificationActionPerformed] and
     * [NotificationPlugin.extractLocalNotificationData].
     *
     * Mirrors the structure set by [TauriNotificationManager.buildIntent] in the
     * warm path (JS-triggered sendNotification).
     */
    private fun buildPushIntent(
        context: Context,
        notifId: Int,
        roomId: String,
        eventId: String,
        userId: String,
        action: String = DEFAULT_PRESS_ACTION,
        actionTypeId: String = ACTION_TYPE_ID
    ): Intent {
        val intent = context.packageManager.getLaunchIntentForPackage(context.packageName)
            ?: Intent(Intent.ACTION_MAIN).setPackage(context.packageName)
        intent.action = Intent.ACTION_MAIN
        intent.addCategory(Intent.CATEGORY_LAUNCHER)
        intent.flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        intent.putExtra(NOTIFICATION_INTENT_KEY, notifId)
        intent.putExtra(ACTION_INTENT_KEY, action)
        intent.putExtra(NOTIFICATION_IS_REMOVABLE_KEY, true)

        val extraJson = JSONObject().apply {
            put("room_id", roomId)
            put("event_id", eventId)
            if (userId.isNotEmpty()) put("user_id", userId)
            put("instance", UnifiedPushStateStore.INSTANCE)
        }
        val sourceJson = JSONObject().apply {
            put("id", notifId)
            put("extra", extraJson)
            put("actionTypeId", actionTypeId)
        }.toString()
        intent.putExtra(NOTIFICATION_OBJ_INTENT_KEY, sourceJson)

        return intent
    }

    private fun messageText(context: Context, notification: JSONObject): String {
        if (notification.optString("type") != "m.room.encrypted") {
            PushDiagnostics.record(context, PushOutcome.PLAINTEXT)
            return previewText(notification) ?: "New message"
        }

        return ENCRYPTED_PLACEHOLDER
    }

    /** A decrypted event, or none and why. [network]: the homeserver did not answer. */
    private data class Decryption(
        val event: JSONObject?,
        val outcome: PushOutcome,
        val network: Boolean = false,
    )

    /** [attempt]: 0 for the push itself, then the retries (for the app's push journal). */
    private fun decryptedEvent(
        context: Context,
        notification: JSONObject,
        attempt: Int,
    ): Decryption {
        val state = UnifiedPushStateStore(context)
        val userId = state.pushUserId ?: return Decryption(null, PushOutcome.NO_ACCOUNT)
        val deviceId = state.pushDeviceId ?: return Decryption(null, PushOutcome.NO_ACCOUNT)
        val roomId = notification.optString("room_id").takeIf { it.isNotEmpty() }
            ?: return Decryption(null, PushOutcome.NO_CONTENT)
        val content = notification.optJSONObject("content")
            ?: return Decryption(null, PushOutcome.NO_CONTENT)

        val event = JSONObject()
            .put("type", "m.room.encrypted")
            .put("room_id", roomId)
            .put("content", content)
            .put("event_id", notification.optString("event_id"))
            .put("sender", notification.optString("sender"))
            .put("origin_server_ts", System.currentTimeMillis())

        val clear = when (
            val result = PushPayloadDecryptor.decrypt(
                context,
                userId,
                deviceId,
                roomId,
                event.toString(),
                attempt,
            )
        ) {
            is PushDecryptResult.Success -> result.clearEventJson
            is PushDecryptResult.Failure -> return Decryption(null, result.outcome, result.network)
        }

        val clearEvent = try {
            JSONObject(clear)
        } catch (_: Exception) {
            null
        }

        return if (clearEvent == null) {
            Decryption(null, PushOutcome.EMPTY_BODY)
        } else {
            Decryption(clearEvent, PushOutcome.DECRYPTED)
        }
    }

    private fun buildBody(sender: String, text: String): String {
        val prefix = if (sender.isNotEmpty()) "$sender: " else ""
        return "$prefix$text"
    }

    private fun buildInviteBody(sender: String, roomName: String): String = when {
        sender.isNotEmpty() && roomName.isNotEmpty() -> "$sender invites you to $roomName"
        sender.isNotEmpty() -> "from $sender"
        roomName.isNotEmpty() -> "to $roomName"
        else -> ""
    }

    private fun ensureChannels(context: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        ensureChannel(
            manager,
            MESSAGES_CHANNEL_ID,
            "Messages",
            "Matrix message notifications",
            NotificationManager.IMPORTANCE_HIGH
        )
        ensureChannel(
            manager,
            INVITES_CHANNEL_ID,
            "Invitations",
            "Room and space invitations",
            NotificationManager.IMPORTANCE_DEFAULT
        )
        ensureChannel(
            manager,
            CALLS_CHANNEL_ID,
            "Calls",
            "Incoming calls",
            NotificationManager.IMPORTANCE_HIGH
        ) { channel ->
            channel.setSound(
                RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE),
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_NOTIFICATION_RINGTONE)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                    .build(),
            )
            channel.enableVibration(true)
            channel.lockscreenVisibility = NotificationCompat.VISIBILITY_PUBLIC
        }
    }

    private fun ensureChannel(
        manager: NotificationManager,
        id: String,
        name: String,
        channelDescription: String,
        importance: Int,
        configure: (NotificationChannel) -> Unit = {}
    ) {
        if (manager.getNotificationChannel(id) != null) return
        manager.createNotificationChannel(
            NotificationChannel(id, name, importance).apply {
                description = channelDescription
                configure(this)
            }
        )
    }
}
