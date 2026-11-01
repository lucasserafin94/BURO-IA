// "42% de 4.1 GB · 12 MB/s · faltam 3 min" with a bar, for a download on the computer.
import { StyleSheet, Text, View } from 'react-native';
import type { DownloadState } from '@buro/shared-types';
import { size } from '../lib/labels';
import { useTheme } from '../lib/theme';

export function Progress({ d }: { d: DownloadState }) {
  const t = useTheme();
  const pct = d.totalBytes ? Math.round((100 * d.completedBytes) / d.totalBytes) : 0;
  return (
    <View style={{ gap: 4, flex: 1 }}>
      <Text style={{ color: t.textSoft, fontSize: 12 }}>
        {d.status === 'verifying' ? 'Verificando…' : `${pct}% de ${size(d.totalBytes)}`}
        {d.bytesPerSecond > 0 ? ` · ${size(d.bytesPerSecond)}/s` : ''}
        {d.etaSeconds ? ` · faltam ${Math.ceil(d.etaSeconds / 60)} min` : ''}
      </Text>
      <View style={[styles.bar, { backgroundColor: t.bgSunken }]}>
        <View style={{ height: 6, width: `${Math.max(2, pct)}%`, backgroundColor: t.accent, borderRadius: 3 }} />
      </View>
    </View>
  );
}

const styles = StyleSheet.create({ bar: { height: 6, borderRadius: 3, overflow: 'hidden' } });
