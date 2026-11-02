// Pieces of the computer's chat screen: folded reasoning, progress with
// steps and elapsed time, the internet and agent selectors next to the
// composer, empty-chat suggestions and the error banner.
import { useEffect, useState } from 'react';
import { Modal, Pressable, StyleSheet, Text, View } from 'react-native';
import { router } from 'expo-router';
import type { AgentPermissions, AppSettings, InternetAccess } from '@buro/shared-types';
import type { Progress, Stage } from '../lib/chat';
import { elapsed } from '../lib/labels';
import { useTheme } from '../lib/theme';
import { useAction, useCallData } from './ui';

export function Thinking({ text, live }: { text: string; live: boolean }) {
  const t = useTheme();
  const [open, setOpen] = useState(false);
  if (!text) return null;
  return (
    <View style={{ marginBottom: 6 }}>
      <Pressable onPress={() => setOpen((v) => !v)} accessibilityRole="button">
        <Text style={{ color: t.textFaint, fontSize: 12 }}>
          {open ? '▾' : '▸'} {live ? 'Pensando…' : 'Raciocínio'}
        </Text>
      </Pressable>
      {open ? (
        <Text style={[styles.thinking, { color: t.textSoft, borderColor: t.border }]} selectable>
          {text}
        </Text>
      ) : null}
    </View>
  );
}

/** "Gerando imagem · passo 4 de 8 · 12 s", with a bar when steps are known. */
export function Working({ progress, since, stages }: { progress?: Progress; since?: number; stages?: Stage[] }) {
  const t = useTheme();
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, []);
  // The timer counts the current step, like on the computer.
  const from = progress?.at ?? since;
  const secs = from ? Math.max(0, Math.round((now - from) / 1000)) : null;
  const steps = progress?.total ? ` · passo ${progress.current ?? 0} de ${progress.total}` : '';
  return (
    <View style={{ gap: 4 }}>
      {(stages ?? []).map((st, i) => (
        <Text key={i} style={{ color: t.textFaint, fontSize: 12 }}>
          ✓ {st.label} · {elapsed(Math.round(st.ms / 1000))}
        </Text>
      ))}
      <Text style={{ color: t.textFaint }}>
        {progress?.label ?? 'Pensando'}
        {steps}
        {secs != null ? ` · ${elapsed(secs)}` : '…'}
      </Text>
      {progress?.total ? (
        <View style={[styles.bar, { backgroundColor: t.bgSunken }]}>
          <View
            style={{
              height: 4,
              borderRadius: 2,
              backgroundColor: t.accent,
              width: `${Math.round((100 * (progress.current ?? 0)) / progress.total)}%`,
            }}
          />
        </View>
      ) : null}
    </View>
  );
}

const INTERNET: { value: InternetAccess; label: string; help: string }[] = [
  { value: 'off', label: 'Desligada', help: 'Nada sai do computador.' },
  { value: 'limited', label: 'Limitada', help: 'Pesquisa quando precisa (Wikipedia e o seu SearXNG).' },
  { value: 'full', label: 'Total', help: 'Também lê as páginas e usa o navegador.' },
];
const AGENT: { value: AgentPermissions; label: string; help: string }[] = [
  { value: 'ask', label: 'Perguntar', help: 'Toda ação que muda algo pede autorização.' },
  { value: 'allowEdits', label: 'Edições', help: 'Cria e edita arquivos sozinho; apagar e comandos perguntam.' },
  { value: 'allowAll', label: 'Tudo', help: 'Faz tudo sem perguntar (instalar e pagar sempre perguntam).' },
];

function Picker<T extends string>({
  icon,
  title,
  value,
  options,
  onPick,
}: {
  icon: string;
  title: string;
  value: T;
  options: { value: T; label: string; help: string }[];
  onPick: (v: T) => void;
}) {
  const t = useTheme();
  const [open, setOpen] = useState(false);
  const current = options.find((o) => o.value === value);
  return (
    <>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={`${title}: ${current?.label}`}
        onPress={() => setOpen(true)}
        style={[styles.chip, { borderColor: t.border, backgroundColor: t.bgElev }]}
      >
        <Text style={{ color: t.text, fontSize: 13 }}>
          {icon} {current?.label} ▾
        </Text>
      </Pressable>
      <Modal visible={open} transparent animationType="slide" onRequestClose={() => setOpen(false)}>
        <Pressable style={styles.backdrop} onPress={() => setOpen(false)} accessibilityLabel="Fechar" />
        <View style={[styles.sheet, { backgroundColor: t.bgElev, borderColor: t.border }]}>
          <Text style={[styles.title, { color: t.text }]}>{title}</Text>
          {options.map((o) => (
            <Pressable
              key={o.value}
              onPress={() => {
                setOpen(false);
                onPick(o.value);
              }}
              style={[styles.item, { borderColor: t.border }]}
            >
              <Text style={{ color: t.text, fontSize: 15 }}>
                {o.value === value ? '●' : '○'} {o.label}
              </Text>
              <Text style={{ color: t.textFaint, fontSize: 12 }}>{o.help}</Text>
            </Pressable>
          ))}
        </View>
      </Modal>
    </>
  );
}

