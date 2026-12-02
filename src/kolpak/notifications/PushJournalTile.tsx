import { useCallback, useEffect, useState, type CSSProperties } from 'react';
import { Box, Button, Spinner, Text } from 'folds';
import { SettingTile } from '$components/setting-tile';
import { kolpakPushJournal } from '$generated/tauri/commands';
import type {
  PushJournal,
  PushJournalAttempt,
  PushJournalEntry,
  PushJournalNote,
  PushJournalStep,
} from '$generated/tauri/types';
import { useMatrixClient } from '$hooks/useMatrixClient';
import { useSetting } from '$state/hooks/settings';
import { settingsAtom } from '$state/settings';
import { copyToClipboard } from '$utils/dom';
import { isAndroidTauri } from '$utils/platform';
import { onPushKeysCopied } from './pushKeyMirror';

// Settings → Notifications, Android only: the push journal (src-tauri/src/push_journal.rs),
// what happened to each recent encrypted push. One line per push: which way decrypted it, or
// the short error; tapped, the push's tries step by step. "Copy" puts the whole journal on the
// clipboard as plain text, for a bug report.

/** Pushes listed; the journal keeps more, and Copy takes them all. */
const LISTED = 20;

const STEP_NAMES: Record<string, string> = {
  copy: 'key copy',
  device: 'notification device',
  backup: 'key backup',
};

/** A step as people read it; a step this screen does not know keeps its own name. */
export const stepName = (name: string | null | undefined): string =>
  name ? (STEP_NAMES[name] ?? name) : 'unknown step';

const pad = (value: number): string => String(value).padStart(2, '0');

/** `2026-12-02 14:05:01`, local time: plain to read and to paste. */
export const stamp = (at: number): string => {
  const date = new Date(at);
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(
    date.getHours()
  )}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
};

const clock = (at: number): string => stamp(at).slice(11);

