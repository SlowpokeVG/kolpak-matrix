import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { isGifLike, parseMp4, probeMp4, type RangeReader } from './mp4Probe';

// Fixtures made with ffmpeg: two seconds of a test picture, without sound (moov at the
// start, and at the end as phones write it) and with a sine tone.

const fixture = (name: string): ArrayBuffer => {
  const bytes = readFileSync(join(__dirname, '__fixtures__', name));
  return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
};

/** A reader that only ever hands out `chunk` bytes from the start, like a slow download. */
const reader =
  (file: ArrayBuffer, reads: [number, number][] = []): RangeReader =>
  async (start, end) => {
    reads.push([start, end]);
    return file.slice(start, Math.min(end, file.byteLength));
  };

const failingReader: RangeReader = async () => {
  throw new Error('offline');
};

describe('probeMp4', () => {
  it('finds no sound in a silent clip, moov first or last', async () => {
    for (const name of ['silent-faststart.mp4', 'silent-moov-end.mp4']) {
      // oxlint-disable-next-line no-await-in-loop
      const info = await probeMp4(reader(fixture(name)));
      expect({ name, ...info }).toMatchObject({ name, hasVideo: true, hasAudio: false });
      expect(Math.round(info?.duration ?? 0)).toBe(2);
      expect({ name, gif: isGifLike(info) }).toEqual({ name, gif: true });
    }
  });

  it('finds the sound track of a real video', async () => {
    const info = await probeMp4(reader(fixture('sound.mp4')));
    expect(info).toMatchObject({ hasVideo: true, hasAudio: true });
    expect(isGifLike(info)).toBe(false);
  });

  it('reads only the box it needs when moov is at the end', async () => {
    const file = fixture('silent-moov-end.mp4');
    // A head read that stops inside the media data.
    const reads: [number, number][] = [];
    const small: RangeReader = async (start, end) => {
      reads.push([start, end]);
      return file.slice(start, Math.min(end, start === 0 ? 100 : file.byteLength));
    };
    const info = await probeMp4(small);
    expect(info).toMatchObject({ hasVideo: true, hasAudio: false });
    expect(reads.length).toBeGreaterThan(1);
    expect(reads.at(-1)?.[0]).toBe(32 + 8 + 2573);
  });

  it('gives up quietly on what is not an MP4', async () => {
    const text = new TextEncoder().encode('hello, this is not a video at all')
      .buffer as ArrayBuffer;
    expect(await probeMp4(reader(text))).toBeUndefined();
    expect('unknown' in parseMp4(text)).toBe(true);
    expect(await probeMp4(failingReader)).toBeUndefined();
  });

  it('treats a long silent video as a video', () => {
    expect(isGifLike({ hasVideo: true, hasAudio: false, duration: 600 })).toBe(false);
    expect(isGifLike({ hasVideo: true, hasAudio: false, duration: 6 })).toBe(true);
  });
});
