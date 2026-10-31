import { useState } from 'react';
import { ScrollView, StyleSheet, Text, TextInput, View } from 'react-native';
import type { TaskView } from '@buro/shared-types';
import { useTheme } from '../lib/theme';
import { Btn, Label, Row, Section, Status, Toggle, useAction, useCallData } from '../components/ui';

export default function Tasks() {
  const t = useTheme();
  const list = useCallData<TaskView[]>('listTasks');
  const action = useAction();
  const [text, setText] = useState('');

  const create = async () => {
    if (!text.trim()) return;
    if (await action.run('createTask', { text: text.trim() }, '')) {
      setText('');
      void list.reload();
    }
  };
  const apply = async (method: 'setTaskEnabled' | 'deleteTask', args: Record<string, unknown>) => {
    const r = await action.run<TaskView[]>(method, args, '');
    if (r) list.setData(r);
  };

  return (
    <ScrollView contentContainerStyle={styles.body}>
      <Section title="Nova tarefa ou lembrete">
        <View style={{ padding: 12, gap: 10 }}>
          <TextInput
            value={text}
            onChangeText={setText}
            placeholder="me lembre amanhã às 9h de ligar para o banco"
            placeholderTextColor={t.textFaint}
            style={[styles.input, { color: t.text, borderColor: t.border }]}
            accessibilityLabel="Nova tarefa"
          />
          <Text style={{ color: t.textFaint, fontSize: 12 }}>
            Também vale: "todo dia às 8h resuma as notícias", "a cada 2 horas…", "dias úteis às 18h…". As tarefas rodam
            no computador, que precisa estar ligado com o BURO aberto.
          </Text>
          <Btn title="Criar" onPress={() => void create()} disabled={!text.trim() || action.busy} />
        </View>
      </Section>
      <Status loading={!list.data && !list.error} error={list.error ?? action.error} />
      {list.data ? (
        <Section title="Agendadas">
          {list.data.length === 0 ? (
            <Row last>
              <Label title="Nenhuma tarefa ainda." />
            </Row>
          ) : (
            list.data.map((task, i) => (
              <Row key={task.id} last={i === list.data!.length - 1}>
                <Label
                  title={`${task.kind === 'reminder' ? '⏰' : '▶'} ${task.title}`}
                  detail={`${task.when}${task.nextRun ? ` · próxima: ${new Date(task.nextRun).toLocaleString('pt-BR', { dateStyle: 'short', timeStyle: 'short' })}` : ''}`}
                />
                <Toggle
                  label={`Ativar ${task.title}`}
                  value={task.enabled}
                  onChange={(v) => void apply('setTaskEnabled', { id: task.id, enabled: v })}
                />
                <Btn title="▶" kind="ghost" onPress={() => void action.run('runTaskNow', { id: task.id }, '')} />
                <Btn title="✕" kind="ghost" onPress={() => void apply('deleteTask', { id: task.id })} />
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
