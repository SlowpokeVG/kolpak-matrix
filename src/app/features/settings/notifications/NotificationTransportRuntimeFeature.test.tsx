import { act, render, waitFor } from '@testing-library/react';
import { createStore, Provider } from 'jotai';
import { beforeEach, expect, it, vi } from 'vitest';
import { unifiedPushEndpointAtom } from '$state/unifiedPushEndpoint';
import { NotificationTransportRuntimeFeature } from './NotificationTransportRuntimeFeature';

type Availability = { available: boolean; reason?: string } | undefined;

const mocks = vi.hoisted(() => ({
  enable: vi.fn<(...args: unknown[]) => Promise<{ endpoint: string }>>(),
  enableNative: vi.fn<(...args: unknown[]) => Promise<{ pushkey: string }>>(),
  moveToNative: vi.fn<(...args: unknown[]) => Promise<unknown>>(),
  moveToUnifiedPush: vi.fn<(...args: unknown[]) => Promise<unknown>>(),
  nativeConfigured: false,
  fcm: undefined as { available: boolean; reason?: string } | undefined,
  fcmListeners: [] as Array<(value: Availability) => void>,
  nativeFailedThisRun: false,
  pushTokenListener: undefined as ((data: unknown) => void) | undefined,
  config: { pushTransport: { unifiedPushEmbeddedServerUrl: 'https://push.example' } } as {
    pushTransport?: { unifiedPushEmbeddedServerUrl?: string };
    pushNotificationDetails?: {
      unifiedPushEmbeddedServerUrl?: string;
      nativePushAppID?: string;
      pushNotifyUrl?: string;
    };
  },
  overrides: {} as { unifiedPushEmbeddedServerUrl?: string },
  settings: {} as Record<string, unknown>,
  mx: {},
  setSetting: vi.fn<(value: unknown) => void>(),
}));

vi.mock('@tauri-apps/api/core', () => ({
  isTauri: () => true,
  addPluginListener: async (_plugin: string, _event: string, handler: (data: unknown) => void) => {
    mocks.pushTokenListener = handler;
    return { unregister: async () => {} };
  },
}));
vi.mock('@tauri-apps/plugin-os', () => ({ type: () => 'android' }));
vi.mock('$hooks/useMatrixClient', () => ({ useMatrixClient: () => mocks.mx }));
vi.mock('$hooks/useClientConfig', () => ({ useClientConfig: () => mocks.config }));
vi.mock('$state/hooks/settings', () => ({
  useSetting: (_atom: unknown, key: string) => [
    key === 'pushTransportOverride' ? mocks.overrides : mocks.settings[key],
    mocks.setSetting,
  ],
}));
vi.mock('./UnifiedPushNotifications', () => ({
  enableUnifiedPush: mocks.enable,
  setEncryptedContentAllowed: async () => {},
  listenForUnifiedPushMessages: async () => ({ unregister: async () => {} }),
}));
vi.mock('./UnifiedPushTransport', () => ({ isUnifiedPushPermissionGranted: async () => true }));
vi.mock('./NativePushNotifications', () => ({
  enableNativePush: mocks.enableNative,
  isNativePushConfigured: () => mocks.nativeConfigured,
  isNativePushPermissionGranted: async () => true,
}));
vi.mock('./androidPushTransport', async () => {
  const { useEffect, useState } = await import('react');
  return {
    moveToNativePush: mocks.moveToNative,
    moveToUnifiedPush: mocks.moveToUnifiedPush,
    nativePushFailedThisRun: () => mocks.nativeFailedThisRun,
    nativePushPreferred: (configured: boolean, fcm: Availability) =>
      configured ? fcm?.available : false,
    nativePushState: (_config: unknown, native: { pushkey: string }) => ({
      endpoint: native.pushkey,
    }),
    // The phone answers when the test says so (see answerFcm).
    useFcmAvailability: (ask: boolean) => {
      const [value, setValue] = useState<Availability>(mocks.fcm);
      useEffect(() => {
        mocks.fcmListeners.push(setValue);
      }, []);
      return ask ? value : undefined;
    },
  };
});

const answerFcm = (value: Availability) =>
  act(async () => {
    mocks.fcm = value;
    mocks.fcmListeners.forEach((listener) => listener(value));
  });

