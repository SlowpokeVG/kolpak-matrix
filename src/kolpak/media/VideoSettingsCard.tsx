import { Box, Text } from 'folds';
import { isTauri } from '@tauri-apps/api/core';
import { SequenceCard, SequenceCardStyle } from '$components/sequence-card';
import { SettingToggle } from '$components/setting-tile';
import { updateVideoSettings, useVideoSettings } from './videoSettings';

// Settings → General, under Shlomo mode: how videos in rooms play (videoSettings.ts).

export function VideoSettingsCard() {
  const settings = useVideoSettings();
  return (
    <Box direction="Column" gap="100">
      <Text size="L400">Videos</Text>
      <SequenceCard className={SequenceCardStyle} variant="SurfaceVariant" direction="Column">
        {isTauri() && (
          <SettingToggle
            title="Play while downloading"
            focusId="kolpak-video-stream"
            description="A video starts as soon as its beginning is in, and stops downloading if you leave it. Off: the whole file downloads first."
            value={settings.stream}
            onChange={(stream) => updateVideoSettings({ stream })}
            ariaLabel="kolpak-video-stream"
          />
        )}
        <SettingToggle
          title="Short silent videos as GIFs"
          focusId="kolpak-video-gifs"
          description="Videos without sound up to a minute long play by themselves in a loop, like GIFs. Small ones are fetched when they come into view to find out."
          value={settings.gifs}
          onChange={(gifs) => updateVideoSettings({ gifs })}
          ariaLabel="kolpak-video-gifs"
        />
      </SequenceCard>
    </Box>
  );
}
