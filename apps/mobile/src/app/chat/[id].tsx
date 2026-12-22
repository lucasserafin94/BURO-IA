import { useEffect, useMemo, useRef, useState } from 'react';
import {
  Alert,
  FlatList,
  KeyboardAvoidingView,
  Platform,
  Pressable,
  Share,
  StyleSheet,
  Text,
  TextInput,
  View,
} from 'react-native';
import { Stack, router, useLocalSearchParams } from 'expo-router';
import { toBase64, type AttachmentRef, type ChatMessage } from '@buro/protocol';
import { emptyConversation, thinkingText, visibleText, type Approval, type ToolStep } from '../../lib/chat';
import { useRemote } from '../../lib/remote';
import { useTheme } from '../../lib/theme';
import { ApprovalCard } from '../../components/ApprovalCard';
import { AssetView, share } from '../../components/AssetView';
import { ConnectionBanner } from '../../components/ConnectionBanner';
import { Markdown } from '../../components/Markdown';
import { Composer } from '../../components/Composer';
import { ModelPicker } from '../../components/ModelPicker';
import { DownloadsButton } from '../../components/DownloadsButton';
import { ModelControls } from '../../components/ModelControls';
import { ErrorBanner, QuickSettings, Suggestions, Thinking, Working } from '../../components/ChatExtras';
import { InstallCard, isInstallMeta } from '../../components/InstallCard';
import type { AppSettings, CompactStart, ContextUsage } from '@buro/shared-types';
import { answerModel, contextReport, messageTime, wasCut } from '../../lib/labels';
import {
  AnswerActions,
  AppActionCard,
  EscalateCard,
  AudioAnswer,
  AnswerFiles,
  CompactionLine,
  Details,
  FixAction,
  MemorySplitCard,
  NoticeLinks,
  SavedSteps,
  Sources,
  metaOf,
} from '../../components/MessageExtras';
import { Btn, useAction, useCallData } from '../../components/ui';
import type { AssetInfo } from '../../lib/chat';

type Row =
  | { kind: 'message'; key: string; message: ChatMessage }
  | { kind: 'outgoing'; key: string; text: string }
  | { kind: 'steps'; key: string; steps: ToolStep[] }
  | { kind: 'approval'; key: string; approval: Approval };

