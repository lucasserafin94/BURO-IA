import { useEffect, useMemo, useRef, useState } from 'react';
import { FlatList, KeyboardAvoidingView, Platform, Pressable, StyleSheet, Text, TextInput, View } from 'react-native';
import { Stack, router, useLocalSearchParams } from 'expo-router';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import type { ChatMessage } from '@buro/protocol';
import { emptyConversation, visibleText, type Approval, type ToolStep } from '../../lib/chat';
import { useRemote } from '../../lib/remote';
import { useTheme } from '../../lib/theme';
import { ApprovalCard } from '../../components/ApprovalCard';
import { AssetView } from '../../components/AssetView';
import { ConnectionBanner } from '../../components/ConnectionBanner';
import { Markdown } from '../../components/Markdown';

type Row =
  | { kind: 'message'; key: string; message: ChatMessage }
  | { kind: 'outgoing'; key: string; text: string }
  | { kind: 'steps'; key: string; steps: ToolStep[] }
  | { kind: 'approval'; key: string; approval: Approval };

export default function Chat() {
  const t = useTheme();
  const { id = 'new' } = useLocalSearchParams<{ id?: string }>();
  const isNew = id === 'new';
  const conv = useRemote((s) => (isNew ? undefined : s.chats[id])) ?? emptyConversation();
  const title = useRemote((s) => s.conversations.find((c) => c.id === id)?.title);
  const { connection, host, openConversation, sendText, answerApproval, cancel, notice } = useRemote();
  const lastAccepted = useRemote((s) => s.lastAccepted);
  const [text, setText] = useState('');
  const [pendingTurn, setPendingTurn] = useState<string | null>(null);
  const list = useRef<FlatList<Row>>(null);
  const insets = useSafeAreaInsets();
  const lastTurnText = useRef('');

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
      .filter((m) => m.role !== 'assistant' || visibleText(m.content) || m.status !== 'complete' || conv.assets[m.id])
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

  const send = () => {
    const body = text.trim();
    if (!body) return;
    const turn = sendText(isNew ? null : id, body);
    if (!turn) return;
    lastTurnText.current = body;
    if (isNew) setPendingTurn(turn);
    setText('');
  };

  const renderRow = ({ item }: { item: Row }) => {
    switch (item.kind) {
      case 'message': {
        const m = item.message;
        const mine = m.role === 'user';
        const body = mine ? m.content : visibleText(m.content);
        const asset = conv.assets[m.id];
        const progress = conv.progress[m.id];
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
            {body && !mine ? (
              <Markdown text={body} />
            ) : body ? (
              <Text style={{ color: t.text, fontSize: 15, lineHeight: 21 }} selectable>
                {body}
              </Text>
            ) : m.status === 'streaming' ? (
              <Text style={{ color: t.textFaint }}>{progress ?? 'Pensando…'}</Text>
            ) : null}
            {progress && body ? <Text style={{ color: t.textFaint, fontSize: 12 }}>{progress}</Text> : null}
            {asset ? <AssetView asset={asset} /> : null}
            {m.status === 'error' || m.status === 'cancelled' ? (
              <Text style={{ color: t.danger, fontSize: 12 }}>{m.status === 'error' ? 'Falhou' : 'Interrompida'}</Text>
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
            onAnswer={(allow, verified) => answerApproval(id, item.approval.approvalId, allow, verified)}
          />
        );
    }
  };

  const connected = connection.kind === 'connected';
  return (
    <KeyboardAvoidingView
      style={{ flex: 1 }}
      behavior={Platform.OS === 'ios' ? 'padding' : undefined}
      keyboardVerticalOffset={90}
    >
      <Stack.Screen options={{ title: isNew ? 'Nova conversa' : (title ?? 'Conversa') }} />
      <ConnectionBanner state={connection} hostName={host?.hostName} />
      <FlatList
        ref={list}
        data={rows}
        keyExtractor={(r) => r.key}
        renderItem={renderRow}
        contentContainerStyle={{ padding: 12, gap: 8 }}
        onContentSizeChange={() => list.current?.scrollToEnd({ animated: false })}
        ListEmptyComponent={
          <Text style={{ color: t.textFaint, textAlign: 'center', marginTop: 40, paddingHorizontal: 24 }}>
            Peça qualquer coisa: o {host?.hostName ?? 'computador'} responde com o modelo local dele e pode trabalhar em
            arquivos, terminal e navegador, sempre pedindo sua autorização.
          </Text>
        }
      />
      {conv.error ? <Text style={[styles.err, { color: t.danger }]}>{conv.error}</Text> : null}
      {notice ? <Text style={[styles.err, { color: t.textSoft }]}>{notice}</Text> : null}
      <View
        style={[
          styles.composer,
          { borderColor: t.border, backgroundColor: t.bgElev, paddingBottom: 8 + insets.bottom },
        ]}
      >
        <TextInput
          value={text}
          onChangeText={setText}
          placeholder={connected ? 'Mensagem para o BURO' : 'Sem conexão com o computador'}
          placeholderTextColor={t.textFaint}
          editable={connected}
          multiline
          style={[styles.input, { color: t.text }]}
          accessibilityLabel="Mensagem"
          onSubmitEditing={send}
          blurOnSubmit={false}
        />
        {conv.busy && conv.turnId ? (
          <Pressable
            accessibilityRole="button"
            onPress={() => cancel(conv.turnId ?? '')}
            style={[styles.send, { borderColor: t.border, borderWidth: 1 }]}
          >
            <Text style={{ color: t.text }}>Parar</Text>
          </Pressable>
        ) : (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Enviar"
            disabled={!connected || !text.trim()}
            onPress={send}
            style={[styles.send, { backgroundColor: connected && text.trim() ? t.accent : t.bgSunken }]}
          >
            <Text style={{ color: t.accentText, fontWeight: '600' }}>Enviar</Text>
          </Pressable>
        )}
      </View>
    </KeyboardAvoidingView>
  );
}

const styles = StyleSheet.create({
  bubble: { maxWidth: '88%', padding: 12, borderRadius: 14, gap: 4 },
  steps: { borderLeftWidth: 2, paddingLeft: 10, gap: 3 },
  composer: {
    flexDirection: 'row',
    alignItems: 'flex-end',
    padding: 8,
    gap: 8,
    borderTopWidth: StyleSheet.hairlineWidth,
  },
  input: { flex: 1, maxHeight: 140, fontSize: 15, paddingHorizontal: 8, paddingVertical: 8 },
  send: { paddingVertical: 10, paddingHorizontal: 16, borderRadius: 10 },
  err: { paddingHorizontal: 12, paddingBottom: 4, fontSize: 13 },
});