/** Internet and agent selectors, like below the computer's composer. */
export function QuickSettings() {
  const t = useTheme();
  const settings = useCallData<AppSettings>('getSettings');
  const action = useAction();
  const s = settings.data;
  if (!s) return null;
  const update = async (patch: Partial<AppSettings>) => {
    const r = await action.run<AppSettings>(
      'updateSettings',
      patch as Record<string, unknown>,
      'Confirme para mudar esta configuração no computador',
    );
    if (r && typeof r === 'object') settings.setData(r);
  };
  return (
    <>
      <Picker
        icon="🌐"
        title="Internet do BURO"
        value={s.internet}
        options={INTERNET}
        onPick={(v) => void update({ internet: v })}
      />
      <Picker
        icon="🛡"
        title="O que o agente faz sem perguntar"
        value={s.agentPermissions}
        options={AGENT}
        onPick={(v) => void update({ agentPermissions: v })}
      />
      {s.uncensoredMode ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="Modo sem censura ativo"
          onPress={() => router.push('/settings')}
          style={[styles.chip, { borderColor: t.border, backgroundColor: t.bgSunken }]}
        >
          <Text style={{ color: t.textSoft, fontSize: 13 }}>✦ sem censura</Text>
        </Pressable>
      ) : null}
      {action.error ? <Text style={{ color: t.danger, fontSize: 12, width: '100%' }}>{action.error}</Text> : null}
    </>
  );
}

const SUGGESTIONS = [
  'Resuma as notícias de tecnologia de hoje',
  'Liste os arquivos da minha pasta Downloads',
  'Crie uma imagem de um farol ao entardecer',
];

export function Suggestions({ onPick }: { onPick: (text: string) => void }) {
  const t = useTheme();
  return (
    <View style={{ gap: 8, marginTop: 12 }}>
      {SUGGESTIONS.map((s) => (
        <Pressable
          key={s}
          onPress={() => onPick(s)}
          style={[styles.suggestion, { borderColor: t.border, backgroundColor: t.bgElev }]}
        >
          <Text style={{ color: t.text }}>{s}</Text>
        </Pressable>
      ))}
    </View>
  );
}

export function ErrorBanner({ text, onClose }: { text: string; onClose: () => void }) {
  const t = useTheme();
  const aboutModels = /modelo|mem[oó]ria|instal/i.test(text);
  return (
    <View style={[styles.banner, { backgroundColor: t.bgSunken, borderColor: t.danger }]}>
      <Text style={{ color: t.danger, flex: 1 }}>{text}</Text>
      {aboutModels ? (
        <Pressable onPress={() => router.push('/models')} accessibilityRole="button">
          <Text style={{ color: t.accentStrong }}>Ver modelos</Text>
        </Pressable>
      ) : null}
      <Pressable onPress={onClose} accessibilityRole="button" accessibilityLabel="Fechar aviso" hitSlop={10}>
        <Text style={{ color: t.textSoft }}>✕</Text>
      </Pressable>
    </View>
  );
}

const styles = StyleSheet.create({
  thinking: { fontSize: 12, lineHeight: 18, borderLeftWidth: 2, paddingLeft: 8, marginTop: 4 },
  bar: { height: 4, borderRadius: 2, overflow: 'hidden' },
  chip: { paddingHorizontal: 10, paddingVertical: 5, borderRadius: 14, borderWidth: 1 },
  backdrop: { flex: 1, backgroundColor: 'rgba(0,0,0,0.4)' },
  sheet: { borderTopLeftRadius: 16, borderTopRightRadius: 16, borderWidth: 1, paddingBottom: 24 },
  title: { fontSize: 16, fontWeight: '700', padding: 16 },
  item: { paddingHorizontal: 16, paddingVertical: 12, borderBottomWidth: StyleSheet.hairlineWidth, gap: 2 },
  suggestion: { padding: 12, borderRadius: 12, borderWidth: StyleSheet.hairlineWidth },
  banner: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 10,
    marginHorizontal: 10,
    marginBottom: 6,
    padding: 10,
    borderRadius: 10,
    borderWidth: 1,
  },
});