const duration = (ms: number): string => (ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} s`);

const attemptName = (n: number): string => (n === 0 ? 'push' : `retry ${n}`);

/** The cause at the end of an error chain: "sync: …: connection reset by peer" → the last. */
const rootCause = (error: string): string => {
  const parts = error.split(': ');
  return parts[parts.length - 1] || error;
};

const clipped = (text: string, max = 90): string =>
  text.length > max ? `${text.slice(0, max - 1)}…` : text;

/** Why an attempt failed, in a few words: from its network step if any, else its last. */
export function shortError(attempt: PushJournalAttempt | undefined): string {
  if (!attempt) return 'no tries recorded';
  const failed = attempt.steps.filter((step) => !step.ok);
  const step = failed.find((s) => s.kind === 'network') ?? failed[failed.length - 1];
  if (!step) return attempt.kind ?? 'failed';
  if (step.kind === 'missing_key') return 'key not found yet';
  if (step.kind === 'network') return `network: ${clipped(rootCause(step.error ?? ''))}`;
  return clipped(step.error ?? 'failed');
}

/** One line for a push: ✓ and what decrypted it, or ✗ and why not. */
export function entrySummary(entry: PushJournalEntry): { ok: boolean; text: string } {
  if (entry.outcome === 'decrypted') {
    const winner = entry.attempts.find((attempt) => attempt.ok);
    const retry = winner && winner.n > 0 ? `, ${attemptName(winner.n)}` : '';
    return { ok: true, text: `✓ ${stepName(entry.via)}${retry}` };
  }
  const tries = entry.attempts.length;
  const parts = [`✗ ${shortError(entry.attempts[tries - 1])}`];
  if (tries > 1) parts.push(`${tries} tries`);
  const last = entry.notes[entry.notes.length - 1];
  if (entry.outcome === 'abandoned' && last) parts.push(last.text);
  return { ok: false, text: parts.join(' · ') };
}

type Moment = { at: number; attempt: PushJournalAttempt } | { at: number; note: PushJournalNote };

/** A push's tries and the notes between them, in order. */
const timeline = (entry: PushJournalEntry): Moment[] =>
  [
    ...entry.attempts.map((attempt) => ({ at: attempt.at, attempt })),
    ...entry.notes.map((note) => ({ at: note.at, note })),
  ].toSorted((a, b) => a.at - b.at);

const attemptLine = (attempt: PushJournalAttempt): string => {
  const head = `${clock(attempt.at)} ${attemptName(attempt.n)} ${attempt.ok ? '✓' : '✗'} ${duration(
    attempt.ms
  )}`;
  if (attempt.ok) return `${head} by ${stepName(attempt.via)}`;
  return attempt.kind ? `${head} [${attempt.kind}]` : head;
};

const stepLine = (step: PushJournalStep): string => {
  let line = `${stepName(step.name)} ${step.ok ? '✓' : '✗'} ${duration(step.ms)}`;
  if (step.kind) line += ` [${step.kind}]`;
  if (step.error) line += `: ${step.error}`;
  if (step.detail) line += ` (${step.detail})`;
  return line;
};

/** The whole journal as text, newest push first, for pasting into a bug report. */
export function journalText(journal: PushJournal, now: number): string {
  const entries = journal.entries.toReversed();
  const lines = [
    `Kolpak push journal, ${entries.length} pushes, newest first (copied ${stamp(now)})`,
  ];
  entries.forEach((entry) => {
    lines.push('', `${stamp(entry.at)} …${entry.event} ${entrySummary(entry).text}`);
    timeline(entry).forEach((moment) => {
      if ('note' in moment) {
        lines.push(`  ${clock(moment.at)} note: ${moment.note.text}`);
        return;
      }
      lines.push(`  ${attemptLine(moment.attempt)}`);
      moment.attempt.steps.forEach((step) => lines.push(`    ${stepLine(step)}`));
    });
  });
  return lines.join('\n');
}

const entryKey = (entry: PushJournalEntry): string => `${entry.at}:${entry.event}`;

const rowStyle: CSSProperties = {
  all: 'unset',
  cursor: 'pointer',
  display: 'block',
  width: '100%',
  fontVariantNumeric: 'tabular-nums',
};

const detailStyle: CSSProperties = {
  paddingLeft: '1em',
  overflowWrap: 'anywhere',
  fontVariantNumeric: 'tabular-nums',
};

function EntryDetails({ entry }: { entry: PushJournalEntry }) {
  return (
    <Box direction="Column" gap="100" style={detailStyle}>
      <Text size="T200">event …{entry.event}</Text>
      {timeline(entry).map((moment) =>
        'note' in moment ? (
          <Text key={`note:${moment.at}:${moment.note.text}`} size="T200">
            {clock(moment.at)} note: {moment.note.text}
          </Text>
        ) : (
          <Box key={`try:${moment.attempt.n}:${moment.at}`} direction="Column" gap="100">
            <Text size="T200">{attemptLine(moment.attempt)}</Text>
            {moment.attempt.steps.map((step) => (
              <Text key={step.name} size="T200" style={{ paddingLeft: '1em' }}>
                {stepLine(step)}
              </Text>
            ))}
          </Box>
        )
      )}
    </Box>
  );
}

export function PushJournalTile() {
  const mx = useMatrixClient();
  const [backgroundPushEnabled] = useSetting(settingsAtom, 'backgroundPushEnabled');
  const [journal, setJournal] = useState<PushJournal>();
  const [error, setError] = useState<string>();
  const [open, setOpen] = useState<ReadonlySet<string>>(() => new Set());
  const [message, setMessage] = useState<string>();
  const [busy, setBusy] = useState(false);
  const show = isAndroidTauri() && backgroundPushEnabled;

  const refresh = useCallback(async (): Promise<PushJournal | undefined> => {
    const userId = mx.getUserId();
    const deviceId = mx.getDeviceId();
    if (!userId || !deviceId) return undefined;
    try {
      const fresh = await kolpakPushJournal({ userId, deviceId });
      setJournal(fresh);
      setError(undefined);
      return fresh;
    } catch (err) {
      setError(String(err));
      return undefined;
    }
  }, [mx]);

  useEffect(() => {
    if (!show) return undefined;
    void refresh();
    return onPushKeysCopied(() => void refresh());
  }, [show, refresh]);

  if (!show) return null;

  const toggle = (key: string) =>
    setOpen((keys) => {
      const next = new Set(keys);
      if (!next.delete(key)) next.add(key);
      return next;
    });

  const copy = async () => {
    setBusy(true);
    setMessage(undefined);
    const fresh = (await refresh()) ?? journal;
    if (fresh) {
      const copied = await copyToClipboard(journalText(fresh, Date.now()));
      setMessage(copied ? 'Copied.' : 'Could not copy to the clipboard.');
    }
    setBusy(false);
  };

  const entries = (journal?.entries ?? []).toReversed().slice(0, LISTED);
  let state: string | undefined;
  if (error) state = `Could not read the log: ${error}`;
  else if (!journal) state = 'Reading…';
  else if (entries.length === 0) state = 'No encrypted notifications yet.';

  return (
    <SettingTile
      title="Notification log"
      focusId="kolpak-push-journal"
      description={
        <Box direction="Column" gap="200">
          <span>
            What happened to the last encrypted notifications: which way decrypted each one, or why
            not. Tap one for its tries. Copy puts the whole log on the clipboard for a bug report;
            it holds no message text.
          </span>
          {state && <span>{state}</span>}
          {entries.length > 0 && (
            <Box direction="Column" gap="100">
              {entries.map((entry) => {
                const key = entryKey(entry);
                const expanded = open.has(key);
                const summary = entrySummary(entry);
                return (
                  <Box key={key} direction="Column" gap="100">
                    <button
                      type="button"
                      style={rowStyle}
                      aria-expanded={expanded}
                      onClick={() => toggle(key)}
                    >
                      <Text as="span" size="T300">
                        {stamp(entry.at).slice(5, 16)} {summary.text}
                      </Text>
                    </button>
                    {expanded && <EntryDetails entry={entry} />}
                  </Box>
                );
              })}
            </Box>
          )}
          {message && <span>{message}</span>}
          <Box gap="200" alignItems="Center" wrap="Wrap">
            <Button
              size="300"
              variant="Secondary"
              fill="Soft"
              radii="300"
              outlined
              disabled={busy}
              onClick={() => void copy()}
            >
              <Text size="B300">Copy</Text>
            </Button>
            <Button
              size="300"
              variant="Secondary"
              fill="Soft"
              radii="300"
              outlined
              disabled={busy}
              onClick={() => void refresh()}
            >
              <Text size="B300">Refresh</Text>
            </Button>
            {busy && <Spinner size="200" variant="Secondary" />}
          </Box>
        </Box>
      }
    />
  );
}
