import { useEffect, useSyncExternalStore, type RefObject } from 'react';
import { attachStream } from './player';
import type { StreamSource } from './stats';
import { readStreamVolume, saveStreamVolume } from './streamStore';
import { BLANK_POSTER } from '$utils/videoFrame';

// One player for the whole app (AI/SPEC.md §6): a single <video> that is moved between the
// dock and theater mode instead of being reloaded. Whichever view is on screen hosts it.
// When no view hosts it any more, playback stops, except on a phone, where it goes on in
// the floating mini player (MiniPlayer.tsx) until that is closed.
//
// Kolpak: the signal is watched. A player error, or a picture that has not moved for a
// while, reloads the same source, again and again with growing pauses while the channel
// is still wanted, and at once when the browser says the network is back. Before, a lost
// connection left the last frame on screen until the stream was closed and opened again.

export type PlayerStatus = 'idle' | 'loading' | 'playing' | 'error';

export type PlayerSnapshot = {
  status: PlayerStatus;
  /** Which source is loaded, as `protocol url`; null while idle. */
  sourceKey: string | null;
  /** The signal was lost; loading again. */
  reconnecting: boolean;
  /** The video is in the floating mini player (phone). */
  mini: boolean;
};

export const sourceKeyOf = (source: StreamSource): string => `${source.protocol} ${source.url}`;

/** No new frame for this long while playing: the signal is gone. */
export const STALL_MS = 10_000;
/** Still not playing after this long: try again. */
export const LOAD_TIMEOUT_MS = 20_000;
const RETRY_BASE_MS = 1_000;
const RETRY_MAX_MS = 15_000;
const WATCH_EVERY_MS = 2_000;

let video: HTMLVideoElement | undefined;
let snapshot: PlayerSnapshot = {
  status: 'idle',
  sourceKey: null,
  reconnecting: false,
  mini: false,
};
let stop: (() => void) | undefined;
let generation = 0;
let source: StreamSource | undefined;
let attempts = 0;
let retryTimer: number | undefined;
let watchTimer: number | undefined;
let lastTime = -1;
let lastProgressAt = 0;
let miniAvailable = false;
const listeners = new Set<() => void>();

const set = (patch: Partial<PlayerSnapshot>): void => {
  snapshot = { ...snapshot, ...patch };
  listeners.forEach((listener) => listener());
};

const resetProgress = (): void => {
  lastTime = video?.currentTime ?? -1;
  lastProgressAt = Date.now();
};

function element(): HTMLVideoElement {
  if (!video) {
    const created = document.createElement('video');
    created.className = 'kolpak-stream__video';
    created.playsInline = true;
    // Kolpak: no webview placeholder (a grey box with a play icon on Android) while loading.
    created.poster = BLANK_POSTER;
    created.addEventListener('playing', () => {
      if (!snapshot.sourceKey) return;
      attempts = 0;
      resetProgress();
      set({ status: 'playing', reconnecting: false });
      // The mini player has its own buttons; the system ones do not fit there.
      created.controls = !snapshot.mini;
    });
    created.addEventListener('volumechange', () => {
      if (!created.muted) saveStreamVolume(created.volume);
    });
    video = created;
  }
  return video;
}

const clearRetry = (): void => {
  window.clearTimeout(retryTimer);
  retryTimer = undefined;
};

const stopWatch = (): void => {
  window.clearInterval(watchTimer);
  watchTimer = undefined;
};

function load(from: StreamSource, reconnecting: boolean): void {
  const target = element();
  stop?.();
  stop = undefined;
  const current = ++generation;
  resetProgress();
  set({ status: 'loading', sourceKey: sourceKeyOf(from), reconnecting });
  attachStream(target, from, () => {
    if (current === generation) signalLost();
  })
    .then((made) => {
      if (current === generation) stop = made;
      else made();
    })
    .catch(() => {
      // The webview cannot play this format at all: trying again will not help.
      if (current === generation) set({ status: 'error', reconnecting: false });
    });
}

/** The connection dropped: drop the dead player and load the same source again soon. */
function signalLost(): void {
  if (!source || retryTimer !== undefined) return;
  generation += 1;
  stop?.();
  stop = undefined;
  set({ status: 'loading', reconnecting: true });
  const delay = Math.min(RETRY_MAX_MS, RETRY_BASE_MS * 2 ** attempts);
  attempts += 1;
  retryTimer = window.setTimeout(() => {
    retryTimer = undefined;
    if (source) load(source, true);
  }, delay);
}

