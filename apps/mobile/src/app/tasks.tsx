import { useEffect, useState } from 'react';
import { ScrollView, StyleSheet, Text, TextInput, View } from 'react-native';
import type { TaskView } from '@buro/shared-types';
import { useTheme } from '../lib/theme';
import { Btn, Label, Row, Section, Status, Toggle, useAction, useCallData } from '../components/ui';

export default function Tasks() {
  const t = useTheme();
  const list = useCallData<TaskView[]>('listTasks');
  const action = useAction();
  const [text, setText] = useState('');
  // Runs, next time and failures change on the computer: keep them fresh.
  const { reload } = list;
  useEffect(() => {
    const id = setInterval(() => void reload(), 15_000);
    return () => clearInterval(id);
  }, [reload]);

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
          <View style={{ flexDirection: 'row', flexWrap: 'wrap', gap: 6 }}>
            {EXAMPLES.map((e) => (
              <Btn key={e} title={e} kind="ghost" onPress={() => setText(e)} />
            ))}
          </View>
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
                <Label title={`${task.kind === 'reminder' ? '⏰' : '▶'} ${task.title}`} detail={detail(task)} />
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

const EXAMPLES = ['me lembre em 10 minutos de…', 'todo dia às 8h resuma as notícias', 'dias úteis às 18h…'];

const when = (iso: string) => new Date(iso).toLocaleString('pt-BR', { dateStyle: 'short', timeStyle: 'short' });

/** "todo dia às 08:00 · próxima: … · rodou 3× · última falhou". */
function detail(task: TaskView): string {
  const parts = [task.when];
  const endedEarly = task.lastStatus === 'interrompida' || task.lastStatus === 'cancelada';
  const once =
    typeof task.schedule === 'object' &&
    task.schedule !== null &&
    'kind' in task.schedule &&
    task.schedule.kind === 'once';
  if (!task.enabled && !once) parts.push('pausada');
  else if (!task.enabled && !endedEarly) parts.push(task.lastRun ? 'concluída' : 'pausada');
  else if (task.folderMissing) parts.push('não encontro a pasta agora');
  else if (!task.watching && task.nextRun) parts.push(`próxima: ${when(task.nextRun)}`);
  if (task.runCount) parts.push(`rodou ${task.runCount}×`);
  if (task.lastStatus === 'executando') parts.push('rodando agora');
  else if (task.lastStatus === 'na fila') parts.push('na fila');
  else if (task.lastStatus === 'interrompida') parts.push('interrompida: o BURO fechou antes de terminar');
  else if (task.lastStatus === 'cancelada') parts.push('a última foi cancelada');
  else if (task.lastStatus === 'erro' && task.lastRun) parts.push(`a última falhou (${when(task.lastRun)})`);
  else if (task.lastRun) parts.push(`última: ${when(task.lastRun)}`);
  return parts.join(' · ');
}

const styles = StyleSheet.create({
  body: { padding: 16, paddingBottom: 48 },
  input: { borderWidth: 1, borderRadius: 10, padding: 10, fontSize: 15 },
});
