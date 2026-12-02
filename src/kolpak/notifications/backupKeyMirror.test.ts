import { EventEmitter } from 'events';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { KeyBackupInfo, MatrixClient } from '$types/matrix-sdk';
import { CryptoEvent } from '$types/matrix-sdk';
import { startBackupKeyMirror, toUnpaddedBase64 } from './backupKeyMirror';

const commands = vi.hoisted(() => ({
  kolpakPushBackupKeySet: vi.fn<(params: unknown) => Promise<boolean>>(async () => true),
}));
vi.mock('$generated/tauri/commands', () => commands);

const KEY = Uint8Array.from({ length: 32 }, (_, i) => i + 1);
const KEY_BASE64 = Buffer.from(KEY).toString('base64').replace(/=+$/, '');

function fakeClient() {
  const emitter = new EventEmitter();
  const state = {
    key: KEY as Uint8Array | null,
    active: '1' as string | null,
    info: {
      algorithm: 'm.megolm_backup.v1.curve25519-aes-sha2',
      auth_data: { public_key: 'PUBLICKEY' },
      version: '1',
      count: 0,
      etag: '0',
    } as KeyBackupInfo | null,
  };
  const handedOut: Uint8Array[] = [];
  const crypto = {
    // A fresh copy each time, as RustCrypto returns.
    getSessionBackupPrivateKey: vi.fn<() => Promise<Uint8Array | null>>(async () => {
      if (!state.key) return null;
      const copy = new Uint8Array(state.key);
      handedOut.push(copy);
      return copy;
    }),
    getActiveSessionBackupVersion: vi.fn<() => Promise<string | null>>(async () => state.active),
    getKeyBackupInfo: vi.fn<() => Promise<KeyBackupInfo | null>>(async () => state.info),
  };
  const mx = Object.assign(emitter, {
    getUserId: () => '@me:example.org',
    getDeviceId: () => 'PHONE',
    getCrypto: () => crypto,
  }) as unknown as MatrixClient;
  return { mx, emitter, state, handedOut };
}

const settle = () => vi.advanceTimersByTimeAsync(0);

describe('backup key mirror', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    commands.kolpakPushBackupKeySet.mockReset();
    commands.kolpakPushBackupKeySet.mockResolvedValue(true);
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it('encodes like the Rust side reads it', () => {
    expect(toUnpaddedBase64(KEY)).toBe(KEY_BASE64);
    expect(toUnpaddedBase64(Uint8Array.of(0xfb, 0xff))).toBe('+/8');
  });

  it('hands the key over shortly after start, checked against the backup, and only once', async () => {
    const { mx, emitter, handedOut } = fakeClient();
    const stop = startBackupKeyMirror(mx);
    await vi.advanceTimersByTimeAsync(14_000);
    expect(commands.kolpakPushBackupKeySet).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1_000);
    expect(commands.kolpakPushBackupKeySet).toHaveBeenCalledTimes(1);
    expect(commands.kolpakPushBackupKeySet).toHaveBeenCalledWith({
      userId: '@me:example.org',
      deviceId: 'PHONE',
      version: '1',
      keyBase64: KEY_BASE64,
      publicKey: 'PUBLICKEY',
    });
    // The key's bytes do not linger in memory.
    expect(handedOut.every((copy) => copy.every((byte) => byte === 0))).toBe(true);

    // Unchanged: nothing crosses the bridge again, on events or on the timer.
    emitter.emit(CryptoEvent.KeyBackupDecryptionKeyCached, '1');
    emitter.emit(CryptoEvent.KeyBackupStatus, true);
    await vi.advanceTimersByTimeAsync(31 * 60_000);
    expect(commands.kolpakPushBackupKeySet).toHaveBeenCalledTimes(1);
    stop();
  });

  it('follows a new backup and a key that goes away', async () => {
    const { mx, emitter, state } = fakeClient();
    const stop = startBackupKeyMirror(mx);
    await vi.advanceTimersByTimeAsync(15_000);

    state.key = Uint8Array.from({ length: 32 }, () => 7);
    state.active = '2';
    state.info = { ...state.info!, version: '2', auth_data: { public_key: 'NEWPUBLIC' } };
    emitter.emit(CryptoEvent.KeyBackupDecryptionKeyCached, '2');
    await settle();
    expect(commands.kolpakPushBackupKeySet).toHaveBeenLastCalledWith(
      expect.objectContaining({ version: '2', publicKey: 'NEWPUBLIC' })
    );

    state.key = null;
    emitter.emit(CryptoEvent.KeyBackupStatus, false);
    await settle();
    expect(commands.kolpakPushBackupKeySet).toHaveBeenLastCalledWith({
      userId: '@me:example.org',
      deviceId: 'PHONE',
      version: null,
      keyBase64: null,
      publicKey: null,
    });
    emitter.emit(CryptoEvent.KeyBackupStatus, false);
    await settle();
    expect(commands.kolpakPushBackupKeySet).toHaveBeenCalledTimes(3);
    stop();
  });

  it("uses the server's backup while backups are not enabled, and waits while nothing is known", async () => {
    const { mx, emitter, state } = fakeClient();
    state.active = null;
    state.info = null;
    const stop = startBackupKeyMirror(mx);
    await vi.advanceTimersByTimeAsync(15_000);
    expect(commands.kolpakPushBackupKeySet).not.toHaveBeenCalled();

    state.info = {
      algorithm: 'm.megolm_backup.v1.curve25519-aes-sha2',
      auth_data: { public_key: 'PUBLICKEY' },
      version: '5',
      count: 0,
      etag: '0',
    };
    emitter.emit(CryptoEvent.KeyBackupStatus, false);
    await settle();
    expect(commands.kolpakPushBackupKeySet).toHaveBeenLastCalledWith(
      expect.objectContaining({ version: '5', publicKey: 'PUBLICKEY' })
    );
    stop();
  });

  it('does not vouch with the public key of another backup version', async () => {
    const { mx, state } = fakeClient();
    state.active = '3';
    const stop = startBackupKeyMirror(mx);
    await vi.advanceTimersByTimeAsync(15_000);
    expect(commands.kolpakPushBackupKeySet).toHaveBeenLastCalledWith(
      expect.objectContaining({ version: '3', publicKey: null })
    );
    stop();
  });

  it('tries again later when the native side refuses', async () => {
    const { mx, emitter } = fakeClient();
    commands.kolpakPushBackupKeySet.mockRejectedValueOnce(new Error('does not open the backup'));
    const stop = startBackupKeyMirror(mx);
    await vi.advanceTimersByTimeAsync(15_000);
    expect(commands.kolpakPushBackupKeySet).toHaveBeenCalledTimes(1);
    emitter.emit(CryptoEvent.KeyBackupDecryptionKeyCached, '1');
    await settle();
    expect(commands.kolpakPushBackupKeySet).toHaveBeenCalledTimes(2);
    stop();
  });

  it('stops', async () => {
    const { mx, emitter } = fakeClient();
    const stop = startBackupKeyMirror(mx);
    stop();
    emitter.emit(CryptoEvent.KeyBackupDecryptionKeyCached, '1');
    await vi.advanceTimersByTimeAsync(60 * 60_000);
    expect(commands.kolpakPushBackupKeySet).not.toHaveBeenCalled();
    expect(emitter.listenerCount(CryptoEvent.KeyBackupStatus)).toBe(0);
    expect(emitter.listenerCount(CryptoEvent.KeyBackupDecryptionKeyCached)).toBe(0);
  });
});
