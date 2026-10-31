// Everything the computer's window shows around a message: agent steps,
// web sources, answer files, the GPU/RAM split card, "turn the internet
// on and continue", links to tasks and the browser, copy / read aloud /
// share, and the details (model, tokens, time).
import { useEffect, useState } from 'react';
import { Linking, Platform, Pressable, Share, StyleSheet, Text, View } from 'react-native';
import { router } from 'expo-router';
import * as Clipboard from 'expo-clipboard';
import * as Speech from 'expo-speech';
import type { Execution } from '@buro/shared-types';
import { useRemote } from '../lib/remote';
import { useTheme } from '../lib/theme';
import { Btn, useAction } from './ui';

type Meta = Record<string, unknown> & { type?: string };

const GB = 1024 ** 3;

export function metaOf(m: unknown): Meta | null {
  return typeof m === 'object' && m !== null ? (m as Meta) : null;
}

/** Steps the agent took, saved with the finished answer. */
export function SavedSteps({ meta }: { meta: Meta }) {
  const t = useTheme();
  const steps = (meta.steps as { stepId: string; summary: string; ok: boolean }[] | undefined) ?? [];
  if (meta.type !== 'agent' || !steps.length) return null;
  return (
    <View style={[styles.steps, { borderColor: t.border }]}>
      {steps.map((s) => (
        <Text key={s.stepId} style={{ color: s.ok ? t.textSoft : t.danger, fontSize: 12 }}>
          {s.ok ? '✓' : '✗'} {s.summary}
        </Text>
      ))}
    </View>
  );
}

export function Sources({ meta }: { meta: Meta }) {
  const t = useTheme();
  const sources = (meta.sources as { index: number; title: string; url: string }[] | undefined) ?? [];
  if (meta.type !== 'answer' || !sources.length) return null;
  return (
    <View style={{ gap: 4, marginTop: 6 }}>
      <Text style={{ color: t.textFaint, fontSize: 12, fontWeight: '700' }}>Fontes</Text>
      {sources.map((s) => (
        <Pressable key={s.index} onPress={() => void Linking.openURL(s.url)} accessibilityRole="link">
          <Text style={{ color: t.accentStrong, fontSize: 13 }} numberOfLines={1}>
            {s.index}. {s.title}
          </Text>
        </Pressable>
      ))}
    </View>
  );
}

/** Files the answer produced (transcripts, documents). Fetched on demand. */
export function AnswerFiles({ meta }: { meta: Meta }) {
  const t = useTheme();
  const files = (meta.files as { assetId: string; name: string }[] | undefined) ?? [];
  const assets = useRemote((s) => s.assets);
  const load = useRemote((s) => s.loadAsset);
  if (meta.type !== 'answer' || !files.length) return null;
  return (
    <View style={{ gap: 6, marginTop: 6 }}>
      {files.map((f) => {
        const a = assets[f.assetId];
        return (
          <View key={f.assetId} style={[styles.file, { backgroundColor: t.bgSunken }]}>
            <Text style={{ color: t.text, flex: 1 }} numberOfLines={1}>
              📄 {f.name}
            </Text>
            {a?.status === 'ready' && a.uri ? (
              <Btn title="Abrir" kind="ghost" onPress={() => void openFile(a.uri!, f.name)} />
            ) : (
              <Btn
                title={a?.status === 'loading' ? 'Trazendo…' : 'Baixar'}
                kind="ghost"
                disabled={a?.status === 'loading'}
                onPress={() => load(f.assetId, 'file', f.name)}
              />
            )}
          </View>
        );
      })}
    </View>
  );
}

async function openFile(uri: string, name: string) {
  if (Platform.OS === 'web') {
    const a = document.createElement('a');
    a.href = uri;
    a.download = name;
    a.click();
    return;
  }
  const Sharing = await import('expo-sharing');
  await Sharing.shareAsync(uri, { dialogTitle: name });
}

/** "This model doesn't fit the GPU: split it with RAM?" — answered here. */
export function MemorySplitCard({ meta }: { meta: Meta }) {
  const t = useTheme();
  const action = useAction();
  const suggested = Number(meta.suggestedPercent ?? 70);
  const [pct, setPct] = useState(suggested);
  const [done, setDone] = useState<string | null>(null);
  if (meta.type !== 'memorySplit') return null;
  const status = done ?? String(meta.status ?? 'waiting');
  if (status !== 'waiting') {
    return (
      <Text style={{ color: t.textSoft, marginTop: 6 }}>
        {status === 'declined' ? 'Mantido só na placa de vídeo.' : 'Dividido entre placa de vídeo e RAM.'}
      </Text>
    );
  }
  const answer = async (split: boolean, always: boolean) => {
    const ok = split
      ? await action.run(
          'resolveMemorySplit',
          { pendingId: meta.pendingId, model: meta.model, percent: pct, neverAsk: always },
          '',
        )
      : await action.run('declineMemorySplit', { pendingId: meta.pendingId, gpuOnlyAlways: always }, '');
    if (ok !== null) setDone(split ? 'resumed' : 'declined');
  };
  return (
    <View style={[styles.card, { borderColor: t.accent, backgroundColor: t.bgElev }]}>
      <Text style={{ color: t.text }}>
        Precisa de {(Number(meta.neededBytes) / GB).toFixed(1)} GB; a placa tem{' '}
        {(Number(meta.vramBytes) / GB).toFixed(1)} GB. Dividir com a RAM ({(Number(meta.ramAvailable) / GB).toFixed(1)}{' '}
        GB livres) deixa mais lento, mas funciona.
      </Text>
      <View style={styles.row}>
        {[40, 60, suggested, 80, 90]
          .filter((v, i, a) => a.indexOf(v) === i)
          .sort((a, b) => a - b)
          .map((v) => (
            <Pressable
              key={v}
              onPress={() => setPct(v)}
              style={[styles.chip, { backgroundColor: v === pct ? t.accent : t.bgSunken }]}
            >
              <Text style={{ color: v === pct ? t.accentText : t.text, fontSize: 12 }}>{v}% GPU</Text>
            </Pressable>
          ))}
      </View>
      <Btn title={`Dividir (${pct}% na placa) e continuar`} onPress={() => void answer(true, false)} />
      <Btn title="Sempre dividir sem perguntar" kind="ghost" onPress={() => void answer(true, true)} />
      <Btn title="Só placa de vídeo" kind="ghost" onPress={() => void answer(false, false)} />
      {action.error ? <Text style={{ color: t.danger }}>{action.error}</Text> : null}
    </View>
  );
}

