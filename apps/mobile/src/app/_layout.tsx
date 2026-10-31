import '../lib/polyfills';
import { useEffect } from 'react';
import { Stack } from 'expo-router';
import { StatusBar } from 'expo-status-bar';
import { useRemote } from '../lib/remote';
import { useTheme } from '../lib/theme';

export default function RootLayout() {
  const init = useRemote((s) => s.init);
  const t = useTheme();
  useEffect(() => {
    void init();
  }, [init]);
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
      </Stack>
    </>
  );
}
