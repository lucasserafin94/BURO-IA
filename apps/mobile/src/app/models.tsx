// Models, like the computer's Settings → Modelos: "Instalados" and
// "Descobrir" (the whole catalog by category, rated for this computer's
// hardware, searchable, installed on the computer with real progress).
import { useEffect, useMemo, useState } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, TextInput, View } from 'react-native';
import type {
  AppSettings,
  Capability,
  CatalogEntry,
  DownloadState,
  InstalledModelView,
  RecommendationsView,
} from '@buro/shared-types';
import { useRemote } from '../lib/remote';
import { useTheme } from '../lib/theme';
import { CAPABILITY_LABEL, CATEGORIES, PLACEMENT_LABEL, RATING_LABEL, size } from '../lib/labels';
import { Btn, Label, Row, Section, Segmented, Status, useAction, useCallData } from '../components/ui';

const ACTIVE = new Set(['queued', 'downloading', 'verifying']);
const CHAT = new Set(['CHAT', 'CODING', 'REASONING']);

/** Real progress of the computer's downloads, refreshed while any runs. */
function useDownloads() {
  const call = useRemote((s) => s.call);
  const [list, setList] = useState<DownloadState[]>([]);
  const [tick, setTick] = useState(0);
  const active = list.some((d) => ACTIVE.has(d.status));
  useEffect(() => {
    let stop = false;
    void call<DownloadState[]>('listDownloads').then(
      (l) => !stop && setList(l),
      () => undefined,
    );
    const id = setTimeout(() => setTick((n) => n + 1), active ? 1500 : 6000);
    return () => {
      stop = true;
      clearTimeout(id);
    };
  }, [call, tick, active]);
  return { list, refresh: () => setTick((n) => n + 1) };
}

function Progress({ d }: { d: DownloadState }) {
  const t = useTheme();
  const pct = d.totalBytes ? Math.round((100 * d.completedBytes) / d.totalBytes) : 0;
  return (
    <View style={{ gap: 4, flex: 1 }}>
      <Text style={{ color: t.textSoft, fontSize: 12 }}>
        {d.status === 'verifying' ? 'Verificando…' : `${pct}% de ${size(d.totalBytes)}`}
        {d.bytesPerSecond > 0 ? ` · ${size(d.bytesPerSecond)}/s` : ''}
        {d.etaSeconds ? ` · faltam ${Math.ceil(d.etaSeconds / 60)} min` : ''}
      </Text>
      <View style={[styles.bar, { backgroundColor: t.bgSunken }]}>
        <View style={{ height: 6, width: `${Math.max(2, pct)}%`, backgroundColor: t.accent, borderRadius: 3 }} />
      </View>
    </View>
  );
}

