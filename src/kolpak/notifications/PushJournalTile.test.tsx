import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { PushJournal, PushJournalAttempt, PushJournalEntry } from '$generated/tauri/types';
import type * as Platform from '$utils/platform';
import { PushJournalTile, entrySummary, journalText } from './PushJournalTile';

const native = vi.hoisted(() => ({
  kolpakPushJournal: vi.fn<(params: { userId: string; deviceId: string }) => Promise<unknown>>(),
}));
vi.mock('$generated/tauri/commands', () => native);
const dom = vi.hoisted(() => ({
  copyToClipboard: vi.fn<(text: string) => Promise<boolean>>(async () => true),
}));
vi.mock('$utils/dom', () => dom);
vi.mock('./pushKeyMirror', () => ({ onPushKeysCopied: () => () => undefined }));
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

const at = (hours: number, minutes: number, seconds = 0) =>
  new Date(2026, 11, 2, hours, minutes, seconds).getTime();

/** The push itself lost its connection. */
const lostConnection: PushJournalAttempt = {
  n: 0,
  at: at(14, 5, 1),
  ms: 3200,
  ok: false,
  kind: 'network',
  steps: [
    { name: 'copy', ok: false, ms: 4, kind: 'missing_key', error: 'no room key' },
    {
      name: 'device',
      ok: false,
      ms: 3100,
      kind: 'network',
      error:
        'sync: error sending request for url (https://matrix.example.org/_matrix/client/v3/sync): client error (SendRequest): connection closed before message completed (4 tries)',
      detail: '3 requests resent',
    },
  ],
};

/** Lost the connection on the push, decrypted by the device on the first retry. */
const recovered: PushJournalEntry = {
  at: at(14, 5, 1),
  event: 'abcdefgh',
  outcome: 'decrypted',
  via: 'device',
  attempts: [
    lostConnection,
    {
      n: 1,
      at: at(14, 5, 16),
      ms: 820,
      ok: true,
      via: 'device',
      steps: [
        { name: 'copy', ok: false, ms: 3, kind: 'missing_key', error: 'no room key' },
        { name: 'device', ok: true, ms: 815, detail: '1 sync, 1 room key' },
      ],
    },
  ],
  notes: [{ at: at(14, 5, 3), text: 'offline: retrying as soon as the network is back' }],
};

const abandoned: PushJournalEntry = {
  at: at(14, 30),
  event: 'ijklmnop',
  outcome: 'abandoned',
  attempts: [
    {
      n: 0,
      at: at(14, 30),
      ms: 900,
      ok: false,
      kind: 'missing_key',
      steps: [
        { name: 'copy', ok: false, ms: 5, kind: 'missing_key', error: 'no room key' },
        { name: 'device', ok: false, ms: 890, kind: 'missing_key', error: 'no room key' },
      ],
    },
  ],
  notes: [{ at: at(14, 31), text: 'the notification is gone (read or dismissed)' }],
};

const quick: PushJournalEntry = {
  at: at(15, 0),
  event: 'qrstuvwx',
  outcome: 'decrypted',
  via: 'copy',
  attempts: [{ n: 0, at: at(15, 0), ms: 12, ok: true, via: 'copy', steps: [] }],
  notes: [],
};

const journal: PushJournal = { entries: [recovered, abandoned, quick] };

const copiedText = (): string => dom.copyToClipboard.mock.calls.at(-1)?.[0] ?? '';

/** The push rows (the buttons that open a push), top to bottom. */
const rows = () =>
  screen
    .getAllByRole('button')
    .filter((button) => button.hasAttribute('aria-expanded'))
    .map((button) => button.textContent);

