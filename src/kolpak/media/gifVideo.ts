import { blobRangeReader, GIF_MAX_SECONDS, isGifLike, probeMp4 } from '$utils/mp4Probe';

// Kolpak: videos that are really GIFs (Telegram and Twitter send GIFs as short MP4s without
// sound). They play like GIFs: by themselves, looping, muted, without controls.
//
// - Sent from Kolpak: the file is probed before sending, and a GIF gets the flags mautrix's
//   Telegram bridge uses (fi.mau.*), so Kolpak shows it as one without looking inside.
// - From elsewhere, flagged or not: a small enough video is fetched when it scrolls into
//   view and its header probed (mp4Probe.ts); no sound track and short means a GIF.

/** The flags put on a GIF-like video's `info` when Kolpak sends it. */
export const GIF_VIDEO_FLAGS = {
  'fi.mau.gif': true,
  'fi.mau.loop': true,
  'fi.mau.autoplay': true,
  'fi.mau.hide_controls': true,
  'fi.mau.no_audio': true,
} as const;

/** Biggest unflagged video fetched just to see whether it is a GIF. */
export const GIF_PROBE_MAX_BYTES = 8 * 1024 * 1024;

type VideoInfoLike = Record<string, unknown> | undefined;

/** The sender said it is a GIF. */
export function flaggedAsGif(info: VideoInfoLike): boolean {
  if (!info) return false;
  return (
    info['fi.mau.gif'] === true ||
    (info['fi.mau.loop'] === true && info['fi.mau.autoplay'] === true)
  );
}

const PROBEABLE = new Set(['video/mp4', 'video/quicktime', 'video/x-m4v']);

/** Worth fetching to find out: an MP4 small and short enough, nothing said either way. */
export function mightBeGif(mimeType: string, info: VideoInfoLike): boolean {
  if (!PROBEABLE.has(mimeType.split(';')[0]?.trim().toLowerCase() ?? '')) return false;
  const size = info?.size;
  if (typeof size !== 'number' || size <= 0 || size > GIF_PROBE_MAX_BYTES) return false;
  const duration = info?.duration;
  return typeof duration !== 'number' || duration <= GIF_MAX_SECONDS * 1000;
}

/** The flags for a file about to be sent, if it is a GIF-like video; none otherwise. */
export async function gifFlagsForFile(file: Blob): Promise<typeof GIF_VIDEO_FLAGS | undefined> {
  const info = await probeMp4(blobRangeReader(file));
  return isGifLike(info) ? GIF_VIDEO_FLAGS : undefined;
}
