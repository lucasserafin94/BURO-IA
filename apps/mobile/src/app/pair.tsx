import { useEffect, useState } from 'react';
import { Platform, Pressable, ScrollView, StyleSheet, Text, TextInput, View } from 'react-native';
import { CameraView, useCameraPermissions, type BarcodeScanningResult } from 'expo-camera';
import { router, useLocalSearchParams } from 'expo-router';
import { isPairingLink, useRemote } from '../lib/remote';
import { useTheme } from '../lib/theme';
import { connectionLabel } from '../components/ConnectionBanner';

export default function Pair() {
  const t = useTheme();
  const { pair, connection, host } = useRemote();
  const [permission, requestPermission] = useCameraPermissions();
  const [scanning, setScanning] = useState(false);
  const { d } = useLocalSearchParams<{ d?: string }>();
  const [link, setLink] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [started, setStarted] = useState(false);

  useEffect(() => {
    if (started && connection.kind === 'connected' && host) router.replace('/');
  }, [started, connection.kind, host]);

  const start = async (text: string) => {
    setScanning(false);
    const e = await pair(text.trim());
    setError(e);
    if (!e) setStarted(true);
  };

  useEffect(() => {
    if (d && !started) {
      const fromUrl = `buro://pair?d=${d}`;
      setLink(fromUrl);
      void start(fromUrl);
    }
    // Only when the app is opened by a pairing link.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [d]);

  const onScan = (r: BarcodeScanningResult) => {
    if (isPairingLink(r.data)) void start(r.data);
  };

  const status = started ? connectionLabel(connection) : null;

  return (
    <ScrollView contentContainerStyle={styles.body}>
      <Text style={[styles.h1, { color: t.text }]}>Use o BURO do seu computador de qualquer lugar</Text>
      <Text style={{ color: t.textSoft, lineHeight: 20 }}>
        No computador, abra o BURO → Configurações → Conexões → App BURO no celular → Parear um celular. Leia o QR code
        que aparecer. O computador precisa ficar ligado: toda resposta e toda ação acontecem nele.
      </Text>

      {started && connection.kind === 'waiting_confirmation' ? (
        <View style={[styles.card, { backgroundColor: t.bgElev, borderColor: t.border }]}>
          <Text style={{ color: t.text }}>
            Confira se o computador mostra este mesmo código e toque em permitir lá:
          </Text>
          <Text style={[styles.sas, { color: t.text }]} accessibilityLabel={`Código ${connection.sas}`}>
            {connection.sas.slice(0, 3)} {connection.sas.slice(3)}
          </Text>
          <Text style={{ color: t.textFaint, fontSize: 12 }}>
            Se os códigos forem diferentes, recuse no computador: alguém pode estar no meio da conexão.
          </Text>
        </View>
      ) : null}

      {status && connection.kind !== 'waiting_confirmation' ? (
        <Text style={{ color: connection.kind === 'failed' ? t.danger : t.textSoft }}>{status}</Text>
      ) : null}

      {Platform.OS !== 'web' && !started ? (
        scanning && permission?.granted ? (
          <View style={styles.camera}>
            <CameraView
              style={StyleSheet.absoluteFill}
              facing="back"
              barcodeScannerSettings={{ barcodeTypes: ['qr'] }}
              onBarcodeScanned={onScan}
            />
          </View>
        ) : (
          <Pressable
            accessibilityRole="button"
            style={[styles.btn, { backgroundColor: t.accent }]}
            onPress={async () => {
              if (!permission?.granted) {
                const p = await requestPermission();
                if (!p.granted) {
                  setError('Sem acesso à câmera. Cole o link de pareamento abaixo.');
                  return;
                }
              }
              setScanning(true);
            }}
          >
            <Text style={{ color: t.accentText, fontWeight: '600' }}>Ler QR code</Text>
          </Pressable>
        )
      ) : null}

      {!started || connection.kind === 'failed' ? (
        <View style={{ gap: 8 }}>
          <Text style={{ color: t.textSoft }}>Ou cole o link de pareamento (buro://pair?…):</Text>
          <TextInput
            value={link}
            onChangeText={setLink}
            autoCapitalize="none"
            autoCorrect={false}
            placeholder="buro://pair?d=…"
            placeholderTextColor={t.textFaint}
            style={[styles.input, { color: t.text, borderColor: t.border, backgroundColor: t.bgElev }]}
            accessibilityLabel="Link de pareamento"
          />
          <Pressable
            accessibilityRole="button"
            disabled={!link.trim()}
            style={[styles.btn, { backgroundColor: link.trim() ? t.accent : t.bgSunken }]}
            onPress={() => void start(link)}
          >
            <Text style={{ color: t.accentText, fontWeight: '600' }}>Parear</Text>
          </Pressable>
        </View>
      ) : null}

      {error ? <Text style={{ color: t.danger }}>{error}</Text> : null}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  body: { padding: 20, gap: 16 },
  h1: { fontSize: 22, fontWeight: '700' },
  card: { padding: 16, borderRadius: 12, borderWidth: StyleSheet.hairlineWidth, gap: 10 },
  sas: { fontSize: 40, fontWeight: '700', letterSpacing: 6, textAlign: 'center', fontVariant: ['tabular-nums'] },
  camera: { height: 320, borderRadius: 16, overflow: 'hidden' },
  btn: { padding: 14, borderRadius: 12, alignItems: 'center' },
  input: { borderWidth: 1, borderRadius: 10, padding: 12, fontSize: 14 },
});
