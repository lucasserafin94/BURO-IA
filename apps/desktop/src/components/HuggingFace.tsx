import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { HfFile } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { formatBytes } from '../lib/format';
import { qk } from '../lib/chat';
import { selectDownloadFor, useDownloads } from '../store/ui';
import { DownloadProgress } from './models';
import { Icon } from './Icon';

const FIT_LABEL: Record<HfFile['fit'], string> = {
  gpu: 'Cabe na placa de vídeo',
  ram: 'Usa também a RAM (mais lento)',
  too_big: 'Grande demais para este PC',
};

/** Curated uncensored repos from docs/GUIA-SEM-CENSURA.md (verified on Hugging Face, 2026-11-01). */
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

/** "Hugging Face" in Discover: any GGUF, like LM Studio, plus a .gguf from this PC. */
export function HuggingFaceBrowser() {
  const qc = useQueryClient();
  const [query, setQuery] = useState('');
  const [searched, setSearched] = useState('');
  const [repo, setRepo] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const repos = useQuery({
    queryKey: ['hf-search', searched],
    // Empty search lists the most downloaded GGUF repositories right away.
    queryFn: () => api.hfSearch(searched),
    staleTime: 60_000,
  });
  const importLocal = useMutation({
    mutationFn: api.importLocalGguf,
    onSuccess: (m) => {
      if (!m) return;
      setNotice(`"${m.name}" foi importado e já está em Instalados.`);
      void qc.invalidateQueries({ queryKey: ['recommendations'] });
      void qc.invalidateQueries({ queryKey: qk.installed });
    },
  });

  return (
    <div className="hf">
      <div className="notice-card">
        <Icon name="info" size={15} />
        Modelos daqui não são verificados pelo BURO: você escolhe e decide. O arquivo é conferido (tamanho e sha256) e o
        BURO só aceita tipos de modelo que o motor dele roda.
      </div>
      <div className="notice-card">
        <Icon name="info" size={15} />
        Quer um modelo sem censura? Busque por “uncensored” ou “abliterated” aqui (por exemplo, Euryale, huihui-wizardlm
        ou variantes uncensored de modelos conhecidos). O passo a passo completo está em{' '}
        <code>docs/GUIA-SEM-CENSURA.md</code>.
      </div>
      <form
        className="memory-add"
        onSubmit={(e) => {
          e.preventDefault();
          setRepo(null);
          setSearched(query.trim());
        }}
      >
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Buscar no Hugging Face (ex.: qwen, llama, mistral)"
          aria-label="Buscar modelos no Hugging Face"
        />
        <button type="submit" className="primary-btn small" disabled={!query.trim()}>
          Buscar
        </button>
      </form>
      <div className="hf-actions">
        {['uncensored', 'abliterated'].map((chip) => (
          <button
            key={chip}
            type="button"
            className="ghost-btn small"
            title={`Buscar modelos sem censura no Hugging Face: "${chip}"`}
            onClick={() => {
              setQuery(chip);
              setRepo(null);
              setSearched(chip);
            }}
          >
            {chip}
          </button>
        ))}
        <button
          type="button"
          className="ghost-btn small"
          disabled={importLocal.isPending}
          onClick={() => importLocal.mutate()}
        >
          <Icon name="folder" size={14} /> {importLocal.isPending ? 'Importando…' : 'Importar .gguf do PC'}
        </button>
      </div>
      {importLocal.error && (
        <div className="error-text" role="alert">
          {errorMessage(importLocal.error)}
        </div>
      )}
      {notice && <div className="notice-card">{notice}</div>}

      <section className="hf-curated" aria-label="Modelos sem censura curados">
        <div className="hf-curated-head">
          <span className="model-name">Sem censura — curados</span>
          <span className="muted small">Escolhidos do guia; clique para ver os arquivos.</span>
        </div>
        <div className="model-list">
          {UNCENSORED_PICKS.map((p) => (
            <button key={p.repo} type="button" className="hf-repo" onClick={() => setRepo(p.repo)}>
              <span className="model-name">{p.label}</span>
              <span className="muted small">
                {p.note} · {p.repo}
              </span>
            </button>
          ))}
        </div>
      </section>

      {repo ? (
        <RepoFiles repo={repo} onBack={() => setRepo(null)} />
      ) : (
        <>
          <div className="hf-curated-head">
            <span className="model-name">{searched ? `Resultados para “${searched}”` : 'Mais baixados com GGUF'}</span>
            {searched && (
              <button
                type="button"
                className="ghost-btn small"
                onClick={() => {
                  setQuery('');
                  setSearched('');
                }}
              >
                Ver mais baixados
              </button>
            )}
          </div>
          {repos.isLoading && <div className="loading-card">Buscando…</div>}
          {repos.error && <div className="error-text">{errorMessage(repos.error)}</div>}
          {repos.data && repos.data.length === 0 && <div className="empty-card">Nada encontrado com GGUF.</div>}
          <div className="model-list">
            {repos.data?.map((r) => (
              <button key={r.id} type="button" className="hf-repo" onClick={() => setRepo(r.id)}>
                <span className="model-name">{r.id}</span>
                <span className="muted small">
                  {r.downloads.toLocaleString('pt-BR')} downloads · {r.likes.toLocaleString('pt-BR')} curtidas
                </span>
              </button>
            ))}
          </div>
        </>
      )}
    </div>
  );
}

