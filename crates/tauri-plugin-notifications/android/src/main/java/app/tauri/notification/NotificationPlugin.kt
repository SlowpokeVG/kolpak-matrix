package app.tauri.notification

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.provider.Settings
import android.webkit.WebView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import app.tauri.PermissionState
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.Logger
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import org.unifiedpush.android.connector.UnifiedPush
import java.util.ArrayDeque
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

const val LOCAL_NOTIFICATIONS = "permissionState"
private const val MAX_PENDING_ACTIONS = 32
private const val PUSH_REGISTRATION_TIMEOUT_MS = 30_000L

/** Kolpak: how long an FCM push waits for the main thread to say whether the webview takes it. */
private const val MAIN_THREAD_WAIT_MS = 2_000L

@InvokeArg
class PluginConfig {
  var icon: String? = null
  var sound: String? = null
  var iconColor: String? = null
  var actionTypes: List<ActionType>? = null
}

@InvokeArg
class BatchArgs {
  lateinit var notifications: List<Notification>
}

@InvokeArg
class CancelArgs {
  lateinit var notifications: List<Int>
}

@InvokeArg
class NotificationAction {
  lateinit var id: String
  var title: String? = null
  var input: Boolean? = null
}

@InvokeArg
class ActionType {
  lateinit var id: String
  lateinit var actions: List<NotificationAction>
}

@InvokeArg
class RegisterActionTypesArgs {
  lateinit var types: List<ActionType>
}

@InvokeArg
class RegisterPushArgs {
  var vapid: String? = null
  var provider: String? = null
  var embeddedGatewayUrl: String? = null
  /** Stored so a cold push knows which account to decrypt against. */
  var userId: String? = null
  var deviceId: String? = null
}

@InvokeArg
class SetClickListenerActiveArgs {
  var active: Boolean = false
}

@InvokeArg
class SetActionListenerActiveArgs {
  var active: Boolean = false
}

@InvokeArg
class SetPushMessageListenerActiveArgs {
  var active: Boolean = false
}

@InvokeArg
class SetEncryptedContentAllowedArgs {
  var allowed: Boolean = false
}

@InvokeArg
class DistributorArgs {
  var distributor: String? = null
}

@InvokeArg
class ActiveNotification {
  var id: Int = 0
  var tag: String? = null
}

@InvokeArg
class RemoveActiveArgs {
  var notifications: List<ActiveNotification> = listOf()
}

@TauriPlugin(
  permissions = [
    Permission(strings = [Manifest.permission.POST_NOTIFICATIONS], alias = "permissionState")
  ]
)
class NotificationPlugin(private val activity: Activity): Plugin(activity) {
  private var webView: WebView? = null
  private lateinit var manager: TauriNotificationManager
  private lateinit var notificationManager: NotificationManager
  private lateinit var notificationStorage: NotificationStorage
  private var channelManager = ChannelManager(activity)

  private data class PushRegistration(
    val vapid: String?,
    val provider: String,
    val embeddedGatewayUrl: String?,
    val instance: String?,
    var distributor: String?,
    var phase: PushRegistrationPhase,
    val invoke: Invoke,
    val generation: Long,
    /** Kolpak: the transport in use when the registration began. */
    val previousProvider: String?,
    var timeout: Runnable? = null,
    var embeddedPreviousRegistration: UnifiedPushStateStore.Registration? = null,
  )

  private enum class PushRegistrationPhase { PERMISSION, DISTRIBUTOR, UNIFIED_PUSH, FCM, EMBEDDED }

  private var pendingPushRegistration: PushRegistration? = null
  private val mainHandler = Handler(Looper.getMainLooper())
  private var fcmToken: String? = null
  private val unifiedPushState = UnifiedPushStateStore(activity)
  private var unifiedPushGeneration = 0L


  // Click listener tracking for cold-start support
  private var hasClickedListener = false
  private var pendingNotificationClick: JSObject? = null
  private var hasActionListener = false
  private val pendingNotificationActions = ArrayDeque<JSObject>()

  // Push-message listener readiness: UnifiedPushReceiver always posts the
  // native notification itself; the JS "push-message" event is emitted only
  // once a listener has attached.
  private var hasPushMessageListener = false

  // onNewIntent can fire before load() during a cold start triggered
  // by a notification tap (Android delivers the launch intent via
  // both onCreate's activity.intent AND onNewIntent in certain launch
  // modes; if Tauri's PluginManager hasn't called load() yet,
  // `manager` is uninitialized and the original code crashed with
  // `lateinit property manager has not been initialized`). Buffer the
  // intent and drain in load() instead.
  private var pendingIntent: Intent? = null