function ModelCard({
  entry,
  download,
  onChanged,
}: {
  entry: CatalogEntry;
  download?: DownloadState;
  onChanged: () => void;
}) {
  const t = useTheme();
  const action = useAction();
  const [open, setOpen] = useState(false);
  const d = entry.descriptor;
  const r = entry.recommendation;
  const variant = d.variants.find((v) => v.id === r.variantId);
  const installed = r.installed || download?.status === 'completed';
  const good = r.rating === 'excellent' || r.rating === 'good';
  return (
    <View style={[styles.card, { backgroundColor: t.bgElev, borderColor: t.border }]}>
      <Pressable
        onPress={() => setOpen((v) => !v)}
        accessibilityRole="button"
        accessibilityLabel={`Detalhes de ${d.name}`}
      >
        <View style={styles.cardHead}>
          <Text style={{ color: t.text, fontWeight: '700', fontSize: 15, flex: 1 }}>{d.name}</Text>
          <Text
            style={[
              styles.badge,
              {
                backgroundColor: good ? t.accentSoft : t.bgSunken,
                color: r.rating === 'incompatible' ? t.danger : t.text,
              },
            ]}
          >
            {RATING_LABEL[r.rating]}
          </Text>
        </View>
        <Text style={{ color: t.textSoft, fontSize: 13 }} numberOfLines={open ? undefined : 2}>
          {d.description}
        </Text>
        <Text style={{ color: t.textFaint, fontSize: 12, marginTop: 4 }}>
          {PLACEMENT_LABEL[r.placement]} · {size(r.downloadSize)}
          {entry.unverified ? ' · não verificado' : ''}
          {open ? '' : ' · toque para detalhes'}
        </Text>
      </Pressable>
      {open ? (
        <View style={{ gap: 2, marginTop: 6 }}>
          <Text style={{ color: t.textFaint, fontSize: 12 }}>
            {d.capabilities.map((c) => CAPABILITY_LABEL[c]).join(' · ')}
          </Text>
          <Text style={{ color: t.textFaint, fontSize: 12 }}>
            Variante {variant?.quantization} ({r.variantLabel}) · memória ~{size(r.memoryRequired)} · contexto{' '}
            {d.contextLength?.toLocaleString('pt-BR')} tokens
          </Text>
          <Text style={{ color: t.textFaint, fontSize: 12 }}>
            {d.provider} · licença {d.license.name}
          </Text>
        </View>
      ) : null}
      <View style={styles.cardFoot}>
        {installed ? (
          <Text style={{ color: t.ok }}>✓ Instalado no computador</Text>
        ) : download && ACTIVE.has(download.status) ? (
          <>
            <Progress d={download} />
            <Btn
              title="Cancelar"
              kind="ghost"
              onPress={() => void action.run('cancelDownload', { id: download.id }, '').then(onChanged)}
            />
          </>
        ) : r.installRef ? (
          <Btn
            title={`${download?.status === 'failed' ? 'Tentar de novo' : 'Instalar no computador'} · ${size(r.downloadSize)}`}
            disabled={action.busy || r.rating === 'incompatible'}
            onPress={() =>
              void action.run('startModelDownload', { modelRef: r.installRef, modelId: d.id }, '').then(onChanged)
            }
          />
        ) : (
          <Text style={{ color: t.textFaint }}>Ainda não instalável nesta versão</Text>
        )}
      </View>
      {download?.status === 'failed' ? <Text style={{ color: t.danger, fontSize: 12 }}>{download.error}</Text> : null}
      {action.error ? <Text style={{ color: t.danger, fontSize: 12 }}>{action.error}</Text> : null}
    </View>
  );
}

function Discover({ downloads, refresh }: { downloads: DownloadState[]; refresh: () => void }) {
  const t = useTheme();
  const [cap, setCap] = useState<Capability>('CHAT');
  const [query, setQuery] = useState('');
  const rec = useCallData<RecommendationsView>('getRecommendations', { capability: cap });
  const entries = useMemo(() => {
    const all = rec.data ? [...(rec.data.top ? [rec.data.top] : []), ...rec.data.others] : [];
    const q = query.trim().toLowerCase();
    return q
      ? all.filter((e) =>
          [e.descriptor.name, e.descriptor.description, e.descriptor.family, e.descriptor.provider]
            .join(' ')
            .toLowerCase()
            .includes(q),
        )
      : all;
  }, [rec.data, query]);
  return (
    <View style={{ gap: 10 }}>
      <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={{ gap: 6 }}>
        {CATEGORIES.map((c) => (
          <Pressable
            key={c.cap}
            onPress={() => setCap(c.cap)}
            style={[styles.chip, { backgroundColor: c.cap === cap ? t.accent : t.bgElev, borderColor: t.border }]}
          >
            <Text style={{ color: c.cap === cap ? t.accentText : t.text, fontSize: 13 }}>{c.label}</Text>
          </Pressable>
        ))}
      </ScrollView>
      <TextInput
        value={query}
        onChangeText={setQuery}
        placeholder="Buscar no catálogo (nome, família, empresa)"
        placeholderTextColor={t.textFaint}
        style={[styles.search, { color: t.text, borderColor: t.border, backgroundColor: t.bgElev }]}
        accessibilityLabel="Buscar modelos"
      />
      {rec.data?.freeDisk != null ? (
        <Text style={{ color: t.textFaint, fontSize: 12 }}>Espaço livre no computador: {size(rec.data.freeDisk)}</Text>
      ) : null}
      <Status loading={!rec.data && !rec.error} error={rec.error} />
      {rec.data && !entries.length ? <Text style={{ color: t.textSoft }}>Nada encontrado nesta categoria.</Text> : null}
      {entries.map((e) => (
        <ModelCard
          key={e.descriptor.id}
          entry={e}
          download={downloads.find((d) => d.modelRef === e.recommendation.installRef)}
          onChanged={() => {
            refresh();
            void rec.reload();
          }}
        />
      ))}
    </View>
  );
}

