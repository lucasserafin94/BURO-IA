// The BURO browser on the computer, live: what the agent sees, and the
// person can tap, type and navigate like in the computer's browser panel.
import { useCallback, useEffect, useState } from 'react';
import { Image, Pressable, ScrollView, StyleSheet, Text, TextInput, View, type LayoutChangeEvent } from 'react-native';
import { useFocusEffect } from 'expo-router';
import type { BrowserFrame } from '@buro/shared-types';
import { useRemote } from '../lib/remote';
import { useTheme } from '../lib/theme';
import { Btn, Status, useAction } from '../components/ui';

export default function Browser() {
  const t = useTheme();
  const call = useRemote((s) => s.call);
  const action = useAction();
  const [frame, setFrame] = useState<BrowserFrame | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [url, setUrl] = useState('');
  const [text, setText] = useState('');
  const [width, setWidth] = useState(0);

  const refresh = useCallback(async () => {
    try {
      const f = await call<BrowserFrame | null>('browserFrame');
      setFrame(f);
      setLoaded(true);
      if (f && !url) setUrl(f.url);
    } catch {
      setLoaded(true);
    }
  }, [call, url]);

  // Live while this screen is open.
  useFocusEffect(
    useCallback(() => {
      void refresh();
      const id = setInterval(() => void refresh(), 1500);
      return () => clearInterval(id);
    }, [refresh]),
  );
  useEffect(() => {
    if (frame && !url) setUrl(frame.url);
  }, [frame, url]);

  const run = async (method: Parameters<typeof action.run>[0], args: Record<string, unknown>) => {
    const f = await action.run<BrowserFrame | null>(method, args, '');
    if (f && typeof f === 'object') setFrame(f);
  };

  const height = frame && width ? (width * frame.height) / frame.width : 0;
  return (
    <ScrollView contentContainerStyle={styles.body} keyboardShouldPersistTaps="handled">
      <View style={styles.row}>
        <TextInput
          value={url}
          onChangeText={setUrl}
          autoCapitalize="none"
          autoCorrect={false}
          keyboardType="url"
          placeholder="Endereço ou pesquisa"
          placeholderTextColor={t.textFaint}
          onSubmitEditing={() => void run('browserGo', { url })}
          style={[styles.input, { color: t.text, borderColor: t.border, backgroundColor: t.bgElev }]}
          accessibilityLabel="Endereço"
        />
        <Btn title="Ir" onPress={() => void run('browserGo', { url })} disabled={!url.trim()} />
      </View>
      <View style={styles.row}>
        {(
          [
            ['←', 'back'],
            ['→', 'forward'],
            ['⟳', 'reload'],
            ['▲', 'up'],
            ['▼', 'down'],
          ] as const
        ).map(([label, nav]) => (
          <Btn key={nav} title={label} kind="ghost" onPress={() => void run('browserNav', { action: nav })} />
        ))}
        <Btn
          title="Fechar"
          kind="danger"
          onPress={() => void action.run('browserClose', {}, '').then(() => setFrame(null))}
        />
      </View>
      <Status loading={!loaded} error={action.error} />
      {frame ? (
        <>
          <Text style={{ color: t.textFaint, fontSize: 12 }} numberOfLines={1}>
            {frame.title} — toque na página para clicar
          </Text>
          <Pressable
            onLayout={(e: LayoutChangeEvent) => setWidth(e.nativeEvent.layout.width)}
            onPress={(e) => {
              if (!width) return;
              const scale = frame.width / width;
              void run('browserClick', { x: e.nativeEvent.locationX * scale, y: e.nativeEvent.locationY * scale });
            }}
            accessibilityLabel="Página do navegador"
          >
            {width ? (
              <Image
                source={{ uri: frame.dataUrl }}
                style={{ width, height, borderRadius: 8, borderWidth: 1, borderColor: t.border }}
              />
            ) : (
              <View style={{ height: 1 }} />
            )}
          </Pressable>
          <View style={styles.row}>
            <TextInput
              value={text}
              onChangeText={setText}
              placeholder="Digitar no campo selecionado"
              placeholderTextColor={t.textFaint}
              style={[styles.input, { color: t.text, borderColor: t.border, backgroundColor: t.bgElev }]}
              accessibilityLabel="Texto para digitar"
            />
            <Btn
              title="Digitar"
              disabled={!text}
              onPress={() => void run('browserInput', { text, key: null }).then(() => setText(''))}
            />
            <Btn title="Enter" kind="ghost" onPress={() => void run('browserInput', { text: null, key: 'Enter' })} />
          </View>
          <View style={styles.row}>
            {KEYS.map(([key, label]) => (
              <Btn key={key} title={label} kind="ghost" onPress={() => void run('browserInput', { text: null, key })} />
            ))}
          </View>
        </>
      ) : loaded ? (
        <Text style={{ color: t.textSoft }}>
          O navegador do BURO está fechado. Digite um endereço acima para abrir, ou peça no chat ("abra o site…").
        </Text>
      ) : null}
    </ScrollView>
  );
}

// Keys the computer's browser accepts (crates/browser press()).
const KEYS: [string, string][] = [
  ['Backspace', '⌫ Apagar'],
  ['Tab', 'Tab'],
  ['Escape', 'Esc'],
  ['ArrowUp', '↑'],
  ['ArrowDown', '↓'],
];

const styles = StyleSheet.create({
  body: { padding: 12, gap: 10, paddingBottom: 40 },
  row: { flexDirection: 'row', gap: 6, alignItems: 'center', flexWrap: 'wrap' },
  input: { flex: 1, minWidth: 160, borderWidth: 1, borderRadius: 10, paddingHorizontal: 10, paddingVertical: 8 },
});
