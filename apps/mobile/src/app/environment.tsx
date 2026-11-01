// "Ambiente": the computer's hardware, AI engines, models in memory and the
// GPU/RAM split, like the computer's side panel.
import { ScrollView, StyleSheet, Text, View } from 'react-native';
import type { AppSettings, HardwareView, LoadedModel, MemoryStatus, RuntimeStatus } from '@buro/shared-types';
import { useTheme } from '../lib/theme';
import { Btn, Label, Row, Section, Segmented, Status, useAction, useCallData } from '../components/ui';

const GB = 1024 ** 3;
const gb = (b: number | null | undefined) => (b ? `${(b / GB).toFixed(1)} GB` : '—');
const ENGINE: Record<string, string> = {
  llamaCpp: 'Motor de conversa (llama.cpp)',
  sdCpp: 'Imagem e vídeo (stable-diffusion.cpp)',
  whisperCpp: 'Voz (whisper.cpp)',
  ollama: 'Ollama',
};

export default function Environment() {
  const t = useTheme();
  const hw = useCallData<HardwareView>('getHardwareProfile');
  const runtimes = useCallData<RuntimeStatus[]>('getRuntimeStatus');
  const loaded = useCallData<LoadedModel[]>('getLoadedModels');
  const memory = useCallData<MemoryStatus>('getMemoryStatus');
  const settings = useCallData<AppSettings>('getSettings');
  const action = useAction();
  const p = hw.data?.profile;
  const s = settings.data;

  const redetect = async () => {
    const r = await action.run<HardwareView>('getHardwareProfile', { refresh: true }, '');
    if (r && typeof r === 'object') hw.setData(r);
    void memory.reload();
  };

  const unload = async (name: string) => {
    if ((await action.run('unloadModel', { name }, '')) !== null) {
      void loaded.reload();
      void memory.reload();
    }
  };
  const split = async (model: string, percent: number | null) => {
    if ((await action.run('setModelGpuSplit', { model, percent }, '')) !== null) void memory.reload();
  };

  return (
    <ScrollView contentContainerStyle={styles.body}>
      <Status loading={!hw.data && !hw.error} error={hw.error ?? action.error} />
      {s ? (
        <Section title="Agora">
          <Row>
            <Label title="Modelo das respostas" detail={s.autoMode ? 'Automático' : (s.chatModel ?? 'Automático')} />
          </Row>
          <Row last>
            <Label
              title="Internet"
              detail={{ off: 'Desligada', limited: 'Limitada', full: 'Total' }[s.internet] ?? s.internet}
            />
          </Row>
        </Section>
      ) : null}
      {p ? (
        <Section title="Este computador">
          <Row>
            <Label title={`${p.os.name} ${p.os.version}`} detail={p.architecture} />
          </Row>
          <Row>
            <Label title={p.cpu.brand} detail={`${p.cpu.physicalCores ?? '?'} núcleos · ${p.cpu.threads} threads`} />
          </Row>
          <Row last={!p.gpus.length}>
            <Label title="Memória RAM" detail={`${gb(p.ramAvailable)} livres de ${gb(p.ramTotal)}`} />
          </Row>
          {p.gpus.map((g, i) => {
            const live = memory.data?.gpus.find((x) => x.name === g.model) ?? memory.data?.gpus[i];
            const used = live && live.free != null && live.total ? 1 - live.free / live.total : null;
            return (
              <Row key={g.model} last={i === p.gpus.length - 1 && !p.storage.length}>
                <View style={{ flex: 1, gap: 4 }}>
                  <Label
                    title={g.model}
                    detail={[
                      g.integrated ? 'Integrada' : 'Dedicada',
                      gb(g.vramTotal),
                      g.backends.join(', '),
                      g.driver ? `driver ${g.driver}` : null,
                      g.computeCapability ? `compute ${g.computeCapability}` : null,
                    ]
                      .filter(Boolean)
                      .join(' · ')}
                  />
                  {used != null && live ? (
                    <>
                      <View style={[styles.bar, { backgroundColor: t.bgSunken }]}>
                        <View
                          style={{
                            height: 6,
                            borderRadius: 3,
                            width: `${Math.round(100 * used)}%`,
                            backgroundColor: used > 0.9 ? t.danger : t.accent,
                          }}
                        />
                      </View>
                      <Text style={{ color: t.textFaint, fontSize: 12 }}>
                        {gb(live.total - (live.free ?? 0))} em uso de {gb(live.total)}
                      </Text>
                    </>
                  ) : null}
                </View>
              </Row>
            );
          })}
          {p.storage.map((d, i) => (
            <Row key={d.mountPoint} last={i === p.storage.length - 1}>
              <Label
                title={`Disco ${d.mountPoint}${d.removable ? ' (removível)' : ''}`}
                detail={`${gb(d.available)} livres de ${gb(d.total)}`}
              />
            </Row>
          ))}
        </Section>
      ) : null}
      {p ? (
        <View style={{ marginBottom: 14 }}>
          <Btn title="Detectar novamente" kind="ghost" onPress={() => void redetect()} disabled={action.busy} />
          <Text style={{ color: t.textFaint, fontSize: 12, marginTop: 4 }}>
            Detectado em {new Date(p.detectedAt).toLocaleString('pt-BR', { dateStyle: 'short', timeStyle: 'short' })}.
            Use depois de trocar a placa de vídeo ou a memória.
          </Text>
        </View>
      ) : null}

      <Section title="Motores de IA">
        {(runtimes.data ?? []).map((r, i, all) => (
          <Row key={r.kind} last={i === all.length - 1}>
            <Label title={ENGINE[r.kind] ?? r.kind} detail={r.version ?? undefined} />
            <Text style={{ color: r.running ? t.ok : r.installed ? t.textSoft : t.textFaint }}>
              {r.running ? 'Rodando' : r.installed ? 'Instalado' : 'Não instalado'}
            </Text>
          </Row>
        ))}
      </Section>

      <Section title="Modelos na memória">
        {(loaded.data ?? []).length === 0 ? (
          <Row last>
            <Label title="Nenhum modelo carregado agora." />
          </Row>
        ) : (
          (loaded.data ?? []).map((m, i, all) => {
            const s = memory.data?.loaded.find((x) => x.name === m.name);
            return (
              <Row key={m.name} last={i === all.length - 1}>
                <Label
                  title={m.name}
                  detail={`${gb(m.size)}${s ? ` · ${s.gpuPercent}% na placa, ${gb(s.sizeRam)} na RAM` : ''}`}
                />
                <Btn title="Descarregar" kind="ghost" onPress={() => void unload(m.name)} />
              </Row>
            );
          })
        )}
      </Section>

      {memory.data?.loaded.length ? (
        <Section title="Divisão placa de vídeo / RAM">
          {memory.data.loaded.map((s, i, all) => (
            <Row key={s.name} last={i === all.length - 1}>
              <Label title={s.name} detail="Parte do modelo na placa de vídeo; o resto roda da RAM (mais lento)." />
              <Segmented<string>
                value={s.chosenPercent == null ? 'auto' : String(s.chosenPercent)}
                onChange={(v) => void split(s.name, v === 'auto' ? null : Number(v))}
                options={[
                  { value: 'auto', label: 'Auto' },
                  { value: '50', label: '50%' },
                  { value: '75', label: '75%' },
                  { value: '100', label: '100%' },
                ]}
              />
            </Row>
          ))}
        </Section>
      ) : null}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  body: { padding: 16, paddingBottom: 48 },
  bar: { height: 6, borderRadius: 3, overflow: 'hidden' },
});