function Installed({ downloads, refresh }: { downloads: DownloadState[]; refresh: () => void }) {
  const t = useTheme();
  const installed = useCallData<InstalledModelView[]>('listInstalledModels');
  const settings = useCallData<AppSettings>('getSettings');
  const action = useAction();
  const active = downloads.filter((d) => ACTIVE.has(d.status));
  const remove = async (m: InstalledModelView) => {
    const ok = await action.run(
      'deleteModel',
      { runtime: m.runtime, name: m.name },
      `Confirme para apagar ${m.displayName}`,
    );
    if (ok !== null) void installed.reload();
  };
  const useForChat = async (name: string) => {
    const r = await action.run<AppSettings>('updateSettings', { autoMode: false, chatModel: name }, '');
    if (r) settings.setData(r);
  };
  return (
    <View>
      {active.length ? (
        <Section title="Baixando no computador">
          {active.map((d, i) => (
            <Row key={d.id} last={i === active.length - 1}>
              <View style={{ flex: 1, gap: 4 }}>
                <Text style={{ color: t.text }}>{d.modelId ?? d.modelRef}</Text>
                <Progress d={d} />
              </View>
              <Btn
                title="Cancelar"
                kind="ghost"
                onPress={() => void action.run('cancelDownload', { id: d.id }, '').then(refresh)}
              />
            </Row>
          ))}
        </Section>
      ) : null}
      <Status loading={!installed.data && !installed.error} error={installed.error ?? action.error} />
      <Section title="Instalados no computador">
        {(installed.data ?? []).map((m, i, all) => {
          const chat = m.capabilities.some((c) => CHAT.has(c));
          const inUse = !!settings.data && !settings.data.autoMode && settings.data.chatModel === m.name;
          return (
            <Row key={`${m.runtime}-${m.name}`} last={i === all.length - 1}>
              <Label
                title={m.displayName}
                detail={`${m.capabilities.map((c) => CAPABILITY_LABEL[c]).join(', ')} · ${size(m.size)}${m.quantization ? ` · ${m.quantization}` : ''}${inUse ? ' · em uso nas conversas' : ''}`}
              />
              {chat && !inUse ? <Btn title="Usar" kind="ghost" onPress={() => void useForChat(m.name)} /> : null}
              <Btn title="Apagar" kind="danger" onPress={() => void remove(m)} />
            </Row>
          );
        })}
      </Section>
    </View>
  );
}

export default function Models() {
  const t = useTheme();
  const [tab, setTab] = useState<'installed' | 'discover'>('installed');
  const { list, refresh } = useDownloads();
  return (
    <ScrollView contentContainerStyle={styles.body} keyboardShouldPersistTaps="handled">
      <Segmented<'installed' | 'discover'>
        value={tab}
        onChange={setTab}
        options={[
          { value: 'installed', label: 'Instalados' },
          { value: 'discover', label: 'Descobrir e instalar' },
        ]}
      />
      <View style={{ height: 12 }} />
      {tab === 'installed' ? (
        <Installed downloads={list} refresh={refresh} />
      ) : (
        <Discover downloads={list} refresh={refresh} />
      )}
      <Text style={{ color: t.textFaint, fontSize: 12, marginTop: 8 }}>
        Os modelos ficam e rodam no computador. A nota de cada um é para o hardware do seu computador. Apagar pede
        biometria no celular.
      </Text>
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  body: { padding: 16, paddingBottom: 48 },
  card: { borderRadius: 12, borderWidth: StyleSheet.hairlineWidth, padding: 12, gap: 4 },
  cardHead: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  cardFoot: { flexDirection: 'row', alignItems: 'center', gap: 8, marginTop: 8 },
  badge: { fontSize: 11, paddingHorizontal: 8, paddingVertical: 2, borderRadius: 10, overflow: 'hidden' },
  chip: { paddingHorizontal: 12, paddingVertical: 7, borderRadius: 14, borderWidth: 1 },
  search: { borderWidth: 1, borderRadius: 12, paddingHorizontal: 12, paddingVertical: 10, fontSize: 15 },
  bar: { height: 6, borderRadius: 3, overflow: 'hidden' },
});
