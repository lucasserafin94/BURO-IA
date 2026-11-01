import '../lib/polyfills';
import { useEffect } from 'react';
import { AppState, Platform } from 'react-native';
import { Stack, router } from 'expo-router';
import * as Notifications from 'expo-notifications';
import { syncPush } from '../components/PushToggle';
import { StatusBar } from 'expo-status-bar';
import { useRemote } from '../lib/remote';
import { useTheme } from '../lib/theme';

export default function RootLayout() {
  const init = useRemote((s) => s.init);
  const t = useTheme();
  const wake = useRemote((s) => s.wake);
  useEffect(() => {
    void init();
  }, [init]);
  // Push tokens can change: refresh it on the computer at each connection.
  const connected = useRemote((s) => s.connection.kind === 'connected');
  const call = useRemote((s) => s.call);
  useEffect(() => {
    if (connected) void syncPush(call).catch(() => undefined);
  }, [connected, call]);
  // Tapping a notification opens its conversation.
  useEffect(() => {
    if (Platform.OS === 'web') return;
    const sub = Notifications.addNotificationResponseReceivedListener((r) => {
      const id = (r.notification.request.content.data as { conversationId?: string } | null)?.conversationId;
      if (id) router.push({ pathname: '/chat/[id]', params: { id } });
    });
    return () => sub.remove();
  }, []);
  useEffect(() => {
    const sub = AppState.addEventListener('change', (st) => {
      if (st === 'active') wake();
    });
    return () => sub.remove();
  }, [wake]);
  return (
    <>
      <StatusBar style="auto" />
      <Stack
        screenOptions={{
          headerStyle: { backgroundColor: t.bgElev },
          headerTintColor: t.text,
          contentStyle: { backgroundColor: t.bg },
          headerShadowVisible: false,
        }}
      >
        <Stack.Screen name="index" options={{ title: 'BURO' }} />
        <Stack.Screen name="pair" options={{ title: 'Parear com o computador' }} />
        <Stack.Screen name="chat/[id]" options={{ title: 'Conversa' }} />
        <Stack.Screen name="settings" options={{ title: 'Ajustes' }} />
        <Stack.Screen name="tasks" options={{ title: 'Tarefas e lembretes' }} />
        <Stack.Screen name="memory" options={{ title: 'Memória' }} />
        <Stack.Screen name="models" options={{ title: 'Modelos' }} />
        <Stack.Screen name="skills" options={{ title: 'Skills' }} />
        <Stack.Screen name="tools" options={{ title: 'Ferramentas (MCP)' }} />
        <Stack.Screen name="agent" options={{ title: 'Agente' }} />
        <Stack.Screen name="audio" options={{ title: 'Áudio' }} />
        <Stack.Screen name="privacy" options={{ title: 'Privacidade' }} />
        <Stack.Screen name="advanced" options={{ title: 'Avançado' }} />
        <Stack.Screen name="environment" options={{ title: 'Ambiente' }} />
        <Stack.Screen name="outputs" options={{ title: 'Saídas' }} />
        <Stack.Screen name="browser" options={{ title: 'Navegador' }} />
      </Stack>
    </>
  );
}
