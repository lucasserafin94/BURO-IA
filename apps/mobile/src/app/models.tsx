import { useEffect } from 'react';
import { ScrollView, StyleSheet, Text } from 'react-native';
import type { DownloadState, InstalledModelView, RecommendationsView } from '@buro/shared-types';
import { useTheme } from '../lib/theme';
import { Btn, Label, Row, Section, Status, useAction, useCallData } from '../components/ui';

const GB = 1024 ** 3;
const size = (b: number) => (b >= GB ? `${(b / GB).toFixed(1)} GB` : `${Math.round(b / 1024 ** 2)} MB`);

const CAPS = [
  { capability: 'CHAT', label: 'Conversa' },
  { capability: 'VISION', label: 'Visão (entender imagens)' },
  { capability: 'IMAGE_GENERATION', label: 'Criar imagens' },
  { capability: 'VIDEO_GENERATION', label: 'Criar vídeos' },
  { capability: 'SPEECH_TO_TEXT', label: 'Voz (transcrição)' },
] as const;

function Recommended({ capability, label, onInstall }: { capability: string; label: string; onInstall: () => void }) {
  const rec = useCallData<RecommendationsView>('getRecommendations', { capability });
  const action = useAction();
  const top = rec.data?.top;
  if (!top) return null;
  const r = top.recommendation;
  return (
    <Row>
      <Label
        title={`${label}: ${r.modelName}`}
        detail={`${r.variantLabel} · ${size(r.downloadSize)}${r.installed ? ' · instalado' : ''}${action.error ? ` · ${action.error}` : ''}`}
      />
      {!r.installed && r.installRef ? (
        <Btn
          title="Instalar"
          disabled={action.busy}
          onPress={async () => {
            if (await action.run('startModelDownload', { modelRef: r.installRef, modelId: top.descriptor.id }, '')) {
              onInstall();
            }
          }}
        />
      ) : null}
    </Row>
  );
}

export default function Models() {
  const t = useTheme();
  const installed = useCallData<InstalledModelView[]>('listInstalledModels');
  const downloads = useCallData<DownloadState[]>('listDownloads');
  const action = useAction();
  const active = (downloads.data ?? []).filter((d) => ['queued', 'downloading', 'verifying'].includes(d.status));

  // Real progress while something downloads on the computer.
  useEffect(() => {
    if (!active.length) return;
    const id = setInterval(() => {
      void downloads.reload();
      void installed.reload();
    }, 2000);
    return () => clearInterval(id);
  }, [active.length, downloads, installed]);

  const remove = async (m: InstalledModelView) => {
    if (
      await action.run('deleteModel', { runtime: m.runtime, name: m.name }, `Confirme para apagar ${m.displayName}`)
    ) {
      void installed.reload();
    }
  };

  return (
    <ScrollView contentContainerStyle={styles.body}>
      <Status error={installed.error ?? action.error} />
      {active.length ? (
        <Section title="Baixando no computador">
          {active.map((d, i) => (
            <Row key={d.id} last={i === active.length - 1}>
              <Label
                title={d.modelId ?? d.modelRef}
                detail={`${d.phase} · ${d.totalBytes ? Math.round((100 * d.completedBytes) / d.totalBytes) : 0}% de ${size(d.totalBytes)}`}
              />
              <Btn
                title="Cancelar"
                kind="ghost"
                onPress={() => void action.run('cancelDownload', { id: d.id }, '').then(() => downloads.reload())}
              />
            </Row>
          ))}
        </Section>
      ) : null}
      <Section title="Recomendados para este computador">
        {CAPS.map((c) => (
          <Recommended key={c.capability} {...c} onInstall={() => void downloads.reload()} />
        ))}
      </Section>
      <Section title="Instalados">
        {(installed.data ?? []).map((m, i, all) => (
          <Row key={`${m.runtime}-${m.name}`} last={i === all.length - 1}>
            <Label title={m.displayName} detail={`${size(m.size)}${m.quantization ? ` · ${m.quantization}` : ''}`} />
            <Btn title="Apagar" kind="danger" onPress={() => void remove(m)} />
          </Row>
        ))}
      </Section>
      <Text style={{ color: t.textFaint, fontSize: 12 }}>
        Os modelos ficam e rodam no computador. Apagar pede biometria no celular.
      </Text>
    </ScrollView>
  );
}

const styles = StyleSheet.create({ body: { padding: 16, paddingBottom: 48 } });
