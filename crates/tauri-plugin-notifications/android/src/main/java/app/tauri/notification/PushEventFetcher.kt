package app.tauri.notification

import android.content.Context
import android.util.Log
import org.json.JSONObject

/**
 * Kolpak: fetches the event a push names only by id.
 *
 * Pushes through Firebase and a Sygnal gateway are registered `event_id_only` (see
 * NativePushNotifications.ts and AI/FCM-SETUP.md): they carry the room and the event id, but
 * no type, content, sender or names. The app's native library fetches the event with the
 * notification device's session (src-tauri/src/push_fetch.rs, JNI symbol
 * `Java_app_tauri_notification_PushEventFetcher_nativeFetchPushEvent`) and answers with the
 * fields a full push would have carried, which [fillIn] puts into the push, so the rest of
 * [UnifiedPushNotifier] builds the same notification as for a full push (an encrypted event
 * then goes on to [PushPayloadDecryptor]).
 *
 * Blocks while the event is fetched (usually well under a second, never more than about
 * 8 seconds): call it on the push's own worker thread, never on the main thread.
 */
internal object PushEventFetcher {
    private const val TAG = "PushEventFetcher"

    /** Tauri names the app's Rust library `app_lib` by convention. */
    private const val HOST_LIBRARY = "app_lib"

    /** What a full push carries and an event-id-only one leaves out. */
    private val FIELDS = listOf(
        "type",
        "content",
        "sender",
        "sender_display_name",
        "room_name",
        "membership",
        "user_is_target",
    )

    sealed interface Fetched {
        /** The push gateway's notification fields for the event. */
        data class Event(val fields: JSONObject) : Fetched

        /** Why not, in words, for the log or the push diagnostics. */
        data class Failed(val reason: String) : Fetched
    }

    @Volatile
    private var loaded: Boolean? = null

    private external fun nativeFetchPushEvent(
        storeDir: String,
        userId: String,
        roomId: String,
        eventId: String,
    ): String?

    private fun available(): Boolean {
        loaded?.let { return it }
        val result = try {
            System.loadLibrary(HOST_LIBRARY)
            true
        } catch (error: UnsatisfiedLinkError) {
            Log.i(TAG, "No native event fetcher in this build: ${error.message}")
            false
        }
        loaded = result
        return result
    }

    /** True when the push names an event without carrying it: there is something to fetch. */
    fun isIdOnly(notification: JSONObject): Boolean =
        notification.optString("event_id").isNotEmpty() &&
            notification.optString("room_id").isNotEmpty() &&
            notification.optJSONObject("content") == null

    /** The event's notification fields, or null (the reason goes to the log). */
    fun fetch(context: Context, userId: String, roomId: String, eventId: String): JSONObject? =
        when (val result = fetchResult(context, userId, roomId, eventId)) {
            is Fetched.Event -> result.fields
            is Fetched.Failed -> {
                Log.i(TAG, "Push event not fetched: ${result.reason}")
                null
            }
        }

    fun fetchResult(context: Context, userId: String, roomId: String, eventId: String): Fetched {
        if (userId.isEmpty() || roomId.isEmpty() || eventId.isEmpty()) {
            return Fetched.Failed("the push names no account, room or event")
        }
        val answer = try {
            // Tauri resolves its app data dir to dataDir, not filesDir.
            nativeAnswer(context.dataDir.absolutePath, userId, roomId, eventId)
        } catch (error: Throwable) {
            return Fetched.Failed("the native fetcher failed: ${error.message}")
        }
        return parseAnswer(answer)
    }

    /** The native call; null when the build has no native library. */
    internal fun nativeAnswer(storeDir: String, userId: String, roomId: String, eventId: String): String? {
        if (!available()) return null
        return nativeFetchPushEvent(storeDir, userId, roomId, eventId)
    }

    /** The native side answers `{"event": {...}}` or `{"error": "..."}`. */
    internal fun parseAnswer(answer: String?): Fetched {
        if (answer.isNullOrEmpty()) return Fetched.Failed("no native event fetcher in this build")
        val parsed = try {
            JSONObject(answer)
        } catch (_: Exception) {
            return Fetched.Failed("the native fetcher answered something unreadable")
        }
        parsed.optJSONObject("event")?.let { return Fetched.Event(it) }
        return Fetched.Failed(parsed.optString("error").ifEmpty { "no event in the answer" })
    }

    /**
     * Puts the fetched fields into the push's notification where it has none of its own
     * (the push's ids, user id and counts stay). Returns [notification].
     */
    fun fillIn(notification: JSONObject, fields: JSONObject): JSONObject {
        for (key in FIELDS) {
            if (!fields.has(key) || fields.isNull(key)) continue
            val own = notification.opt(key)
            if (own != null && own != JSONObject.NULL && own.toString().isNotEmpty()) continue
            notification.put(key, fields.get(key))
        }
        return notification
    }
}
