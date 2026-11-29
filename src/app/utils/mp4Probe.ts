// Kolpak: what an MP4 (or MOV) holds, read from its boxes without decoding anything: the
// kinds of its tracks and its length. Enough to tell a "GIF" (a short video without a sound
// track, which is what Telegram and Twitter turn GIFs into) from a real video.
//
// The track list is in the `moov` box. Files made for the web carry it at the start; phone
// recordings often at the end, after the media data. probeMp4 reads the start, and if
// `moov` is not there but its place is known, reads just that box.

export type Mp4Info = {
  hasAudio: boolean;
  hasVideo: boolean;
  /** Seconds, when the header says. */
  duration?: number;
};

type Box = { type: string; start: number; size: number; header: number };

const fourcc = (view: DataView, at: number): string =>
  String.fromCharCode(
    view.getUint8(at),
    view.getUint8(at + 1),
    view.getUint8(at + 2),
    view.getUint8(at + 3)
  );

/** The box at `at`, or undefined when its header does not fit in the buffer. */
function readBox(view: DataView, at: number, end: number): Box | undefined {
  if (at + 8 > end) return undefined;
  let size = view.getUint32(at);
  const type = fourcc(view, at + 4);
  let header = 8;
  if (size === 1) {
    if (at + 16 > end) return undefined;
    const high = view.getUint32(at + 8);
    const low = view.getUint32(at + 12);
    size = high * 2 ** 32 + low;
    header = 16;
  } else if (size === 0) {
    size = end - at;
  }
  if (size < header) return undefined;
  return { type, start: at, size, header };
}

function* children(view: DataView, parent: Box, limit: number): Generator<Box> {
  const end = Math.min(parent.start + parent.size, limit);
  let at = parent.start + parent.header;
  while (at < end) {
    const box = readBox(view, at, end);
    if (!box) return;
    yield box;
    at += box.size;
  }
}

function parseMoov(view: DataView, moov: Box, limit: number): Mp4Info {
  const info: Mp4Info = { hasAudio: false, hasVideo: false };
  for (const box of children(view, moov, limit)) {
    if (box.type === 'mvhd') {
      const at = box.start + box.header;
      const version = view.getUint8(at);
      const timescaleAt = version === 1 ? at + 20 : at + 12;
      if (timescaleAt + (version === 1 ? 12 : 8) <= limit) {
        const timescale = view.getUint32(timescaleAt);
        const duration =
          version === 1
            ? view.getUint32(timescaleAt + 4) * 2 ** 32 + view.getUint32(timescaleAt + 8)
            : view.getUint32(timescaleAt + 4);
        if (timescale > 0) info.duration = duration / timescale;
      }
    } else if (box.type === 'trak') {
      for (const mdia of children(view, box, limit)) {
        if (mdia.type !== 'mdia') continue;
        for (const hdlr of children(view, mdia, limit)) {
          if (hdlr.type !== 'hdlr') continue;
          // version and flags (4), pre_defined (4), then the handler type.
          const at = hdlr.start + hdlr.header + 8;
          if (at + 4 > limit) continue;
          const handler = fourcc(view, at);
          if (handler === 'soun') info.hasAudio = true;
          if (handler === 'vide') info.hasVideo = true;
        }
      }
    }
  }
  return info;
}

/** Boxes an MP4 or an older QuickTime file starts with. */
const FIRST_BOXES = new Set(['ftyp', 'moov', 'wide', 'free', 'skip', 'mdat', 'pnot']);

export type ParseResult =
  | { found: Mp4Info }
  /** `moov` is outside the bytes given; this is where. */
  | { moovAt: { offset: number; size: number } }
  | { unknown: true };

/** Read the top-level boxes of part of a file: `bytes`, found at `offset` in it. */
export function parseMp4(bytes: ArrayBuffer, offset = 0): ParseResult {
  const view = new DataView(bytes);
  const end = bytes.byteLength;
  let at = 0;
  let sawFtyp = false;
  while (at + 8 <= end) {
    const box = readBox(view, at, end);
    if (!box) break;
    if (box.type === 'ftyp') sawFtyp = true;
    if (box.type === 'moov') {
      if (box.start + box.size <= end) return { found: parseMoov(view, box, end) };
      return { moovAt: { offset: offset + box.start, size: box.size } };
    }
    if (!sawFtyp && at === 0 && !FIRST_BOXES.has(box.type)) {
      // Not an ISO media file (or not one we understand).
      return { unknown: true };
    }
    if (box.start + box.size > end) {
      // The media data runs past what we have; `moov` comes right after it.
      return { moovAt: { offset: offset + box.start + box.size, size: 0 } };
    }
    at += box.size;
  }
  return { unknown: true };
}

/** Read a part of a file: a URL fetched with a Range header, or a local Blob. */
export type RangeReader = (start: number, endExclusive: number) => Promise<ArrayBuffer>;

const HEAD_BYTES = 256 * 1024;
const MAX_MOOV_BYTES = 8 * 1024 * 1024;

/** What `read` holds, or undefined when it is not an MP4 or cannot be read. */
export async function probeMp4(read: RangeReader): Promise<Mp4Info | undefined> {
  try {
    const head = await read(0, HEAD_BYTES);
    const first = parseMp4(head);
    if ('found' in first) return first.found;
    if (!('moovAt' in first)) return undefined;
    let { offset, size } = first.moovAt;
    if (size === 0) {
      // Only the place is known: read the box header there first.
      const header = await read(offset, offset + 16);
      const box = readBox(new DataView(header), 0, header.byteLength);
      if (!box || box.type !== 'moov') return undefined;
      size = box.size;
    }
    if (size > MAX_MOOV_BYTES) return undefined;
    const moov = await read(offset, offset + size);
    const result = parseMp4(moov, offset);
    return 'found' in result ? result.found : undefined;
  } catch {
    return undefined;
  }
}

/** A reader over a URL that answers Range requests (the loopback server, a blob URL). */
export const urlRangeReader =
  (url: string): RangeReader =>
  async (start, endExclusive) => {
    const response = await fetch(url, { headers: { Range: `bytes=${start}-${endExclusive - 1}` } });
    if (!response.ok) throw new Error(`range read failed: ${response.status}`);
    const buffer = await response.arrayBuffer();
    // A server that ignored the range sent the whole file: cut out the part asked for.
    if (response.status === 200 && buffer.byteLength > endExclusive - start) {
      return buffer.slice(start, endExclusive);
    }
    return buffer;
  };

/** A reader over a local file (before sending it). */
export const blobRangeReader =
  (blob: Blob): RangeReader =>
  (start, endExclusive) =>
    blob.slice(start, endExclusive).arrayBuffer();

/** Longest silent video still treated as a GIF. */
export const GIF_MAX_SECONDS = 60;

/** Whether a probed video plays like a GIF: no sound track and short. */
export const isGifLike = (info: Mp4Info | undefined): boolean =>
  !!info && info.hasVideo && !info.hasAudio && (info.duration ?? 0) <= GIF_MAX_SECONDS;