  companion object {
    var instance: NotificationPlugin? = null

    const val EMBEDDED_DISTRIBUTOR = "embedded-websocket"

    /** Kolpak: starts the rejection of an "fcm" registration that FCM cannot serve here. */
    const val FCM_UNAVAILABLE = "Native push (FCM) is unavailable"

    private const val MAIN_PENDING = 0
    private const val MAIN_TAKEN = 1
    private const val MAIN_ABANDONED = 2

    /**
     * Kolpak: an FCM data message (TauriFirebaseMessagingService, gms builds), handled like a
     * UnifiedPush push (UnifiedPushReceiver.onMessage). Sygnal's flat string map becomes the
     * JSON a UnifiedPush push carries first ([MatrixPushPayload.fromFcmData]). While the app
     * is on screen the webview takes it; otherwise the native path posts it, here, and offers
     * it to the webview only when it could say no more than "Encrypted message". A push for a
     * token this device no longer delivers with (another transport took over) is dropped.
     *
     * Blocks while the notification is built: call it on the message's own worker thread.
     */
    fun handleFcmMessage(context: Context, data: Map<String, String>) {
      if (!BuildConfig.ENABLE_PUSH_NOTIFICATIONS || data.isEmpty()) return
      if (UnifiedPushStateStore(context).activeProvider != "fcm") return
      val body = MatrixPushPayload.fromFcmData(data) ?: return
      val toWebview = askMainThread {
        val plugin = instance
        plugin != null && plugin.canDeliverPushToWebview() && plugin.isAppOnScreen() &&
          plugin.onFcmMessage(body)
      }
      if (toWebview) return
      val shown = try {
        UnifiedPushNotifier.showFromPush(context.applicationContext, body)
      } catch (error: Exception) {
        Logger.error(Logger.tags(TAG), "Could not show an FCM push", error)
        return
      }
      if (shown == UnifiedPushNotifier.Shown.PLACEHOLDER) {
        Handler(Looper.getMainLooper()).post {
          runCatching { instance?.takeIf { it.canDeliverPushToWebview() }?.onFcmMessage(body) }
        }
      }
    }

    /**
     * Kolpak: runs [block] on the main thread, where the plugin's webview state lives, and
     * waits for its answer. False when the main thread does not get to it within
     * [MAIN_THREAD_WAIT_MS]; the block is then skipped, so the webview and the native path
     * do not both take the push.
     */
    private fun askMainThread(block: () -> Boolean): Boolean {
      if (Looper.myLooper() == Looper.getMainLooper()) return runCatching(block).getOrDefault(false)
      val state = AtomicInteger(MAIN_PENDING)
      val answer = AtomicBoolean(false)
      val done = CountDownLatch(1)
      Handler(Looper.getMainLooper()).post {
        if (!state.compareAndSet(MAIN_PENDING, MAIN_TAKEN)) return@post
        try {
          answer.set(block())
        } catch (_: Exception) {
        } finally {
          done.countDown()
        }
      }
      if (done.await(MAIN_THREAD_WAIT_MS, TimeUnit.MILLISECONDS)) return answer.get()
      if (state.compareAndSet(MAIN_PENDING, MAIN_ABANDONED)) return false
      // The main thread started on it just now; it only hands a string to the webview.
      return done.await(MAIN_THREAD_WAIT_MS, TimeUnit.MILLISECONDS) && answer.get()
    }

    fun triggerNotification(notification: Notification, source: String = "local") {
      val data = JSObject()
      data.put("source", source)
      data.put("id", notification.id)
      notification.title?.let { data.put("title", it) }
      notification.body?.let { data.put("body", it) }
      notification.largeBody?.let { data.put("largeBody", it) }
      notification.summary?.let { data.put("summary", it) }
      notification.sound?.let { data.put("sound", it) }
      notification.actionTypeId?.let { data.put("actionTypeId", it) }
      notification.group?.let { data.put("group", it) }
      notification.channelId?.let { data.put("channelId", it) }
      if (notification.isGroupSummary) data.put("groupSummary", true)
      if (notification.isOngoing) data.put("ongoing", true)
      if (notification.isAutoCancel) data.put("autoCancel", true)
      notification.silent?.let { data.put("silent", it) }
      notification.extra?.let { data.put("extra", it) }
      notification.inboxLines?.let { data.put("inboxLines", JSArray(it)) }
      notification.attachments?.let { attachments ->
        val arr = JSArray()
        for (att in attachments) {
          val obj = JSObject()
          att.id?.let { obj.put("id", it) }
          att.url?.let { obj.put("url", it) }
          arr.put(obj)
        }
        data.put("attachments", arr)
      }
      instance?.trigger("notification", data)
    }
  }

  override fun load(webView: WebView) {
    instance = this

    super.load(webView)
    this.webView = webView
    notificationStorage = NotificationStorage(activity, jsonMapper())
    
    val manager = TauriNotificationManager(
      notificationStorage,
      activity,
      activity,
      getConfig(PluginConfig::class.java)
    )
    manager.createNotificationChannel()
    
    this.manager = manager
    getConfig(PluginConfig::class.java)?.actionTypes?.let { notificationStorage.writeActionGroup(it) }
    
    notificationManager = activity.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager

    val intent = activity.intent
    intent?.let {
      onIntent(it)
    }
    // Drain any intent that arrived via onNewIntent before load() ran.
    pendingIntent?.let {
      pendingIntent = null
      // Skip if onIntent(activity.intent) above already handled the
      // same intent — comparing by reference is the cheapest dedup
      // (Tauri's TauriActivity calls setIntent() in onNewIntent, so
      // activity.intent points at the same Intent instance).
      if (it !== intent) onIntent(it)
    }
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    if (!::manager.isInitialized) {
      Logger.debug(
        Logger.tags(TAG),
        "onNewIntent fired before plugin load(); buffering until init"
      )
      pendingIntent = intent
      return
    }
    onIntent(intent)
  }

  override fun onDestroy() {
    pendingPushRegistration?.let { registration ->
      if (registration.phase == PushRegistrationPhase.UNIFIED_PUSH ||
        registration.phase == PushRegistrationPhase.DISTRIBUTOR) retireUnifiedPush(registration.instance)
    }
    finishPushRegistrationError("Notification plugin destroyed during push registration")
    if (instance === this) instance = null
    super.onDestroy()
  }

  fun onIntent(intent: Intent) {
    Logger.debug(Logger.tags(TAG), "onIntent called - action: ${intent.action}, extras: ${intent.extras?.keySet()}")

    // Handle local notification click (requires ACTION_MAIN)
    if (Intent.ACTION_MAIN == intent.action) {
      val dataJson = manager.handleNotificationActionPerformed(intent, notificationStorage)
      if (dataJson != null) {
        when (dataJson.getString("actionId")) {
          DEFAULT_PRESS_ACTION -> {
            triggerActionPerformed(dataJson)
            triggerNotificationClicked(
              intent.getIntExtra(NOTIFICATION_INTENT_KEY, -1),
              extractLocalNotificationData(intent)
            )
          }
          "dismiss" -> triggerActionPerformed(dataJson)
          else -> triggerActionPerformed(dataJson)
        }
        return
      }
    }

    // Handle push notification click (Firebase background notification)
    // Firebase may use different actions, so check for push data regardless of action
    val pushData = extractPushNotificationData(intent)
    if (pushData != null) {
      Logger.debug(Logger.tags(TAG), "Push notification clicked with data: $pushData")
      triggerNotificationClicked(-1, pushData)
    }
  }

