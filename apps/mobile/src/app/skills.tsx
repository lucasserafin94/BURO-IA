import { useState } from 'react';
import { ScrollView, StyleSheet, Text, TextInput, View } from 'react-native';
import type { SkillView } from '@buro/shared-types';
import { useTheme } from '../lib/theme';
import { Btn, Label, Row, Section, Status, Toggle, useAction, useCallData } from '../components/ui';

const EMPTY = { name: '', description: '', instructions: '', triggers: '' };

export default function Skills() {
  const t = useTheme();
  const list = useCallData<SkillView[]>('listSkills');
  const action = useAction();
  const [draft, setDraft] = useState<typeof EMPTY | null>(null);
  const [editing, setEditing] = useState<string | null>(null);

  const toggle = async (id: string, enabled: boolean) => {
    const r = await action.run<SkillView[]>('setSkillEnabled', { id, enabled }, '');
    if (r) list.setData(r);
  };
  const save = async () => {
    if (!draft) return;
    const skill = {
      id: editing ?? '',
      name: draft.name.trim(),
      description: draft.description.trim(),
      category: 'Minhas',
      instructions: draft.instructions.trim(),
      triggers: draft.triggers
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean),
      official: false,
    };
    const r = await action.run<SkillView[]>('saveCustomSkill', { skill }, '');
    if (r) {
      list.setData(r);
      setDraft(null);
      setEditing(null);
    }
  };
  const remove = async (id: string) => {
    const r = await action.run<SkillView[]>('deleteCustomSkill', { id }, '');
    if (r) list.setData(r);
  };

  const field = (key: keyof typeof EMPTY, placeholder: string, multiline = false) => (
    <TextInput
      value={draft?.[key] ?? ''}
      onChangeText={(v) => setDraft((d) => ({ ...(d ?? EMPTY), [key]: v }))}
      placeholder={placeholder}
      placeholderTextColor={t.textFaint}
      multiline={multiline}
      style={[styles.input, { color: t.text, borderColor: t.border }, multiline && { minHeight: 90 }]}
      accessibilityLabel={placeholder}
    />
  );

  return (
    <ScrollView contentContainerStyle={styles.body}>
      <Text style={{ color: t.textSoft, marginBottom: 14 }}>
        Habilidades que o BURO usa quando o pedido combina (resumir vídeo do YouTube, revisar texto…). Você também pode
        criar as suas.
      </Text>
      {draft ? (
        <Section title={editing ? 'Editar skill' : 'Nova skill'}>
          <View style={{ padding: 12, gap: 8 }}>
            {field('name', 'Nome (ex.: Revisor jurídico)')}
            {field('description', 'O que ela faz')}
            {field('triggers', 'Frases que ativam, separadas por vírgula')}
            {field('instructions', 'Instruções para o modelo', true)}
            <View style={{ flexDirection: 'row', gap: 8 }}>
              <Btn title="Salvar" onPress={() => void save()} disabled={!draft.name.trim() || action.busy} />
              <Btn
                title="Cancelar"
                kind="ghost"
                onPress={() => {
                  setDraft(null);
                  setEditing(null);
                }}
              />
            </View>
          </View>
        </Section>
      ) : (
        <View style={{ marginBottom: 14 }}>
          <Btn title="＋ Criar skill" onPress={() => setDraft(EMPTY)} />
        </View>
      )}
      <Status loading={!list.data && !list.error} error={list.error ?? action.error} />
      {list.data ? (
        <Section title="Skills">
          {list.data.map((s, i) => (
            <Row key={s.id} last={i === list.data!.length - 1}>
              <Label
                title={s.official ? s.name : `${s.name} · sua`}
                detail={s.missing.length ? `${s.description} · Falta: ${s.missing.join(', ')}` : s.description}
              />
              {!s.official ? (
                <>
                  <Btn
                    title="✎"
                    kind="ghost"
                    onPress={() => {
                      setEditing(s.id);
                      setDraft({
                        name: s.name,
                        description: s.description,
                        instructions: s.instructions,
                        triggers: s.triggers.join(', '),
                      });
                    }}
                  />
                  <Btn title="✕" kind="ghost" onPress={() => void remove(s.id)} />
                </>
              ) : null}
              <Toggle label={`Ativar ${s.name}`} value={s.enabled} onChange={(v) => void toggle(s.id, v)} />
            </Row>
          ))}
        </Section>
      ) : null}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  body: { padding: 16, paddingBottom: 48 },
  input: { borderWidth: 1, borderRadius: 10, padding: 10, fontSize: 15 },
});
