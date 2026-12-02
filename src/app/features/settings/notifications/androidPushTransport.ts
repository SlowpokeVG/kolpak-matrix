// Kolpak: the "Auto" background push transport on Android.
//
// Firebase (FCM through a Sygnal push gateway, AI/FCM-SETUP.md) when it can deliver to this
// phone and config.json names its gateway: Google Play services, which keep one connection
// for every app anyway, wake the app, so it keeps none of its own (no "Background connection"
// notification, no battery exemption), as in Element. UnifiedPush otherwise: the built-in
// distributor or a distributor app, as before. This module answers which one, and moves a
// device between the two: the old pusher leaves the homeserver, and the native side stops the
// built-in distributor as soon as Firebase has a token (NotificationPlugin.retireForFcm).

import { useEffect, useState } from 'react';
import type { MatrixClient } from '$types/matrix-sdk';
import type { ClientConfig } from '$hooks/useClientConfig';
import type { UnifiedPushState } from '$state/unifiedPushEndpoint';
import { createDebugLogger } from '$utils/debugLogger';
import {
  disableNativePush,
  enableNativePush,
  getFcmAvailability,
  isNativePushConfigured,
  type FcmAvailability,
  type NativePushResult,
} from './NativePushNotifications';
import {
  DEFAULT_UNIFIED_PUSH_APP_ID,
  removeUnifiedPushPushers,
  tryEnableUnifiedPush,
  type UnifiedPushTransportConfigInput,
} from './UnifiedPushNotifications';

const log = createDebugLogger('android-push-transport');

/** Firebase's answer for this phone, once asked; undefined before that or when `ask` is off. */
export function useFcmAvailability(ask: boolean): FcmAvailability | undefined {
  const [availability, setAvailability] = useState<FcmAvailability>();
  useEffect(() => {
    if (!ask) return undefined;
    let active = true;
    void getFcmAvailability().then((answer) => {
      if (active) setAvailability(answer);
    });
    return () => {
      active = false;
    };
  }, [ask]);
  return ask ? availability : undefined;
}

/**
 * Whether "Auto" means Firebase: config.json names its gateway and FCM can deliver here.
 * Undefined while the native side has not answered, so nothing registers UnifiedPush first
 * only to replace it a moment later.
 */
export function nativePushPreferred(
  nativeConfigured: boolean,
  fcm: FcmAvailability | undefined
): boolean | undefined {
  if (!nativeConfigured) return false;
  return fcm?.available;
}

/** The same question, asked now. */
export async function preferNativePush(
  clientConfig: ClientConfig,
  pushNotifyUrlOverride?: string
): Promise<boolean> {
  if (!isNativePushConfigured(clientConfig, pushNotifyUrlOverride)) return false;
  return (await getFcmAvailability()).available;
}

let nativePushFailed = false;

/**
 * Firebase was tried and failed since the app started (a phone whose Google Play services
 * cannot reach FCM, say). "Auto" then keeps UnifiedPush until the next start rather than trying
 * again on every change.
 */
export function noteNativePushFailed(): void {
  nativePushFailed = true;
}

export function nativePushFailedThisRun(): boolean {
  return nativePushFailed;
}

export function resetNativePushFailureForTests(): void {
  nativePushFailed = false;
}

const errorMessage = (error: unknown): string =>
  error instanceof Error ? error.message : String(error);

/**
 * "Auto" switched on in the settings: Firebase first when it is preferred, UnifiedPush when it
 * is not or when Firebase fails (noted for the rest of the run, see noteNativePushFailed).
 * A UnifiedPush failure is thrown, with Firebase's reason when that failed too.
 */
export async function activateAndroidAuto(params: {
  preferNative: () => Promise<boolean>;
  activateNative: () => Promise<void>;
  activateUnifiedPush: () => Promise<void>;
}): Promise<'native' | 'unifiedpush'> {
  let nativeFailure: string | undefined;
  if (await params.preferNative()) {
    try {
      await params.activateNative();
      return 'native';
    } catch (error) {
      nativeFailure = errorMessage(error);
      noteNativePushFailed();
    }
  }
  try {
    await params.activateUnifiedPush();
    return 'unifiedpush';
  } catch (error) {
    if (!nativeFailure) throw error;
    throw new Error(`${errorMessage(error)} Firebase failed too: ${nativeFailure}`, {
      cause: error,
    });
  }
}