describe('PushJournalTile', () => {
  beforeEach(() => {
    native.kolpakPushJournal.mockReset();
    dom.copyToClipboard.mockClear();
  });

  it('lists the pushes newest first, one line each', async () => {
    native.kolpakPushJournal.mockResolvedValue(journal);
    render(<PushJournalTile />);

    await screen.findByText('12-02 15:00 ✓ key copy');
    expect(native.kolpakPushJournal).toHaveBeenCalledWith({ userId: '@me:x', deviceId: 'PHONE' });
    expect(rows()).toEqual([
      '12-02 15:00 ✓ key copy',
      '12-02 14:30 ✗ key not found yet · the notification is gone (read or dismissed)',
      '12-02 14:05 ✓ notification device, retry 1',
    ]);
  });

  it('opens a push to show its tries step by step', async () => {
    native.kolpakPushJournal.mockResolvedValue(journal);
    render(<PushJournalTile />);
    const row = await screen.findByText('12-02 14:05 ✓ notification device, retry 1');

    fireEvent.click(row);
    expect(screen.getByText('event …abcdefgh')).toBeTruthy();
    expect(screen.getByText('14:05:01 push ✗ 3.2 s [network]')).toBeTruthy();
    expect(
      screen.getByText(
        /^notification device ✗ 3.1 s \[network\]: sync: error sending request .* \(3 requests resent\)$/
      )
    ).toBeTruthy();
    expect(
      screen.getByText('14:05:03 note: offline: retrying as soon as the network is back')
    ).toBeTruthy();
    expect(screen.getByText('14:05:16 retry 1 ✓ 820 ms by notification device')).toBeTruthy();
    expect(screen.getByText('notification device ✓ 815 ms (1 sync, 1 room key)')).toBeTruthy();

    fireEvent.click(row);
    expect(screen.queryByText('event …abcdefgh')).toBeNull();
  });

  it('copies the whole journal as text', async () => {
    native.kolpakPushJournal.mockResolvedValue(journal);
    render(<PushJournalTile />);
    await screen.findByText('12-02 15:00 ✓ key copy');

    fireEvent.click(screen.getByText('Copy'));

    expect(await screen.findByText('Copied.')).toBeTruthy();
    const text = copiedText();
    expect(text).toMatch(/^Kolpak push journal, 3 pushes, newest first \(copied /);
    expect(text).toContain('2026-12-02 14:05:01 …abcdefgh ✓ notification device, retry 1');
    expect(text).toContain('  14:05:01 push ✗ 3.2 s [network]');
    expect(text).toContain('    key copy ✗ 4 ms [missing_key]: no room key');
    expect(text).toContain('  14:05:03 note: offline: retrying as soon as the network is back');
    expect(text).toContain('2026-12-02 15:00:00 …qrstuvwx ✓ key copy');
    // Newest first.
    expect(text.indexOf('…qrstuvwx')).toBeLessThan(text.indexOf('…abcdefgh'));
  });

  it('lists the last 20 pushes and copies them all', async () => {
    const many = Array.from({ length: 25 }, (_, n) => ({
      ...quick,
      at: at(10, n),
      event: `event${String(n).padStart(3, '0')}`,
    }));
    native.kolpakPushJournal.mockResolvedValue({ entries: many });
    render(<PushJournalTile />);
    await screen.findByText('12-02 10:24 ✓ key copy');

    expect(rows()).toHaveLength(20);
    fireEvent.click(screen.getByText('Copy'));
    await waitFor(() => expect(dom.copyToClipboard).toHaveBeenCalled());
    expect(copiedText()).toContain('…event000');
  });

  it('says so when there is nothing yet, or what went wrong', async () => {
    native.kolpakPushJournal.mockResolvedValueOnce({ entries: [] });
    const { unmount } = render(<PushJournalTile />);
    expect(await screen.findByText('No encrypted notifications yet.')).toBeTruthy();
    unmount();

    native.kolpakPushJournal.mockRejectedValueOnce(new Error('no such command'));
    render(<PushJournalTile />);
    expect(await screen.findByText(/Could not read the log: .*no such command/)).toBeTruthy();
  });
});

describe('entrySummary', () => {
  it('names the network failure by its cause', () => {
    const failed: PushJournalEntry = {
      ...recovered,
      outcome: 'failed',
      via: null,
      attempts: [lostConnection, { ...lostConnection, n: 1 }],
      notes: [],
    };
    expect(entrySummary(failed)).toEqual({
      ok: false,
      text: '✗ network: connection closed before message completed (4 tries) · 2 tries',
    });
  });

  it('keeps an unknown step under its own name', () => {
    expect(entrySummary({ ...quick, via: 'backup' }).text).toBe('✓ key backup');
    expect(entrySummary({ ...quick, via: 'carrier-pigeon' }).text).toBe('✓ carrier-pigeon');
  });
});

describe('journalText', () => {
  it('writes a push with its tries and notes in order', () => {
    expect(journalText({ entries: [abandoned] }, at(15, 0)).split('\n')).toEqual([
      'Kolpak push journal, 1 pushes, newest first (copied 2026-12-02 15:00:00)',
      '',
      '2026-12-02 14:30:00 …ijklmnop ✗ key not found yet · the notification is gone (read or dismissed)',
      '  14:30:00 push ✗ 900 ms [missing_key]',
      '    key copy ✗ 5 ms [missing_key]: no room key',
      '    notification device ✗ 890 ms [missing_key]: no room key',
      '  14:31:00 note: the notification is gone (read or dismissed)',
    ]);
  });
});
