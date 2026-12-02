import { useEffect, useMemo, useRef } from 'react';
import { useAtom } from 'jotai';
import { addPluginListener, isTauri } from '@tauri-apps/api/core';
import { createLogger } from '$utils/debug';
import { type as osType } from '@tauri-apps/plugin-os';
import { useMatrixClient } from '$hooks/useMatrixClient';
import { useClientConfig } from '$hooks/useClientConfig';
import { useSetting } from '$state/hooks/settings';
import { settingsAtom } from '$state/settings';
import { unifiedPushEndpointAtom } from '$state/unifiedPushEndpoint';
import { enableUnifiedPush, setEncryptedContentAllowed } from './UnifiedPushNotifications';
import { healDormantWebPushPusher } from './webPushActivation';
import {
  enableNativePush,
  isNativePushConfigured,
  isNativePushPermissionGranted,
} from './NativePushNotifications';
import { isUnifiedPushPermissionGranted } from './UnifiedPushTransport';
import {
  NotificationTransportRuntime,
  type NotificationTransportRuntimeContext,
} from './NotificationTransportRuntime';
import {
  type NotificationTransportPlatform,
  type NotificationTransportProvider,
  normalizeNotificationTransportMode,
  resolvePreferredNotificationTransportProvider,
} from './NotificationTransport';
import {
  moveToNativePush,
  moveToUnifiedPush,
  nativePushFailedThisRun,
  nativePushPreferred,
  nativePushState,
  useFcmAvailability,
} from './androidPushTransport';

const log = createLogger('NotificationTransportRuntimeFeature');

async function checkPushPermission(
  provider: NotificationTransportProvider | null
): Promise<boolean | null> {
  try {
    if (provider === 'unifiedpush') return await isUnifiedPushPermissionGranted();
    if (provider === 'native') return await isNativePushPermissionGranted();
    return null;
  } catch (error) {
    // An unavailable native plugin must not fail the entire application startup.
    log.warn('Unable to check push notification permission', error);
    return null;
  }
}

function currentPlatform(): NotificationTransportPlatform {
  if (!isTauri()) return 'web';
  const platform = osType();
  if (platform === 'android') return 'android';
  if (platform === 'ios') return 'ios';
  return 'desktop';
}

