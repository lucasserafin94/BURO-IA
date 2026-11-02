// Everything the computer's window shows around a message: agent steps,
// web sources, answer files, the GPU/RAM split card, "turn the internet
// on and continue", links to tasks and the browser, copy / read aloud /
// share, and the details (model, tokens, time).
import { useEffect, useState } from 'react';
import { Linking, Platform, Pressable, Share, StyleSheet, Text, View } from 'react-native';
import { router } from 'expo-router';
import * as Clipboard from 'expo-clipboard';
import * as Speech from 'expo-speech';
import { useAudioPlayer, useAudioPlayerStatus } from 'expo-audio';
import type { DownloadState, Execution } from '@buro/shared-types';
import { useRemote } from '../lib/remote';
import { elapsed, size } from '../lib/labels';
import { Progress } from './DownloadProgress';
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
        {[20, 40, 60, 80, suggested]
          // Never above the suggestion: that is the most that fits.
          .filter((v, i, a) => v <= suggested && a.indexOf(v) === i)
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

/** "Instalar o Qwen3 14B e responder de novo": a stronger model for a
 * question this one struggled with. The computer may already do it alone
 * ("Instalar sozinho" + "Autorizar tudo"); here it is always a tap. */
export function EscalateCard({ meta, conversationId }: { meta: Meta; conversationId: string }) {
  const t = useTheme();
  const action = useAction();
  const call = useRemote((s) => s.call);
  const sendWith = useRemote((s) => s.sendText);
  const setChoice = useRemote((s) => s.setModelChoice);
  const [state, setState] = useState<'idle' | 'installing' | 'done' | 'no'>('idle');
  const [download, setDownload] = useState<DownloadState | null>(null);
  const ok = meta.type === 'escalate' && typeof meta.modelRef === 'string' && typeof meta.retry === 'string';
  const modelRef = String(meta.modelRef ?? '');
  const answer = () => {
    setState('done');
    // The phone's next turns use the stronger model, like the computer's picker.
    setChoice(modelRef);
    sendWith(conversationId, String(meta.retry));
  };
  // Real download progress; answers again when it finishes.
  useEffect(() => {
    if (state !== 'installing') return;
    const id = setInterval(() => {
      void call<DownloadState[]>('listDownloads').then(
        (list) => {
          const d = list.find((x) => x.modelRef === modelRef) ?? null;
          setDownload(d);
          if (d?.status === 'completed') answer();
          if (d?.status === 'failed' || d?.status === 'cancelled') setState('idle');
        },
        () => undefined,
      );
    }, 2000);
    return () => clearInterval(id);
  }, [state]); // eslint-disable-line react-hooks/exhaustive-deps
  if (!ok) return null;
  const name = String(meta.modelName ?? modelRef);
  if (state === 'no') return <Text style={{ color: t.textFaint, fontSize: 12 }}>Ok, continuo com o modelo atual.</Text>;
  if (state === 'done') return <Text style={{ color: t.ok }}>✓ Respondendo de novo com o {name}.</Text>;
  const go = async () => {
    if (meta.installed) return answer();
    const d = await action.run<DownloadState>(
      'startModelDownload',
      { modelRef, modelId: String(meta.modelId ?? '') },
      '',
    );
    if (d && typeof d === 'object') {
      setDownload(d);
      setState('installing');
    }
  };
  return (
    <View style={{ gap: 6, marginTop: 6 }}>
      {state === 'installing' ? (
        download ? (
          <Progress d={download} />
        ) : (
          <Text style={{ color: t.textFaint }}>Começando o download…</Text>
        )
      ) : (
        <>
          <Btn
            title={
              meta.installed
                ? `Responder de novo com o ${name}`
                : `Instalar o ${name} (${size(Number(meta.downloadSize ?? 0))}) e responder de novo`
            }
            disabled={action.busy}
            onPress={() => void go()}
          />
          <Btn title="Agora não" kind="ghost" onPress={() => setState('no')} />
        </>
      )}
      {download?.status === 'failed' ? (
        <Text style={{ color: t.danger }}>O download falhou: {download.error}</Text>
      ) : null}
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

/** The "Contexto compactado" line: progress, then "Ver resumo" and "Desfazer". */
export function CompactionLine({ meta, conversationId }: { meta: Meta; conversationId: string }) {
  const t = useTheme();
  const action = useAction();
  const [open, setOpen] = useState(false);
  if (meta.type !== 'compaction') return null;
  if (meta.status === 'running') {
    return (
      <Text style={{ color: t.textSoft, fontSize: 13 }}>
        {typeof meta.progress === 'string' && meta.progress ? meta.progress : 'Resumindo as mensagens antigas'}…
      </Text>
    );
  }
  const summary = typeof meta.summary === 'string' ? meta.summary : '';
  const id = typeof meta.compactionId === 'string' ? meta.compactionId : '';
  if (!summary || !id) return null;
  return (
    <View style={{ gap: 6, marginTop: 4 }}>
      <View style={{ flexDirection: 'row', gap: 8, flexWrap: 'wrap' }}>
        <Btn title={open ? 'Esconder resumo' : 'Ver resumo'} kind="ghost" onPress={() => setOpen((v) => !v)} />
        {meta.status === 'active' ? (
          <Btn
            title={action.busy ? 'Desfazendo…' : 'Desfazer'}
            kind="ghost"
            disabled={action.busy}
            onPress={() => void action.run('undoCompaction', { conversationId, compactionId: id }, '')}
          />
        ) : null}
      </View>
      {meta.status === 'superseded' ? (
        <Text style={{ color: t.textFaint, fontSize: 12 }}>Substituído por uma compactação mais nova.</Text>
      ) : null}
      {action.error ? <Text style={{ color: t.danger }}>{action.error}</Text> : null}
      {open ? (
        <Text style={{ color: t.text, fontSize: 13, lineHeight: 19 }} selectable>
          {summary}
        </Text>
      ) : null}
    </View>
  );
}

/** Copy, read aloud (this phone's voice) and share an answer. */
/** Copy, read aloud and share an answer. "Ouvir" uses the computer's
 * natural voice when it is installed; otherwise this phone's voice. */
export function AnswerActions({
  text,
  conversationId,
  messageId,
}: {
  text: string;
  conversationId: string;
  messageId: string;
}) {
  const t = useTheme();
  const call = useRemote((s) => s.call);
  const load = useRemote((s) => s.loadAsset);
  const [voiceAsset, setVoiceAsset] = useState<string | null>(null);
  const audio = useRemote((s) => (voiceAsset ? s.assets[voiceAsset] : undefined));
  const [state, setState] = useState<'idle' | 'making' | 'phone'>('idle');
  const [problem, setProblem] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  useEffect(() => () => void Speech.stop(), []);

  const phoneVoice = async () => {
    const voices = await Speech.getAvailableVoicesAsync().catch(() => []);
    if (Platform.OS === 'android' && voices.length === 0) {
      setProblem('Sem voz neste celular. Instale a voz natural do BURO em Ajustes → Áudio.');
      setState('idle');
      return;
    }
    setState('phone');
    Speech.speak(text.replace(/[*#`_>]/g, ''), {
      language: 'pt-BR',
      onDone: () => setState('idle'),
      onStopped: () => setState('idle'),
      onError: () => {
        setState('idle');
        setProblem('A voz do celular falhou. Instale a voz natural do BURO em Ajustes → Áudio.');
      },
    });
  };

  const speak = async () => {
    setProblem(null);
    if (state === 'phone') {
      void Speech.stop();
      setState('idle');
      return;
    }
    setState('making');
    try {
      const id = await call<string>('speakMessage', { conversationId, messageId });
      setVoiceAsset(id);
      load(id, 'audio', 'voz.wav');
      setState('idle');
    } catch {
      // No natural voice on the computer (or no permission): this phone's voice.
      await phoneVoice();
    }
  };

  return (
    <View style={{ marginTop: 6, gap: 6 }}>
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
        <Pressable accessibilityRole="button" onPress={() => void speak()} disabled={state === 'making'}>
          <Text style={[styles.action, { color: t.textFaint }]}>
            {state === 'making' ? 'Gerando a voz…' : state === 'phone' ? 'Parar' : 'Ouvir'}
          </Text>
        </Pressable>
        <Pressable accessibilityRole="button" onPress={() => void Share.share({ message: text })}>
          <Text style={[styles.action, { color: t.textFaint }]}>Compartilhar</Text>
        </Pressable>
      </View>
      {audio?.status === 'ready' && audio.uri ? <AudioPlayer uri={audio.uri} autoplay /> : null}
      {audio?.status === 'loading' ? (
        <Text style={{ color: t.textFaint, fontSize: 12 }}>Trazendo a voz do computador…</Text>
      ) : null}
      {problem ? <Text style={{ color: t.danger, fontSize: 12 }}>{problem}</Text> : null}
    </View>
  );
}

/** Model, tokens and time, like "Mostrar detalhes" on the computer. */
export function Details({ details }: { details: unknown }) {
  const t = useTheme();
  const e = details as Partial<Execution> | undefined;
  if (!e || typeof e !== 'object') return null;
  const tokPerSec =
    e.completionTokens && e.latencyMs && e.latencyMs > (e.firstTokenMs ?? 0)
      ? e.completionTokens / ((e.latencyMs - (e.firstTokenMs ?? 0)) / 1000)
      : null;
  // What the engine ran with ("Ligado: flash attention…"), when recorded.
  const plan = (e as { plan?: unknown }).plan;
  const engine =
    plan && typeof plan === 'object' && typeof (plan as { engine?: unknown }).engine === 'string'
      ? `motor: ${(plan as { engine: string }).engine}`
      : null;
  const parts = [
    e.model,
    e.runtime,
    engine,
    e.locality === 'CLOUD' ? '☁ nuvem' : 'local',
    e.locality === 'CLOUD'
      ? e.costUsd != null
        ? `≈ US$ ${e.costUsd.toLocaleString('pt-BR', { minimumFractionDigits: 2, maximumFractionDigits: e.costUsd < 0.01 ? 4 : 2 })}`
        : 'plano do provedor'
      : null,
    e.promptTokens != null ? `${e.promptTokens}→${e.completionTokens ?? '?'} tokens` : null,
    tokPerSec ? `${tokPerSec.toFixed(1)} tok/s` : null,
    e.error ? `erro: ${e.error}` : null,
    e.firstTokenMs != null ? `1º token ${(e.firstTokenMs / 1000).toFixed(1)} s` : null,
    e.latencyMs != null
      ? `total ${e.latencyMs < 60_000 ? `${(e.latencyMs / 1000).toFixed(1)} s` : elapsed(Math.round(e.latencyMs / 1000))}`
      : null,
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
  audio: { flexDirection: 'row', alignItems: 'center', gap: 10, padding: 10, borderRadius: 12, marginTop: 6 },
  track: { flex: 1, height: 4, borderRadius: 2, overflow: 'hidden' },
});

/** A spoken answer (natural voice, WAV made on the computer), played here. */
export function AudioAnswer({ meta, createdAt }: { meta: Meta; createdAt: string }) {
  const t = useTheme();
  const assetId = typeof meta.assetId === 'string' ? meta.assetId : null;
  const data = useRemote((s) => (assetId ? s.assets[assetId] : undefined));
  const load = useRemote((s) => s.loadAsset);
  // Plays by itself only when it just arrived, not when reopening history.
  const fresh = meta.autoplay === true && Date.now() - new Date(createdAt).getTime() < 120_000;
  useEffect(() => {
    if (assetId && !data) load(assetId, 'audio', 'voz.wav');
  }, [assetId, data, load]);
  if (meta.type !== 'audio' || !assetId) return null;
  if (data?.status === 'ready' && data.uri) return <AudioPlayer uri={data.uri} autoplay={fresh} />;
  return (
    <Text style={{ color: data?.status === 'error' ? t.danger : t.textSoft, marginTop: 6 }}>
      {data?.status === 'error' ? 'Não foi possível trazer o áudio.' : 'Trazendo o áudio do computador…'}
    </Text>
  );
}

function AudioPlayer({ uri, autoplay }: { uri: string; autoplay: boolean }) {
  const t = useTheme();
  const player = useAudioPlayer(uri);
  const status = useAudioPlayerStatus(player);
  useEffect(() => {
    if (autoplay) player.play();
    // Only once, when the answer arrives.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const toggle = () => {
    if (status.playing) {
      player.pause();
      return;
    }
    if (status.didJustFinish || (status.duration > 0 && status.currentTime >= status.duration - 0.1)) {
      void player.seekTo(0);
    }
    player.play();
  };
  const secs = (n: number) => `${Math.floor(n / 60)}:${String(Math.floor(n % 60)).padStart(2, '0')}`;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={status.playing ? 'Pausar áudio' : 'Tocar áudio'}
      onPress={toggle}
      style={[styles.audio, { backgroundColor: t.accentSoft }]}
    >
      <Text style={{ color: t.text, fontSize: 18 }}>{status.playing ? '❚❚' : '▶'}</Text>
      <View style={[styles.track, { backgroundColor: t.bgSunken }]}>
        <View
          style={{
            height: 4,
            borderRadius: 2,
            backgroundColor: t.accent,
            width: `${status.duration ? Math.min(100, (100 * status.currentTime) / status.duration) : 0}%`,
          }}
        />
      </View>
      <Text style={{ color: t.textSoft, fontSize: 12 }}>
        {secs(status.currentTime)} / {secs(status.duration || 0)}
      </Text>
    </Pressable>
  );
}

/** "Quer que eu mude agora?": applies the computer's suggested settings
 * change; widening ones (internet, permissions) ask for biometrics. */
export function AppActionCard({ meta }: { meta: Meta }) {
  const t = useTheme();
  const action = useAction();
  const [done, setDone] = useState(false);
  if (meta.type !== 'appAction' || typeof meta.patch !== 'object' || meta.patch === null) return null;
  const apply = async () => {
    const ok = await action.run(
      'updateSettings',
      meta.patch as Record<string, unknown>,
      'Confirme para mudar esta configuração no computador',
    );
    if (ok !== null) setDone(true);
  };
  return (
    <View style={{ gap: 6, marginTop: 6 }}>
      {done ? (
        <Text style={{ color: t.ok }}>Feito: {String(meta.label ?? 'configuração alterada')}.</Text>
      ) : (
        <Btn title={String(meta.label ?? 'Mudar agora')} disabled={action.busy} onPress={() => void apply()} />
      )}
      {action.error ? <Text style={{ color: t.danger }}>{action.error}</Text> : null}
    </View>
  );
}