export default function Chat() {
  const t = useTheme();
  const { id = 'new', rename } = useLocalSearchParams<{ id?: string; rename?: string }>();
  const isNew = id === 'new';
  const conv = useRemote((s) => (isNew ? undefined : s.chats[id])) ?? emptyConversation();
  const title = useRemote((s) => s.conversations.find((c) => c.id === id)?.title);
  const { connection, host, openConversation, sendText, answerApproval, cancel, notice, clearError } = useRemote();
  const lastAccepted = useRemote((s) => s.lastAccepted);
  const [pendingTurn, setPendingTurn] = useState<string | null>(null);
  const list = useRef<FlatList<Row>>(null);
  const lastTurnText = useRef('');
  const settings = useCallData<AppSettings>('getSettings');
  const action = useAction();
  const call = useRemote((s) => s.call);
  const refresh = useRemote((s) => s.refreshConversations);
  const [renaming, setRenaming] = useState<string | null>(rename ? '' : null);
  useEffect(() => {
    if (rename && title) setRenaming((r) => (r === '' ? title : r));
  }, [rename, title]);

  const showContext = async () => {
    try {
      const u = await call<ContextUsage>('getContextUsage', { conversationId: id });
      if (Platform.OS === 'web') {
        globalThis.alert?.(contextReport(u));
        if (u.canCompact && globalThis.confirm?.('Compactar agora?')) void compactNow();
        return;
      }
      Alert.alert('Uso do contexto', contextReport(u), [
        ...(u.canCompact ? [{ text: 'Compactar agora', onPress: () => void compactNow() }] : []),
        { text: 'Fechar', style: 'cancel' as const },
      ]);
    } catch (e) {
      Alert.alert('Contexto', e instanceof Error ? e.message : String(e));
    }
  };
  const compactNow = async () => {
    const r = await action.run<CompactStart>('compactContext', { conversationId: id }, '');
    if (r && !r.started && r.message) Alert.alert('Compactar contexto', r.message);
  };
  const exportChat = async (format: 'markdown' | 'html' | 'json') => {
    const r = await action.run<{ title: string; text: string }>('exportConversation', { id, format }, '');
    if (!r) return;
    if (format === 'markdown' || Platform.OS === 'web') {
      await Share.share({ title: r.title, message: r.text });
      return;
    }
    // HTML and JSON go as a file (opens in the browser or other apps).
    const mime = format === 'html' ? 'text/html' : 'application/json';
    const name = `${(r.title || 'conversa').slice(0, 60)}.${format}`;
    await share(`data:${mime};base64,${toBase64(new TextEncoder().encode(r.text))}`, name);
  };
  const exportMenu = () =>
    Alert.alert('Exportar conversa', 'Escolha o formato.', [
      { text: 'Texto (Markdown)', onPress: () => void exportChat('markdown') },
      { text: 'Página (HTML)', onPress: () => void exportChat('html') },
      { text: 'Dados (JSON)', onPress: () => void exportChat('json') },
    ]);
  const remove = async () => {
    const ok = await action.run('deleteConversation', { id }, 'Confirme para apagar a conversa no computador');
    if (ok !== null) {
      refresh();
      router.back();
    }
  };
  const menu = () => {
    const items = [
      { text: 'Renomear', onPress: () => setRenaming(title ?? '') },
      {
        text: 'Exportar e compartilhar',
        onPress: () => (Platform.OS === 'web' ? void exportChat('markdown') : exportMenu()),
      },
      { text: 'Uso do contexto', onPress: () => void showContext() },
      {
        text: 'Arquivos desta conversa',
        onPress: () => router.push({ pathname: '/outputs', params: { conversationId: id } }),
      },
      { text: 'Apagar conversa', style: 'destructive' as const, onPress: () => void remove() },
    ];
    if (Platform.OS === 'web') {
      const pick = globalThis.prompt?.(items.map((it, i) => `${i + 1}. ${it.text}`).join('\n'));
      items[Number(pick) - 1]?.onPress();
      return;
    }
    Alert.alert(title ?? 'Conversa', undefined, [
      ...items,
      { text: 'Cancelar', style: 'cancel' as const, onPress: () => {} },
    ]);
  };
  const saveTitle = async () => {
    if (renaming === null) return;
    const ok = await action.run('renameConversation', { id, title: renaming.trim() }, '');
    if (ok !== null) {
      setRenaming(null);
      refresh();
    }
  };

  useEffect(() => {
    if (!isNew && connection.kind === 'connected') openConversation(id);
  }, [id, isNew, connection.kind, openConversation]);

  // A new chat becomes a real conversation once the computer accepts it.
  useEffect(() => {
    if (isNew && pendingTurn && lastAccepted?.clientTurnId === pendingTurn) {
      router.replace({ pathname: '/chat/[id]', params: { id: lastAccepted.conversationId } });
    }
  }, [isNew, pendingTurn, lastAccepted]);

  const rows = useMemo<Row[]>(() => {
    const out: Row[] = conv.messages
      .filter(
        (m) =>
          m.role !== 'assistant' ||
          visibleText(m.content) ||
          m.status !== 'complete' ||
          conv.assets[m.id] ||
          // Image/video answers, also when they failed: never hidden.
          ['image', 'video'].includes(String((m.meta as { type?: string } | undefined)?.type)),
      )
      .map((m) => ({ kind: 'message', key: m.id, message: m }));
    // Agent steps and approval cards sit between the request and the answer.
    const turn: Row[] = [];
    if (conv.steps.length) turn.push({ kind: 'steps', key: 'steps', steps: conv.steps.slice(-6) });
    for (const a of conv.approvals) turn.push({ kind: 'approval', key: `ap-${a.approvalId}`, approval: a });
    const lastUser = out.map((r) => r.kind === 'message' && r.message.role === 'user').lastIndexOf(true);
    out.splice(lastUser + 1, 0, ...turn);
    for (const o of conv.outgoing) out.push({ kind: 'outgoing', key: `out-${o.clientTurnId}`, text: o.text });
    if (isNew && pendingTurn) out.push({ kind: 'outgoing', key: 'new', text: lastTurnText.current });
    return out;
  }, [conv, isNew, pendingTurn]);

  const send = (body: string, attachments: AttachmentRef[]): boolean => {
    const turn = sendText(isNew ? null : id, body, attachments);
    if (!turn) return false;
    lastTurnText.current = body || attachments.map((a) => a.name).join(', ');
    if (isNew) setPendingTurn(turn);
    return true;
  };

  const renderRow = ({ item }: { item: Row }) => {
    switch (item.kind) {
      case 'message': {
        const m = item.message;
        const mine = m.role === 'user';
        const body = mine ? m.content : visibleText(m.content);
        const meta = metaOf(m.meta);
        // History (no live AssetCreated): the message's own meta names the file.
        const asset: AssetInfo | undefined =
          conv.assets[m.id] ??
          (meta && (meta.type === 'image' || meta.type === 'video') && typeof meta.assetId === 'string'
            ? {
                assetId: meta.assetId,
                kind: meta.type,
                name: meta.type === 'image' ? 'imagem.png' : 'video.webm',
                size: 0,
              }
            : undefined);
        const attached = mine && meta?.type === 'attachments' ? ((meta.items as { name: string }[]) ?? []) : [];
        const progress = conv.progress[m.id];
        const latency =
          m.role === 'assistant' && m.details && typeof m.details === 'object'
            ? (m.details as { latencyMs?: number | null }).latencyMs
            : null;
        const time = messageTime(m.createdAt, latency);
        const answeredBy = m.role === 'assistant' ? answerModel(m.details) : null;
        return (
          <View
            style={[
              styles.bubble,
              mine
                ? { alignSelf: 'flex-end', backgroundColor: t.accentSoft }
                : {
                    alignSelf: 'stretch',
                    backgroundColor: m.role === 'notice' ? t.bgSunken : t.bgElev,
                    borderColor: t.border,
                    borderWidth: StyleSheet.hairlineWidth,
                  },
            ]}
          >
            {answeredBy ? <Text style={{ color: t.textFaint, fontSize: 11 }}>{answeredBy}</Text> : null}
            {meta && !mine ? <SavedSteps meta={meta} /> : null}
            {attached.length ? (
              <Text style={{ color: t.textSoft, fontSize: 12 }}>📎 {attached.map((a) => a.name).join(', ')}</Text>
            ) : null}
            {m.role === 'assistant' ? (
              <Thinking text={thinkingText(m.content)} live={m.status === 'streaming' && !body} />
            ) : null}
            {body && !mine ? (
              <Markdown text={body} />
            ) : body ? (
              <Text style={{ color: t.text, fontSize: 15, lineHeight: 21 }} selectable>
                {body}
              </Text>
            ) : null}
            {m.status === 'streaming' && (!body || progress) ? (
              <Working progress={progress} since={conv.startedAt} stages={conv.stages[m.id]} />
            ) : null}
            {asset ? <AssetView asset={asset} /> : null}
            {isInstallMeta(m.meta) ? <InstallCard meta={m.meta} /> : null}
            {meta ? <MemorySplitCard meta={meta} /> : null}
            {meta ? <FixAction meta={meta} conversationId={id} /> : null}
            {meta && m.role === 'notice' ? <NoticeLinks meta={meta} /> : null}
            {meta && m.role === 'notice' ? <CompactionLine meta={meta} conversationId={id} /> : null}
            {meta ? <AppActionCard meta={meta} /> : null}
            {meta ? <EscalateCard meta={meta} conversationId={id} /> : null}
            {meta ? <AudioAnswer meta={meta} createdAt={m.createdAt} /> : null}
            {meta ? <Sources meta={meta} /> : null}
            {meta?.type === 'answer' && typeof meta.skill === 'string' ? (
              <Text style={{ color: t.textFaint, fontSize: 11 }}>⚡ Skill: {meta.skill}</Text>
            ) : null}
            {meta ? <AnswerFiles meta={meta} /> : null}
            {m.role === 'assistant' && body && m.status === 'complete' ? (
              <AnswerActions text={body} conversationId={id} messageId={m.id} />
            ) : null}
            {m.role === 'assistant' && m.status === 'complete' && wasCut(m.details) ? (
              <Text style={{ color: t.textSoft, fontSize: 12 }}>A resposta foi cortada pelo limite de tamanho.</Text>
            ) : null}
            {m.role === 'assistant' && settings.data?.showDetails ? (
              <Details details={m.details} text={m.content} usedTools={meta?.type === 'agent'} />
            ) : null}
            {m.status === 'error' || m.status === 'cancelled' ? (
              <Text style={{ color: t.danger, fontSize: 12 }}>{m.status === 'error' ? 'Falhou' : 'Interrompida'}</Text>
            ) : null}
            {m.status !== 'streaming' && time ? (
              <Text style={{ color: t.textFaint, fontSize: 11, alignSelf: mine ? 'flex-end' : 'flex-start' }}>
                {time}
              </Text>
            ) : null}
          </View>
        );
      }
      case 'outgoing':
        return (
          <View style={[styles.bubble, { alignSelf: 'flex-end', backgroundColor: t.accentSoft, opacity: 0.7 }]}>
            <Text style={{ color: t.text, fontSize: 15 }}>{item.text}</Text>
            <Text style={{ color: t.textFaint, fontSize: 11 }}>enviando ao computador…</Text>
          </View>
        );
      case 'steps':
        return (
          <View style={[styles.steps, { borderColor: t.border }]}>
            {item.steps.map((s) => (
              <Text key={s.stepId} style={{ color: s.ok === false ? t.danger : t.textSoft, fontSize: 13 }}>
                {s.ok === undefined ? '…' : s.ok ? '✓' : '✗'} {s.summary}
              </Text>
            ))}
          </View>
        );
      case 'approval':
        return (
          <ApprovalCard
            approval={item.approval}
            onAnswer={(answer, verified) => answerApproval(id, item.approval.approvalId, answer, verified)}
          />
        );
    }
  };

  const connected = connection.kind === 'connected';
  return (
    <KeyboardAvoidingView
      style={{ flex: 1 }}
      // Android draws edge to edge (the window no longer shrinks for the
      // keyboard), so the composer must be lifted on both platforms.
      behavior="padding"
      keyboardVerticalOffset={90}
    >
      <Stack.Screen
        options={{
          title: isNew ? 'Nova conversa' : (title ?? 'Conversa'),
          headerRight: isNew
            ? () => <DownloadsButton />
            : () => (
                <View style={{ flexDirection: 'row', alignItems: 'center', gap: 6 }}>
                  <DownloadsButton />
                  <Pressable
                    accessibilityRole="button"
                    accessibilityLabel="Opções da conversa"
                    onPress={menu}
                    hitSlop={12}
                  >
                    <Text style={{ color: t.text, fontSize: 22, paddingHorizontal: 6 }}>⋯</Text>
                  </Pressable>
                </View>
              ),
        }}
      />
      {renaming !== null ? (
        <View style={[styles.rename, { backgroundColor: t.bgElev, borderColor: t.border }]}>
          <TextInput
            value={renaming}
            onChangeText={setRenaming}
            autoFocus
            style={{ flex: 1, color: t.text, fontSize: 15 }}
            accessibilityLabel="Novo título"
            onSubmitEditing={() => void saveTitle()}
          />
          <Btn title="Salvar" onPress={() => void saveTitle()} disabled={!renaming.trim()} />
          <Btn title="✕" kind="ghost" onPress={() => setRenaming(null)} />
        </View>
      ) : null}
      {action.error ? <Text style={[styles.err, { color: t.danger }]}>{action.error}</Text> : null}
      <ConnectionBanner state={connection} hostName={host?.hostName} />
      <FlatList
        ref={list}
        data={rows}
        keyExtractor={(r) => r.key}
        renderItem={renderRow}
        contentContainerStyle={{ padding: 12, gap: 8 }}
        onContentSizeChange={() => list.current?.scrollToEnd({ animated: false })}
        ListEmptyComponent={
          <View style={{ marginTop: 32, paddingHorizontal: 12 }}>
            <Text style={{ color: t.textFaint, textAlign: 'center' }}>
              Peça qualquer coisa: o {host?.hostName ?? 'computador'} responde com o modelo local dele e pode trabalhar
              em arquivos, terminal e navegador, sempre pedindo sua autorização. Toque em 📎 para enviar fotos e
              arquivos, e em 🎤 para falar.
            </Text>
            {connected ? <Suggestions onPick={(text) => void send(text, [])} /> : null}
          </View>
        }
      />
      {conv.error && !isNew ? <ErrorBanner text={conv.error} onClose={() => clearError(id)} /> : null}
      {notice ? <Text style={[styles.err, { color: t.textSoft }]}>{notice}</Text> : null}
      <View style={styles.pickers}>
        <ModelPicker />
        {!isNew ? <ModelControls conversationId={id} /> : null}
        <QuickSettings />
      </View>
      <Composer
        connected={connected}
        busy={conv.busy && !!conv.turnId}
        onSend={send}
        onStop={() => cancel(conv.turnId ?? '')}
      />
    </KeyboardAvoidingView>
  );
}

const styles = StyleSheet.create({
  bubble: { maxWidth: '88%', padding: 12, borderRadius: 14, gap: 4 },
  steps: { borderLeftWidth: 2, paddingLeft: 10, gap: 3 },
  err: { paddingHorizontal: 12, paddingBottom: 4, fontSize: 13 },
  pickers: { flexDirection: 'row', flexWrap: 'wrap', gap: 6, paddingHorizontal: 10, paddingTop: 6 },
  rename: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    padding: 8,
    borderBottomWidth: StyleSheet.hairlineWidth,
  },
});
