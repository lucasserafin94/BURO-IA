// Notifications while the app is closed: the computer sends a generic
// alert (no conversation content) through the Expo push service when this
// phone is offline. Needs an EAS project (Expo account) and, on Android, the
// Firebase credentials in EAS; without them this reports "not configured".
import { Platform } from 'react-native';
import Constants from 'expo-constants';
import * as Device from 'expo-device';
import * as Notifications from 'expo-notifications';

export type PushSetup =
  | { ok: true; token: string }
  | { ok: false; reason: 'web' | 'simulator' | 'denied' | 'not_configured' | 'error'; detail?: string };

Notifications.setNotificationHandler({
  handleNotification: async () => ({
    shouldShowBanner: true,
    shouldShowList: true,
    shouldPlaySound: false,
    shouldSetBadge: false,
  }),
});

export function projectId(): string | null {
  const extra = Constants.expoConfig?.extra as { eas?: { projectId?: string } } | undefined;
  return extra?.eas?.projectId ?? Constants.easConfig?.projectId ?? null;
}

export async function setupPush(): Promise<PushSetup> {
  if (Platform.OS === 'web') return { ok: false, reason: 'web' };
  if (!Device.isDevice) return { ok: false, reason: 'simulator' };
  const id = projectId();
  if (!id) return { ok: false, reason: 'not_configured' };
  if (Platform.OS === 'android') {
    await Notifications.setNotificationChannelAsync('buro', {
      name: 'BURO',
      importance: Notifications.AndroidImportance.HIGH,
    });
  }
  let { status } = await Notifications.getPermissionsAsync();
  if (status !== 'granted') status = (await Notifications.requestPermissionsAsync()).status;
  if (status !== 'granted') return { ok: false, reason: 'denied' };
  try {
    const token = (await Notifications.getExpoPushTokenAsync({ projectId: id })).data;
    return { ok: true, token };
  } catch (e) {
    return { ok: false, reason: 'error', detail: e instanceof Error ? e.message : String(e) };
  }
}

export function pushProblem(s: PushSetup): string | null {
  if (s.ok) return null;
  switch (s.reason) {
    case 'web':
      return 'Notificações não funcionam na versão web.';
    case 'simulator':
      return 'Notificações só funcionam num aparelho de verdade.';
    case 'denied':
      return 'Permissão de notificação negada. Libere nas configurações do celular.';
    case 'not_configured':
      return 'Este app ainda não foi publicado com notificações (projeto EAS). Veja docs/remote/DEPLOY.md.';
    case 'error':
      return `Não foi possível ativar: ${s.detail ?? 'erro'}`;
  }
}