/** Rendered with a store of its own, so what one test registered does not leak into the next. */
function renderFeature(store = createStore()) {
  render(
    <Provider store={store}>
      <NotificationTransportRuntimeFeature />
    </Provider>
  );
  return store;
}

const firebaseConfig = {
  pushNotificationDetails: {
    nativePushAppID: 'com.klpq.kolpak',
    pushNotifyUrl: 'https://matrix.klpq.io/_matrix/push/v1/notify',
  },
};

beforeEach(() => {
  mocks.enable.mockReset().mockResolvedValue({ endpoint: 'https://push.example/topic' });
  mocks.enableNative.mockReset().mockResolvedValue({ pushkey: 'fcm-token' });
  mocks.moveToNative.mockReset().mockResolvedValue({
    provider: 'native',
    state: { endpoint: 'fcm-token', appId: 'com.klpq.kolpak', status: 'registered' },
  });
  mocks.moveToUnifiedPush.mockReset().mockResolvedValue({
    provider: 'unifiedpush',
    state: { endpoint: 'https://ntfy.sh/up1?up=1', appId: 'moe.sable.up', status: 'registered' },
  });
  mocks.setSetting.mockReset();
  mocks.nativeConfigured = false;
  mocks.fcm = undefined;
  mocks.fcmListeners = [];
  mocks.nativeFailedThisRun = false;
  mocks.pushTokenListener = undefined;
  mocks.overrides = {};
  mocks.config = { pushTransport: { unifiedPushEmbeddedServerUrl: 'https://push.example' } };
  mocks.settings = {
    backgroundPushEnabled: true,
    backgroundPushProvider: 'unifiedpush',
    pushTransportMode: 'unifiedpush',
  };
  localStorage.clear();
});

it('keeps the configured built-in server during startup registration', async () => {
  renderFeature();
  await waitFor(() =>
    expect(mocks.enable).toHaveBeenCalledWith(
      mocks.mx,
      expect.objectContaining({ unifiedPushEmbeddedServerUrl: 'https://push.example' })
    )
  );
});

it('uses the saved built-in server override during startup registration', async () => {
  mocks.overrides = { unifiedPushEmbeddedServerUrl: 'https://custom.example' };
  renderFeature();
  await waitFor(() =>
    expect(mocks.enable).toHaveBeenCalledWith(
      mocks.mx,
      expect.objectContaining({ unifiedPushEmbeddedServerUrl: 'https://custom.example' })
    )
  );
});

it('falls back to the built-in server from the push notification details', async () => {
  mocks.config = {
    pushNotificationDetails: { unifiedPushEmbeddedServerUrl: 'https://custom.example' },
  };
  renderFeature();
  await waitFor(() =>
    expect(mocks.enable).toHaveBeenCalledWith(
      mocks.mx,
      expect.objectContaining({ unifiedPushEmbeddedServerUrl: 'https://custom.example' })
    )
  );
});

it('keeps UnifiedPush in "Auto" when config.json names no Firebase gateway', async () => {
  mocks.settings = {
    backgroundPushEnabled: true,
    backgroundPushProvider: null,
    pushTransportMode: 'auto',
  };

  renderFeature();

  await waitFor(() => expect(mocks.enable).toHaveBeenCalledOnce());
  expect(mocks.moveToNative).not.toHaveBeenCalled();
  // Remembered, so a later Firebase build moves this device and removes its old pusher.
  await waitFor(() => expect(mocks.setSetting).toHaveBeenCalledWith('unifiedpush'));
});

it('waits for the phone, then moves an "Auto" device from UnifiedPush to Firebase', async () => {
  mocks.config = firebaseConfig;
  mocks.nativeConfigured = true;
  mocks.settings = {
    backgroundPushEnabled: true,
    backgroundPushProvider: 'unifiedpush',
    pushTransportMode: 'auto',
  };
  const store = createStore();
  store.set(unifiedPushEndpointAtom, {
    endpoint: 'https://ntfy.sh/up1?up=1',
    appId: 'moe.sable.up',
  });

  renderFeature(store);
  await act(async () => {});
  // Nothing registers before the phone says whether Firebase works.
  expect(mocks.enable).not.toHaveBeenCalled();
  expect(mocks.moveToNative).not.toHaveBeenCalled();

  await answerFcm({ available: true });

  await waitFor(() => expect(mocks.moveToNative).toHaveBeenCalledOnce());
  expect(mocks.moveToNative).toHaveBeenCalledWith(
    expect.objectContaining({
      mx: mocks.mx,
      clientConfig: firebaseConfig,
      previous: expect.objectContaining({ endpoint: 'https://ntfy.sh/up1?up=1' }),
    })
  );
  await waitFor(() => expect(mocks.setSetting).toHaveBeenCalledWith('native'));
  expect(store.get(unifiedPushEndpointAtom)).toMatchObject({ endpoint: 'fcm-token' });
  expect(mocks.enable).not.toHaveBeenCalled();
});

