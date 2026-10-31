import { useEffect, useState } from 'react';
import {
  ActivityIndicator,
  Alert,
  FlatList,
  Image,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  TextInput,
  View,
} from 'react-native';
import { Redirect, Stack, router } from 'expo-router';
import type { ConversationSummary } from '@buro/protocol';
import { useRemote } from '../lib/remote';
import { useTheme } from '../lib/theme';
import { ConnectionBanner } from '../components/ConnectionBanner';
import { useAction } from '../components/ui';

const SHORTCUTS = [
  { href: '/browser', icon: '🌐', label: 'Navegador' },
  { href: '/outputs', icon: '🖼️', label: 'Saídas' },
  { href: '/tasks', icon: '⏰', label: 'Tarefas' },
  { href: '/environment', icon: '🖥️', label: 'Ambiente' },
] as const;

export default function Home() {
  const t = useTheme();
  const { ready, host, connection, conversations, refreshConversations } = useRemote();
  const action = useAction();
  const [query, setQuery] = useState('');
  const [found, setFound] = useState<ConversationSummary[] | null>(null);
  const connected = connection.kind === 'connected';

  useEffect(() => {
    if (connected) refreshConversations();
  }, [connected, refreshConversations]);

  // Search runs on the computer, over all conversations (titles and text).
  useEffect(() => {
    const q = query.trim();
    if (!q || !connected) {
      setFound(null);
      return;
    }
    const id = setTimeout(() => {
      useRemote
        .getState()
        .searchConversations(q)
        .then(setFound, () => setFound([]));
    }, 300);
    return () => clearTimeout(id);
  }, [query, connected]);

  if (!ready) return <ActivityIndicator style={{ marginTop: 40 }} />;
  if (!host) return <Redirect href="/pair" />;

  const options = (c: ConversationSummary) => {
    const rename = () => {
      const apply = (title?: string) => {
        if (!title?.trim()) return;
        void action.run('renameConversation', { id: c.id, title: title.trim() }, '').then(() => refreshConversations());
      };
      if (Platform.OS === 'ios') Alert.prompt('Renomear', undefined, apply, 'plain-text', c.title);
      else if (Platform.OS === 'web') apply(globalThis.prompt?.('Novo título', c.title) ?? undefined);
      // Android has no text prompt: rename in the conversation's own bar.
      else router.push({ pathname: '/chat/[id]', params: { id: c.id, rename: '1' } });
    };
    const remove = () =>
      void action
        .run('deleteConversation', { id: c.id }, 'Confirme para apagar a conversa no computador')
        .then(() => refreshConversations());
    if (Platform.OS === 'web') {
      const pick = globalThis.prompt?.('1. Renomear\n2. Apagar', '');
      if (pick === '1') rename();
      if (pick === '2') remove();
      return;
    }
    Alert.alert(c.title, undefined, [
      { text: 'Renomear', onPress: rename },
      { text: 'Apagar', style: 'destructive', onPress: remove },
      { text: 'Cancelar', style: 'cancel' },
    ]);
  };

  const list = found ?? conversations;
  return (
    <View style={{ flex: 1 }}>
      <Stack.Screen
        options={{
          headerTitle: () => (
            <View style={styles.brand}>
              <Image
                source={require('../../assets/favicon.png')}
                style={styles.logo}
                accessibilityIgnoresInvertColors
              />
              <View>
                <Text style={{ color: t.text, fontWeight: '700', fontSize: 17 }}>BURO</Text>
                <Text style={{ color: connected ? t.ok : t.textFaint, fontSize: 11 }}>
                  {connected ? `● ${host.hostName}` : `○ ${host.hostName}`}
                </Text>
              </View>
            </View>
          ),
          headerRight: () => (
            <Pressable accessibilityRole="button" onPress={() => router.push('/settings')} hitSlop={10}>
              <Text style={{ color: t.text, fontSize: 22, paddingHorizontal: 8 }}>⚙︎</Text>
            </Pressable>
          ),
        }}
      />
      <ConnectionBanner state={connection} hostName={host.hostName} />
      <FlatList
        data={list}
        keyExtractor={(c) => c.id}
        keyboardShouldPersistTaps="handled"
        ListHeaderComponent={
          <View style={{ gap: 12, padding: 16 }}>
            <Pressable
              accessibilityRole="button"
              onPress={() => router.push({ pathname: '/chat/[id]', params: { id: 'new' } })}
              style={[styles.newBtn, { backgroundColor: t.accent }]}
            >
              <Text style={{ color: t.accentText, fontWeight: '700', fontSize: 16 }}>＋ Nova conversa</Text>
            </Pressable>
            <View style={styles.grid}>
              {SHORTCUTS.map((s) => (
                <Pressable
                  key={s.href}
                  accessibilityRole="button"
                  onPress={() => router.push(s.href)}
                  style={[styles.tile, { backgroundColor: t.bgElev, borderColor: t.border }]}
                >
                  <Text style={{ fontSize: 22 }}>{s.icon}</Text>
                  <Text style={{ color: t.text, fontSize: 12 }}>{s.label}</Text>
                </Pressable>
              ))}
            </View>
            <TextInput
              value={query}
              onChangeText={setQuery}
              placeholder="Buscar conversas"
              placeholderTextColor={t.textFaint}
              style={[styles.search, { color: t.text, borderColor: t.border, backgroundColor: t.bgElev }]}
              accessibilityLabel="Buscar conversas"
            />
            {action.error ? <Text style={{ color: t.danger }}>{action.error}</Text> : null}
          </View>
        }
        ListEmptyComponent={
          <Text style={{ color: t.textFaint, textAlign: 'center', marginTop: 12 }}>
            {!connected ? '' : found ? 'Nada encontrado.' : 'Nenhuma conversa ainda.'}
          </Text>
        }
        renderItem={({ item }) => (
          <Pressable
            onPress={() => router.push({ pathname: '/chat/[id]', params: { id: item.id } })}
            onLongPress={() => options(item)}
            delayLongPress={350}
            style={[styles.row, { borderColor: t.border }]}
          >
            <Text style={{ color: t.text, fontSize: 16 }} numberOfLines={1}>
              {item.title}
            </Text>
            <Text style={{ color: t.textFaint, fontSize: 12 }}>
              {new Date(item.updatedAt).toLocaleString('pt-BR', { dateStyle: 'short', timeStyle: 'short' })}
            </Text>
          </Pressable>
        )}
      />
      <Text style={[styles.hint, { color: t.textFaint }]}>Segure uma conversa para renomear ou apagar.</Text>
    </View>
  );
}

const styles = StyleSheet.create({
  brand: { flexDirection: 'row', alignItems: 'center', gap: 10 },
  logo: { width: 30, height: 30, borderRadius: 7 },
  newBtn: { padding: 14, borderRadius: 14, alignItems: 'center' },
  grid: { flexDirection: 'row', gap: 8 },
  tile: {
    flex: 1,
    alignItems: 'center',
    gap: 4,
    paddingVertical: 12,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
  },
  search: { borderWidth: 1, borderRadius: 12, paddingHorizontal: 12, paddingVertical: 10, fontSize: 15 },
  row: { paddingHorizontal: 16, paddingVertical: 14, borderBottomWidth: StyleSheet.hairlineWidth, gap: 4 },
  hint: { textAlign: 'center', fontSize: 11, paddingBottom: 10 },
});
