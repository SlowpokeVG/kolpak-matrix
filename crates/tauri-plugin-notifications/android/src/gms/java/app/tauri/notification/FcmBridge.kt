package app.tauri.notification

import android.content.Context
import com.google.android.gms.common.ConnectionResult
import com.google.android.gms.common.GoogleApiAvailabilityLight
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging

object FcmBridge {
  /** The build had google-services.json, so Firebase set up its default app. */
  fun isConfigured(context: Context): Boolean =
    try {
      FirebaseApp.getApps(context).isNotEmpty()
    } catch (_: Exception) {
      false
    }

  /**
   * Kolpak: null when FCM can deliver to this phone: Firebase is configured and Google Play
   * services, which hold FCM's connection, work here. Otherwise why not, in words.
   */
  fun unavailableReason(context: Context): String? {
    if (!isConfigured(context)) {
      return "this build has no Firebase configuration (google-services.json)"
    }
    val status = try {
      GoogleApiAvailabilityLight.getInstance().isGooglePlayServicesAvailable(context)
    } catch (_: Exception) {
      ConnectionResult.SERVICE_MISSING
    }
    return when (status) {
      ConnectionResult.SUCCESS -> null
      ConnectionResult.SERVICE_MISSING, ConnectionResult.SERVICE_INVALID ->
        "Google Play services are not installed on this phone"
      ConnectionResult.SERVICE_DISABLED -> "Google Play services are disabled on this phone"
      ConnectionResult.SERVICE_VERSION_UPDATE_REQUIRED ->
        "Google Play services on this phone need an update"
      ConnectionResult.SERVICE_UPDATING -> "Google Play services are being updated"
      else -> "Google Play services cannot be used (status $status)"
    }
  }

  fun fetchToken(onResult: (FcmTokenResult) -> Unit) {
    try {
      FirebaseMessaging.getInstance().token.addOnCompleteListener { task ->
        onResult(
          if (task.isSuccessful) FcmTokenResult.Success(task.result)
          else FcmTokenResult.Failed("Failed to get FCM token: ${task.exception?.message}")
        )
      }
    } catch (error: Exception) {
      onResult(FcmTokenResult.Unavailable(error.message ?: "Failed to get FCM token"))
    }
  }

  fun deleteToken(onResult: (FcmDeleteResult) -> Unit) {
    try {
      FirebaseMessaging.getInstance().deleteToken().addOnCompleteListener { task ->
        onResult(
          if (task.isSuccessful) FcmDeleteResult.Deleted
          else FcmDeleteResult.Failed("Failed to delete FCM token: ${task.exception?.message}")
        )
      }
    } catch (_: Exception) {
      onResult(FcmDeleteResult.NotConfigured)
    }
  }
}
