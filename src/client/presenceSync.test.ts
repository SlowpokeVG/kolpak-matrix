import { describe, expect, it, vi } from 'vitest';
import type { MatrixClient } from '$types/matrix-sdk';
import { PresenceSyncManager } from './presenceSync';

// Kolpak: the presence poll is a classic /sync, which acknowledges (and so deletes on the
// server) the device's to-device messages. It must process them, not drop them, and only
// move its token on once they are processed.

type Response = { next_batch: string; to_device: { events: object[] } };

const client = (authedRequest: ReturnType<typeof vi.fn>, crypto: Record<string, unknown>) =>
  ({
    getCrypto: () => crypto,
    getUserId: () => '@me:example.org',
    getOrCreateFilter: vi.fn<() => Promise<string>>().mockResolvedValue('presence-filter'),
    getEventMapper: () => () => undefined,
    clientRunning: true,
    emit: vi.fn<() => boolean>(),
    http: { authedRequest },
  }) as unknown as MatrixClient;

const keyEvent = { type: 'm.room.encrypted', sender: '@alice:example.org', content: {} };

describe('PresenceSyncManager', () => {
  it('hands the to-device messages it acknowledges to the crypto machine', async () => {
    const preprocessToDeviceMessages = vi
      .fn<(events: object[]) => Promise<object[]>>()
      .mockResolvedValue([]);
    const processKeyCounts = vi.fn<() => Promise<void>>().mockResolvedValue(undefined);
    const authedRequest = vi
      .fn<() => Promise<Response>>()
      .mockResolvedValue({ next_batch: 'next', to_device: { events: [keyEvent] } });
    const manager = new PresenceSyncManager(
      client(authedRequest, { preprocessToDeviceMessages, processKeyCounts }),
      1,
      10
    );

    manager.start();
    await vi.waitFor(() => expect(preprocessToDeviceMessages).toHaveBeenCalledWith([keyEvent]));
    manager.dispose();
  });

  it('asks again from the same point when processing fails', async () => {
    const preprocessToDeviceMessages = vi
      .fn<(events: object[]) => Promise<object[]>>()
      .mockRejectedValueOnce(new Error('store busy'))
      .mockResolvedValue([]);
    const processKeyCounts = vi.fn<() => Promise<void>>().mockResolvedValue(undefined);
    const authedRequest = vi
      .fn<(method: string, path: string, query: { since?: string }) => Promise<Response>>()
      .mockResolvedValue({ next_batch: 'next', to_device: { events: [keyEvent] } });
    const manager = new PresenceSyncManager(
      client(authedRequest, { preprocessToDeviceMessages, processKeyCounts }),
      1,
      10
    );

    manager.start();
    await vi.waitFor(() => expect(authedRequest.mock.calls.length).toBeGreaterThanOrEqual(2), {
      timeout: 3000,
    });
    manager.dispose();
    // The failed batch was not acknowledged: the second request starts from the same place.
    expect(authedRequest.mock.calls[0]?.[2]?.since).toBeUndefined();
    expect(authedRequest.mock.calls[1]?.[2]?.since).toBeUndefined();
  });
});
