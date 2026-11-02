// "⬇ 2" in the chat header while the computer downloads models, like the
// computer's downloads button. Tapping opens Modelos.
import { useEffect, useState } from 'react';
import { Pressable, Text } from 'react-native';
import { router } from 'expo-router';
import type { DownloadState } from '@buro/shared-types';
import { useRemote } from '../lib/remote';
import { useTheme } from '../lib/theme';

const ACTIVE = new Set(['queued', 'downloading', 'verifying']);

export function DownloadsButton() {
  const t = useTheme();
  const call = useRemote((s) => s.call);
  const connected = useRemote((s) => s.connection.kind === 'connected');
  const [active, setActive] = useState<DownloadState[]>([]);
  useEffect(() => {
    if (!connected) return;
    let stop = false;
    const tick = () =>
      void call<DownloadState[]>('listDownloads').then(
        (l) => !stop && setActive(l.filter((d) => ACTIVE.has(d.status))),
        () => undefined,
      );
    tick();
    const id = setInterval(tick, 5000);
    return () => {
      stop = true;
      clearInterval(id);
    };
  }, [call, connected]);
  if (!active.length) return null;
  const done = active.reduce((a, d) => a + d.completedBytes, 0);
  const total = active.reduce((a, d) => a + d.totalBytes, 0);
  const pct = total ? Math.round((100 * done) / total) : 0;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={`${active.length} download(s) no computador, ${pct}%`}
      onPress={() => router.push('/models')}
      hitSlop={8}
    >
      <Text style={{ color: t.accentStrong, fontSize: 13 }}>
        ⬇ {active.length > 1 ? `${active.length} · ` : ''}
        {pct}%
      </Text>
    </Pressable>
  );
}
