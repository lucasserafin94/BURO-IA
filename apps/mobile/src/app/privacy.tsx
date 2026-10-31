// "Privacidade": internet access, the user's own SearXNG and where BURO
// keeps its data on the computer.
import { useEffect, useState } from 'react';
import { ScrollView, StyleSheet, Text, TextInput, View } from 'react-native';
import type { AppInfo, AppSettings, InternetAccess } from '@buro/shared-types';
import { useTheme } from '../lib/theme';
import { Btn, Label, Row, Section, Segmented, Status, useAction, useCallData } from '../components/ui';

export default function Privacy() {
  const t = useTheme();
  const settings = useCallData<AppSettings>('getSettings');
  const info = useCallData<AppInfo>('getAppInfo');
  const action = useAction();
  const s = settings.data;
  const [searx, setSearx] = useState('');
  useEffect(() => setSearx(s?.searxngUrl ?? ''), [s?.searxngUrl]);

  const update = async (patch: Partial<AppSettings>) => {
    const r = await action.run<AppSettings>(
      'updateSettings',
      patch as Record<string, unknown>,
      'Confirme para ligar a internet do BURO',
    );
    if (r) settings.setData(r);
  };

  return (
    <ScrollView contentContainerStyle={styles.body}>
      <Status loading={!s && !settings.error} error={settings.error ?? action.error} />
      {s ? (
        <>
          <Section title="Internet do BURO">
            <Row last>
              <Label
                title={
                  s.internet === 'off'
                    ? 'Desligada: nada sai do computador.'
                    : s.internet === 'limited'
                      ? 'Limitada: pesquisa e lê páginas quando precisa.'
                      : 'Total: também usa o navegador e sites.'
                }
                detail="Ligar pede biometria no celular."
              />
            </Row>
            <Row last>
              <Segmented<InternetAccess>
                value={s.internet}
                onChange={(v) => void update({ internet: v })}
                options={[
                  { value: 'off', label: 'Desligada' },
                  { value: 'limited', label: 'Limitada' },
                  { value: 'full', label: 'Total' },
                ]}
              />
            </Row>
          </Section>
          <Section title="Pesquisa própria (SearXNG)">
            <View style={{ padding: 12, gap: 8 }}>
              <TextInput
                value={searx}
                onChangeText={setSearx}
                autoCapitalize="none"
                autoCorrect={false}
                placeholder="http://localhost:8888"
                placeholderTextColor={t.textFaint}
                style={[styles.input, { color: t.text, borderColor: t.border }]}
                accessibilityLabel="Endereço do SearXNG"
              />
              <Btn title="Salvar" onPress={() => void update({ searxngUrl: searx.trim() || null })} />
            </View>
          </Section>
        </>
      ) : null}
      {info.data ? (
        <Section title="Dados no computador">
          <Row>
            <Label title="Pasta de dados" detail={info.data.dataDir} />
          </Row>
          <Row>
            <Label title="Modelos" detail={info.data.modelsDir} />
          </Row>
          <Row last>
            <Label title="Registros" detail={info.data.logDir} />
          </Row>
        </Section>
      ) : null}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  body: { padding: 16, paddingBottom: 48 },
  input: { borderWidth: 1, borderRadius: 10, padding: 10, fontSize: 15 },
});
