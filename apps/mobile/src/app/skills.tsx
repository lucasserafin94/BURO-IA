import { ScrollView, StyleSheet, Text } from 'react-native';
import type { SkillView } from '@buro/shared-types';
import { useTheme } from '../lib/theme';
import { Label, Row, Section, Status, Toggle, useAction, useCallData } from '../components/ui';

export default function Skills() {
  const t = useTheme();
  const list = useCallData<SkillView[]>('listSkills');
  const action = useAction();

  const toggle = async (id: string, enabled: boolean) => {
    const r = await action.run<SkillView[]>('setSkillEnabled', { id, enabled }, '');
    if (r) list.setData(r);
  };

  return (
    <ScrollView contentContainerStyle={styles.body}>
      <Text style={{ color: t.textSoft, marginBottom: 14 }}>
        Habilidades prontas que o BURO usa quando o pedido combina (resumir vídeo do YouTube, revisar texto…). Criar
        skills novas é feito no computador.
      </Text>
      <Status loading={!list.data && !list.error} error={list.error ?? action.error} />
      {list.data ? (
        <Section title="Skills">
          {list.data.map((s, i) => (
            <Row key={s.id} last={i === list.data!.length - 1}>
              <Label
                title={s.name}
                detail={s.missing.length ? `${s.description} · Falta: ${s.missing.join(', ')}` : s.description}
              />
              <Toggle label={`Ativar ${s.name}`} value={s.enabled} onChange={(v) => void toggle(s.id, v)} />
            </Row>
          ))}
        </Section>
      ) : null}
    </ScrollView>
  );
}

const styles = StyleSheet.create({ body: { padding: 16, paddingBottom: 48 } });
