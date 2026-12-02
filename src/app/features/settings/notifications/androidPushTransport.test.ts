import { renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type * as NativePushModule from './NativePushNotifications';
import {
  activateAndroidAuto,
  moveToNativePush,
  moveToUnifiedPush,
  nativePushFailedThisRun,
  nativePushPreferred,
  preferNativePush,
  resetNativePushFailureForTests,
  useFcmAvailability,
} from './androidPushTransport';

const mocks = vi.hoisted(() => ({
  enableNativePush:
    vi.fn<
      (...args: unknown[]) => Promise<{ pushkey: string; endpoint?: string; gatewayUrl?: string }>
    >(),
  disableNativePush: vi.fn<(...args: unknown[]) => Promise<void>>(),
  getFcmAvailability: vi.fn<() => Promise<{ available: boolean; reason?: string }>>(),
  tryEnableUnifiedPush: vi.fn<(...args: unknown[]) => Promise<Record<string, unknown>>>(),
  removeUnifiedPushPushers: vi.fn<(...args: unknown[]) => Promise<void>>(),
}));

vi.mock('./NativePushNotifications', async (importOriginal) => {
  const actual = await importOriginal<typeof NativePushModule>();
  return {
    // The real config check: what config.json must name for Firebase.
    isNativePushConfigured: actual.isNativePushConfigured,
    enableNativePush: mocks.enableNativePush,
    disableNativePush: mocks.disableNativePush,
    getFcmAvailability: mocks.getFcmAvailability,
  };
});

vi.mock('./UnifiedPushNotifications', () => ({
  DEFAULT_UNIFIED_PUSH_APP_ID: 'moe.sable.up',
  tryEnableUnifiedPush: mocks.tryEnableUnifiedPush,
  removeUnifiedPushPushers: mocks.removeUnifiedPushPushers,
}));

const mx = { id: 'mx' } as never;

const firebaseConfig = {
  pushNotificationDetails: {
    nativePushAppID: 'com.klpq.kolpak',
    pushNotifyUrl: 'https://matrix.klpq.io/_matrix/push/v1/notify',
    webPushAppID: 'com.klpq.kolpak.web',
  },
};

const unifiedPushConfig = {
  unifiedPushEmbeddedServerUrl: 'https://ntfy.sh',
  webPushAppID: 'com.klpq.kolpak.web',
};

/** What the settings knew about the built-in distributor's registration. */
const builtIn = {
  endpoint: 'https://ntfy.sh/up0123456789ab?up=1',
  appId: 'moe.sable.up',
  gatewayUrl: 'https://matrix.gateway.unifiedpush.org/_matrix/push/v1/notify',
  status: 'registered' as const,
  distributor: 'embedded-websocket',
};

beforeEach(() => {
  resetNativePushFailureForTests();
  mocks.enableNativePush.mockResolvedValue({
    pushkey: 'fcm-token:APA91b',
    gatewayUrl: 'https://matrix.klpq.io/_matrix/push/v1/notify',
  });
  mocks.disableNativePush.mockResolvedValue(undefined);
  mocks.getFcmAvailability.mockResolvedValue({ available: true });
  mocks.removeUnifiedPushPushers.mockResolvedValue(undefined);
  mocks.tryEnableUnifiedPush.mockResolvedValue({
    status: 'registered',
    endpoint: builtIn.endpoint,
    gatewayUrl: builtIn.gatewayUrl,
    distributor: 'embedded-websocket',
  });
});

afterEach(() => {
  vi.clearAllMocks();
});

describe('which transport "Auto" means', () => {
  it('is Firebase only when config.json names its gateway and FCM can deliver here', () => {
    expect(nativePushPreferred(true, { available: true })).toBe(true);
    expect(nativePushPreferred(true, { available: false, reason: 'FOSS build' })).toBe(false);
    expect(nativePushPreferred(false, { available: true })).toBe(false);
    // Not known yet: nothing should register in the meantime.
    expect(nativePushPreferred(true, undefined)).toBeUndefined();
    expect(nativePushPreferred(false, undefined)).toBe(false);
  });

  it('does not ask the phone when config.json has no Firebase gateway', async () => {
    await expect(preferNativePush({})).resolves.toBe(false);
    await expect(
      preferNativePush({
        pushNotificationDetails: { nativePushAppID: 'com.klpq.kolpak', pushNotifyUrl: 'http://x' },
      })
    ).resolves.toBe(false);
    expect(mocks.getFcmAvailability).not.toHaveBeenCalled();

    await expect(preferNativePush(firebaseConfig)).resolves.toBe(true);
    mocks.getFcmAvailability.mockResolvedValue({ available: false, reason: 'no Play services' });
    await expect(preferNativePush(firebaseConfig)).resolves.toBe(false);
  });

  it('asks the phone once, and only when the answer matters', async () => {
    const { result, rerender } = renderHook(({ ask }) => useFcmAvailability(ask), {
      initialProps: { ask: false },
    });
    expect(result.current).toBeUndefined();
    expect(mocks.getFcmAvailability).not.toHaveBeenCalled();

    rerender({ ask: true });
    await waitFor(() => expect(result.current).toEqual({ available: true }));
    expect(mocks.getFcmAvailability).toHaveBeenCalledOnce();
  });
});

describe('switching "Auto" on in the settings', () => {
  it('takes Firebase when it is preferred', async () => {
    const activateUnifiedPush = vi.fn<() => Promise<void>>();

    await expect(
      activateAndroidAuto({
        preferNative: async () => true,
        activateNative: async () => {},
        activateUnifiedPush,
      })
    ).resolves.toBe('native');
    expect(activateUnifiedPush).not.toHaveBeenCalled();
  });

  it('falls back to UnifiedPush when Firebase fails, and remembers that for this run', async () => {
    await expect(
      activateAndroidAuto({
        preferNative: async () => true,
        activateNative: async () => {
          throw new Error('SERVICE_NOT_AVAILABLE');
        },
        activateUnifiedPush: async () => {},
      })
    ).resolves.toBe('unifiedpush');
    expect(nativePushFailedThisRun()).toBe(true);
  });

  it('says why when neither works', async () => {
    await expect(
      activateAndroidAuto({
        preferNative: async () => true,
        activateNative: async () => {
          throw new Error('SERVICE_NOT_AVAILABLE');
        },
        activateUnifiedPush: async () => {
          throw new Error('Timed out registering for push notifications');
        },
      })
    ).rejects.toThrow(
      'Timed out registering for push notifications Firebase failed too: SERVICE_NOT_AVAILABLE'
    );
  });

  it('uses UnifiedPush alone where Firebase is not preferred', async () => {
    const activateNative = vi.fn<() => Promise<void>>();

    await expect(
      activateAndroidAuto({
        preferNative: async () => false,
        activateNative,
        activateUnifiedPush: async () => {},
      })
    ).resolves.toBe('unifiedpush');
    expect(activateNative).not.toHaveBeenCalled();

    await expect(
      activateAndroidAuto({
        preferNative: async () => false,
        activateNative,
        activateUnifiedPush: async () => {
          throw new Error('UnifiedPush is not configured.');
        },
      })
    ).rejects.toThrow(/^UnifiedPush is not configured\.$/);
    expect(nativePushFailedThisRun()).toBe(false);
  });
});

describe('moving a device to Firebase', () => {
  it('registers Firebase first, then takes the UnifiedPush pushers off the homeserver', async () => {
    const order: string[] = [];
    mocks.enableNativePush.mockImplementation(async () => {
      order.push('firebase');
      return {
        pushkey: 'fcm-token:APA91b',
        gatewayUrl: firebaseConfig.pushNotificationDetails.pushNotifyUrl,
      };
    });
    mocks.removeUnifiedPushPushers.mockImplementation(async () => {
      order.push('remove unifiedpush pushers');
    });

    const move = await moveToNativePush({
      mx,
      clientConfig: firebaseConfig,
      pushNotifyUrlOverride: undefined,
      unifiedPush: unifiedPushConfig,
      previous: builtIn,
    });

    expect(order).toEqual(['firebase', 'remove unifiedpush pushers']);
    expect(mocks.enableNativePush).toHaveBeenCalledWith(mx, firebaseConfig, undefined);
    expect(mocks.removeUnifiedPushPushers).toHaveBeenCalledWith(mx, {
      pushkey: builtIn.endpoint,
      config: { unifiedPushAppID: 'moe.sable.up', webPushAppID: 'com.klpq.kolpak.web' },
    });
    expect(mocks.tryEnableUnifiedPush).not.toHaveBeenCalled();
    expect(move).toEqual({
      provider: 'native',
      state: {
        endpoint: 'fcm-token:APA91b',
        appId: 'com.klpq.kolpak',
        gatewayUrl: 'https://matrix.klpq.io/_matrix/push/v1/notify',
        status: 'registered',
        permissionState: 'granted',
      },
    });
  });

  it('keeps UnifiedPush when Firebase fails, without touching its pushers', async () => {
    mocks.enableNativePush.mockRejectedValue(new Error('SERVICE_NOT_AVAILABLE'));

    const move = await moveToNativePush({
      mx,
      clientConfig: firebaseConfig,
      unifiedPush: unifiedPushConfig,
      previous: builtIn,
    });

    expect(move.provider).toBe('unifiedpush');
    expect(move.state).toMatchObject({
      endpoint: builtIn.endpoint,
      distributor: 'embedded-websocket',
    });
    expect(mocks.tryEnableUnifiedPush).toHaveBeenCalledWith(mx, unifiedPushConfig);
    expect(mocks.removeUnifiedPushPushers).not.toHaveBeenCalled();
    expect(nativePushFailedThisRun()).toBe(true);
  });

  it('never takes pushers of the Firebase app off, whatever the settings remembered', async () => {
    await moveToNativePush({
      mx,
      clientConfig: firebaseConfig,
      unifiedPush: { unifiedPushAppID: 'com.klpq.kolpak' },
      previous: { endpoint: 'old-fcm-token', appId: 'com.klpq.kolpak', status: 'registered' },
    });

    expect(mocks.removeUnifiedPushPushers).toHaveBeenCalledWith(mx, {
      pushkey: undefined,
      config: { unifiedPushAppID: undefined, webPushAppID: undefined },
    });
  });

  it('is not undone when an old pusher cannot be removed', async () => {
    mocks.removeUnifiedPushPushers.mockRejectedValue(new Error('M_UNKNOWN'));

    await expect(
      moveToNativePush({ mx, clientConfig: firebaseConfig, unifiedPush: unifiedPushConfig })
    ).resolves.toMatchObject({ provider: 'native' });
  });
});

describe('moving a device back to UnifiedPush', () => {
  it('takes the Firebase pusher off, then registers UnifiedPush', async () => {
    const order: string[] = [];
    mocks.disableNativePush.mockImplementation(async () => {
      order.push('remove firebase');
    });
    mocks.tryEnableUnifiedPush.mockImplementation(async () => {
      order.push('unifiedpush');
      return {
        status: 'registered',
        endpoint: builtIn.endpoint,
        gatewayUrl: builtIn.gatewayUrl,
        distributor: 'embedded-websocket',
      };
    });

    const move = await moveToUnifiedPush({
      mx,
      clientConfig: firebaseConfig,
      unifiedPush: unifiedPushConfig,
    });

    expect(order).toEqual(['remove firebase', 'unifiedpush']);
    expect(mocks.disableNativePush).toHaveBeenCalledWith(mx, firebaseConfig);
    expect(move).toEqual({
      provider: 'unifiedpush',
      state: {
        endpoint: builtIn.endpoint,
        appId: 'moe.sable.up',
        gatewayUrl: builtIn.gatewayUrl,
        status: 'registered',
        distributor: 'embedded-websocket',
        permissionState: 'granted',
      },
    });
  });

  it('registers UnifiedPush even when the Firebase pusher cannot be removed', async () => {
    mocks.disableNativePush.mockRejectedValue(new Error('offline'));

    await expect(
      moveToUnifiedPush({ mx, clientConfig: firebaseConfig, unifiedPush: unifiedPushConfig })
    ).resolves.toMatchObject({ provider: 'unifiedpush' });
  });

  it('fails when UnifiedPush cannot register either', async () => {
    mocks.tryEnableUnifiedPush.mockResolvedValue({
      status: 'hard-failure',
      permissionState: 'granted',
      error: 'No UnifiedPush distributor available',
    });

    await expect(
      moveToUnifiedPush({ mx, clientConfig: firebaseConfig, unifiedPush: unifiedPushConfig })
    ).rejects.toThrow('No UnifiedPush distributor available');
  });
});
