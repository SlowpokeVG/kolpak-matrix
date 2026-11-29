import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { flaggedAsGif, gifFlagsForFile, GIF_VIDEO_FLAGS, mightBeGif } from './gifVideo';

const file = (name: string) =>
  new Blob([readFileSync(join(__dirname, '../../app/utils/__fixtures__', name))], {
    type: 'video/mp4',
  });

describe('GIF-like videos', () => {
  it('flags a silent clip before sending, and leaves one with sound alone', async () => {
    expect(await gifFlagsForFile(file('silent-faststart.mp4'))).toEqual(GIF_VIDEO_FLAGS);
    expect(await gifFlagsForFile(file('sound.mp4'))).toBeUndefined();
  });

  it('reads what senders say', () => {
    expect(flaggedAsGif(GIF_VIDEO_FLAGS)).toBe(true);
    expect(flaggedAsGif({ 'fi.mau.loop': true, 'fi.mau.autoplay': true })).toBe(true);
    expect(flaggedAsGif({ 'fi.mau.loop': true })).toBe(false);
    expect(flaggedAsGif(undefined)).toBe(false);
  });

  it('only looks into small, short MP4s', () => {
    expect(mightBeGif('video/mp4', { size: 700_000, duration: 6000 })).toBe(true);
    expect(mightBeGif('video/mp4', { size: 700_000 })).toBe(true);
    expect(mightBeGif('video/mp4', { size: 40_000_000, duration: 6000 })).toBe(false);
    expect(mightBeGif('video/mp4', { size: 700_000, duration: 600_000 })).toBe(false);
    expect(mightBeGif('video/webm', { size: 700_000, duration: 6000 })).toBe(false);
    expect(mightBeGif('video/mp4', {})).toBe(false);
  });
});
