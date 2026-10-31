import '../lib/polyfills';
import { useEffect } from 'react';
import { AppState } from 'react-native';
import { Stack } from 'expo-router';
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
      </Stack>
    </>
  );
}