function RepoFiles({ repo, onBack }: { repo: string; onBack: () => void }) {
  const files = useQuery({ queryKey: ['hf-files', repo], queryFn: () => api.hfRepoFiles(repo) });
  const models = files.data?.filter((f) => !f.mmproj) ?? [];
  const projector = files.data?.filter((f) => f.mmproj).sort((a, b) => a.size - b.size)[0] ?? null;
  const [vision, setVision] = useState(true);
  return (
    <div className="hf-files">
      <button type="button" className="ip-link" onClick={onBack}>
        ← Voltar para a busca
      </button>
      <div className="model-name">{repo}</div>
      {files.isLoading && <div className="loading-card">Lendo os arquivos…</div>}
      {files.error && <div className="error-text">{errorMessage(files.error)}</div>}
      {files.data && models.length === 0 && <div className="empty-card">Este repositório não tem um GGUF único.</div>}
      {projector && (
        <label className="toggle-inline">
          <input type="checkbox" checked={vision} onChange={(e) => setVision(e.target.checked)} />
          Incluir visão (entender imagens) · +{formatBytes(projector.size)}
        </label>
      )}
      <div className="model-list">
        {models.map((f) => (
          <FileRow key={f.path} repo={repo} file={f} mmproj={vision && projector ? projector.path : null} />
        ))}
      </div>
    </div>
  );
}

function FileRow({ repo, file, mmproj }: { repo: string; file: HfFile; mmproj: string | null }) {
  const qc = useQueryClient();
  const [ref, setRef] = useState<string | null>(null);
  const download = useDownloads((s) => selectDownloadFor(s.byId, ref));
  const upsert = useDownloads((s) => s.upsert);
  const install = useMutation({
    mutationFn: async () => {
      const added = await api.addHfModel(repo, file.path, mmproj);
      setRef(added.installRef);
      const d = await api.startModelDownload(added.installRef, added.modelId);
      upsert(d);
      void qc.invalidateQueries({ queryKey: ['recommendations'] });
      return added;
    },
  });
  return (
    <div className={`model-card hf-file fit-${file.fit}`}>
      <div className="model-card-head">
        <div>
          <div className="model-name">{file.path}</div>
          <div className="model-desc">
            {file.quantization || 'GGUF'} · {formatBytes(file.size)} · {FIT_LABEL[file.fit]}
          </div>
        </div>
      </div>
      {download ? (
        download.status === 'completed' ? (
          <span className="installed-pill">
            <Icon name="check" size={14} /> Instalado — escolha em Modelos ou no seletor do chat
          </span>
        ) : (
          <DownloadProgress d={download} />
        )
      ) : (
        <button
          type="button"
          className="primary-btn small"
          disabled={install.isPending || file.fit === 'too_big'}
          onClick={() => install.mutate()}
        >
          {install.isPending ? 'Conferindo o arquivo…' : 'Instalar'}
        </button>
      )}
      {install.error && (
        <div className="error-text" role="alert">
          {errorMessage(install.error)}
        </div>
      )}
    </div>
  );
}
