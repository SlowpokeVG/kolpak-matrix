import { render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { PushKeysStatus } from '$generated/tauri/types';
import type * as Platform from '$utils/platform';
import { PushKeysTile } from './PushKeysTile';

const native = vi.hoisted(() => ({
  kolpakPushKeysStatus: vi.fn<() => Promise<PushKeysStatus>>(),
}));
vi.mock('$generated/tauri/commands', () => native);
vi.mock('./pushKeyMirror', () => ({
  checkPushDecryption: vi.fn<() => Promise<undefined>>(),
  copyPushKeysNow: vi.fn<() => Promise<void>>(),
  onPushKeysCopied: () => () => undefined,
}));
const mx = vi.hoisted(() => ({ getUserId: () => '@me:x', getDeviceId: () => 'PHONE' }));
vi.mock('$hooks/useMatrixClient', () => ({ useMatrixClient: () => mx }));
vi.mock('$state/hooks/settings', () => ({ useSetting: () => [true, () => undefined] }));
vi.mock('$utils/platform', async (importOriginal) => ({
  ...(await importOriginal<typeof Platform>()),
  isAndroidTauri: () => true,
}));
vi.mock('$components/setting-tile', () => ({
  SettingTile: ({ title, description }: { title: string; description: React.ReactNode }) => (
    <div>
      <h3>{title}</h3>
      {description}
    </div>
  ),
}));

const status = (lastPush: PushKeysStatus['lastPush']): PushKeysStatus => ({
  sessions: 3,
  lastCopy: null,
  lastPush,
  app: {},
});

describe('PushKeysTile', () => {
  it('says which retry decrypted the last notification, and by what', async () => {
    native.kolpakPushKeysStatus.mockResolvedValueOnce(
      status({ at: 1, ok: true, via: 'device', attempt: 2 })
    );
    render(<PushKeysTile />);
    expect(
      await screen.findByText(/Last notification decrypted by the notification device \(retry 2\)/)
    ).toBeTruthy();
  });

  it('says nothing of retries for the push itself', async () => {
    native.kolpakPushKeysStatus.mockResolvedValueOnce(
      status({ at: 1, ok: false, error: 'no key', attempt: 0 })
    );
    render(<PushKeysTile />);
    expect(await screen.findByText(/Last notification not decrypted .*: no key/)).toBeTruthy();
    expect(screen.queryByText(/retry/)).toBeNull();
  });
});
