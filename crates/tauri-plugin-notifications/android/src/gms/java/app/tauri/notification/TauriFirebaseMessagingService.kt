package app.tauri.notification

import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage

/**
 * Kolpak: Firebase's entry point, for pushes from a Sygnal `gcm` app (AI/FCM-SETUP.md). Sygnal
 * sends data messages only, so every push comes through [onMessageReceived], on a worker
 * thread, whether the app runs or not; [NotificationPlugin.handleFcmMessage] does the rest.
 */
class TauriFirebaseMessagingService : FirebaseMessagingService() {

  override fun onNewToken(token: String) {
    super.onNewToken(token)
    NotificationPlugin.instance?.handleNewToken(token)
  }

  override fun onMessageReceived(message: RemoteMessage) {
    super.onMessageReceived(message)
    // Blocks while the notification is built: Firebase keeps the app running until this
    // returns (about ten seconds at most), and the work fits in that.
    NotificationPlugin.handleFcmMessage(this, message.data)
  }
}
