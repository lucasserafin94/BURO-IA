import { useState } from 'react';
import { Platform, Pressable, StyleSheet, Text, View } from 'react-native';
import * as LocalAuthentication from 'expo-local-authentication';
import { requiresBiometrics } from '@buro/protocol';
import type { Approval } from '../lib/chat';
import { useTheme } from '../lib/theme';

const RISK: Record<Approval['risk'], string> = {
  READ_ONLY: 'Só leitura',
  SAFE_ACTION: 'Ação segura',
  WRITE: 'Altera arquivos',
  DESTRUCTIVE: 'Arriscado',
  PRIVILEGED: 'Administrador',
};

/** Face ID / fingerprint before risky approvals. */
async function verifyUser(): Promise<boolean> {
  if (Platform.OS === 'web') return false;
  const has = await LocalAuthentication.hasHardwareAsync();
  const enrolled = has && (await LocalAuthentication.isEnrolledAsync());
  if (!enrolled) return false;
  const r = await LocalAuthentication.authenticateAsync({
    promptMessage: 'Confirme para autorizar a ação no computador',
    disableDeviceFallback: false,
  });
  return r.success;
}

export function ApprovalCard({
  approval,
  onAnswer,
}: {
  approval: Approval;
  onAnswer: (allow: boolean, userVerified: boolean) => boolean;
}) {
  const t = useTheme();
  const [err, setErr] = useState<string | null>(null);
  const risky = requiresBiometrics(approval.risk);
  const open = approval.status === 'pending';

  const allow = async () => {
    setErr(null);
    let verified = false;
    if (risky) {
      verified = await verifyUser();
      if (!verified) {
        setErr(
          Platform.OS === 'web'
            ? 'Esta ação exige Face ID/biometria; autorize no celular ou no computador.'
            : 'Não foi possível confirmar sua identidade.',
        );
        return;
      }
    }
    if (!onAnswer(true, verified)) setErr('Sem conexão com o computador.');
  };

  return (
    <View style={[styles.card, { backgroundColor: t.bgElev, borderColor: risky ? t.danger : t.accent }]}>
      <Text style={{ color: t.text, fontWeight: '700' }}>Posso fazer isto no computador?</Text>
      <Text style={{ color: t.text }}>{approval.summary || approval.action}</Text>
      <Text style={[styles.target, { color: t.textSoft, backgroundColor: t.bgSunken }]} selectable>
        {approval.target}
      </Text>
      <Text style={{ color: risky ? t.danger : t.textFaint, fontSize: 12 }}>
        {RISK[approval.risk]}
        {risky ? ' · pede Face ID' : ''}
      </Text>
      {open ? (
        <View style={styles.row}>
          <Pressable accessibilityRole="button" style={[styles.btn, { backgroundColor: t.accent }]} onPress={allow}>
            <Text style={{ color: t.accentText, fontWeight: '600' }}>Autorizar</Text>
          </Pressable>
          <Pressable
            accessibilityRole="button"
            style={[styles.btn, { borderColor: t.border, borderWidth: 1 }]}
            onPress={() => {
              setErr(null);
              if (!onAnswer(false, false)) setErr('Sem conexão com o computador.');
            }}
          >
            <Text style={{ color: t.text }}>Negar</Text>
          </Pressable>
        </View>
      ) : (
        <Text style={{ color: approval.status === 'allowed' ? t.ok : t.textSoft }}>
          {approval.status === 'sending' ? 'Enviando…' : approval.status === 'allowed' ? 'Autorizado' : 'Negado'}
        </Text>
      )}
      {err ? <Text style={{ color: t.danger }}>{err}</Text> : null}
    </View>
  );
}

const styles = StyleSheet.create({
  card: { borderWidth: 1.5, borderRadius: 12, padding: 14, gap: 8, marginVertical: 6 },
  target: {
    fontFamily: Platform.select({ ios: 'Menlo', default: 'monospace' }),
    fontSize: 12,
    padding: 8,
    borderRadius: 6,
  },
  row: { flexDirection: 'row', gap: 10 },
  btn: { paddingVertical: 10, paddingHorizontal: 18, borderRadius: 10 },
});
