import { invoke } from '@tauri-apps/api/core';
import { isAndroidTauri } from './TauriNotificationsApiClient';
import type { PushAccount } from './pushAccount';

export type NativePushRegistration = {
  deviceToken: string;
  p256dh?: string;
  auth?: string;
};

/**
 * Kolpak: whether Firebase Cloud Messaging can deliver to this phone: a build with Firebase
 * (gms flavour and google-services.json) and Google Play services on the phone. `reason` says
 * why not.
 */
export type FcmAvailability = {
  available: boolean;
  reason?: string;
};

export type NativePushNotificationsApi = {
  isPermissionGranted: () => Promise<boolean | null>;
  requestPermission: () => Promise<NotificationPermission>;
  registerForPushNotifications: (
    vapid?: string,
    account?: PushAccount
  ) => Promise<NativePushRegistration>;
  unregisterForPushNotifications: () => Promise<void>;
  isFcmAvailable: () => Promise<FcmAvailability>;
};

let nativePushNotificationsApiPromise: Promise<NativePushNotificationsApi> | null = null;

export async function getNativePushNotificationsApi(): Promise<NativePushNotificationsApi> {
  if (!nativePushNotificationsApiPromise) {
    nativePushNotificationsApiPromise = import('@sableclient/tauri-plugin-notifications-api').then(
      (notificationsApi) => ({
        isPermissionGranted: notificationsApi.isPermissionGranted,
        requestPermission: notificationsApi.requestPermission,
        registerForPushNotifications: (vapid?: string, account?: PushAccount) =>
          invoke<NativePushRegistration>('plugin:notifications|register_for_push_notifications', {
            vapid,
            userId: account?.userId,
            deviceId: account?.deviceId,
            ...(isAndroidTauri() ? { provider: 'fcm' } : {}),
          }),
        unregisterForPushNotifications: notificationsApi.unregisterForPushNotifications,
        // Kolpak: answered by the Android plugin itself (NotificationPlugin.isFcmAvailable).
        isFcmAvailable: () =>
          isAndroidTauri()
            ? invoke<FcmAvailability>('plugin:notifications|is_fcm_available')
            : Promise.resolve({ available: false, reason: 'Firebase is used on Android only' }),
      })
    );
  }

  return nativePushNotificationsApiPromise;
}
