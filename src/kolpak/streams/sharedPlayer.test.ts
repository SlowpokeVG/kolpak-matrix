import { createElement, useRef } from 'react';
import { act, render } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { StreamSource } from './stats';
import type * as SharedPlayer from './sharedPlayer';

// The shared player: it reloads a stream whose signal was lost, and on a phone hands the
// video to the mini player instead of stopping when the view that showed it closes.

const attach = vi.hoisted(() =>
  vi.fn<(video: HTMLVideoElement, source: unknown, onError: () => void) => Promise<() => void>>()
);
vi.mock('./player', () => ({ attachStream: attach }));

const SOURCE: StreamSource = { protocol: 'flv', url: 'wss://example/live.flv' } as StreamSource;

type Player = typeof SharedPlayer;

let player: Player;

/** The video the player made, with playback faked (jsdom does not play anything). */
const fakePlayback = (video: HTMLVideoElement) => {
  let time = 0;
  Object.defineProperty(video, 'paused', { configurable: true, get: () => false });
  Object.defineProperty(video, 'currentTime', { configurable: true, get: () => time });
  return {
    advance: (seconds: number) => {
      time += seconds;
    },
  };
};

const flush = async () => {
  await act(async () => {
    await Promise.resolve();
  });
};

beforeEach(async () => {
  vi.useFakeTimers();
  vi.resetModules();
  attach.mockReset();
  attach.mockImplementation(async () => () => undefined);
  player = await import('./sharedPlayer');
});

afterEach(() => {
  player.stopStream();
  vi.useRealTimers();
});

describe('reconnecting', () => {
  it('loads the source again after the player reports an error', async () => {
    player.playStream(SOURCE);
    await flush();
    expect(attach).toHaveBeenCalledTimes(1);
    const onError = attach.mock.calls[0]![2];

    act(() => onError());
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    expect(attach).toHaveBeenCalledTimes(2);
  });

  it('notices a picture that stopped moving and reloads it', async () => {
    player.playStream(SOURCE);
    await flush();
    const video = attach.mock.calls[0]![0];
    const playback = fakePlayback(video);
    video.dispatchEvent(new Event('playing'));

    // Moving: nothing happens.
    for (let i = 0; i < 10; i += 1) {
      playback.advance(2);
      // oxlint-disable-next-line no-await-in-loop
      await act(async () => {
        await vi.advanceTimersByTimeAsync(2_000);
      });
    }
    expect(attach).toHaveBeenCalledTimes(1);

    // Frozen on the last frame: reloaded after the stall limit and a short pause.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(player.STALL_MS + 4_000);
    });
    expect(attach).toHaveBeenCalledTimes(2);
  });

  it('tries again at once when the network comes back', async () => {
    player.playStream(SOURCE);
    await flush();
    // Several failures in a row: the next try is a while away.
    for (let i = 0; i < 4; i += 1) {
      act(() => attach.mock.calls.at(-1)![2]());
      // oxlint-disable-next-line no-await-in-loop
      await act(async () => {
        await vi.advanceTimersByTimeAsync(2 ** i * 1_000);
      });
    }
    const before = attach.mock.calls.length;
    act(() => attach.mock.calls.at(-1)![2]());
    act(() => {
      window.dispatchEvent(new Event('online'));
    });
    expect(attach.mock.calls.length).toBe(before + 1);
  });

  it('stops watching once the stream is stopped', async () => {
    player.playStream(SOURCE);
    await flush();
    player.stopStream();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(player.LOAD_TIMEOUT_MS * 3);
    });
    expect(attach).toHaveBeenCalledTimes(1);
  });
});

describe('the mini player', () => {
  function Host() {
    const ref = useRef<HTMLDivElement>(null);
    player.usePlayerHost(ref);
    return createElement('div', { ref });
  }

  it('takes the stream when the view showing it closes on a phone', async () => {
    const withdraw = player.offerMiniPlayer();
    player.playStream(SOURCE);
    await flush();
    const view = render(createElement(Host));
    view.unmount();
    await flush();
    let snapshot: ReturnType<Player['usePlayer']> | undefined;
    function Probe() {
      snapshot = player.usePlayer();
      return null;
    }
    render(createElement(Probe));
    expect(snapshot?.mini).toBe(true);
    expect(snapshot?.status).toBe('loading');

    // A view opening again takes it back.
    render(createElement(Host));
    expect(snapshot?.mini).toBe(false);
    withdraw();
  });

  it('is not there on a desktop: closing the view stops the stream', async () => {
    player.playStream(SOURCE);
    await flush();
    const view = render(createElement(Host));
    view.unmount();
    await flush();
    let status: string | undefined;
    function Probe() {
      status = player.usePlayer().status;
      return null;
    }
    render(createElement(Probe));
    expect(status).toBe('idle');
  });
});
