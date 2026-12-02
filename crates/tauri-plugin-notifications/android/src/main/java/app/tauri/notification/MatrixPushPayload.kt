package app.tauri.notification

import org.json.JSONObject

internal object MatrixPushPayload {
    /** The push gateway's counts, as Matrix nests them under `counts`. */
    private val COUNT_KEYS = listOf("unread", "missed_calls")

    fun parse(raw: String): JSONObject? {
        val root = try { JSONObject(raw) } catch (_: Exception) { return null }
        val notification = when (val nested = root.opt("notification")) {
            null -> root
            is JSONObject -> nested
            is String -> try { JSONObject(nested) } catch (_: Exception) { return null }
            else -> return null
        }
        val recipients = mutableSetOf<String>()
        fun add(value: Any?) {
            if (value is String && value.isNotBlank()) recipients.add(value.trim())
        }
        add(root.opt("user_id"))
        add(notification.opt("user_id"))
        val devices = notification.optJSONArray("devices")
        for (index in 0 until (devices?.length() ?: 0)) {
            val data = devices?.optJSONObject(index)?.optJSONObject("data") ?: continue
            add(data.opt("user_id"))
            add(data.optJSONObject("default_payload")?.opt("user_id"))
        }
        if (recipients.size > 1) return null
        recipients.singleOrNull()?.let { notification.put("user_id", it) }
        normalizeFlatPush(notification)
        return notification
    }

    /**
     * Kolpak: an FCM data message as the JSON a UnifiedPush push carries, for
     * [UnifiedPushNotifier.showFromPush] and the webview alike; null when it is not a push
     * for one account.
     */
    fun fromFcmData(data: Map<String, String>): String? =
        parse(JSONObject(data).toString())?.toString()

    /**
     * Kolpak: Sygnal hands Firebase (HTTP v1 API) a flat map of strings (sygnal/gcmpushkin.py,
     * `_build_data`): the pusher's `default_payload` merged in at the top (so `user_id`), the
     * ids, `prio` as "high" or "normal", and the counts as top-level strings (`"unread": "2"`)
     * instead of a `counts` object. A full (not `event_id_only`) push brings its content as
     * `content_*` strings, which stay as they are: no `content` object, so the event is
     * fetched (PushEventFetcher.isIdOnly). The counts go back under `counts` as numbers and
     * "normal" back to Matrix's "low", so the rest reads an FCM push like a UnifiedPush one;
     * a zero unread count (Sygnal 0.17.0 leaves it out, later versions send "0") then still
     * clears the room's notification.
     */
    private fun normalizeFlatPush(notification: JSONObject) {
        if (notification.opt("counts") !is JSONObject) {
            val counts = JSONObject()
            for (key in COUNT_KEYS) {
                val count = when (val value = notification.opt(key)) {
                    is Number -> value.toInt()
                    is String -> value.trim().toIntOrNull()
                    else -> null
                } ?: continue
                counts.put(key, count)
                notification.remove(key)
            }
            if (counts.length() > 0) notification.put("counts", counts)
        }
        if (notification.optString("prio") == "normal") notification.put("prio", "low")
    }
}