  private fun extractLocalNotificationData(intent: Intent): JSObject? {
    val notificationJson = intent.getStringExtra(NOTIFICATION_OBJ_INTENT_KEY) ?: return null
    return try {
      val notification = JSObject(notificationJson)
      if (notification.has("extra")) notification.getJSObject("extra") else null
    } catch (e: Exception) {
      Logger.error(Logger.tags(TAG), "Failed to extract local notification data: ${e.message}", e)
      null
    }
  }

  private fun extractPushNotificationData(intent: Intent): JSObject? {
    val extras = intent.extras ?: return null
    // Skip if no extras or if it's a regular app launch
    if (extras.isEmpty) return null

    Logger.debug(Logger.tags(TAG), "extractPushNotificationData - all extras: ${extras.keySet().map { "$it=${extras.getString(it)}" }}")

    // Filter out system/internal keys, keep user data
    val data = JSObject()
    for (key in extras.keySet()) {
      // Skip Android/Firebase internal keys
      if (key.startsWith("android.") || key.startsWith("google.") ||
          key.startsWith("gcm.") || key == "from" || key == "collapse_key") continue
      extras.getString(key)?.let { data.put(key, it) }
    }
    Logger.debug(Logger.tags(TAG), "extractPushNotificationData - filtered data length: ${data.length()}")
    return if (data.length() > 0) data else null
  }

  private fun triggerNotificationClicked(id: Int, data: JSObject?) {
    val clickedData = JSObject()
    clickedData.put("id", id)
    if (data != null) {
      clickedData.put("data", data)
    }

    Logger.debug(Logger.tags(TAG), "triggerNotificationClicked - id: $id, hasClickedListener: $hasClickedListener, data: $data")

    if (hasClickedListener) {
      trigger("notificationClicked", clickedData)
    } else {
      Logger.debug(Logger.tags(TAG), "No click listener, storing as pending")
      pendingNotificationClick = clickedData
    }
  }

  private fun triggerActionPerformed(data: JSObject) {
    if (hasActionListener) {
      trigger("actionPerformed", data)
    } else {
      if (pendingNotificationActions.size >= MAX_PENDING_ACTIONS) pendingNotificationActions.removeFirst()
      pendingNotificationActions.add(data)
    }
  }

  @Command
  fun show(invoke: Invoke) {
    val notification = invoke.parseArgs(Notification::class.java)
    notification.sourceJson = invoke.getRawArgs()

    val id = manager.schedule(notification)
    if (notification.schedule != null) {
      notificationStorage.appendNotifications(listOf(notification))
    }

    invoke.resolveObject(id)
  }

  @Command
  fun batch(invoke: Invoke) {
    val args = invoke.parseArgs(BatchArgs::class.java)
    val mapper = jsonMapper()
    for (notification in args.notifications) {
      notification.sourceJson = mapper.writeValueAsString(notification)
    }

    val ids = manager.schedule(args.notifications)
    notificationStorage.appendNotifications(args.notifications)

    invoke.resolveObject(ids)
  }

  @Command
  fun cancel(invoke: Invoke) {
    val args = invoke.parseArgs(CancelArgs::class.java)
    manager.cancel(args.notifications)
    invoke.resolve()
  }

  @Command
  fun cancelAll(invoke: Invoke) {
    val ids = notificationStorage.getSavedNotificationIds().mapNotNull { it.toIntOrNull() }
    manager.cancel(ids)
    invoke.resolve()
  }

  @Command
  fun removeActive(invoke: Invoke) {
    val args = invoke.parseArgs(RemoveActiveArgs::class.java)

    if (args.notifications.isEmpty()) {
      notificationManager.cancelAll()
      invoke.resolve()
    } else {
      for (notification in args.notifications) {
        if (notification.tag == null) {
          notificationManager.cancel(notification.id)
        } else {
          notificationManager.cancel(notification.tag, notification.id)
        }
      }
      invoke.resolve()
    }
  }

  @Command
  fun getPending(invoke: Invoke) {
    val notifications = notificationStorage.getSavedNotifications()
    val result = Notification.buildNotificationPendingList(notifications)
    invoke.resolveObject(result)
  }

  @Command
  fun registerActionTypes(invoke: Invoke) {
    val args = invoke.parseArgs(RegisterActionTypesArgs::class.java)
    notificationStorage.writeActionGroup(args.types)
    invoke.resolve()
  }