export function NotificationTransportRuntimeFeature() {
  const mx = useMatrixClient();
  const clientConfig = useClientConfig();
  const [backgroundPushEnabled, setBackgroundPushEnabled] = useSetting(
    settingsAtom,
    'backgroundPushEnabled'
  );
  const [backgroundPushProvider, setBackgroundPushProvider] = useSetting(
    settingsAtom,
    'backgroundPushProvider'
  );
  const [pushTransportMode] = useSetting(settingsAtom, 'pushTransportMode');
  const [pushTransportOverride] = useSetting(settingsAtom, 'pushTransportOverride');
  const [useInAppNotifications] = useSetting(settingsAtom, 'useInAppNotifications');
  const [isNotificationSounds] = useSetting(settingsAtom, 'isNotificationSounds');
  const [showMessageContent] = useSetting(settingsAtom, 'showMessageContentInNotifications');
  const [showEncryptedMessageContent] = useSetting(
    settingsAtom,
    'showMessageContentInEncryptedNotifications'
  );
  const [useRichPushPayloads] = useSetting(settingsAtom, 'useRichPushPayloads');
  const [pushNotifyUrlOverride] = useSetting(settingsAtom, 'pushNotifyUrlOverride');
  const [upEndpoint, setUpEndpoint] = useAtom(unifiedPushEndpointAtom);

  // The native cold path posts notifications without us.
  useEffect(() => {
    void setEncryptedContentAllowed(showMessageContent && showEncryptedMessageContent);
  }, [showMessageContent, showEncryptedMessageContent]);

  const runtimeRef = useRef<NotificationTransportRuntime | undefined>(undefined);
  if (!runtimeRef.current) runtimeRef.current = new NotificationTransportRuntime();

  // Read fresh by the listener for each incoming push, so toggling display
  // settings doesn't tear the listener down.
  const contextRef = useRef<NotificationTransportRuntimeContext>({
    mx,
    showMessageContent,
    showEncryptedMessageContent,
    notificationSoundEnabled: isNotificationSounds,
    useInAppNotifications,
  });
  contextRef.current = {
    mx,
    showMessageContent,
    showEncryptedMessageContent,
    notificationSoundEnabled: isNotificationSounds,
    useInAppNotifications,
  };

  const platform = currentPlatform();
  const normalizedMode = normalizeNotificationTransportMode(pushTransportMode, platform);
  // Kolpak: "Auto" on Android follows what Firebase can do here (androidPushTransport.ts):
  // Firebase when config.json names its gateway and the phone can use FCM, UnifiedPush
  // otherwise. The native side is asked only when the answer matters.
  const autoAndroid = backgroundPushEnabled && platform === 'android' && normalizedMode === 'auto';
  const nativeConfigured = isNativePushConfigured(clientConfig, pushNotifyUrlOverride);
  const fcm = useFcmAvailability(autoAndroid && nativeConfigured);
  const preferNative = nativePushPreferred(nativeConfigured, fcm);

  // undefined: not known yet (waiting for the native side's answer about Firebase).
  const provider = useMemo<NotificationTransportProvider | null | undefined>(() => {
    if (!backgroundPushEnabled) return null;
    if (autoAndroid) {
      if (preferNative === undefined) return undefined;
      return resolvePreferredNotificationTransportProvider('auto', 'android', preferNative);
    }
    const preferred = resolvePreferredNotificationTransportProvider(normalizedMode, platform);
    return backgroundPushProvider ?? preferred;
  }, [
    backgroundPushEnabled,
    backgroundPushProvider,
    autoAndroid,
    preferNative,
    normalizedMode,
    platform,
  ]);

  useEffect(() => {
    if (provider === undefined) return;
    void runtimeRef.current?.sync(provider, () => contextRef.current);
  }, [provider]);

  const upConfigRef = useRef<{
    unifiedPushAppID?: string;
    unifiedPushGatewayUrl?: string;
    unifiedPushEmbeddedServerUrl?: string;
    vapidPublicKey?: string;
    webPushAppID?: string;
    pushNotifyUrl?: string;
    useRichPushPayloads?: boolean;
    pushNotifyUrlOverride?: string;
  }>({});
  upConfigRef.current = {
    unifiedPushAppID:
      pushTransportOverride?.unifiedPushAppID ??
      clientConfig.pushTransport?.unifiedPushAppID ??
      clientConfig.pushNotificationDetails?.unifiedPushAppID,
    unifiedPushGatewayUrl:
      pushTransportOverride?.unifiedPushGatewayUrl ??
      clientConfig.pushTransport?.unifiedPushGatewayUrl ??
      clientConfig.pushNotificationDetails?.unifiedPushGatewayUrl,
    unifiedPushEmbeddedServerUrl:
      pushTransportOverride?.unifiedPushEmbeddedServerUrl ??
      clientConfig.pushTransport?.unifiedPushEmbeddedServerUrl ??
      clientConfig.pushNotificationDetails?.unifiedPushEmbeddedServerUrl,
    vapidPublicKey: clientConfig.pushNotificationDetails?.vapidPublicKey,
    webPushAppID: clientConfig.pushNotificationDetails?.webPushAppID,
    pushNotifyUrl: clientConfig.pushNotificationDetails?.pushNotifyUrl,
    useRichPushPayloads,
    pushNotifyUrlOverride,
  };

  // Keep the pusher current: establish it when UnifiedPush becomes the active
  // transport (so it survives a fresh install/session, not just a manual toggle)
  // and refresh it whenever the distributor rotates the endpoint. Deduped by
  // endpoint so re-registration can't loop.
  const clientConfigRef = useRef(clientConfig);
  clientConfigRef.current = clientConfig;

  const pushNotifyUrlOverrideRef = useRef(pushNotifyUrlOverride);
  pushNotifyUrlOverrideRef.current = pushNotifyUrlOverride;

  // Read by the registration below without re-running it when it stores what it registered.
  const backgroundPushProviderRef = useRef(backgroundPushProvider);
  backgroundPushProviderRef.current = backgroundPushProvider;
  const upEndpointRef = useRef(upEndpoint);
  upEndpointRef.current = upEndpoint;

  const lastEndpointRef = useRef<string | null>(null);
  useEffect(() => {
    if (!mx || provider === undefined) return undefined;

    void (async () => {
      const granted = await checkPushPermission(provider);
      if (granted === false) {
        setBackgroundPushEnabled(false);
        setBackgroundPushProvider(null);
        return;
      }

      try {
        // Kolpak: in "Auto" on Android, what this device registered last decides whether the
        // provider above is a move. A device that registered before Kolpak remembered it used
        // UnifiedPush. After Firebase failed in this run, UnifiedPush stays.
        const registered = autoAndroid
          ? (backgroundPushProviderRef.current ?? 'unifiedpush')
          : provider;
        const target =
          provider === 'native' && registered === 'unifiedpush' && nativePushFailedThisRun()
            ? 'unifiedpush'
            : provider;
        if (autoAndroid && target && target !== registered) {
          const params = {
            mx,
            clientConfig: clientConfigRef.current,
            pushNotifyUrlOverride: pushNotifyUrlOverrideRef.current,
            unifiedPush: upConfigRef.current,
            previous: upEndpointRef.current ?? undefined,
          };
          const move =
            target === 'native' ? await moveToNativePush(params) : await moveToUnifiedPush(params);
          lastEndpointRef.current = move.state?.endpoint ?? null;
          setUpEndpoint(move.state);
          setBackgroundPushProvider(move.provider);
          return;
        }

        if (target === 'unifiedpush') {
          const result = await enableUnifiedPush(mx, upConfigRef.current);
          lastEndpointRef.current = result.endpoint;

          // An MSC4174 pusher whose validation push arrived while the app was closed
          // stays dormant forever, and the server never resends. Re-register so a fresh
          // one is issued now, with the app running to ack it.
          const appId = upConfigRef.current?.webPushAppID;
          if (appId) {
            const healed = await healDormantWebPushPusher(mx, appId, () =>
              enableUnifiedPush(mx, upConfigRef.current)
            );
            if (healed) log.log('Re-registered a dormant MSC4174 pusher');
          }
        } else if (target === 'native') {
          const native = await enableNativePush(
            mx,
            clientConfigRef.current,
            pushNotifyUrlOverrideRef.current
          );
          lastEndpointRef.current = native.pushkey;
        }
        // Kolpak: remembered, so a later change of what Firebase can do here is a move that
        // takes the old pusher off the homeserver.
        if (autoAndroid && target && backgroundPushProviderRef.current !== target) {
          setBackgroundPushProvider(target);
        }
      } catch (error) {
        log.warn('Pusher registration failed at startup', error);
        if ((await checkPushPermission(provider)) === false) {
          setBackgroundPushEnabled(false);
          setBackgroundPushProvider(null);
        }
      }
    })();

    return () => {};
  }, [
    provider,
    mx,
    autoAndroid,
    useRichPushPayloads,
    pushNotifyUrlOverride,
    setBackgroundPushEnabled,
    setBackgroundPushProvider,
    setUpEndpoint,
  ]);

  // Kolpak: Firebase renewed its token while the app runs (NotificationPlugin.handleNewToken):
  // register the pusher again; enableNativePush also takes the old token's pusher off.
  useEffect(() => {
    if (!mx || provider !== 'native' || platform !== 'android') return undefined;
    let disposed = false;
    let unregister: (() => Promise<void> | void) | undefined;
    void addPluginListener(
      'notifications',
      'push-token',
      (data: { token?: string; provider?: string }) => {
        if (data?.provider !== 'fcm' || !data.token || data.token === lastEndpointRef.current) {
          return;
        }
        void enableNativePush(mx, clientConfigRef.current, pushNotifyUrlOverrideRef.current)
          .then((native) => {
            lastEndpointRef.current = native.pushkey;
            setUpEndpoint(nativePushState(clientConfigRef.current, native));
          })
          .catch((error) => log.warn('Pusher refresh for a new Firebase token failed', error));
      }
    )
      .then((listener) => {
        if (disposed) void listener.unregister();
        else unregister = () => listener.unregister();
      })
      .catch((error) => log.warn('Cannot follow Firebase token renewals', error));
    return () => {
      disposed = true;
      void unregister?.();
    };
  }, [mx, provider, platform, setUpEndpoint]);

  useEffect(
    () => () => {
      void runtimeRef.current?.dispose();
    },
    []
  );

  return null;
}