/** Every few seconds: has the picture moved since last time? */
function watch(): void {
  if (!video || !source || retryTimer !== undefined) return;
  // A hidden page may not decode at all; judge it again once it is seen.
  if (document.visibilityState === 'hidden') {
    resetProgress();
    return;
  }
  // Paused with the video's own controls: the user's choice, not a lost signal.
  if (snapshot.status === 'playing' && video.paused) {
    resetProgress();
    return;
  }
  if (video.currentTime !== lastTime) {
    resetProgress();
    return;
  }
  const limit = snapshot.status === 'playing' ? STALL_MS : LOAD_TIMEOUT_MS;
  if (Date.now() - lastProgressAt >= limit) signalLost();
}

const onOnline = (): void => {
  if (!source || (!snapshot.reconnecting && snapshot.status !== 'loading')) return;
  clearRetry();
  attempts = 0;
  load(source, true);
};

export function playStream(next: StreamSource): void {
  const key = sourceKeyOf(next);
  if (snapshot.sourceKey === key && snapshot.status !== 'error') return;
  stopStream();
  source = next;
  attempts = 0;
  element().volume = readStreamVolume();
  load(next, false);
  watchTimer = window.setInterval(watch, WATCH_EVERY_MS);
  window.addEventListener('online', onOnline);
}

export function stopStream(): void {
  generation += 1;
  source = undefined;
  attempts = 0;
  clearRetry();
  stopWatch();
  window.removeEventListener('online', onOnline);
  stop?.();
  stop = undefined;
  if (video) video.controls = false;
  if (snapshot.status !== 'idle' || snapshot.sourceKey !== null || snapshot.mini) {
    set({ status: 'idle', sourceKey: null, reconnecting: false, mini: false });
  }
}

const subscribe = (listener: () => void): (() => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};

const getSnapshot = (): PlayerSnapshot => snapshot;

export function usePlayer(): PlayerSnapshot {
  return useSyncExternalStore(subscribe, getSnapshot);
}

/** The shared video while something plays, for picture in picture; undefined otherwise. */
export function activeVideo(): HTMLVideoElement | undefined {
  return snapshot.status === 'playing' ? video : undefined;
}

/**
 * Move the shared video into `container` for a while (Android's picture in picture, where
 * the page shows nothing but the video). The returned function moves it back where it was
 * and keeps it playing; call it before `container` leaves the page.
 */
export function borrowPlayer(container: HTMLElement): () => void {
  const target = element();
  const home = target.parentElement;
  const wasPlaying = !target.paused;
  container.appendChild(target);
  return () => {
    if (home?.isConnected) home.appendChild(target);
    if (wasPlaying && target.paused && snapshot.status === 'playing') {
      void target.play().catch(() => undefined);
    }
  };
}

/**
 * Put the shared video inside `host` while the calling component is mounted. When a view
 * unmounts and no other view has taken the video by the end of the same update, playback
 * stops, or, where the mini player is offered (a phone), goes on there: closing the live
 * panel leaves the stream playing over the chat; switching dock and theater changes nothing.
 */
export function usePlayerHost(host: RefObject<HTMLElement | null>): void {
  useEffect(() => {
    const container = host.current;
    if (!container) return undefined;
    container.appendChild(element());
    if (snapshot.mini) {
      set({ mini: false });
      if (snapshot.status === 'playing' && video) video.controls = true;
    }
    return () => {
      queueMicrotask(() => {
        if (!video || video.isConnected) return;
        if (miniAvailable && source && snapshot.status !== 'error') set({ mini: true });
        else stopStream();
      });
    };
  }, [host]);
}

/** The mini player is on the page (a phone): views hand the stream to it when they close. */
export function offerMiniPlayer(): () => void {
  miniAvailable = true;
  return () => {
    miniAvailable = false;
  };
}

/** Whether the mini player is on the page (a phone). */
export function miniPlayerOffered(): boolean {
  return miniAvailable;
}

/** The mini player shows the video in `container` while it is mounted. */
export function hostInMiniPlayer(container: HTMLElement): () => void {
  const target = element();
  container.appendChild(target);
  target.controls = false;
  if (target.paused && snapshot.status === 'playing') {
    void target.play().catch(() => undefined);
  }
  return () => {
    if (snapshot.status === 'playing') target.controls = true;
  };
}
