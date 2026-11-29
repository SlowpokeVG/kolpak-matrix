import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { VideoContent } from './VideoContent';
import { getDebugLogger } from '$utils/debugLogger';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, beforeEach } from 'vitest';
import { updateVideoSettings } from '../../../../kolpak/media/videoSettings';

const mocks = vi.hoisted(() => ({
  tauri: true,
  loopbackTargets: [] as string[],
  commands: [] as string[],
}));
vi.mock('@tauri-apps/api/core', () => ({
  isTauri: () => mocks.tauri,
  // Real convertFileSrc percent-encodes the target into the URI path.
  convertFileSrc: (url: string, protocol: string) =>
    `${protocol}://localhost/${encodeURIComponent(url)}`,
  invoke: async (command: string, { url }: { url: string }) => {
    mocks.commands.push(command);
    mocks.loopbackTargets.push(url);
    return `http://127.0.0.1:45678/${mocks.loopbackTargets.length}`;
  },
}));

vi.mock('$hooks/useMatrixClient', () => ({
  useMatrixClient: () => ({}),
}));
vi.mock('$hooks/useMediaAuthentication', () => ({
  useMediaAuthentication: () => true,
}));
vi.mock('$hooks/useObjectURL', () => ({
  useCreateObjectURL: () => (value: string) => value,
}));

const SABLE_MEDIA_URL =
  'sable-media://https://hs.example/_matrix/client/v1/media/download/example.org/vid123?__sable_media_cache=3';
vi.mock('$utils/matrix', () => ({
  mxcUrlToHttp: () => SABLE_MEDIA_URL,
  rewriteAuthenticatedMediaUrl: (url: string | null) => url,
  downloadMedia: vi.fn<() => Promise<ArrayBuffer>>(),
  downloadEncryptedMedia: vi.fn<() => Promise<ArrayBuffer>>(),
  decryptFile: vi.fn<() => Promise<ArrayBuffer>>(),
}));
vi.mock('$utils/swMediaAuth', () => ({
  probeSWMediaAuthSupport: async () => true,
}));

const fixture = (name: string) =>
  readFileSync(join(__dirname, '../../../utils/__fixtures__', name));
const renderVideo = (info: Record<string, unknown>) => {
  const seen: { autoPlay?: boolean; loop?: boolean; controls?: boolean }[] = [];
  render(
    <VideoContent
      body="clip.mp4"
      mimeType="video/mp4"
      url="mxc://example.org/vid123"
      info={info}
      renderVideo={(props) => {
        seen.push(props);
        return (
          <video data-testid="video" src={props.src}>
            <track kind="captions" />
          </video>
        );
      }}
    />
  );
  return seen;
};

