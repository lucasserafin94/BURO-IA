// "Avançado": model catalog, GPU/RAM policy and message details.
import { ScrollView, StyleSheet } from 'react-native';
import type { AppInfo, AppSettings, MemoryMode } from '@buro/shared-types';
import { Btn, Label, Row, Section, Segmented, Status, Toggle, useAction, useCallData } from '../components/ui';

export default function Advanced() {
  const settings = useCallData<AppSettings>('getSettings');
  const info = useCallData<AppInfo>('getAppInfo');
  const action = useAction();
  const s = settings.data;

  const update = async (patch: Partial<AppSettings>) => {
    const r = await action.run<AppSettings>('updateSettings', patch as Record<string, unknown>, '');
    if (r) settings.setData(r);
  };
  const refreshCatalog = async () => {
    if ((await action.run('updateRegistry', {}, '')) !== null) void info.reload();
  };

  return (
    <ScrollView contentContainerStyle={styles.body}>
      <Status loading={!s && !settings.error} error={settings.error ?? action.error} />
      {s ? (
        <>
          <Section title="Quando o modelo não cabe na placa de vídeo">
            <Row last>
              <Segmented<MemoryMode>
                value={s.memoryMode}
                onChange={(v) => void update({ memoryMode: v })}
                options={[
                  { value: 'ask', label: 'Perguntar' },
                  { value: 'allowRam', label: 'Usar RAM' },
                  { value: 'gpuOnly', label: 'Só placa' },
                ]}
              />
            </Row>
          </Section>
          <Section title="Mensagens">
            <Row last>
              <Label title="Mostrar detalhes" detail="Modelo, tokens e tempo de cada resposta." />
              <Toggle
                label="Mostrar detalhes"
                value={s.showDetails}
                onChange={(v) => void update({ showDetails: v })}
              />
            </Row>
          </Section>
        </>
      ) : null}
      {info.data ? (
        <Section title="Catálogo de modelos">
          <Row last>
            <Label
              title={`Versão ${info.data.registryVersion} · ${info.data.registryModels} modelos`}
              detail={`${info.data.registryOrigin === 'cached' ? 'Atualizado' : 'Embutido'} em ${new Date(info.data.registryUpdatedAt).toLocaleDateString('pt-BR')}${info.data.registryRemoteEnabled ? '' : ' · atualização remota desligada neste build'}`}
            />
            {info.data.registryRemoteEnabled ? (
              <Btn title="Atualizar" kind="ghost" onPress={() => void refreshCatalog()} disabled={action.busy} />
            ) : null}
          </Row>
        </Section>
      ) : null}
    </ScrollView>
  );
}

const styles = StyleSheet.create({ body: { padding: 16, paddingBottom: 48 } });
