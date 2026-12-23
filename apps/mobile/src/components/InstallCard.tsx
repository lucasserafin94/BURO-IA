// "Instalar no computador e continuar": the computer needs a model for this
// request (image, video, vision, voice). Installing starts the download on
// the computer; the waiting request runs there by itself when it finishes,
// and the answer arrives here like any other.
import { useEffect, useState } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import type { CatalogEntry, DownloadState, RecommendationsView } from '@buro/shared-types';
import { useRemote } from '../lib/remote';
import { useTheme } from '../lib/theme';
import { Btn, useAction, useCallData } from './ui';
import { Progress } from './DownloadProgress';
import { RATING_LABEL } from '../lib/labels';

const USABLE = new Set(['excellent', 'good', 'compatible', 'slow']);
const GB = 1024 ** 3;

export interface InstallMeta {
  type: 'installRequired';
  capability: string;
  status?: string;
  installRef?: string | null;
}

export function isInstallMeta(meta: unknown): meta is InstallMeta {
  return typeof meta === 'object' && meta !== null && (meta as { type?: unknown }).type === 'installRequired';
}

export function InstallCard({ meta }: { meta: InstallMeta }) {
  const t = useTheme();
  const call = useRemote((s) => s.call);
  const recs = useCallData<RecommendationsView>('getRecommendations', { capability: meta.capability });
  const action = useAction();
  const [download, setDownload] = useState<DownloadState | null>(null);
  const [pickedId, setPickedId] = useState<string | null>(null);
  const [choosing, setChoosing] = useState(false);
  const entries: CatalogEntry[] = recs.data ? [...(recs.data.top ? [recs.data.top] : []), ...recs.data.others] : [];
  const usable = entries.filter((e) => USABLE.has(e.recommendation.rating) && e.recommendation.installRef);
  // The computer's pick, or another one the user chose here.
  const chosen = usable.find((e) => e.descriptor.id === pickedId) ?? usable[0];
  const ref =
    (pickedId ? chosen?.recommendation.installRef : meta.installRef) ?? chosen?.recommendation.installRef ?? null;
  const active = download && ['queued', 'downloading', 'verifying'].includes(download.status);
  const done = meta.status === 'resumed' || download?.status === 'completed';

  // Real progress from the computer while it downloads.
  useEffect(() => {
    if (!ref || done) return;
    let stop = false;
    const tick = async () => {
      try {
        const list = await call<DownloadState[]>('listDownloads');
        if (!stop) setDownload(list.find((d) => d.modelRef === ref) ?? null);
      } catch {
        /* keeps the last state; the card stays usable */
      }
    };
    void tick();
    const id = setInterval(() => void tick(), 2000);
    return () => {
      stop = true;
      clearInterval(id);
    };
  }, [call, ref, done]);

  const install = async (always: boolean) => {
    if (!chosen?.recommendation.installRef) return;
    const patch: Record<string, unknown> = {};
    if (meta.capability === 'IMAGE_GENERATION') patch.imageModel = chosen.recommendation.installRef;
    if (always) patch.autoInstall = true;
    if (Object.keys(patch).length) {
      const ok = await action.run('updateSettings', patch, 'Confirme para o BURO instalar sozinho o que faltar');
      if (!ok) return;
    }
    const d = await action.run<DownloadState>(
      'startModelDownload',
      { modelRef: chosen.recommendation.installRef, modelId: chosen.descriptor.id },
      '',
    );
    if (d) setDownload(d);
  };

  const r = chosen?.recommendation;
  return (
    <View style={[styles.card, { borderColor: t.accent, backgroundColor: t.bgElev }]}>
      {done ? (
        <Text style={{ color: t.ok }}>
          {meta.status === 'resumed'
            ? 'Instalado. O computador está fazendo o seu pedido agora.'
            : 'Instalado. O computador faz o seu pedido assim que esta conversa estiver livre.'}
        </Text>
      ) : active && download ? (
        <View style={{ gap: 6 }}>
          <Text style={{ color: t.text }}>Instalando no computador…</Text>
          <Progress d={download} />
          <Text style={{ color: t.textFaint, fontSize: 12 }}>
            O pedido continua sozinho quando terminar. Pode fechar o app.
          </Text>
          <Btn
            title="Cancelar instalação"
            kind="ghost"
            onPress={() =>
              void action.run('cancelDownload', { id: download.id }, '').then((ok) => {
                if (ok) setDownload({ ...download, status: 'cancelled' });
              })
            }
          />
        </View>
      ) : r ? (
        <View style={{ gap: 8 }}>
          <Text style={{ color: t.text }}>
            {r.modelName} · {(r.downloadSize / GB).toFixed(1)} GB · {RATING_LABEL[r.rating]}
          </Text>
          {usable.length > 1 ? (
            <Btn
              title={choosing ? 'Fechar opções' : `Outras opções (${usable.length - 1})`}
              kind="ghost"
              onPress={() => setChoosing((v) => !v)}
            />
          ) : null}
          {choosing
            ? usable.map((e) => (
                <Btn
                  key={e.descriptor.id}
                  title={`${e.descriptor.id === chosen?.descriptor.id ? '● ' : '○ '}${e.recommendation.modelName} · ${(
                    e.recommendation.downloadSize / GB
                  ).toFixed(1)} GB · ${RATING_LABEL[e.recommendation.rating]}`}
                  kind="ghost"
                  onPress={() => {
                    setPickedId(e.descriptor.id);
                    setChoosing(false);
                  }}
                />
              ))
            : null}
          <Btn title="Instalar no computador e continuar" onPress={() => void install(false)} disabled={action.busy} />
          <Btn title="Sempre instalar sozinho" kind="ghost" onPress={() => void install(true)} disabled={action.busy} />
          {download?.status === 'failed' ? (
            <Text style={{ color: t.danger }}>A instalação falhou: {download.error}</Text>
          ) : null}
        </View>
      ) : recs.error ? (
        <Text style={{ color: t.danger }}>{recs.error}</Text>
      ) : (
        <Text style={{ color: t.textSoft }}>Procurando o modelo certo para este computador…</Text>
      )}
      {action.error ? <Text style={{ color: t.danger }}>{action.error}</Text> : null}
    </View>
  );
}

const styles = StyleSheet.create({
  card: { borderWidth: 1.5, borderRadius: 12, padding: 12, marginTop: 8, gap: 8 },
});