describe('VideoContent', () => {
  it('requests a distinct sable-media target from the loopback on retry in Tauri', async () => {
    mocks.loopbackTargets.length = 0;
    const srcs: string[] = [];
    render(
      <VideoContent
        body="clip"
        mimeType="video/mp4"
        url="mxc://example.org/vid123"
        info={{ w: 640, h: 360, duration: 1000 }}
        renderVideo={(props) => {
          srcs.push(props.src);
          return (
            <video data-testid="video" src={props.src} onError={props.onError}>
              <track kind="captions" />
            </video>
          );
        }}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: 'Watch' }));

    const video = await screen.findByTestId('video');
    await waitFor(() => {
      expect(srcs[srcs.length - 1]).toMatch(/^http:\/\/127\.0\.0\.1:45678\//);
      expect(mocks.loopbackTargets[mocks.loopbackTargets.length - 1]).toBe(SABLE_MEDIA_URL);
    });
    const initialSrc = mocks.loopbackTargets[mocks.loopbackTargets.length - 1];

    fireEvent.error(video);
    fireEvent.click(await screen.findByRole('button', { name: 'Retry' }));

    await waitFor(() => {
      const retriedSrc = mocks.loopbackTargets[mocks.loopbackTargets.length - 1] ?? '';
      expect(retriedSrc).not.toBe(initialSrc);
      // The decoded scheme path is the `target` Rust feeds into cache_key.
      const schemePath = retriedSrc.replace(/^sable-media:\/\/localhost\//, '').split('?')[0]!;
      expect(decodeURIComponent(schemePath)).toMatch(
        /^https:\/\/hs\.example\/_matrix\/client\/v1\/media\/download\/example\.org\/vid123#__sable_media_retry=\d+$/
      );
      expect(retriedSrc).toContain('__sable_media_cache=3');
    });
  });

  it('records the video element failure in the diagnostics buffer', async () => {
    mocks.loopbackTargets.length = 0;
    getDebugLogger().clear();
    render(
      <VideoContent
        body="clip"
        mimeType="video/webm"
        url="mxc://example.org/vid123"
        info={{ w: 640, h: 360, duration: 1000 }}
        renderVideo={(props) => (
          <video data-testid="video" src={props.src} onError={props.onError}>
            <track kind="captions" />
          </video>
        )}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: 'Watch' }));
    fireEvent.error(await screen.findByTestId('video'));

    // Error-level entries are buffered without debug logging enabled.
    const entry = getDebugLogger()
      .getLogs()
      .find((log) => log.category === 'media' && log.level === 'error');
    expect(entry?.message).toContain('Video element error');
    expect(entry?.message).toContain('mime=video/webm');
    expect(entry?.message).toContain('scheme=http');
  });

  // Kolpak: streaming while downloading, and GIF-like videos.
  describe('Kolpak', () => {
    const serve = (name: string) => {
      const bytes = fixture(name);
      vi.stubGlobal(
        'fetch',
        vi.fn<(url: string, init?: RequestInit) => Promise<Response>>(async (_url, init) => {
          const range = new Headers(init?.headers).get('Range') ?? '';
          const [, from, to] = /bytes=(\d+)-(\d+)/.exec(range) ?? [];
          const start = Number(from ?? 0);
          const end = Math.min(Number(to ?? bytes.length - 1) + 1, bytes.length);
          return new Response(bytes.subarray(start, end), { status: 206 });
        })
      );
    };
    // The shared setup's observer never fires; here everything is on screen at once.
    beforeEach(() => {
      vi.stubGlobal(
        'IntersectionObserver',
        class {
          private readonly callback: IntersectionObserverCallback;

          constructor(callback: IntersectionObserverCallback) {
            this.callback = callback;
          }

          observe(target: Element) {
            this.callback(
              [{ isIntersecting: true, target } as IntersectionObserverEntry],
              this as unknown as IntersectionObserver
            );
          }

          disconnect() {}

          unobserve() {}
        }
      );
    });

    afterEach(() => {
      vi.unstubAllGlobals();
      updateVideoSettings({ stream: true, gifs: true });
    });

    it('streams through the loopback while the setting is on, and not when it is off', async () => {
      mocks.commands.length = 0;
      renderVideo({ w: 640, h: 360, duration: 120_000, size: 50_000_000 });
      fireEvent.click(screen.getByRole('button', { name: 'Watch' }));
      await screen.findByTestId('video');
      expect(mocks.commands.at(-1)).toBe('prepare_loopback_stream');

      updateVideoSettings({ stream: false });
      mocks.commands.length = 0;
      renderVideo({ w: 640, h: 360, duration: 120_000, size: 50_000_000 });
      fireEvent.click(screen.getAllByRole('button', { name: 'Watch' }).at(-1)!);
      await waitFor(() => expect(mocks.commands.at(-1)).toBe('prepare_loopback_media'));
    });

    it('plays a video started with Watch at once', async () => {
      const seen = renderVideo({ w: 640, h: 360, duration: 120_000, size: 50_000_000 });
      fireEvent.click(screen.getByRole('button', { name: 'Watch' }));
      await screen.findByTestId('video');
      expect(seen.at(-1)).toMatchObject({ autoPlay: true, controls: true });
    });

    it('plays a flagged GIF by itself, looping, without controls', async () => {
      const seen = renderVideo({
        w: 320,
        h: 240,
        duration: 6000,
        size: 700_000,
        'fi.mau.gif': true,
      });
      expect(screen.queryByRole('button', { name: 'Watch' })).toBeNull();
      await screen.findByTestId('video');
      expect(seen.at(-1)).toMatchObject({ autoPlay: true, loop: true, controls: false });
      expect(screen.getByText('GIF')).toBeTruthy();
    });

    it('looks into a small unflagged MP4 and plays a silent one as a GIF', async () => {
      serve('silent-faststart.mp4');
      const seen = renderVideo({ w: 64, h: 48, duration: 2000, size: 3671 });
      await screen.findByTestId('video');
      expect(seen.at(-1)).toMatchObject({ autoPlay: true, loop: true, controls: false });
    });

    it('keeps one with a sound track a video, with its controls', async () => {
      serve('sound.mp4');
      const seen = renderVideo({ w: 64, h: 48, duration: 2000, size: 22_498 });
      await screen.findByTestId('video');
      expect(seen.at(-1)).toMatchObject({ autoPlay: false, controls: true });
      expect(screen.queryByText('GIF')).toBeNull();
    });

    it('leaves big videos alone until asked', () => {
      mocks.commands.length = 0;
      renderVideo({ w: 640, h: 360, duration: 6000, size: 40_000_000 });
      expect(screen.getByRole('button', { name: 'Watch' })).toBeTruthy();
      expect(mocks.commands).toEqual([]);
    });
  });
});
