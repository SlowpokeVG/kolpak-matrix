package app.tauri.notification

import android.content.Context
import android.util.Log
import org.json.JSONObject

internal sealed interface PushDecryptResult {
    /** [via]: which of the app's ways decrypted it ("copy", "device", …), when it says. */
    data class Success(val clearEventJson: String, val via: String? = null) : PushDecryptResult

    data class Failure(
        val outcome: PushOutcome,
        /**
         * Kolpak: the key could not be fetched because the homeserver did not answer (offline,
         * DNS, a dropped connection, a timeout), so a retry may work as soon as the phone is
         * online again.
         */
        val network: Boolean = false,
        val error: String? = null,
    ) : PushDecryptResult
}

/**
 * Decrypts a push payload without a webview. The host app supplies this by exporting the
 * JNI symbol from its native library; builds that do not simply skip decryption.
 *
 * Kolpak: the app (src-tauri/src/push_keys.rs) answers with JSON, `{"clear": event, "via":
 * step}` or `{"error": text, "kind": "network" | "missing_key" | "other"}`, and keeps a
 * journal of every attempt (the push is attempt 0, the retries count up), which [note]
 * adds the plugin's side to.
 */
internal object PushPayloadDecryptor {
    private const val TAG = "PushPayloadDecryptor"

    /** Tauri names the app's Rust library `app_lib` by convention. */
    private const val HOST_LIBRARY = "app_lib"

    private var loaded: Boolean? = null

    private external fun nativeDecryptPush(
        storeDir: String,
        userId: String,
        deviceId: String,
        roomId: String,
        eventJson: String,
        attempt: Int,
    ): String?

    private external fun nativePushNote(
        storeDir: String,
        userId: String,
        deviceId: String,
        eventId: String,
        text: String,
        closing: Boolean,
    )

    private fun available(): Boolean {
        loaded?.let { return it }

        val result = try {
            System.loadLibrary(HOST_LIBRARY)
            true
        } catch (error: UnsatisfiedLinkError) {
            Log.i(TAG, "No native decryptor in this build: ${error.message}")
            false
        }
        loaded = result
        return result
    }

    /** [attempt]: 0 for the push itself, then 1, 2, … for the retries. */
    fun decrypt(
        context: Context,
        userId: String,
        deviceId: String,
        roomId: String,
        eventJson: String,
        attempt: Int = 0,
    ): PushDecryptResult {
        if (!available()) return PushDecryptResult.Failure(PushOutcome.NO_NATIVE_LIB)

        val reply = try {
            nativeDecryptPush(
                // Tauri resolves its app data dir to dataDir, not filesDir.
                context.dataDir.absolutePath,
                userId,
                deviceId,
                roomId,
                eventJson,
                attempt,
            )
        } catch (error: Throwable) {
            // Expected while the Megolm key is still in flight, so not an error.
            Log.i(TAG, "Push payload not decryptable: ${error.message}")
            null
        }
        return parseReply(reply)
    }

    /**
     * Kolpak: a word for the app's push journal about the push of [eventId]: that a retry
     * waits for the network, or why retrying stopped ([closing]).
     */
    fun note(
        context: Context,
        userId: String,
        deviceId: String,
        eventId: String,
        text: String,
        closing: Boolean,
    ) {
        if (eventId.isEmpty() || !available()) return
        try {
            nativePushNote(context.dataDir.absolutePath, userId, deviceId, eventId, text, closing)
        } catch (error: Throwable) {
            Log.i(TAG, "Push journal note not written: ${error.message}")
        }
    }

    internal fun parseReply(reply: String?): PushDecryptResult {
        if (reply.isNullOrEmpty()) return PushDecryptResult.Failure(PushOutcome.DECRYPT_FAILED)
        val json = try {
            JSONObject(reply)
        } catch (_: Exception) {
            return PushDecryptResult.Failure(PushOutcome.DECRYPT_FAILED)
        }
        val clear = json.optString("clear")
        if (clear.isNotEmpty()) {
            return PushDecryptResult.Success(clear, json.optString("via").ifEmpty { null })
        }
        // An app library from before the JSON answer returns the clear event itself.
        if (json.has("type") && json.has("content")) return PushDecryptResult.Success(reply)
        val network = json.optString("kind") == "network"
        return PushDecryptResult.Failure(
            if (network) PushOutcome.DECRYPT_FAILED_NETWORK else PushOutcome.DECRYPT_FAILED,
            network,
            json.optString("error").ifEmpty { null },
        )
    }
}
