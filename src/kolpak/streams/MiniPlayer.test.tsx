import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type * as SharedPlayer from './sharedPlayer';
import type * as LiveSheet from '../mobile/liveSheetStore';

// The floating mini player: it shows while a stream plays with no view open, a tap opens
// the live panel, × stops the stream, and a drag moves it to the nearest corner.

vi.mock('./useStreamView', () => ({ useStreamView: () => undefined }));
vi.mock('./player', () => ({ attachStream: async () => () => undefined }));

let player: typeof SharedPlayer;
let sheet: typeof LiveSheet;

const startInMini = async () => {
  const { MiniPlayer } = await import('./MiniPlayer');
  render(<MiniPlayer />);
  player.playStream({ protocol: 'flv', url: 'wss://example/live.flv' } as Parameters<
    typeof SharedPlayer.playStream
  >[0]);
  // A view showed it and closed.
  const { createElement, useRef } = await import('react');
  function Host() {
    const ref = useRef<HTMLDivElement>(null);
    player.usePlayerHost(ref);
    return createElement('div', { ref });
  }
  const shown = render(createElement(Host));
  shown.unmount();
  await act(async () => {
    await Promise.resolve();
  });
};

beforeEach(async () => {
  vi.resetModules();
  player = await import('./sharedPlayer');
  sheet = await import('../mobile/liveSheetStore');
});

afterEach(() => {
  player.stopStream();
});

describe('MiniPlayer', () => {
  it('floats the stream once the view closes, with the video in it', async () => {
    await startInMini();
    const box = screen.getByRole('group', { name: 'Stream, playing' });
    expect(box.querySelector('video')).not.toBeNull();
    expect(box.getAttribute('data-corner')).toBe('top-right');
  });

  it('opens the live panel on a tap', async () => {
    await startInMini();
    const box = screen.getByRole('group', { name: 'Stream, playing' });
    const opened = vi.fn<(open: boolean) => void>();
    vi.spyOn(sheet, 'setLiveSheetOpen').mockImplementation(opened);
    fireEvent.pointerDown(box, { pointerId: 1, clientX: 100, clientY: 100 });
    fireEvent.pointerUp(box, { pointerId: 1, clientX: 102, clientY: 101 });
    expect(opened).toHaveBeenCalledWith(true);
  });

  it('stops the stream with ×', async () => {
    await startInMini();
    fireEvent.click(screen.getByRole('button', { name: 'stop the stream' }));
    expect(screen.queryByRole('group', { name: 'Stream, playing' })).toBeNull();
  });

  it('settles in the corner it was dragged to', async () => {
    await startInMini();
    const box = screen.getByRole('group', { name: 'Stream, playing' });
    vi.spyOn(box, 'getBoundingClientRect').mockReturnValue({
      left: 10,
      top: window.innerHeight - 120,
      width: 200,
      height: 112,
    } as DOMRect);
    fireEvent.pointerDown(box, { pointerId: 1, clientX: 300, clientY: 100 });
    fireEvent.pointerMove(box, { pointerId: 1, clientX: 80, clientY: 600 });
    fireEvent.pointerUp(box, { pointerId: 1, clientX: 80, clientY: 600 });
    expect(box.getAttribute('data-corner')).toBe('bottom-left');
  });
});
