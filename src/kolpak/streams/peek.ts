import { useEffect, useState } from 'react';
import { drawVideoFrame } from '$utils/videoFrame';
import { attachStream } from './player';
import { sourceKeyOf } from './sharedPlayer';
import type { StreamSource } from './stats';

// Kolpak: a still of the live stream for the picture before it is played. The stream
// service has no thumbnails, so this tunes in without sound in a hidden player, takes the
// first frame and hangs up: a second or two of the stream's bandwidth, at most once every
// few minutes per channel, and only while the picture is on screen.

/** A still is reused for this long. */
const FRESH_MS = 3 * 60_000;
/** Give up on a stream that sends no picture in this time. */
const PEEK_TIMEOUT_MS = 10_000;

const stills = new Map<string, { url: string; at: number }>();
const pending = new Map<string, Promise<string | undefined>>();

/** Resolves once the video has painted a frame (or after the timeout, with false). */
function firstFrame(video: HTMLVideoElement): Promise<boolean> {
  return new Promise((resolve) => {
    const timer = window.setTimeout(() => finish(false), PEEK_TIMEOUT_MS);
    const onTime = () => {
      if (video.currentTime > 0 && video.videoWidth > 0) finish(true);
    };
    function finish(ok: boolean) {
      window.clearTimeout(timer);
      video.removeEventListener('timeupdate', onTime);
      resolve(ok);
    }
    video.addEventListener('timeupdate', onTime);
  });
}

async function takeStill(source: StreamSource): Promise<string | undefined> {
  const video = document.createElement('video');
  video.muted = true;
  video.playsInline = true;
  // On the page but out of sight: some webviews do not decode a detached video.
  Object.assign(video.style, {
    position: 'fixed',
    left: '-10000px',
    top: '0',
    width: '160px',
    height: '90px',
    opacity: '0',
    pointerEvents: 'none',
  });
  document.body.appendChild(video);
  let stop: (() => void) | undefined;
  try {
    stop = await attachStream(video, source, () => undefined);
    if (!(await firstFrame(video))) return undefined;
    const blob = await drawVideoFrame(video, 640);
    return blob ? URL.createObjectURL(blob) : undefined;
  } catch {
    return undefined;
  } finally {
    stop?.();
    video.remove();
  }
}

/** A still of `source`, fresh enough; undefined while there is none. */
export function peekStream(source: StreamSource): Promise<string | undefined> {
  const key = sourceKeyOf(source);
  const known = stills.get(key);
  if (known && Date.now() - known.at < FRESH_MS) return Promise.resolve(known.url);
  const running = pending.get(key);
  if (running) return running;
  const next = takeStill(source)
    .then((url) => {
      if (url) {
        const old = stills.get(key);
        if (old) URL.revokeObjectURL(old.url);
        stills.set(key, { url, at: Date.now() });
      }
      return url ?? stills.get(key)?.url;
    })
    .finally(() => pending.delete(key));
  pending.set(key, next);
  return next;
}

/** The still for the picture while `enabled` (live, not playing, on screen). */
export function useStreamStill(
  source: StreamSource | undefined,
  enabled: boolean
): string | undefined {
  const [still, setStill] = useState<string>();
  const key = source ? sourceKeyOf(source) : undefined;
  useEffect(() => {
    if (!enabled || !source || document.visibilityState === 'hidden') return undefined;
    let alive = true;
    const known = stills.get(sourceKeyOf(source));
    if (known) setStill(known.url);
    void peekStream(source).then((url) => {
      if (alive && url) setStill(url);
    });
    return () => {
      alive = false;
    };
    // `source` is identified by `key`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, enabled]);
  return enabled ? still : undefined;
}
