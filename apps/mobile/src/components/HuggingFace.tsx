// "Hugging Face" in Modelos: any GGUF, like on the computer. The search,
// the file check (size and sha256) and the download all run on the computer.
import { useEffect, useState } from 'react';
import { Pressable, StyleSheet, Text, TextInput, View } from 'react-native';
import type { CustomModelAdded, DownloadState, HfFile, HfRepo } from '@buro/shared-types';
import { size } from '../lib/labels';
import { useTheme } from '../lib/theme';
import { Progress } from './DownloadProgress';
import { Btn, Status, useAction, useCallData } from './ui';

const FIT_LABEL: Record<HfFile['fit'], string> = {
  gpu: 'Cabe na placa de vídeo',
  ram: 'Usa também a RAM (mais lento)',
  too_big: 'Grande demais para este PC',
};

/** The computer's curated uncensored picks (docs/GUIA-SEM-CENSURA.md). */
const UNCENSORED_PICKS = [
  {
    repo: 'huihui-ai/Huihui-Qwen3.8-27B-abliterated-GGUF',
    label: 'Qwen3.8 27B abliterated (huihui)',
    note: 'GPU de 24 GB',
  },
  {
    repo: 'JonathanColetti/Qwen3.8-27B-Uncensored-GGUF',
    label: 'Qwen3.8 27B Uncensored (JonathanColetti)',
    note: 'GPU de 24 GB',
  },
  {
    repo: 'DavidAU/Qwen3.5-9B-The-Defiant-Fable-Uncensored-Heretic-NEO-IMATRIX-MAX-MTP-GGUF',
    label: 'Qwen3.5 9B Defiant Fable (DavidAU)',
    note: 'PC modesto',
  },
  {
    repo: 'mradermacher/Ornith-1.5-9B-uncensored-GGUF',
    label: 'Ornith 1.5 9B uncensored (mradermacher)',
    note: 'PC modesto',
  },
  {
    repo: 'HauhauCS/Gemma-4-E4B-Uncensored-HauhauCS-Aggressive',
    label: 'Gemma 4 E4B Uncensored (HauhauCS)',
    note: 'bem leve (~3 GB)',
  },
  {
    repo: 'mradermacher/Qwen3-VL-8B-Instruct-abliterated-GGUF',
    label: 'Qwen3-VL 8B abliterated (mradermacher)',
    note: 'visão + texto',
  },
];

export function HuggingFace({ downloads, refresh }: { downloads: DownloadState[]; refresh: () => void }) {
  const t = useTheme();
  const [query, setQuery] = useState('');
  const [searched, setSearched] = useState('');
  const [repo, setRepo] = useState<string | null>(null);
  // Empty search lists the most downloaded GGUF repositories.
  const repos = useCallData<HfRepo[]>('hfSearch', { query: searched });

  const search = (q: string) => {
    setQuery(q);
    setRepo(null);
    setSearched(q.trim());
  };

  if (repo) return <RepoFiles repo={repo} onBack={() => setRepo(null)} downloads={downloads} refresh={refresh} />;
  return (
    <View style={{ gap: 10 }}>
      <Text style={{ color: t.textSoft, fontSize: 13 }}>
        Modelos daqui não são verificados pelo BURO: você escolhe e decide. O computador confere o arquivo (tamanho e
        sha256) e só aceita tipos de modelo que o motor dele roda. Importar um .gguf do PC só pelo computador.
      </Text>
      <TextInput
        value={query}
        onChangeText={setQuery}
        onSubmitEditing={() => search(query)}
        returnKeyType="search"
        autoCapitalize="none"
        autoCorrect={false}
        placeholder="Buscar no Hugging Face (ex.: qwen, llama, mistral)"
        placeholderTextColor={t.textFaint}
        style={[styles.search, { color: t.text, borderColor: t.border, backgroundColor: t.bgElev }]}
        accessibilityLabel="Buscar modelos no Hugging Face"
      />
      <View style={styles.row}>
        <Btn title="Buscar" onPress={() => search(query)} disabled={!query.trim()} />
        {['uncensored', 'abliterated'].map((chip) => (
          <Btn key={chip} title={chip} kind="ghost" onPress={() => search(chip)} />
        ))}
      </View>

      <Text style={[styles.head, { color: t.text }]}>Sem censura — curados</Text>
      {UNCENSORED_PICKS.map((p) => (
        <Pressable
          key={p.repo}
          onPress={() => setRepo(p.repo)}
          style={[styles.card, { backgroundColor: t.bgElev, borderColor: t.border }]}
          accessibilityRole="button"
        >
          <Text style={{ color: t.text, fontWeight: '600' }}>{p.label}</Text>
          <Text style={{ color: t.textFaint, fontSize: 12 }} numberOfLines={1}>
            {p.note} · {p.repo}
          </Text>
        </Pressable>
      ))}

      <View style={[styles.row, { justifyContent: 'space-between', alignItems: 'center' }]}>
        <Text style={[styles.head, { color: t.text }]}>
          {searched ? `Resultados para “${searched}”` : 'Mais baixados com GGUF'}
        </Text>
        {searched ? <Btn title="Ver mais baixados" kind="ghost" onPress={() => search('')} /> : null}
      </View>
      <Status loading={!repos.data && !repos.error} error={repos.error} />
      {repos.data && repos.data.length === 0 ? (
        <Text style={{ color: t.textSoft }}>Nada encontrado com GGUF.</Text>
      ) : null}
      {(repos.data ?? []).map((r) => (
        <Pressable
          key={r.id}
          onPress={() => setRepo(r.id)}
          style={[styles.card, { backgroundColor: t.bgElev, borderColor: t.border }]}
          accessibilityRole="button"
        >
          <Text style={{ color: t.text, fontWeight: '600' }}>{r.id}</Text>
          <Text style={{ color: t.textFaint, fontSize: 12 }}>
            {r.downloads.toLocaleString('pt-BR')} downloads · {r.likes.toLocaleString('pt-BR')} curtidas
          </Text>
        </Pressable>
      ))}
    </View>
  );
}

