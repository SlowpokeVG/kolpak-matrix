import { kolpakPushBackupKeySet } from '$generated/tauri/commands';
import type { MatrixClient } from '$types/matrix-sdk';
import { CryptoEvent } from '$types/matrix-sdk';
import { createLogger } from '$utils/debug';

// Kolpak, Android: the key backup's decryption key for the native push path
// (src-tauri/src/push_backup.rs).
//
// When a push's room key is neither in the native copy of the room keys (pushKeyMirror.ts)
// nor with the notification device (notifyDevice.ts), the push service asks the account's key
// backup on the server for that one key. The backup only opens with its decryption key, which
// this session holds once it is verified (from secret storage or another device). This hands
// the key over, with the backup version it opens, whenever either changes; the native side
// checks it against the backup's public key before keeping it, and keeps it in app-private
// storage next to the copy of the room keys. Signing out wipes both (wipePushKeys).

const log = createLogger('kolpak:backup-key');

const START_DELAY_MS = 15_000;
/** The key rarely changes, and the events below catch most changes; this is a safety net. */
const PERIOD_MS = 30 * 60_000;
const MEGOLM_BACKUP_V1 = 'm.megolm_backup.v1.curve25519-aes-sha2';

export const toUnpaddedBase64 = (bytes: Uint8Array): string => {
  let binary = '';
  bytes.forEach((byte) => {
    binary += String.fromCharCode(byte);
  });
  return btoa(binary).replace(/=+$/, '');
};

/**
 * A short fingerprint of what was handed over, so the same key is not handed over again,
 * without keeping a second copy of the key around for the app's lifetime (FNV-1a).
 */
const fingerprint = (version: string, key: Uint8Array): string => {
  let hash = 0x811c9dc5;
  key.forEach((byte) => {
    hash = Math.imul(hash ^ byte, 0x01000193) >>> 0;
  });
  return `${version}:${hash.toString(16)}`;
};

const NO_KEY = 'none';

/**
 * Android only (the caller checks the platform): keep the native push path's copy of the key
 * backup's decryption key current. Returns a function that stops it.
 */
export function startBackupKeyMirror(mx: MatrixClient): () => void {
  const userId = mx.getUserId();
  const deviceId = mx.getDeviceId();
  if (!userId || !deviceId) return () => undefined;

  let stopped = false;
  let running: Promise<void> | undefined;
  let again = false;
  /** What the native side holds, as far as this session knows. */
  let handedOver: string | undefined;

  const handOver = async (): Promise<void> => {
    const crypto = mx.getCrypto();
    if (!crypto) return;
    const key = await crypto.getSessionBackupPrivateKey();
    if (stopped) return;
    if (!key) {
      // No key (any more): the one kept natively opens nothing this session can vouch for.
      if (handedOver === NO_KEY) return;
      await kolpakPushBackupKeySet({
        userId,
        deviceId,
        version: null,
        keyBase64: null,
        publicKey: null,
      });
      handedOver = NO_KEY;
      return;
    }
    try {
      const info = await crypto.getKeyBackupInfo().catch(() => null);
      // Null while backups are not enabled (yet, or for an untrusted backup); then the
      // server's backup, which the key must open (checked natively against its public key).
      const version = (await crypto.getActiveSessionBackupVersion()) ?? info?.version ?? null;
      if (!version || stopped) return;
      const authData = info?.version === version ? info.auth_data : undefined;
      const publicKey =
        info?.algorithm === MEGOLM_BACKUP_V1 && authData && 'public_key' in authData
          ? authData.public_key
          : null;
      const current = fingerprint(version, key);
      if (current === handedOver) return;
      const changed = await kolpakPushBackupKeySet({
        userId,
        deviceId,
        version,
        keyBase64: toUnpaddedBase64(key),
        publicKey,
      });
      handedOver = current;
      log.log('backup key for notifications', { version, changed, checked: publicKey !== null });
    } finally {
      key.fill(0);
    }
  };

  const run = (): Promise<void> => {
    if (stopped) return Promise.resolve();
    if (running) {
      again = true;
      return running;
    }
    running = handOver()
      .catch((error: unknown) => log.warn('handing over the backup key failed', error))
      .finally(() => {
        running = undefined;
        if (again) {
          again = false;
          void run();
        }
      });
    return running;
  };

  const onChange = (): void => {
    void run();
  };

  const first = window.setTimeout(onChange, START_DELAY_MS);
  const timer = window.setInterval(onChange, PERIOD_MS);
  // The key arrives (verification, secret storage) or the backup is switched on, off or reset.
  mx.on(CryptoEvent.KeyBackupDecryptionKeyCached, onChange);
  mx.on(CryptoEvent.KeyBackupStatus, onChange);

  return () => {
    stopped = true;
    window.clearTimeout(first);
    window.clearInterval(timer);
    mx.off(CryptoEvent.KeyBackupDecryptionKeyCached, onChange);
    mx.off(CryptoEvent.KeyBackupStatus, onChange);
  };
}
