import { useState } from 'react';
import { ScrollView, StyleSheet, Text, TextInput, View } from 'react-native';
import type { Memory } from '@buro/shared-types';
import { useTheme } from '../lib/theme';
import { Btn, Label, Row, Section, Status, useAction, useCallData } from '../components/ui';

export default function MemoryScreen() {
  const t = useTheme();
  const list = useCallData<Memory[]>('listMemories');
  const action = useAction();
  const [text, setText] = useState('');

  const add = async () => {
    if (!text.trim()) return;
    if (await action.run('addMemory', { content: text.trim() }, '')) {
      setText('');
      void list.reload();
    }
  };
  const remove = async (id: string) => {
    if (await action.run('deleteMemory', { id }, '')) void list.reload();
  };

  return (
    <ScrollView contentContainerStyle={styles.body}>
      <Text style={{ color: t.textSoft, marginBottom: 14 }}>
        O que o BURO lembra em todas as conversas. Também dá para pedir no chat: "lembre que…" ou "esqueça que…".
      </Text>
      <Section title="Adicionar">
        <View style={{ padding: 12, gap: 10 }}>
          <TextInput
            value={text}
            onChangeText={setText}
            placeholder="Meu nome é Lucas e prefiro respostas curtas"
            placeholderTextColor={t.textFaint}
            style={[styles.input, { color: t.text, borderColor: t.border }]}
            accessibilityLabel="Nova memória"
            maxLength={500}
          />
          <Btn title="Guardar" onPress={() => void add()} disabled={!text.trim() || action.busy} />
        </View>
      </Section>
      <Status loading={!list.data && !list.error} error={list.error ?? action.error} />
      {list.data ? (
        <Section title="Memória">
          {list.data.length === 0 ? (
            <Row last>
              <Label title="Nada guardado ainda." />
            </Row>
          ) : (
            list.data.map((m, i) => (
              <Row key={m.id} last={i === list.data!.length - 1}>
                <Label title={m.content} detail={new Date(m.createdAt).toLocaleDateString('pt-BR')} />
                <Btn title="✕" kind="ghost" onPress={() => void remove(m.id)} />
              </Row>
            ))
          )}
        </Section>
      ) : null}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  body: { padding: 16, paddingBottom: 48 },
  input: { borderWidth: 1, borderRadius: 10, padding: 10, fontSize: 15 },
});