/** "Turn the internet on (Total) and continue" for a request that needs it. */
export function FixAction({ meta, conversationId }: { meta: Meta; conversationId: string }) {
  const t = useTheme();
  const action = useAction();
  const send = useRemote((s) => s.sendText);
  const [done, setDone] = useState(false);
  if (meta.type !== 'fix' || typeof meta.retry !== 'string') return null;
  const go = async () => {
    const ok = await action.run('updateSettings', { internet: 'full' }, 'Confirme para ligar a internet do BURO');
    if (!ok) return;
    setDone(true);
    send(conversationId, meta.retry as string);
  };
  return (
    <View style={{ gap: 6, marginTop: 6 }}>
      <Btn
        title={done ? 'Internet Total ligada' : 'Ligar internet Total e continuar'}
        disabled={done || action.busy}
        onPress={() => void go()}
      />
      {action.error ? <Text style={{ color: t.danger }}>{action.error}</Text> : null}
    </View>
  );
}

export function NoticeLinks({ meta }: { meta: Meta }) {
  if (meta.type === 'task') return <Btn title="Ver tarefas" kind="ghost" onPress={() => router.push('/tasks')} />;
  if (meta.type === 'browser') {
    return <Btn title="Mostrar navegador" kind="ghost" onPress={() => router.push('/browser')} />;
  }
  return null;
}

/** Copy, read aloud (this phone's voice) and share an answer. */
export function AnswerActions({ text }: { text: string }) {
  const t = useTheme();
  const [speaking, setSpeaking] = useState(false);
  const [copied, setCopied] = useState(false);
  useEffect(() => () => void Speech.stop(), []);
  const speak = () => {
    if (speaking) {
      void Speech.stop();
      setSpeaking(false);
      return;
    }
    setSpeaking(true);
    Speech.speak(text.replace(/[*#`_>]/g, ''), {
      language: 'pt-BR',
      onDone: () => setSpeaking(false),
      onStopped: () => setSpeaking(false),
      onError: () => setSpeaking(false),
    });
  };
  return (
    <View style={styles.actions}>
      <Pressable
        accessibilityRole="button"
        onPress={() => {
          void Clipboard.setStringAsync(text);
          setCopied(true);
          setTimeout(() => setCopied(false), 1500);
        }}
      >
        <Text style={[styles.action, { color: t.textFaint }]}>{copied ? 'Copiado' : 'Copiar'}</Text>
      </Pressable>
      <Pressable accessibilityRole="button" onPress={speak}>
        <Text style={[styles.action, { color: t.textFaint }]}>{speaking ? 'Parar' : 'Ouvir'}</Text>
      </Pressable>
      <Pressable accessibilityRole="button" onPress={() => void Share.share({ message: text })}>
        <Text style={[styles.action, { color: t.textFaint }]}>Compartilhar</Text>
      </Pressable>
    </View>
  );
}

/** Model, tokens and time, like "Mostrar detalhes" on the computer. */
export function Details({ details }: { details: unknown }) {
  const t = useTheme();
  const e = details as Partial<Execution> | undefined;
  if (!e || typeof e !== 'object') return null;
  const parts = [
    e.model,
    e.promptTokens != null ? `${e.promptTokens}→${e.completionTokens ?? '?'} tokens` : null,
    e.firstTokenMs != null ? `1º token ${(e.firstTokenMs / 1000).toFixed(1)} s` : null,
    e.latencyMs != null ? `total ${(e.latencyMs / 1000).toFixed(1)} s` : null,
  ].filter(Boolean);
  if (!parts.length) return null;
  return <Text style={{ color: t.textFaint, fontSize: 11, marginTop: 4 }}>{parts.join(' · ')}</Text>;
}

const styles = StyleSheet.create({
  steps: { borderLeftWidth: 2, paddingLeft: 8, gap: 2, marginBottom: 6 },
  file: { flexDirection: 'row', alignItems: 'center', gap: 8, padding: 8, borderRadius: 8 },
  card: { borderWidth: 1.5, borderRadius: 12, padding: 12, marginTop: 8, gap: 8 },
  row: { flexDirection: 'row', flexWrap: 'wrap', gap: 6 },
  chip: { paddingHorizontal: 10, paddingVertical: 5, borderRadius: 12 },
  actions: { flexDirection: 'row', gap: 16, marginTop: 6 },
  action: { fontSize: 12 },
});
