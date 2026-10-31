// Face ID / fingerprint before risky actions (approvals, turning the
// internet on, deleting). The computer refuses those without it.
import { Platform } from 'react-native';
import * as LocalAuthentication from 'expo-local-authentication';

export const BIOMETRY = Platform.OS === 'ios' ? 'Face ID' : 'biometria';

/** `null` when the person was verified; otherwise the reason to show. */
export async function verifyUser(prompt: string): Promise<string | null> {
  if (Platform.OS === 'web') return `Esta ação exige ${BIOMETRY}; faça pelo celular ou no computador.`;
  const has = await LocalAuthentication.hasHardwareAsync();
  const enrolled = has && (await LocalAuthentication.isEnrolledAsync());
  if (!enrolled) {
    return 'Este celular não tem biometria nem bloqueio de tela configurado. Configure no Android/iOS ou faça no computador.';
  }
  const r = await LocalAuthentication.authenticateAsync({ promptMessage: prompt, disableDeviceFallback: false });
  return r.success ? null : 'Não foi possível confirmar sua identidade.';
}
