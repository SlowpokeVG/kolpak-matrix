package app.tauri.notification

import android.content.Context

object FcmBridge {
  fun isConfigured(context: Context): Boolean = false

  /** Kolpak: the FOSS flavour has no Firebase at all (see FcmBridge in the gms flavour). */
  fun unavailableReason(context: Context): String? =
    "this is a FOSS build, without Firebase"

  fun fetchToken(onResult: (FcmTokenResult) -> Unit) {
    onResult(FcmTokenResult.Unavailable("FCM is not available in this build"))
  }

  fun deleteToken(onResult: (FcmDeleteResult) -> Unit) {
    onResult(FcmDeleteResult.NotConfigured)
  }
}
