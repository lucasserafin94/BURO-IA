// "⚡ Automático ▾": which model answers, like the picker above the
// computer's chat. Choosing one also makes it the computer's default.
import { useState } from 'react';
import { Modal, Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import { router } from 'expo-router';
import type { AppSettings, CloudModelsView, InstalledModelView } from '@buro/shared-types';
import { useRemote } from '../lib/remote';
import { useTheme } from '../lib/theme';
import { useAction, useCallData } from './ui';

const CHAT = new Set(['CHAT', 'CODING', 'REASONING']);
const GB = 1024 ** 3;

export function ModelPicker() {
  const t = useTheme();
  const [open, setOpen] = useState(false);
  const models = useCallData<InstalledModelView[]>('listInstalledModels');
  // The computer calls the cloud; the phone only picks and sees the price.
  const cloud = useCallData<CloudModelsView>('listCloudModels');
  const settings = useCallData<AppSettings>('getSettings');
  const choice = useRemote((s) => s.modelChoice);
  const setChoice = useRemote((s) => s.setModelChoice);
  const action = useAction();
  const chat = (models.data ?? []).filter((m) => m.capabilities.some((c) => CHAT.has(c)));
  // The computer's default when nothing was picked on this phone.
  const current = choice ?? (settings.data && !settings.data.autoMode ? (settings.data.chatModel ?? null) : null);
  const cloudModels = cloud.data?.available ? cloud.data.models : [];
  const label = current
    ? (chat.find((m) => m.name === current)?.displayName ??
      cloudModels.find((m) => m.reference === current)?.displayName ??
      current)
    : 'Automático';
  const isCloud = !!current && current.startsWith('cloud:');

  const pick = async (name: string | null) => {
    setChoice(name);
    setOpen(false);
    const r = await action.run<AppSettings>(
      'updateSettings',
      name ? { autoMode: false, chatModel: name } : { autoMode: true },
      '',
    );
    if (r) settings.setData(r);
  };

  return (
    <>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={`Modelo: ${label}`}
        onPress={() => {
          setOpen(true);
          void models.reload();
          void cloud.reload();
        }}
        style={[styles.chip, { borderColor: t.border, backgroundColor: t.bgElev }]}
      >
        <Text style={{ color: t.text, fontSize: 13 }} numberOfLines={1}>
          {isCloud ? '☁' : '⚡'} {label} ▾
        </Text>
      </Pressable>
      {action.error ? (
        <Text style={{ color: t.danger, fontSize: 12, paddingHorizontal: 12 }}>{action.error}</Text>
      ) : null}
      <Modal visible={open} transparent animationType="slide" onRequestClose={() => setOpen(false)}>
        <Pressable style={styles.backdrop} onPress={() => setOpen(false)} accessibilityLabel="Fechar" />
        <View style={[styles.sheet, { backgroundColor: t.bgElev, borderColor: t.border }]}>
          <Text style={[styles.title, { color: t.text }]}>Modelo das respostas</Text>
          <ScrollView style={{ maxHeight: 420 }}>
            <Pressable onPress={() => void pick(null)} style={[styles.item, { borderColor: t.border }]}>
              <Text style={{ color: t.text, fontSize: 15 }}>{current ? '○' : '●'} Automático</Text>
              <Text style={{ color: t.textFaint, fontSize: 12 }}>
                O BURO escolhe o melhor instalado para cada pedido.
              </Text>
            </Pressable>
            {chat.map((m) => (
              <Pressable
                key={m.name}
                onPress={() => void pick(m.name)}
                style={[styles.item, { borderColor: t.border }]}
              >
                <Text style={{ color: t.text, fontSize: 15 }}>
                  {current === m.name ? '●' : '○'} {m.displayName}
                </Text>
                <Text style={{ color: t.textFaint, fontSize: 12 }}>
                  {[m.parameterSize, m.quantization, `${(m.size / GB).toFixed(1)} GB`].filter(Boolean).join(' · ')}
                </Text>
              </Pressable>
            ))}
            {cloudModels.length > 0 ? (
              <Text style={[styles.group, { color: t.textFaint }]}>☁ NUVEM · a conversa sai do computador</Text>
            ) : null}
            {cloudModels.map((m) => (
              <Pressable
                key={m.reference}
                onPress={() => void pick(m.reference)}
                style={[styles.item, { borderColor: t.border }]}
              >
                <Text style={{ color: t.text, fontSize: 15 }}>
                  {current === m.reference ? '●' : '○'} ☁ {m.displayName}
                </Text>
                <Text style={{ color: t.textFaint, fontSize: 12 }}>{m.priceLabel}</Text>
              </Pressable>
            ))}
            {models.error ? <Text style={{ color: t.danger, padding: 12 }}>{models.error}</Text> : null}
          </ScrollView>
          <Pressable
            onPress={() => {
              setOpen(false);
              router.push('/models');
            }}
            style={styles.item}
          >
            <Text style={{ color: t.accentStrong, fontSize: 15 }}>＋ Procurar e instalar outros modelos</Text>
          </Pressable>
        </View>
      </Modal>
    </>
  );
}

const styles = StyleSheet.create({
  chip: {
    alignSelf: 'flex-start',
    paddingHorizontal: 10,
    paddingVertical: 5,
    borderRadius: 14,
    borderWidth: 1,
    maxWidth: '80%',
  },
  backdrop: { flex: 1, backgroundColor: 'rgba(0,0,0,0.4)' },
  sheet: { borderTopLeftRadius: 16, borderTopRightRadius: 16, borderWidth: 1, paddingBottom: 24 },
  title: { fontSize: 16, fontWeight: '700', padding: 16 },
  item: { paddingHorizontal: 16, paddingVertical: 12, borderBottomWidth: StyleSheet.hairlineWidth, gap: 2 },
  group: { fontSize: 11, fontWeight: '700', paddingHorizontal: 16, paddingTop: 14, paddingBottom: 4 },
});
