import { Alert, Platform, Pressable, ScrollView, StyleSheet, Text } from 'react-native';
import { router } from 'expo-router';
import { useRemote } from '../lib/remote';
import { useTheme } from '../lib/theme';

export default function Settings() {
  const t = useTheme();
  const { host, connection, unpair } = useRemote();

  const forget = async () => {
    await unpair();
    router.replace('/pair');
  };

  const confirm = () => {
    const msg = 'Este celular deixa de acessar o computador. Para voltar, pareie de novo com um QR code.';
    if (Platform.OS === 'web') {
      if (globalThis.confirm?.(msg)) void forget();
      return;
    }
    Alert.alert('Desparear?', msg, [
      { text: 'Cancelar', style: 'cancel' },
      { text: 'Desparear', style: 'destructive', onPress: () => void forget() },
    ]);
  };

  return (
    <ScrollView contentContainerStyle={styles.body}>
      <Text style={[styles.h, { color: t.text }]}>Computador</Text>
      <Text style={{ color: t.textSoft }}>
        {host?.hostName ?? '—'} ·{' '}
        {connection.kind === 'connected'
          ? `conectado (BURO ${connection.host.appVersion})`
          : connection.kind === 'host_offline'
            ? 'desligado ou sem internet'
            : 'conectando'}
      </Text>
      {connection.kind === 'connected' && connection.host.capabilities.length ? (
        <Text style={{ color: t.textFaint, fontSize: 12 }}>Pronto para: {connection.host.capabilities.join(', ')}</Text>
      ) : null}
      <Text style={[styles.h, { color: t.text }]}>Segurança</Text>
      <Text style={{ color: t.textSoft, lineHeight: 20 }}>
        A conversa é cifrada de ponta a ponta entre este celular e o computador; o relay só repassa dados que não
        consegue ler. O celular não roda IA nem executa nada: ele envia pedidos e mostra o que o computador responde.
        Ações no computador sempre pedem sua autorização, e as arriscadas pedem Face ID.
      </Text>
      <Pressable accessibilityRole="button" onPress={confirm} style={[styles.btn, { borderColor: t.danger }]}>
        <Text style={{ color: t.danger, fontWeight: '600' }}>Desparear este celular</Text>
      </Pressable>
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  body: { padding: 20, gap: 10 },
  h: { fontSize: 17, fontWeight: '700', marginTop: 10 },
  btn: { marginTop: 20, padding: 14, borderRadius: 12, alignItems: 'center', borderWidth: 1 },
});
