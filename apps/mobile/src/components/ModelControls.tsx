// Effort, fast mode and cloud usage for the model of this conversation,
// next to the model picker (the computer's controls under the message
// box). Saved on the computer per conversation; one row per model, so a
// team of models (F13) gets one each.
import { useState } from 'react';
import { Modal, Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import type { CloudUsageView, Effort, ModelControlsEntry, ModelControlsView, UsageBar } from '@buro/shared-types';
import { useRemote } from '../lib/remote';
import { useTheme } from '../lib/theme';
import { useAction, useCallData } from './ui';

const EFFORT_LABEL: Record<Effort, string> = {
  off: 'Sem pensar',
  on: 'Pensar',
  minimal: 'Mínimo',
  low: 'Baixo',
  medium: 'Médio',
  high: 'Alto',
  xhigh: 'Muito alto',
  max: 'Máximo',
};

const usd = (v: number) =>
  `US$ ${v.toLocaleString('pt-BR', { minimumFractionDigits: 2, maximumFractionDigits: v > 0 && v < 0.01 ? 4 : 2 })}`;

function amount(b: UsageBar): string {
  if (b.unit === 'percent') return `${Math.round(b.used)}% usado`;
  if (b.unit === 'requests') return b.limit != null ? `${b.used} de ${b.limit} pedidos` : `${b.used}`;
  return b.limit != null ? `${usd(b.used)} de ${usd(b.limit)}` : usd(b.used);
}

function reset(iso: string | null): string {
  if (!iso) return '';
  const d = new Date(iso);
  const days = (d.getTime() - Date.now()) / 86_400_000;
  const time = d.toLocaleTimeString('pt-BR', { hour: '2-digit', minute: '2-digit' });
  return ` · reinicia ${days < 6.5 ? `${d.toLocaleDateString('pt-BR', { weekday: 'short' })} ${time}` : d.toLocaleDateString('pt-BR')}`;
}

export function ModelControls({ conversationId }: { conversationId: string }) {
  const model = useRemote((s) => s.modelChoice);
  const view = useCallData<ModelControlsView>('getModelControls', {
    conversationId,
    ...(model ? { model } : {}),
  });
  return (
    <>
      {view.data?.models.map((e) => (
        <Row key={e.model} entry={e} conversationId={conversationId} onSaved={(v) => view.setData(v)} />
      ))}
    </>
  );
}

function Row({
  entry,
  conversationId,
  onSaved,
}: {
  entry: ModelControlsEntry;
  conversationId: string;
  onSaved: (v: ModelControlsView) => void;
}) {
  const t = useTheme();
  const action = useAction();
  const [menu, setMenu] = useState<'effort' | 'usage' | null>(null);
  const effort = entry.effort ?? entry.spec.effort?.default ?? null;
  const save = async (next: { effort: Effort | null; fast: boolean }) => {
    setMenu(null);
    const v = await action.run<ModelControlsView>(
      'setModelControls',
      { conversationId, model: entry.model, effort: next.effort, fast: next.fast },
      '',
    );
    if (v) onSaved(v);
  };
  const chip = [styles.chip, { borderColor: t.border, backgroundColor: t.bgElev }];
  return (
    <>
      {entry.spec.effort ? (
        <Pressable accessibilityRole="button" onPress={() => setMenu('effort')} style={chip}>
          <Text style={{ color: t.text, fontSize: 13 }}>🧠 {effort ? EFFORT_LABEL[effort] : 'Padrão'} ▾</Text>
        </Pressable>
      ) : null}
      {entry.spec.fast ? (
        <Pressable
          accessibilityRole="switch"
          accessibilityState={{ checked: entry.fast }}
          onPress={() => void save({ effort: entry.effort, fast: !entry.fast })}
          style={[chip, entry.fast ? { borderColor: t.accentStrong } : null]}
        >
          <Text style={{ color: entry.fast ? t.accentStrong : t.text, fontSize: 13 }}>⚡ Rápido</Text>
        </Pressable>
      ) : null}
      {entry.cloud ? (
        <Pressable accessibilityRole="button" onPress={() => setMenu('usage')} style={chip}>
          <Text style={{ color: t.text, fontSize: 13 }}>☁ Uso</Text>
        </Pressable>
      ) : null}
      {action.error ? <Text style={{ color: t.danger, fontSize: 12 }}>{action.error}</Text> : null}
      <Modal visible={menu !== null} transparent animationType="slide" onRequestClose={() => setMenu(null)}>
        <Pressable style={styles.backdrop} onPress={() => setMenu(null)} accessibilityLabel="Fechar" />
        <View style={[styles.sheet, { backgroundColor: t.bgElev, borderColor: t.border }]}>
          {menu === 'effort' && entry.spec.effort ? (
            <>
              <Text style={[styles.title, { color: t.text }]}>Raciocínio de {entry.displayName}</Text>
              {[...entry.spec.effort.levels].reverse().map((l) => (
                <Pressable
                  key={l}
                  onPress={() => void save({ effort: l, fast: entry.fast })}
                  style={[styles.item, { borderColor: t.border }]}
                >
                  <Text style={{ color: t.text, fontSize: 15 }}>
                    {l === effort ? '●' : '○'} {EFFORT_LABEL[l]}
                  </Text>
                </Pressable>
              ))}
            </>
          ) : null}
          {menu === 'usage' ? <Usage model={entry.model} conversationId={conversationId} /> : null}
        </View>
      </Modal>
    </>
  );
}

function Usage({ model, conversationId }: { model: string; conversationId: string }) {
  const t = useTheme();
  const u = useCallData<CloudUsageView>('getCloudUsage', { conversationId, model });
  const line = (b: UsageBar) => {
    const pct = b.limit ? Math.min(100, Math.max(0, (b.used / b.limit) * 100)) : null;
    return (
      <View key={b.label} style={{ gap: 4, paddingVertical: 6 }}>
        <View style={{ flexDirection: 'row', justifyContent: 'space-between' }}>
          <Text style={{ color: t.text, fontSize: 14 }}>{b.label}</Text>
          {pct != null ? <Text style={{ color: t.textFaint, fontSize: 13 }}>{Math.round(pct)}%</Text> : null}
        </View>
        {pct != null ? (
          <View style={[styles.track, { backgroundColor: t.border }]}>
            <View
              style={{ width: `${pct}%`, height: '100%', backgroundColor: pct >= 90 ? t.danger : t.accentStrong }}
            />
          </View>
        ) : null}
        <Text style={{ color: t.textFaint, fontSize: 12 }}>
          {amount(b)}
          {reset(b.resetsAt)}
        </Text>
      </View>
    );
  };
  return (
    <ScrollView style={{ maxHeight: 480 }} contentContainerStyle={{ padding: 16 }}>
      <Text style={[styles.title, { color: t.text, padding: 0, paddingBottom: 6 }]}>Limites do BURO</Text>
      {u.error ? <Text style={{ color: t.danger }}>{u.error}</Text> : null}
      {!u.data && !u.error ? <Text style={{ color: t.textFaint }}>Buscando o uso…</Text> : null}
      {u.data?.buro.map(line)}
      {u.data && u.data.providerBars.length > 0 ? (
        <Text style={[styles.title, { color: t.text, padding: 0, paddingTop: 10, paddingBottom: 6 }]}>
          {u.data.providerLabel}
        </Text>
      ) : null}
      {u.data?.providerBars.map(line)}
      {u.data?.notes.map((n) => (
        <Text key={n} style={{ color: t.textFaint, fontSize: 12, marginTop: 6 }}>
          {n}
        </Text>
      ))}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  chip: { paddingHorizontal: 10, paddingVertical: 5, borderRadius: 14, borderWidth: 1 },
  backdrop: { flex: 1, backgroundColor: 'rgba(0,0,0,0.4)' },
  sheet: { borderTopLeftRadius: 16, borderTopRightRadius: 16, borderWidth: 1, paddingBottom: 24 },
  title: { fontSize: 16, fontWeight: '700', padding: 16 },
  item: { paddingHorizontal: 16, paddingVertical: 12, borderBottomWidth: StyleSheet.hairlineWidth },
  track: { height: 6, borderRadius: 3, overflow: 'hidden' },
});
