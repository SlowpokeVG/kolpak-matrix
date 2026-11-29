import { useSyncExternalStore } from 'react';

// Kolpak's video settings, per device (Settings → General → Videos):
// - stream: play a video while it downloads (the app; src-tauri media_protocol/stream.rs)
//   instead of after the whole file is in;
// - gifs: play short silent videos like GIFs, looping without sound or controls
//   (gifVideo.ts).

export type VideoSettings = { stream: boolean; gifs: boolean };

const STORAGE_KEY = 'kolpak:video';
const DEFAULTS: VideoSettings = { stream: true, gifs: true };

export function sanitizeVideoSettings(raw: unknown): VideoSettings {
  const src = raw && typeof raw === 'object' ? (raw as Record<string, unknown>) : {};
  return {
    stream: typeof src.stream === 'boolean' ? src.stream : DEFAULTS.stream,
    gifs: typeof src.gifs === 'boolean' ? src.gifs : DEFAULTS.gifs,
  };
}

const read = (): VideoSettings => {
  try {
    return sanitizeVideoSettings(JSON.parse(localStorage.getItem(STORAGE_KEY) ?? '{}'));
  } catch {
    return { ...DEFAULTS };
  }
};

let settings = read();
const listeners = new Set<() => void>();

export function updateVideoSettings(patch: Partial<VideoSettings>): void {
  settings = sanitizeVideoSettings({ ...settings, ...patch });
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(settings));
  } catch {
    // Without storage the choice lasts until the app closes.
  }
  listeners.forEach((listener) => listener());
}

const subscribe = (listener: () => void): (() => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};

const getSettings = (): VideoSettings => settings;

export function getVideoSettings(): VideoSettings {
  return settings;
}

export function useVideoSettings(): VideoSettings {
  return useSyncExternalStore(subscribe, getSettings);
}
