import { StyleSheet, Text, View } from 'react-native';
import type { ClientState } from '@buro/remote-client';
import { useTheme } from '../lib/theme';

export function connectionLabel(c: ClientState, hostName?: string): string | null {
  switch (c.kind) {
    case 'connected':
      return null;
    case 'host_offline':
      return `${hostName ?? 'O computador'} está desligado ou sem internet. O BURO só funciona com o computador ligado.`;
    case 'connecting':
    case 'idle':
      return 'Conectando ao computador…';
    case 'handshake':
      return 'Estabelecendo conexão cifrada…';
    case 'waiting_confirmation':
      return 'Esperando confirmação no computador…';
    case 'failed':
      return c.message;
  }
}

export function ConnectionBanner({ state, hostName }: { state: ClientState; hostName?: string }) {
  const t = useTheme();
  const label = connectionLabel(state, hostName);
  if (!label) return null;
  const bad = state.kind === 'failed' || state.kind === 'host_offline';
  return (
    <View style={[styles.banner, { backgroundColor: bad ? t.bgSunken : t.accentSoft, borderColor: t.border }]}>
      <Text style={{ color: bad ? t.danger : t.text, fontSize: 13 }}>{label}</Text>
    </View>
  );
}

const styles = StyleSheet.create({
  banner: { padding: 10, borderBottomWidth: StyleSheet.hairlineWidth },
});
