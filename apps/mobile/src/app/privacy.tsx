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
          <SearchKey />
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

/** "Buscador da web (Brave Search)": the key goes through the encrypted
 * channel straight to the computer's credential store; never shown again. */
function SearchKey() {
  const t = useTheme();
  const status = useCallData<boolean>('searchKeyStatus');
  const action = useAction();
  const [key, setKey] = useState('');
  const save = async (k: string | null) => {
    const r = await action.run<boolean>('setSearchKey', { key: k }, 'Confirme para salvar a chave no computador');
    if (r !== null) {
      setKey('');
      status.setData(k !== null);
    }
  };
  return (
    <Section title="Buscador da web (Brave Search)">
      <View style={{ padding: 12, gap: 8 }}>
        <Text style={{ color: t.textSoft, fontSize: 13 }}>
          Sem ele, a pesquisa usa só a Wikipedia: nada de cotações, notícias ou preços do dia. Crie uma chave grátis em
          api.search.brave.com e cole aqui; ela fica no cofre de senhas do Windows.
          {status.data ? ' Ativo: as respostas com internet usam a web inteira.' : ''}
        </Text>
        {status.data ? (
          <Btn title="Remover a chave" kind="ghost" onPress={() => void save(null)} disabled={action.busy} />
        ) : (
          <>
            <TextInput
              value={key}
              onChangeText={setKey}
              secureTextEntry
              autoCapitalize="none"
              autoCorrect={false}
              placeholder="Chave da API"
              placeholderTextColor={t.textFaint}
              style={[styles.input, { color: t.text, borderColor: t.border }]}
              accessibilityLabel="Chave da API do Brave Search"
              maxLength={200}
            />
            <Btn title="Salvar" onPress={() => void save(key.trim())} disabled={!key.trim() || action.busy} />
          </>
        )}
        {status.error || action.error ? <Text style={{ color: t.danger }}>{status.error ?? action.error}</Text> : null}
      </View>
    </Section>
  );
}

const styles = StyleSheet.create({
  body: { padding: 16, paddingBottom: 48 },
  input: { borderWidth: 1, borderRadius: 10, padding: 10, fontSize: 15 },
});