  @SuppressLint("ObsoleteSdkInt")
  @Command
  fun getActive(invoke: Invoke) {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
      val result = Notification.buildNotificationActiveList(notificationManager.activeNotifications)
      invoke.resolveObject(result)
    } else {
      invoke.resolveObject(emptyList<ActiveNotificationInfo>())
    }
  }

  @Command
  fun createChannel(invoke: Invoke) {
    channelManager.createChannel(invoke)
  }

  @Command
  fun deleteChannel(invoke: Invoke) {
    channelManager.deleteChannel(invoke)
  }

  @Command
  fun listChannels(invoke: Invoke) {
    channelManager.listChannels(invoke)
  }

  @Command
  override fun checkPermissions(invoke: Invoke) {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
      val permissionsResultJSON = JSObject()
      permissionsResultJSON.put("permissionState", getPermissionState())
      invoke.resolve(permissionsResultJSON)
    } else {
      super.checkPermissions(invoke)
    }
  }

  @Command
  override fun requestPermissions(invoke: Invoke) {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
      permissionState(invoke)
    } else {
      if (getPermissionState(LOCAL_NOTIFICATIONS) !== PermissionState.GRANTED) {
        requestPermissionForAlias(LOCAL_NOTIFICATIONS, invoke, "permissionsCallback")
      }
    }
  }

  @Command
  fun registerForPushNotifications(invoke: Invoke) {
    if (!BuildConfig.ENABLE_PUSH_NOTIFICATIONS) {
      invoke.reject("Push notifications are disabled in this build")
      return
    }

    val args = invoke.parseArgs(RegisterPushArgs::class.java)
    val requestedVapid = args.vapid
    val provider = args.provider ?: "auto"
    if (provider !in setOf("auto", "fcm", "unifiedpush", "embedded")) {
      invoke.reject("Unknown push provider: $provider")
      return
    }
    pendingPushRegistration?.let { registration ->
      invoke.reject("Push registration already in progress")
      return
    }
    // Switching between transports is a re-registration rather than a conflict: the one that
    // registers last becomes the active provider.
    val distributor = if (provider == "fcm") null else UnifiedPush.getSavedDistributor(activity)
    val previousProvider = unifiedPushState.activeProvider

    args.userId?.takeIf { it.isNotEmpty() }?.let { unifiedPushState.pushUserId = it }
    args.deviceId?.takeIf { it.isNotEmpty() }?.let { unifiedPushState.pushDeviceId = it }

    pendingPushRegistration = PushRegistration(
      requestedVapid,
      provider,
      args.embeddedGatewayUrl,
      unifiedPushState.instanceForRegistration(),
      distributor,
      PushRegistrationPhase.PERMISSION,
      invoke,
      ++unifiedPushGeneration,
      previousProvider,
    )
    schedulePushRegistrationTimeout()

    // First check if notifications are enabled
    if (!manager.areNotificationsEnabled()) {
      // Request permissions first
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        if (getPermissionState(LOCAL_NOTIFICATIONS) !== PermissionState.GRANTED) {
          try {
            requestPermissionForAlias(LOCAL_NOTIFICATIONS, invoke, "pushPermissionsCallback")
          } catch (error: Exception) {
            finishPushRegistrationError(error.message ?: "Failed to request notification permissions")
          }
          return
        }
      } else {
        finishPushRegistrationError("Notification permissions not granted")
        return
      }
    }

    proceedPushRegistration()
  }

  private fun proceedPushRegistration() {
    val registration = pendingPushRegistration ?: return
    val webPushVapid = registration.vapid
    // Re-read: the saved distributor may be gone, in which case register() sends
    // no broadcast and we'd wait out the timeout. Fall through to selection.
    if (registration.provider == "fcm") {
      // Kolpak: Firebase's registration token whenever FCM can deliver here (Firebase in the
      // build, Google Play services on the phone): the pushkey of an `http` pusher for a
      // Sygnal `gcm` app (AI/FCM-SETUP.md). The answer has no p256dh/auth, so the webview
      // registers that pusher, not a Web Push one.
      val fcmUnavailable = FcmBridge.unavailableReason(activity)
      if (fcmUnavailable == null) {
        registration.phase = PushRegistrationPhase.FCM
        getFirebaseToken(registration)
        return
      }
      // Without a Firebase configuration, UnifiedPush's embedded FCM distributor below, when
      // the build has it (gms flavour). Otherwise nothing can answer: say why at once rather
      // than after the registration timeout.
      if (FcmBridge.isConfigured(activity) || !hasEmbeddedFcmDistributor()) {
        finishPushRegistrationError("$FCM_UNAVAILABLE: $fcmUnavailable")
        return
      }
      registration.phase = PushRegistrationPhase.UNIFIED_PUSH
      registration.distributor = activity.packageName
      try {
        // The embedded FCM distributor needs no google-services.json: it takes a VAPID key at
        // runtime and gives a Web Push endpoint through FCM, for a `webpush` app at the push
        // gateway (or MSC4174), not the token a Sygnal `gcm` app needs.
        UnifiedPush.saveDistributor(activity, activity.packageName)
        UnifiedPush.register(
          activity,
          registration.instance!!,
          vapid = webPushVapid,
          keyManager = CachedKeyManager.getInstance(activity),
        )
      } catch (error: Exception) {
        finishPushRegistrationError(error.message ?: "Native push registration failed")
      }
      return
    }

    // Checked before any installed distributor: the user asked for this one explicitly.
    if (registration.provider == "embedded" ||
      (registration.provider != "fcm" && unifiedPushState.useEmbeddedDistributor)) {
      if (!startEmbeddedPushRegistration(registration)) {
        finishPushRegistrationError(
          "The built-in distributor needs a gateway; set the built-in distributor server first"
        )
      }
      return
    }

    val savedDistributor =
      if (registration.provider == "fcm") null else UnifiedPush.getSavedDistributor(activity)
    registration.distributor = savedDistributor
    if (registration.provider != "fcm" && savedDistributor != null) {
      registration.phase = PushRegistrationPhase.UNIFIED_PUSH
      try {
        UnifiedPush.register(activity, registration.instance!!, vapid = webPushVapid, keyManager = CachedKeyManager.getInstance(activity))
      } catch (error: Exception) {
        finishPushRegistrationError(error.message ?: "UnifiedPush registration failed")
      }
      return
    }

    if (webPushVapid != null && (registration.provider == "unifiedpush" || registration.provider == "auto")) {
      registration.phase = PushRegistrationPhase.DISTRIBUTOR
      try {
        UnifiedPush.tryUseCurrentOrDefaultDistributor(activity) { success ->
          if (pendingPushRegistration !== registration) return@tryUseCurrentOrDefaultDistributor
          if (!success) {
            finishPushRegistrationError("No UnifiedPush distributor available")
            return@tryUseCurrentOrDefaultDistributor
          }
          try {
            registration.distributor = UnifiedPush.getSavedDistributor(activity)
            registration.phase = PushRegistrationPhase.UNIFIED_PUSH
            UnifiedPush.register(activity, registration.instance!!, vapid = webPushVapid, keyManager = CachedKeyManager.getInstance(activity))
          } catch (error: Exception) {
            finishPushRegistrationError(error.message ?: "UnifiedPush registration failed")
          }
        }
      } catch (error: Exception) {
        finishPushRegistrationError(error.message ?: "UnifiedPush registration failed")
      }
      return
    }

    if (registration.provider != "fcm" && UnifiedPush.getSavedDistributor(activity) != null) {
      registration.phase = PushRegistrationPhase.UNIFIED_PUSH
      try {
        UnifiedPush.register(activity, registration.instance!!, keyManager = CachedKeyManager.getInstance(activity))
      } catch (error: Exception) {
        finishPushRegistrationError(error.message ?: "UnifiedPush registration failed")
      }
      return
    }

    if (registration.provider == "unifiedpush" || registration.provider == "embedded") {
      if (!startEmbeddedPushRegistration(registration)) {
        finishPushRegistrationError("No UnifiedPush distributor available")
      }
      return
    }

    fcmToken?.let {
      retireForFcm()
      unifiedPushState.activeProvider = "fcm"
      val result = JSObject()
      result.put("deviceToken", it)
      finishPushRegistrationSuccess(result)
      return
    }

    // No Firebase config, or no Google Play services: FCM can never resolve, so skip the
    // token timeout.
    if (FcmBridge.unavailableReason(activity) != null && startEmbeddedPushRegistration(registration)) return

    registration.phase = PushRegistrationPhase.FCM
    getFirebaseToken(registration)
  }

  /** Kolpak: UnifiedPush's embedded FCM distributor is in the build: our own package answers as one. */
  private fun hasEmbeddedFcmDistributor(): Boolean =
    try {
      UnifiedPush.getDistributors(activity).contains(activity.packageName)
    } catch (_: Exception) {
      false
    }

  /**
   * Kolpak: FCM takes over from whatever delivered before. The built-in distributor's socket
   * stops, and the "Background connection" notification with it; its topic is kept (the rest
   * of its state is not), so going back to it reuses the same endpoint without replaying what
   * came meanwhile. An installed distributor drops our registration. The webview removes
   * their pushers from the homeserver.
   */
  private fun retireForFcm() {
    EmbeddedPushService.stop(activity)
    when (unifiedPushState.activeProvider) {
      "unifiedpush" -> retireUnifiedPush(unifiedPushState.activeInstance ?: UnifiedPushStateStore.INSTANCE)
      "embedded" -> unifiedPushState.clearRegistration(keepEmbeddedTopic = true)
    }
  }

  /**
   * Kolpak: whether FCM can deliver here (Firebase in the build, Google Play services on the
   * phone), and why not. The webview's "Auto" transport uses FCM when it can, and UnifiedPush
   * (the built-in distributor or a distributor app) otherwise.
   */
  @Command
  fun isFcmAvailable(invoke: Invoke) {
    val reason = if (BuildConfig.ENABLE_PUSH_NOTIFICATIONS) {
      FcmBridge.unavailableReason(activity)
    } else {
      "push notifications are disabled in this build"
    }
    val result = JSObject()
    result.put("available", reason == null)
    reason?.let { result.put("reason", it) }
    invoke.resolve(result)
  }

  /** Returns false when no gateway is configured, leaving the caller to report why. */
  private fun startEmbeddedPushRegistration(registration: PushRegistration): Boolean {
    val gateway = EmbeddedPushEndpoint.normalizeGateway(registration.embeddedGatewayUrl)
      ?: return false

    val savedTopic = unifiedPushState.embeddedTopic?.takeIf { EmbeddedPushEndpoint.isValidTopic(it) }
    val topic = savedTopic ?: EmbeddedPushEndpoint.generateTopic()
    val endpoint = EmbeddedPushEndpoint.endpointUrl(gateway, topic) ?: return false

    // A gateway relays the body untouched, so the homeserver must encrypt to us directly.
    val keys = EmbeddedWebPushKeys.publicKeys(activity)

    registration.phase = PushRegistrationPhase.EMBEDDED
    registration.embeddedPreviousRegistration = unifiedPushState.snapshotRegistration()
    unifiedPushState.embeddedTopic = topic
    unifiedPushState.endpoint = endpoint
    unifiedPushState.prepareEmbeddedReplay(endpoint, savedTopic == null)
    unifiedPushState.p256dh = keys?.p256dh
    unifiedPushState.auth = keys?.auth
    unifiedPushState.distributor = EMBEDDED_DISTRIBUTOR
    unifiedPushState.activeProvider = "embedded"
    unifiedPushState.activeInstance = UnifiedPushStateStore.INSTANCE

    EmbeddedPushService.start(activity)
    return true
  }

  internal fun onEmbeddedPushReady(endpoint: String) {
    val registration = pendingPushRegistration ?: return
    if (registration.phase != PushRegistrationPhase.EMBEDDED ||
        unifiedPushState.activeProvider != "embedded" ||
        unifiedPushState.endpoint != endpoint) return

    val p256dh = unifiedPushState.p256dh
    val auth = unifiedPushState.auth
    triggerUnifiedPushToken(
      endpoint,
      p256dh,
      auth,
      if (p256dh == null || auth == null) "direct" else "webpush",
    )

    val result = JSObject()
    result.put("deviceToken", endpoint)
    if (p256dh != null && auth != null) {
      result.put("p256dh", p256dh)
      result.put("auth", auth)
    }
    result.put("instance", UnifiedPushStateStore.INSTANCE)
    result.put("distributor", EMBEDDED_DISTRIBUTOR)
    finishPushRegistrationSuccess(result)
  }

  @Command
  fun unregisterForPushNotifications(invoke: Invoke) {
    if (!BuildConfig.ENABLE_PUSH_NOTIFICATIONS) {
      invoke.reject("Push notifications are disabled in this build")
      return
    }

    val pendingEmbeddedPush = pendingPushRegistration?.takeIf {
      it.phase == PushRegistrationPhase.EMBEDDED
    }
    val pendingUnifiedPush = pendingPushRegistration?.takeIf {
      it.phase == PushRegistrationPhase.UNIFIED_PUSH || it.phase == PushRegistrationPhase.DISTRIBUTOR
    }
    val instanceToUnregister = pendingUnifiedPush?.instance ?: unifiedPushState.activeInstance ?: UnifiedPushStateStore.INSTANCE
    finishPushRegistrationError("Push registration cancelled by unregister", restoreEmbeddedRegistration = false)
    EmbeddedPushService.stop(activity)

    if (pendingEmbeddedPush != null) {
      invoke.resolve()
      return
    }

    if (unifiedPushState.activeProvider == "embedded") {
      unifiedPushState.clearRegistration(clearProvider = true)
      invoke.resolve()
      return
    }

    if (pendingUnifiedPush != null || unifiedPushState.activeProvider == "unifiedpush") {
      try {
        retireUnifiedPush(instanceToUnregister)
      } catch (error: Exception) {
        invoke.reject(error.message ?: "Failed to unregister UnifiedPush")
        return
      }
      unifiedPushState.activeProvider = null
      invoke.resolve()
      return
    }

    FcmBridge.deleteToken { result ->
      if (result is FcmDeleteResult.Failed) {
        invoke.reject(result.message)
        return@deleteToken
      }
      fcmToken = null
      if (unifiedPushState.activeProvider == "fcm") unifiedPushState.activeProvider = null
      invoke.resolve()
    }
  }

  @PermissionCallback
  private fun pushPermissionsCallback(invoke: Invoke) {
    val registration = pendingPushRegistration
    if (registration?.phase != PushRegistrationPhase.PERMISSION) {
      return
    }
    if (!manager.areNotificationsEnabled()) {
      finishPushRegistrationError("Notification permissions denied")
      return
    }

    proceedPushRegistration()
  }

  @Command
  fun listDistributors(invoke: Invoke) {
    val distributors = UnifiedPush.getDistributors(activity)
    val result = JSObject()
    val arr = JSArray()
    // Our own package here is the embedded-FCM distributor: UnifiedPush delivery that
    // still goes through Google, duplicating the native transport. Not offered, so
    // choosing UnifiedPush means no Google either way.
    distributors.filter { it != activity.packageName }.forEach { arr.put(it) }
    arr.put(EMBEDDED_DISTRIBUTOR)
    result.put("distributors", arr)
    invoke.resolve(result)
  }

  @Command
  fun setDistributor(invoke: Invoke) {
    val args = invoke.parseArgs(DistributorArgs::class.java)
    val distributor = args.distributor
    if (distributor == null) {
      invoke.reject("Distributor parameter is required")
      return
    }
    if (pendingPushRegistration != null) {
      // Cancel the in-flight registration so the switch isn't blocked.
      finishPushRegistrationError("Superseded by distributor change")
    }
    if (distributor == EMBEDDED_DISTRIBUTOR) {
      unifiedPushGeneration++
      unifiedPushState.clearRegistration()
      unifiedPushState.activeProvider = null
      unifiedPushState.useEmbeddedDistributor = true
      // Drop any installed distributor, or it wins the next registration.
      try {
        UnifiedPush.unregister(activity, UnifiedPushStateStore.INSTANCE, CachedKeyManager.getInstance(activity))
      } catch (_: Exception) {
      }
      unifiedPushState.ensureExplicitInstance()
      invoke.resolve()
      return
    }
    // The socket outlives the selection otherwise: a foreground service and its
    // ongoing notification, delivering to an endpoint nothing is registered against.
    unifiedPushState.useEmbeddedDistributor = false
    EmbeddedPushService.stop(activity)

    val distributorChanged = UnifiedPush.getSavedDistributor(activity) != distributor
    if (distributorChanged) {
      // saveDistributor already replaces the previous primary. Unregistering
      // here would also wipe it, since unregister() drops every distributor
      // once the last instance is removed.
      unifiedPushGeneration++
      if (unifiedPushState.activeProvider in setOf("unifiedpush", "embedded")) {
        unifiedPushState.activeProvider = null
      }
      unifiedPushState.clearRegistration()
    }
    UnifiedPush.saveDistributor(activity, distributor)
    if (distributorChanged) unifiedPushState.ensureExplicitInstance()
    invoke.resolve()
  }

  @Command
  fun setToken(invoke: Invoke) {
    invoke.resolve()
  }

  fun onUnifiedPushNewEndpoint(endpoint: String, p256dh: String?, auth: String?, instance: String) {
    val registration = pendingPushRegistration
    if (registration?.phase != PushRegistrationPhase.UNIFIED_PUSH ||
      registration.generation != unifiedPushGeneration || instance != registration.instance) {
      // Endpoint rotated outside a registration: keep the cache fresh.
      if (pendingPushRegistration == null &&
        unifiedPushState.activeProvider == "unifiedpush" &&
        instance == (unifiedPushState.activeInstance ?: UnifiedPushStateStore.INSTANCE)
      ) {
        unifiedPushState.endpoint = endpoint
        unifiedPushState.p256dh = p256dh
        unifiedPushState.auth = auth
        unifiedPushState.distributor = UnifiedPush.getSavedDistributor(activity)
        triggerUnifiedPushToken(endpoint, p256dh, auth, if (p256dh == null) "direct" else "webpush")
      }
      return
    }
    unifiedPushState.setUnifiedPushActive()
    unifiedPushState.endpoint = endpoint
    unifiedPushState.activeInstance = registration.instance
    unifiedPushState.p256dh = p256dh
    unifiedPushState.auth = auth
    unifiedPushState.distributor = registration.distributor ?: UnifiedPush.getSavedDistributor(activity)
    unifiedPushState.vapid = registration.vapid
    val result = JSObject()
    result.put("deviceToken", endpoint)
    result.put("instance", UnifiedPushStateStore.INSTANCE)
    p256dh?.let { result.put("p256dh", it) }
    auth?.let { result.put("auth", it) }
    finishPushRegistrationSuccess(result)

    triggerUnifiedPushToken(endpoint, p256dh, auth, if (registration.vapid == null) "direct" else "webpush")
  }

  fun onUnifiedPushRegistrationFailed(reason: String?, instance: String) {
    val registration = pendingPushRegistration
    if (registration?.phase != PushRegistrationPhase.UNIFIED_PUSH ||
      registration.generation != unifiedPushGeneration || instance != registration.instance) return
    finishPushRegistrationError(reason ?: "UnifiedPush registration failed")
  }

  fun onUnifiedPushUnregistered(instance: String) {
  }

  fun onUnifiedPushTemporaryUnavailable(instance: String) {
    // Temporary distributor loss is nonterminal; endpoint/failure/timeout settles registration.
  }

  fun onNotificationDismissed(id: Int) {
    val notification = JSObject()
    notification.put("id", id)
    val action = JSObject()
    action.put("actionId", "dismiss")
    action.put("notification", notification)
    triggerActionPerformed(action)
  }

  /**
   * Kolpak: whether a push can go to the webview, which then posts the notification itself:
   * its push-message listener is attached and its activity is alive (the process can outlive
   * the activity while a foreground service runs; a dead webview would swallow the push).
   */
  fun canDeliverPushToWebview(): Boolean =
    hasPushMessageListener && !activity.isFinishing && !activity.isDestroyed

  /**
   * Kolpak: the app is on screen (picture in picture included), so its webview runs at full
   * speed. In the background it barely runs, and the native push path posts instead.
   */
  fun isAppOnScreen(): Boolean =
    (activity as? LifecycleOwner)?.lifecycle?.currentState?.isAtLeast(Lifecycle.State.STARTED) == true

  fun onUnifiedPushMessage(content: String, instance: String): Boolean {
    if (instance != unifiedPushState.activeInstance) return false
    if (unifiedPushState.activeProvider !in setOf("unifiedpush", "embedded")) return false
    if (!hasPushMessageListener) {
      // UnifiedPushReceiver already posted the native notification; without a
      // JS push-message listener attached yet, the event would be lost, so
      // drop it and let the native post stand.
      return false
    }
    val data = JSObject()
    data.put("message", content)
    data.put("transport", "unifiedpush")
    data.put("instance", "default")
    trigger("push-message", data)
    return true
  }

  /**
   * Kolpak: an FCM push for the webview's push-message listener, in the form a UnifiedPush one
   * has (see [handleFcmMessage]). False when FCM is not this device's transport or nothing
   * listens.
   */
  fun onFcmMessage(content: String): Boolean {
    if (unifiedPushState.activeProvider != "fcm" || !hasPushMessageListener) return false
    val data = JSObject()
    data.put("message", content)
    data.put("transport", "fcm")
    data.put("instance", UnifiedPushStateStore.INSTANCE)
    trigger("push-message", data)
    return true
  }

  private fun triggerUnifiedPushToken(endpoint: String, p256dh: String?, auth: String?, mode: String) {
    val data = JSObject()
    data.put("token", endpoint)
    data.put("provider", "unifiedpush")
    data.put("instance", UnifiedPushStateStore.INSTANCE)
    data.put("mode", mode)
    p256dh?.let { data.put("p256dh", it) }
    auth?.let { data.put("auth", it) }
    trigger("push-token", data)
  }

  private fun getFirebaseToken(registration: PushRegistration) {
    if (!BuildConfig.ENABLE_PUSH_NOTIFICATIONS) {
      finishPushRegistrationError("Push notifications are disabled in this build")
      return
    }

    FcmBridge.fetchToken { outcome ->
      if (outcome is FcmTokenResult.Unavailable) {
        finishPushRegistrationError(outcome.message)
        return@fetchToken
      }
      if (pendingPushRegistration !== registration || registration.phase != PushRegistrationPhase.FCM) {
        return@fetchToken
      }
      if (outcome is FcmTokenResult.Failed) {
        val errorData = JSObject()
        errorData.put("message", outcome.message)
        trigger("push-error", errorData)
        finishPushRegistrationError(outcome.message)
        return@fetchToken
      }
      if (outcome is FcmTokenResult.Success) {
        fcmToken = outcome.token
        retireForFcm()
        unifiedPushState.activeProvider = "fcm"
        val result = JSObject()
        result.put("deviceToken", outcome.token)
        finishPushRegistrationSuccess(result)
      }
    }
  }

  private fun finishPushRegistrationSuccess(result: JSObject) {
    val registration = pendingPushRegistration ?: return
    pendingPushRegistration = null
    registration.timeout?.let { mainHandler.removeCallbacks(it) }
    registration.embeddedPreviousRegistration = null
    // Kolpak: the built-in distributor's socket, and its "Background connection" notification,
    // run only while it is the transport; it does not notice another one taking over.
    if (unifiedPushState.activeProvider != "embedded") EmbeddedPushService.stop(activity)
    // Kolpak: another transport took over from FCM. The Firebase token goes too, so a pusher
    // the webview could not remove is refused by Firebase instead of waking the app for
    // nothing (its pushes are dropped once FCM is not the active provider).
    if (registration.previousProvider == "fcm" && unifiedPushState.activeProvider != "fcm") {
      fcmToken = null
      FcmBridge.deleteToken { }
    }
    registration.invoke.resolve(result)
  }

  private fun finishPushRegistrationError(message: String, restoreEmbeddedRegistration: Boolean = true) {
    val registration = pendingPushRegistration ?: return
    pendingPushRegistration = null
    registration.timeout?.let { mainHandler.removeCallbacks(it) }
    registration.embeddedPreviousRegistration?.let {
      EmbeddedPushService.stop(activity)
      if (restoreEmbeddedRegistration) {
        unifiedPushState.restoreRegistration(it)
        if (it.activeProvider == "embedded") EmbeddedPushService.start(activity)
      } else {
        unifiedPushState.clearRegistration(clearProvider = true)
      }
    }
    registration.invoke.reject(message)
  }

  private fun schedulePushRegistrationTimeout() {
    val registration = pendingPushRegistration ?: return
    val timeout = Runnable {
      if (pendingPushRegistration === registration) {
        if (registration.phase == PushRegistrationPhase.UNIFIED_PUSH || registration.phase == PushRegistrationPhase.DISTRIBUTOR) {
          retireUnifiedPush(registration.instance)
        }
        if (registration.phase == PushRegistrationPhase.EMBEDDED) {
          PushDiagnostics.record(activity, PushOutcome.EMBEDDED_REGISTRATION_TIMEOUT)
        }
        finishPushRegistrationError("Timed out registering for push notifications")
      }
    }
    registration.timeout = timeout
    mainHandler.postDelayed(timeout, PUSH_REGISTRATION_TIMEOUT_MS)
  }

  private fun retireUnifiedPush(instance: String?) {
    unifiedPushGeneration++
    try { UnifiedPush.unregister(activity, instance ?: UnifiedPushStateStore.INSTANCE, CachedKeyManager.getInstance(activity)) } catch (_: Exception) {
    }
    val activeInstance = unifiedPushState.activeInstance
    val retiresActiveInstance = activeInstance == instance ||
      (activeInstance == null && instance == UnifiedPushStateStore.INSTANCE &&
        unifiedPushState.activeProvider == "unifiedpush")
    if (retiresActiveInstance) {
      if (unifiedPushState.activeProvider == "unifiedpush") unifiedPushState.activeProvider = null
      unifiedPushState.clearRegistration()
    }
  }

  // Called by TauriFirebaseMessagingService when a new token is received
  fun handleNewToken(token: String) {
    if (!BuildConfig.ENABLE_PUSH_NOTIFICATIONS) return

    // Kolpak: Firebase calls this on its own worker thread; the plugin's state lives on the
    // main one. The webview registers its pusher again with the new token ("provider" tells
    // it apart from a UnifiedPush endpoint). Pushes themselves go through handleFcmMessage,
    // which gives the webview the same "push-message" as a UnifiedPush push.
    mainHandler.post {
      if (unifiedPushState.activeProvider != "fcm") return@post
      fcmToken = token
      val data = JSObject()
      data.put("token", token)
      data.put("provider", "fcm")
      trigger("push-token", data)
    }
  }

  @Command
  fun permissionState(invoke: Invoke) {
    val permissionsResultJSON = JSObject()
    permissionsResultJSON.put("permissionState", getPermissionState())
    invoke.resolve(permissionsResultJSON)
  }

  @PermissionCallback
  private fun permissionsCallback(invoke: Invoke) {
    val permissionsResultJSON = JSObject()
    permissionsResultJSON.put("permissionState", getPermissionState())
    invoke.resolve(permissionsResultJSON)
  }

  private fun getPermissionState(): String {
    return if (manager.areNotificationsEnabled()) {
      "granted"
    } else {
      "denied"
    }
  }

  @Command
  fun setClickListenerActive(invoke: Invoke) {
    val args = invoke.parseArgs(SetClickListenerActiveArgs::class.java)
    hasClickedListener = args.active

    // If listener just became active and we have pending click, trigger it
    if (args.active && pendingNotificationClick != null) {
      trigger("notificationClicked", pendingNotificationClick!!)
      pendingNotificationClick = null
    }

    invoke.resolve()
  }

  @Command
  fun setActionListenerActive(invoke: Invoke) {
    val args = invoke.parseArgs(SetActionListenerActiveArgs::class.java)
    hasActionListener = args.active

    if (args.active) {
      while (pendingNotificationActions.isNotEmpty()) {
        trigger("actionPerformed", pendingNotificationActions.removeFirst())
      }
    }

    invoke.resolve()
  }

  @Command
  fun setPushMessageListenerActive(invoke: Invoke) {
    val args = invoke.parseArgs(SetPushMessageListenerActiveArgs::class.java)
    val becameActive = args.active && !hasPushMessageListener
    hasPushMessageListener = args.active
    if (becameActive && unifiedPushState.activeProvider == "embedded") {
      EmbeddedPushService.start(activity, replay = true)
    }
    invoke.resolve()
  }

  /** The cold path posts notifications without the webview, so it needs the setting too. */
  @Command
  fun setEncryptedContentAllowed(invoke: Invoke) {
    val args = invoke.parseArgs(SetEncryptedContentAllowedArgs::class.java)
    unifiedPushState.showEncryptedContent = args.allowed
    invoke.resolve()
  }

  @Command
  fun isIgnoringBatteryOptimizations(invoke: Invoke) {
    val manager = activity.getSystemService(Context.POWER_SERVICE) as PowerManager
    val result = JSObject()
    result.put("ignoring", manager.isIgnoringBatteryOptimizations(activity.packageName))
    invoke.resolve(result)
  }

  @Command
  fun requestIgnoreBatteryOptimizations(invoke: Invoke) {
    try {
      activity.startActivity(
        Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS)
          .setData(Uri.parse("package:${activity.packageName}")),
      )
      invoke.resolve()
    } catch (error: Exception) {
      invoke.reject(error.message ?: "Could not open the battery optimization prompt")
    }
  }

  @Command
  fun takePushDiagnostics(invoke: Invoke) {
    val snapshot = PushDiagnostics.drain(activity.applicationContext)

    val counts = JSObject()
    snapshot.counts.forEach { (outcome, count) -> counts.put(outcome, count) }

    val data = JSObject()
    data.put("counts", counts)
    snapshot.lastOutcome?.let { data.put("lastOutcome", it) }
    data.put("lastAt", snapshot.lastAt)

    invoke.resolve(data)
  }
}