/** What the settings show for a Firebase registration (unifiedPushEndpointAtom). */
export function nativePushState(
  clientConfig: ClientConfig,
  native: NativePushResult
): UnifiedPushState {
  return {
    endpoint: native.endpoint ?? native.pushkey,
    appId: clientConfig.pushNotificationDetails?.nativePushAppID ?? '',
    gatewayUrl: native.gatewayUrl,
    status: 'registered',
    permissionState: 'granted',
  };
}

async function registerUnifiedPush(
  mx: MatrixClient,
  config: UnifiedPushTransportConfigInput
): Promise<UnifiedPushState> {
  const result = await tryEnableUnifiedPush(mx, config);
  if (result.status !== 'registered') {
    throw new Error(result.error || 'UnifiedPush registration failed');
  }
  return {
    endpoint: result.endpoint,
    appId: config.unifiedPushAppID?.trim() || DEFAULT_UNIFIED_PUSH_APP_ID,
    gatewayUrl: result.gatewayUrl,
    status: 'registered',
    distributor: result.distributor,
    permissionState: 'granted',
  };
}

/** Where a move ended up: the provider to remember and what the settings show. */
export type AndroidPushMove = {
  provider: 'native' | 'unifiedpush';
  state: UnifiedPushState;
};

export type AndroidPushMoveParams = {
  mx: MatrixClient;
  clientConfig: ClientConfig;
  pushNotifyUrlOverride?: string;
  unifiedPush: UnifiedPushTransportConfigInput;
  /** The registration being replaced, as the settings knew it. */
  previous?: UnifiedPushState;
};

/**
 * From UnifiedPush to Firebase. Firebase registers first, so a failure changes nothing: the
 * native side keeps UnifiedPush until a token is there, and UnifiedPush is then registered
 * again as at any start. With the token the native side has stopped UnifiedPush itself (the
 * built-in distributor's socket and its notification), and the UnifiedPush pushers leave the
 * homeserver. Throws only when neither could be registered.
 */
export async function moveToNativePush(params: AndroidPushMoveParams): Promise<AndroidPushMove> {
  const { mx, clientConfig, pushNotifyUrlOverride, unifiedPush, previous } = params;
  let native: NativePushResult;
  try {
    native = await enableNativePush(mx, clientConfig, pushNotifyUrlOverride);
  } catch (error) {
    noteNativePushFailed();
    log.warn('notification', 'Firebase registration failed; keeping UnifiedPush', { error });
    // Whether or not the native side got as far as a token, the built-in distributor still has
    // its topic: this registers the endpoint the old pusher names (and drops a token).
    return { provider: 'unifiedpush', state: await registerUnifiedPush(mx, unifiedPush) };
  }
  // Never the Firebase app id: that would take the new pusher off too (the remembered state
  // can be an older Firebase registration's).
  const nativeAppId = clientConfig.pushNotificationDetails?.nativePushAppID?.trim();
  const otherThanNative = (appId?: string): string | undefined => {
    const trimmed = appId?.trim();
    return trimmed && trimmed !== nativeAppId ? trimmed : undefined;
  };
  const replaced = otherThanNative(previous?.appId) ? previous : undefined;
  await removeUnifiedPushPushers(mx, {
    pushkey: replaced?.endpoint,
    config: {
      unifiedPushAppID:
        otherThanNative(replaced?.appId) ?? otherThanNative(unifiedPush.unifiedPushAppID),
      webPushAppID: otherThanNative(unifiedPush.webPushAppID),
    },
  }).catch((error) => {
    log.warn('notification', 'Could not remove the UnifiedPush pushers after the move', { error });
  });
  return { provider: 'native', state: nativePushState(clientConfig, native) };
}

/**
 * From Firebase to UnifiedPush (Firebase cannot deliver here any more). The Firebase pusher
 * leaves the homeserver and the token is deleted; a failure there does not stop UnifiedPush
 * from registering.
 */
export async function moveToUnifiedPush(params: AndroidPushMoveParams): Promise<AndroidPushMove> {
  const { mx, clientConfig, unifiedPush } = params;
  await disableNativePush(mx, clientConfig).catch((error) => {
    log.warn('notification', 'Could not remove the Firebase pusher before the move', { error });
  });
  return { provider: 'unifiedpush', state: await registerUnifiedPush(mx, unifiedPush) };
}