it('treats a device from before Kolpak remembered its transport as UnifiedPush', async () => {
  mocks.config = firebaseConfig;
  mocks.nativeConfigured = true;
  mocks.fcm = { available: true };
  mocks.settings = {
    backgroundPushEnabled: true,
    backgroundPushProvider: null,
    pushTransportMode: 'auto',
  };

  renderFeature();

  await waitFor(() => expect(mocks.moveToNative).toHaveBeenCalledOnce());
});

it('re-registers Firebase on a device that already uses it', async () => {
  mocks.config = firebaseConfig;
  mocks.nativeConfigured = true;
  mocks.fcm = { available: true };
  mocks.settings = {
    backgroundPushEnabled: true,
    backgroundPushProvider: 'native',
    pushTransportMode: 'auto',
  };

  renderFeature();

  await waitFor(() => expect(mocks.enableNative).toHaveBeenCalledOnce());
  expect(mocks.moveToNative).not.toHaveBeenCalled();
  expect(mocks.setSetting).not.toHaveBeenCalled();
});

it('moves an "Auto" device back to UnifiedPush when Firebase cannot deliver any more', async () => {
  mocks.config = firebaseConfig;
  mocks.nativeConfigured = true;
  mocks.fcm = { available: false, reason: 'Google Play services are disabled on this phone' };
  mocks.settings = {
    backgroundPushEnabled: true,
    backgroundPushProvider: 'native',
    pushTransportMode: 'auto',
  };

  renderFeature();

  await waitFor(() => expect(mocks.moveToUnifiedPush).toHaveBeenCalledOnce());
  await waitFor(() => expect(mocks.setSetting).toHaveBeenCalledWith('unifiedpush'));
  expect(mocks.enableNative).not.toHaveBeenCalled();
});

it('leaves UnifiedPush alone after Firebase failed in this run', async () => {
  mocks.config = firebaseConfig;
  mocks.nativeConfigured = true;
  mocks.fcm = { available: true };
  mocks.nativeFailedThisRun = true;
  mocks.settings = {
    backgroundPushEnabled: true,
    backgroundPushProvider: 'unifiedpush',
    pushTransportMode: 'auto',
  };

  renderFeature();

  await waitFor(() => expect(mocks.enable).toHaveBeenCalledOnce());
  expect(mocks.moveToNative).not.toHaveBeenCalled();
});

it('keeps a manual UnifiedPush choice where Firebase works', async () => {
  mocks.config = firebaseConfig;
  mocks.nativeConfigured = true;
  mocks.fcm = { available: true };

  renderFeature();

  await waitFor(() => expect(mocks.enable).toHaveBeenCalledOnce());
  expect(mocks.moveToNative).not.toHaveBeenCalled();
});

it('registers the pusher again when Firebase renews its token', async () => {
  mocks.config = firebaseConfig;
  mocks.nativeConfigured = true;
  mocks.fcm = { available: true };
  mocks.settings = {
    backgroundPushEnabled: true,
    backgroundPushProvider: 'native',
    pushTransportMode: 'auto',
  };

  renderFeature();
  await waitFor(() => expect(mocks.enableNative).toHaveBeenCalledOnce());
  await waitFor(() => expect(mocks.pushTokenListener).toBeDefined());

  // A UnifiedPush endpoint change, and the token already registered: nothing to do.
  mocks.pushTokenListener?.({ token: 'https://ntfy.sh/up2', provider: 'unifiedpush' });
  mocks.pushTokenListener?.({ token: 'fcm-token', provider: 'fcm' });
  expect(mocks.enableNative).toHaveBeenCalledOnce();

  mocks.enableNative.mockResolvedValue({ pushkey: 'renewed-token' });
  mocks.pushTokenListener?.({ token: 'renewed-token', provider: 'fcm' });
  await waitFor(() => expect(mocks.enableNative).toHaveBeenCalledTimes(2));
});
