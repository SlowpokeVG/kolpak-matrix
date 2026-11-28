import { useEffect, useLayoutEffect, useRef, useState, type PointerEvent } from 'react';
import { setLiveSheetOpen } from '../mobile/liveSheetStore';
import { hostInMiniPlayer, offerMiniPlayer, stopStream, usePlayer } from './sharedPlayer';
import { useStreamView } from './useStreamView';
import './mini-player.css';

// The floating mini player (phone): when the live panel or theater closes while a stream
// plays, the stream goes on in a small window over the chat instead of stopping. Drag it to
// any corner; tap it to open the live panel again; × stops the stream.

type Corner = 'top-left' | 'top-right' | 'bottom-left' | 'bottom-right';

/** Where the window was left, for the next stream in this run of the app. */
let lastCorner: Corner = 'top-right';

/** A press that moves less than this is a tap. */
const TAP_SLOP_PX = 8;

function MiniWindow({ reconnecting }: { reconnecting: boolean }) {
  // Keeps the rule that a channel going off air stops the player while only this shows it.
  useStreamView();
  const host = useRef<HTMLDivElement>(null);
  const press = useRef<{ x: number; y: number; moved: boolean } | undefined>(undefined);
  const [corner, setCorner] = useState<Corner>(lastCorner);
  const [offset, setOffset] = useState<{ x: number; y: number } | undefined>(undefined);

  useLayoutEffect(() => (host.current ? hostInMiniPlayer(host.current) : undefined), []);

  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if ((event.target as HTMLElement).closest('button')) return;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    press.current = { x: event.clientX, y: event.clientY, moved: false };
  };

  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    const start = press.current;
    if (!start) return;
    const x = event.clientX - start.x;
    const y = event.clientY - start.y;
    if (!start.moved && Math.hypot(x, y) < TAP_SLOP_PX) return;
    start.moved = true;
    setOffset({ x, y });
  };

  const onPointerUp = (event: PointerEvent<HTMLDivElement>) => {
    const start = press.current;
    press.current = undefined;
    if (!start) return;
    if (!start.moved) {
      setLiveSheetOpen(true);
      return;
    }
    const rect = event.currentTarget.getBoundingClientRect();
    const left = rect.left + rect.width / 2 < window.innerWidth / 2;
    const top = rect.top + rect.height / 2 < window.innerHeight / 2;
    const next: Corner = `${top ? 'top' : 'bottom'}-${left ? 'left' : 'right'}`;
    lastCorner = next;
    setCorner(next);
    setOffset(undefined);
  };

  const onPointerCancel = () => {
    press.current = undefined;
    setOffset(undefined);
  };

  return (
    <div
      className="kolpak-mini-player"
      data-corner={corner}
      data-dragging={offset ? 'true' : undefined}
      style={offset ? { transform: `translate3d(${offset.x}px, ${offset.y}px, 0)` } : undefined}
      role="group"
      aria-label="Stream, playing"
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerCancel}
    >
      <div ref={host} className="kolpak-mini-player__host" />
      {reconnecting && <span className="kolpak-mini-player__note">reconnecting.</span>}
      <button
        type="button"
        className="kolpak-mini-player__close"
        onClick={stopStream}
        aria-label="stop the stream"
      >
        <svg viewBox="0 0 20 20" width="14" height="14" aria-hidden="true">
          <path d="M4 4l12 12M16 4L4 16" />
        </svg>
      </button>
    </div>
  );
}

export function MiniPlayer() {
  const player = usePlayer();
  useEffect(() => offerMiniPlayer(), []);
  if (!player.mini || player.status === 'idle') return null;
  return <MiniWindow reconnecting={player.reconnecting} />;
}
