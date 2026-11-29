// Kolpak: frames out of videos, for posters and thumbnails.
//
// A <video> without a poster shows the webview's own placeholder until it plays; Android's
// WebView draws a grey box with a stretched play icon. BLANK_POSTER replaces it with
// nothing, so the element's black background shows instead.
//
// A frame drawn too early is black: Sable drew the send-time thumbnail on `loadeddata`,
// right after play() and pause(), which on Android gave black thumbnails. settleOnVideoFrame
// seeks to a point a little into the video, waits for the frame there, and moves on if it
// is still black.

/** A transparent 1×1 GIF. */
export const BLANK_POSTER =
  'data:image/gif;base64,R0lGODlhAQABAIAAAAAAACH5BAEAAAAALAAAAAABAAEAAAIBRAA7';

const SEEK_TIMEOUT_MS = 3000;
const FRAME_TIMEOUT_MS = 400;

type FrameCallbackVideo = HTMLVideoElement & {
  requestVideoFrameCallback?: (callback: () => void) => number;
};

/** Seek and resolve once the element is there (or after a while, whatever happened). */
export function seekVideo(video: HTMLVideoElement, time: number): Promise<void> {
  return new Promise((resolve) => {
    if (Math.abs(video.currentTime - time) < 0.001 && video.readyState >= 2) {
      resolve();
      return;
    }
    const done = () => {
      window.clearTimeout(timer);
      video.removeEventListener('seeked', done);
      resolve();
    };
    const timer = window.setTimeout(done, SEEK_TIMEOUT_MS);
    video.addEventListener('seeked', done);
    try {
      video.currentTime = time;
    } catch {
      done();
    }
  });
}

/** Wait until the frame at the current position has been decoded, where that can be told. */
function frameReady(video: HTMLVideoElement): Promise<void> {
  return new Promise((resolve) => {
    const timer = window.setTimeout(resolve, FRAME_TIMEOUT_MS);
    const withCallback = video as FrameCallbackVideo;
    if (typeof withCallback.requestVideoFrameCallback === 'function') {
      withCallback.requestVideoFrameCallback(() => {
        window.clearTimeout(timer);
        resolve();
      });
    }
  });
}

/** Whether the picture is (nearly) all black: what a frame drawn before decoding looks like. */
export function isBlankImage(data: Uint8ClampedArray): boolean {
  let brightest = 0;
  for (let i = 0; i + 2 < data.length; i += 4) {
    const luma = 0.299 * (data[i] ?? 0) + 0.587 * (data[i + 1] ?? 0) + 0.114 * (data[i + 2] ?? 0);
    if (luma > brightest) brightest = luma;
  }
  return brightest < 12;
}

function looksBlank(video: HTMLVideoElement): boolean {
  const canvas = document.createElement('canvas');
  canvas.width = 16;
  canvas.height = 16;
  const context = canvas.getContext('2d', { willReadFrequently: true });
  if (!context) return false;
  try {
    context.drawImage(video, 0, 0, 16, 16);
    return isBlankImage(context.getImageData(0, 0, 16, 16).data);
  } catch {
    // A cross-origin picture cannot be read back; it is drawn as it is.
    return false;
  }
}

/** Points to try, in order: a little into the video, then further. */
export function frameTimes(duration: number): number[] {
  if (!Number.isFinite(duration) || duration <= 0) return [0];
  const times = [Math.min(1, duration * 0.1), duration * 0.25, duration * 0.5];
  return times.filter((time, index) => times.indexOf(time) === index);
}

/**
 * Leave `video` paused on a frame worth showing: a little into the video, and not black
 * when a later point is not. Resolves when done; never rejects.
 */
export async function settleOnVideoFrame(video: HTMLVideoElement): Promise<void> {
  video.pause();
  const times = frameTimes(video.duration);
  for (const time of times) {
    // One point after another, each waiting for its frame.
    // oxlint-disable-next-line no-await-in-loop
    await seekVideo(video, time);
    // oxlint-disable-next-line no-await-in-loop
    await frameReady(video);
    if (!looksBlank(video)) return;
  }
}

/** Draw the current frame at most `maxWidth` wide; undefined if it cannot be drawn. */
export function drawVideoFrame(
  video: HTMLVideoElement,
  maxWidth = 640,
  type = 'image/jpeg'
): Promise<Blob | undefined> {
  return new Promise((resolve) => {
    const width = Math.min(maxWidth, video.videoWidth || maxWidth);
    const height = video.videoWidth
      ? Math.round((video.videoHeight / video.videoWidth) * width)
      : Math.round((width * 9) / 16);
    const canvas = document.createElement('canvas');
    canvas.width = width;
    canvas.height = height;
    const context = canvas.getContext('2d');
    if (!context) {
      resolve(undefined);
      return;
    }
    try {
      context.drawImage(video, 0, 0, width, height);
      canvas.toBlob((blob) => resolve(blob ?? undefined), type, 0.85);
    } catch {
      resolve(undefined);
    }
  });
}

/** A frame of a local video file (before sending it), as a blob; undefined if none. */
export async function frameOfVideoFile(file: Blob, maxWidth = 640): Promise<Blob | undefined> {
  const url = URL.createObjectURL(file);
  const video = document.createElement('video');
  video.muted = true;
  video.playsInline = true;
  video.preload = 'auto';
  try {
    await new Promise<void>((resolve, reject) => {
      video.addEventListener('loadeddata', () => resolve(), { once: true });
      video.addEventListener('error', () => reject(new Error('cannot load the video')), {
        once: true,
      });
      video.src = url;
      video.load();
    });
    await settleOnVideoFrame(video);
    return await drawVideoFrame(video, maxWidth);
  } catch {
    return undefined;
  } finally {
    video.removeAttribute('src');
    video.load();
    URL.revokeObjectURL(url);
  }
}
