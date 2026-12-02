import { useEffect } from 'react';
import { getSlidingSyncManager } from '$client/initMatrix';
import { useMatrixClient } from '$hooks/useMatrixClient';
import { isAndroidTauri } from '$utils/platform';
import { startBackupKeyMirror } from './backupKeyMirror';
import { startPushKeyMirror } from './pushKeyMirror';

/**
 * Android: keeps the native push path's copy of the room keys fresh (pushKeyMirror.ts), and
 * hands it the key backup's key, so a push can fetch a missing key from the backup
 * (backupKeyMirror.ts, src-tauri/src/push_backup.rs).
 */
export function PushKeyMirror() {
  const mx = useMatrixClient();
  useEffect(() => {
    if (!isAndroidTauri()) return undefined;
    const mirror = startPushKeyMirror(mx, {
      syncMode: () => (getSlidingSyncManager(mx) ? 'sliding' : 'classic'),
    });
    const stopBackupKey = startBackupKeyMirror(mx);
    return () => {
      mirror.stop();
      stopBackupKey();
    };
  }, [mx]);
  return null;
}
