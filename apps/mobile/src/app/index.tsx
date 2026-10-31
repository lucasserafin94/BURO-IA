import { useEffect } from 'react';
import { ActivityIndicator, FlatList, Pressable, StyleSheet, Text, View } from 'react-native';
import { Link, Redirect, Stack, router } from 'expo-router';
import { useRemote } from '../lib/remote';
import { useTheme } from '../lib/theme';
import { ConnectionBanner } from '../components/ConnectionBanner';

export default function Home() {
  const t = useTheme();
  const { ready, host, connection, conversations, refreshConversations } = useRemote();
  useEffect(() => {
    if (connection.kind === 'connected') refreshConversations();
  }, [connection.kind, refreshConversations]);

  if (!ready) return <ActivityIndicator style={{ marginTop: 40 }} />;
  if (!host) return <Redirect href="/pair" />;

  return (
    <View style={{ flex: 1 }}>
      <Stack.Screen
        options={{
          title: host.hostName,
          headerRight: () => (
            <Link href="/settings" style={{ color: t.accentStrong, fontSize: 15 }}>
              Ajustes
            </Link>
          ),
        }}
      />
      <ConnectionBanner state={connection} hostName={host.hostName} />
      <Pressable
        accessibilityRole="button"
        onPress={() => router.push({ pathname: '/chat/[id]', params: { id: 'new' } })}
        style={[styles.newBtn, { backgroundColor: t.accent }]}
      >
        <Text style={{ color: t.accentText, fontWeight: '600', fontSize: 16 }}>Nova conversa</Text>
      </Pressable>
      <FlatList
        data={conversations}
        keyExtractor={(c) => c.id}
        ListEmptyComponent={
          <Text style={{ color: t.textFaint, textAlign: 'center', marginTop: 24 }}>
            {connection.kind === 'connected' ? 'Nenhuma conversa ainda.' : ''}
          </Text>
        }
        renderItem={({ item }) => (
          <Pressable
            onPress={() => router.push({ pathname: '/chat/[id]', params: { id: item.id } })}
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
    </View>
  );
}

const styles = StyleSheet.create({
  newBtn: { margin: 16, padding: 14, borderRadius: 12, alignItems: 'center' },
  row: { paddingHorizontal: 16, paddingVertical: 14, borderBottomWidth: StyleSheet.hairlineWidth, gap: 4 },
});
