import { useEffect, useState } from 'react';
import { Platform, Pressable, StyleSheet, Text, View } from 'react-native';
import { requiresBiometrics } from '@buro/protocol';
import type { Approval } from '../lib/chat';
import { useTheme } from '../lib/theme';
import { BIOMETRY, verifyUser } from '../lib/verify';

const RISK: Record<Approval['risk'], string> = {
  READ_ONLY: 'Só leitura',
  SAFE_ACTION: 'Ação segura',
  WRITE: 'Altera arquivos',
  DESTRUCTIVE: 'Arriscado',
  PRIVILEGED: 'Administrador',
};

export function ApprovalCard({
  approval,
  onAnswer,
}: {
  approval: Approval;
  onAnswer: (answer: 'allow' | 'conversation' | 'deny', userVerified: boolean) => boolean;
}) {
  const t = useTheme();
  const [err, setErr] = useState<string | null>(null);
  // Like the computer: buttons work 1 s after the card appears (no accidental tap).
  const [armed, setArmed] = useState(false);
  useEffect(() => {
    const id = setTimeout(() => setArmed(true), 1000);
    return () => clearTimeout(id);
  }, []);
  const risky = requiresBiometrics(approval.risk);
  const open = approval.status === 'pending';

  const allow = async (answer: 'allow' | 'conversation' = 'allow') => {
    if (!armed) return;
    setErr(null);
    let verified = false;
    if (risky) {
      const problem = await verifyUser('Confirme para autorizar a ação no computador');
      if (problem) {
        setErr(problem);
        return;
      }
      verified = true;
    }
    if (!onAnswer(answer, verified)) setErr('Sem conexão com o computador.');
  };

  return (
    <View style={[styles.card, { backgroundColor: t.bgElev, borderColor: risky ? t.danger : t.accent }]}>
      <Text style={{ color: t.text, fontWeight: '700' }}>Posso fazer isto no computador?</Text>
      {approval.afterInjection ? (
        <Text style={{ color: t.danger }}>
          Atenção: nesta tarefa a IA leu um texto de fora (página, arquivo, ferramenta ou skill) que pode dar ordens a
          ela. Confira se foi você quem pediu isto.
        </Text>
      ) : null}
      <Text style={{ color: t.text }}>{approval.summary || approval.action}</Text>
      {approval.origin && approval.origin !== 'BURO' ? (
        <Text style={{ color: t.textSoft, fontSize: 12 }}>Ferramenta de: {approval.origin}</Text>
      ) : null}
      <Text style={[styles.target, { color: t.textSoft, backgroundColor: t.bgSunken }]} selectable>
        {approval.target}
      </Text>
      <Text style={{ color: risky ? t.danger : t.textFaint, fontSize: 12 }}>
        {RISK[approval.risk]}
        {risky ? ` · pede ${BIOMETRY}` : ''}
      </Text>
      {open ? (
        <View style={styles.row}>
          <Pressable
            accessibilityRole="button"
            style={[styles.btn, { backgroundColor: t.accent, opacity: armed ? 1 : 0.5 }]}
            onPress={() => void allow('allow')}
          >
            <Text style={{ color: t.accentText, fontWeight: '600' }}>Autorizar</Text>
          </Pressable>
          {approval.canAllowConversation ? (
            <Pressable
              accessibilityRole="button"
              style={[styles.btn, { borderColor: t.accent, borderWidth: 1, opacity: armed ? 1 : 0.5 }]}
              onPress={() => void allow('conversation')}
            >
              <Text style={{ color: t.text }}>Nesta conversa</Text>
            </Pressable>
          ) : null}
          <Pressable
            accessibilityRole="button"
            style={[styles.btn, { borderColor: t.border, borderWidth: 1 }]}
            onPress={() => {
              setErr(null);
              if (!onAnswer('deny', false)) setErr('Sem conexão com o computador.');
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
  row: { flexDirection: 'row', gap: 10, flexWrap: 'wrap' },
  btn: { paddingVertical: 10, paddingHorizontal: 18, borderRadius: 10 },
});