function RepoFiles({
  repo,
  onBack,
  downloads,
  refresh,
}: {
  repo: string;
  onBack: () => void;
  downloads: DownloadState[];
  refresh: () => void;
}) {
  const t = useTheme();
  const files = useCallData<HfFile[]>('hfRepoFiles', { repo });
  const models = (files.data ?? []).filter((f) => !f.mmproj);
  const projector = (files.data ?? []).filter((f) => f.mmproj).sort((a, b) => a.size - b.size)[0] ?? null;
  const [vision, setVision] = useState(true);
  return (
    <View style={{ gap: 10 }}>
      <Btn title="← Voltar para a busca" kind="ghost" onPress={onBack} />
      <Text style={[styles.head, { color: t.text }]}>{repo}</Text>
      <Status loading={!files.data && !files.error} error={files.error} />
      {files.data && models.length === 0 ? (
        <Text style={{ color: t.textSoft }}>Este repositório não tem um GGUF único.</Text>
      ) : null}
      {projector ? (
        <Pressable
          onPress={() => setVision((v) => !v)}
          accessibilityRole="checkbox"
          accessibilityState={{ checked: vision }}
        >
          <Text style={{ color: t.text }}>
            {vision ? '☑' : '☐'} Incluir visão (entender imagens) · +{size(projector.size)}
          </Text>
        </Pressable>
      ) : null}
      {models.map((f) => (
        <FileRow
          key={f.path}
          repo={repo}
          file={f}
          mmproj={vision && projector ? projector.path : null}
          downloads={downloads}
          refresh={refresh}
        />
      ))}
    </View>
  );
}

function FileRow({
  repo,
  file,
  mmproj,
  downloads,
  refresh,
}: {
  repo: string;
  file: HfFile;
  mmproj: string | null;
  downloads: DownloadState[];
  refresh: () => void;
}) {
  const t = useTheme();
  const action = useAction();
  const [ref, setRef] = useState<string | null>(null);
  const download = ref ? downloads.find((d) => d.modelRef === ref) : undefined;
  useEffect(() => {
    if (ref) refresh();
  }, [ref]); // eslint-disable-line react-hooks/exhaustive-deps

  const install = async () => {
    const added = await action.run<CustomModelAdded>('addHfModel', { repo, file: file.path, mmproj }, '');
    if (!added || typeof added !== 'object') return;
    const d = await action.run<DownloadState>(
      'startModelDownload',
      { modelRef: added.installRef, modelId: added.modelId },
      '',
    );
    if (d) setRef(added.installRef);
  };

  return (
    <View style={[styles.card, { backgroundColor: t.bgElev, borderColor: t.border }]}>
      <Text style={{ color: t.text, fontWeight: '600' }}>{file.path}</Text>
      <Text style={{ color: file.fit === 'too_big' ? t.danger : t.textFaint, fontSize: 12 }}>
        {file.quantization || 'GGUF'} · {size(file.size)} · {FIT_LABEL[file.fit]}
      </Text>
      {download ? (
        download.status === 'completed' ? (
          <Text style={{ color: t.ok }}>✓ Instalado — escolha em Instalados ou no seletor do chat</Text>
        ) : download.status === 'failed' ? (
          <Text style={{ color: t.danger }}>A instalação falhou: {download.error}</Text>
        ) : (
          <Progress d={download} />
        )
      ) : (
        <Btn
          title={action.busy ? 'Conferindo o arquivo…' : 'Instalar no computador'}
          onPress={() => void install()}
          disabled={action.busy || file.fit === 'too_big'}
        />
      )}
      {action.error ? <Text style={{ color: t.danger }}>{action.error}</Text> : null}
    </View>
  );
}

const styles = StyleSheet.create({
  search: { borderWidth: 1, borderRadius: 12, paddingHorizontal: 12, paddingVertical: 10, fontSize: 15 },
  row: { flexDirection: 'row', flexWrap: 'wrap', gap: 8 },
  head: { fontSize: 15, fontWeight: '700', marginTop: 6 },
  card: { borderRadius: 12, borderWidth: StyleSheet.hairlineWidth, padding: 12, gap: 4 },
});
