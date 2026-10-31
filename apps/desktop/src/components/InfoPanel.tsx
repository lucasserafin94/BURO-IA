import { useEffect, useState, type ReactNode } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { ContextUsage, LoadedSplit, MemoryMode, MemoryStatus } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { formatBytes, formatMemory } from '../lib/format';
import { useChat, useUi } from '../store/ui';
import { Icon } from './Icon';
import { SplitBar, SplitSlider } from './MemorySplit';

function Section({ title, right, children }: { title: string; right?: ReactNode; children: ReactNode }) {
  const [open, setOpen] = useState(true);
  return (
    <section className="ip-section">
      <header className="ip-head">
        <button type="button" className="ip-title" onClick={() => setOpen((v) => !v)} aria-expanded={open}>
          {title}
          <Icon name={open ? 'chevronDown' : 'chevronRight'} size={13} />
        </button>
        {right}
      </header>
      {open && <div className="ip-body">{children}</div>}
    </section>
  );
}

function Row({
  icon,
  label,
  value,
  action,
}: {
  icon: Parameters<typeof Icon>[0]['name'];
  label: ReactNode;
  value?: ReactNode;
  action?: ReactNode;
}) {
  return (
    <div className="ip-row">
      <Icon name={icon} size={16} />
      <span className="ip-label">{label}</span>
      {value !== undefined && <span className="ip-value">{value}</span>}
      {action}
    </div>
  );
}

const fmtTokens = (n: number) =>
  n >= 1000 ? `${(n / 1000).toFixed(1).replace('.', ',').replace(',0', '')}k` : String(n);

/** Segments of the context bar, in display order. */
export function contextSegments(u: ContextUsage) {
  const total = Math.max(u.contextWindow, 1);
  const seg = (key: string, label: string, tokens: number) => ({
    key,
    label,
    tokens,
    pct: (tokens / total) * 100,
  });
  return [
    seg('messages', 'Mensagens', u.messageTokens),
    seg('system', 'Instruções do sistema', u.systemTokens),
    seg('reserved', 'Reservado para a resposta', u.reservedTokens),
    seg('free', 'Espaço livre', u.freeTokens),
  ];
}

function Environment() {
  const qc = useQueryClient();
  const modelOverride = useUi((s) => s.modelOverride);
  const activeId = useUi((s) => s.activeConversationId);
  const runtimes = useQuery({ queryKey: qk.runtimes, queryFn: api.getRuntimeStatus, refetchInterval: 15_000 });
  const settingsQ = useQuery({ queryKey: qk.settings, queryFn: api.getSettings });
  const hw = useQuery({ queryKey: qk.hardware, queryFn: () => api.getHardwareProfile(false) });
  const usage = useQuery({
    queryKey: qk.context(activeId ?? '', modelOverride),
    queryFn: () => api.getContextUsage(activeId, modelOverride),
  });
  const start = useMutation({
    mutationFn: () => api.startRuntime('ollama'),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: qk.runtimes });
      void qc.invalidateQueries({ queryKey: ['context'] });
    },
  });
  const ollama = runtimes.data?.find((r) => r.kind === 'ollama');
  const llama = runtimes.data?.find((r) => r.kind === 'llamaCpp');
  // Ollama when present; otherwise BURO's own engine.
  const ownEngine = !ollama?.installed && !!llama;
  const gpu = hw.data?.profile.gpus.find((g) => !g.integrated) ?? hw.data?.profile.gpus[0];

  return (
    <Section title="Ambiente">
      <Row
        icon="chip"
        label="Este computador"
        action={
          <span className="badge local" title="Nada sai deste computador">
            LOCAL
          </span>
        }
      />
      <Row
        icon="bolt"
        label="Motor"
        value={
          ownEngine
            ? llama?.installed
              ? `BURO · llama.cpp${llama.running ? '' : ' (inicia ao conversar)'}`
              : 'Instalado com o 1º modelo'
            : ollama?.running
              ? `Ollama ${ollama.version ?? ''}`.trim()
              : ollama?.installed
                ? 'Ollama parado'
                : 'Não instalado'
        }
        action={
          ownEngine ? (
            <span className={`ip-dot${llama?.running ? ' on' : ''}`} aria-hidden="true" />
          ) : ollama && !ollama.running ? (
            ollama.installed ? (
              <button type="button" className="ip-link" onClick={() => start.mutate()} disabled={start.isPending}>
                {start.isPending ? 'Iniciando…' : 'Iniciar'}
              </button>
            ) : (
              <button type="button" className="ip-link" onClick={() => void api.openRuntimeDownload('ollama')}>
                Baixar
              </button>
            )
          ) : (
            <span className={`ip-dot${ollama?.running ? ' on' : ''}`} aria-hidden="true" />
          )
        }
      />
      <Row
        icon="sidebar"
        label="Modelo"
        value={usage.data?.model ?? 'nenhum instalado'}
        action={<span className="ip-sub">{modelOverride ? 'manual' : 'auto'}</span>}
      />
      <Row
        icon="globe"
        label="Internet"
        value={
          settingsQ.data?.internet === 'full'
            ? 'Total'
            : settingsQ.data?.internet === 'limited'
              ? 'Limitada'
              : 'Desligada'
        }
      />
      {gpu && (
        <Row
          icon="chip"
          label="GPU"
          value={`${gpu.model.replace(/^NVIDIA |GeForce /g, '')} · ${formatMemory(gpu.vramTotal)}`}
        />
      )}
      {start.error && <div className="error-text">{errorMessage(start.error)}</div>}
    </Section>
  );
}

function Context() {
  const activeId = useUi((s) => s.activeConversationId);
  const modelOverride = useUi((s) => s.modelOverride);
  const openSettings = useUi((s) => s.openSettings);
  const streaming = useChat((s) => (activeId ? !!s.streams[activeId]?.assistantId : false));
  const { data: u, error } = useQuery({
    queryKey: qk.context(activeId ?? '', modelOverride),
    queryFn: () => api.getContextUsage(activeId, modelOverride),
    refetchInterval: streaming ? 3000 : false,
  });
  if (error)
    return (
      <Section title="Contexto">
        <div className="error-text">{errorMessage(error)}</div>
      </Section>
    );
  if (!u)
    return (
      <Section title="Contexto">
        <div className="muted small">Calculando…</div>
      </Section>
    );
  const used = u.systemTokens + u.messageTokens;
  const pct = Math.min(100, Math.round((used / Math.max(u.contextWindow, 1)) * 100));
  const segs = contextSegments(u);
  return (
    <Section
      title="Contexto"
      right={
        <button type="button" className="ip-link" onClick={() => openSettings('advanced')}>
          Ajustar
        </button>
      }
    >
      <div className="ip-ctx-top">
        <strong>{pct}% usado</strong>
        <span>
          {fmtTokens(used)} / {fmtTokens(u.contextWindow)}
        </span>
      </div>
      <div className="ip-bar" role="img" aria-label={`Contexto ${pct}% usado`}>
        {segs.map((s) => (
          <span key={s.key} className={`ip-seg seg-${s.key}`} style={{ width: `${s.pct}%` }} />
        ))}
      </div>
      <ul className="ip-legend">
        {segs.map((s) => (
          <li key={s.key}>
            <span className={`ip-swatch seg-${s.key}`} />
            <span className="ip-label">{s.label}</span>
            <span className="ip-value">{fmtTokens(s.tokens)}</span>
            <span className="ip-pct">{s.pct.toFixed(1).replace('.', ',')}%</span>
          </li>
        ))}
      </ul>
      <div className="ip-notes">
        {u.messagesTotal > 0 && (
          <div>
            {u.messagesIncluded} de {u.messagesTotal} mensagens cabem na janela
            {u.messagesIncluded < u.messagesTotal ? ' — as mais antigas ficam de fora' : ''}.
          </div>
        )}
        {u.lastMeasuredPromptTokens !== null && (
          <div>Última resposta: {fmtTokens(u.lastMeasuredPromptTokens)} tokens medidos pelo motor.</div>
        )}
        {u.modelMaxContext !== null && <div>O modelo suporta até {fmtTokens(u.modelMaxContext)} tokens.</div>}
        {u.estimated && <div className="muted">Valores estimados (≈3,5 caracteres por token).</div>}
      </div>
    </Section>
  );
}

function UsageBar({ used, total }: { used: number; total: number }) {
  const pct = total > 0 ? Math.min(100, (used / total) * 100) : 0;
  return (
    <div className="ip-bar">
      <span className={`ip-seg ${pct > 90 ? 'seg-hot' : 'seg-messages'}`} style={{ width: `${pct}%` }} />
    </div>
  );
}

function ModelSplitRow({ m }: { m: LoadedSplit }) {
  const qc = useQueryClient();
  const [editing, setEditing] = useState(false);
  const [pct, setPct] = useState(m.chosenPercent ?? m.gpuPercent);
  const apply = useMutation({
    mutationFn: (p: number | null) => api.setModelGpuSplit(m.name, p),
    onSettled: () => {
      setEditing(false);
      void qc.invalidateQueries({ queryKey: qk.memory });
      void qc.invalidateQueries({ queryKey: qk.settings });
    },
  });
  const unload = useMutation({
    mutationFn: () => api.unloadModel(m.name),
    onSettled: () => qc.invalidateQueries({ queryKey: qk.memory }),
  });
  return (
    <div className="mem-model">
      <div className="ip-row">
        <Icon name="bolt" size={16} />
        <span className="ip-label" title={m.name}>
          {m.name}
        </span>
        <button type="button" className="ip-link" onClick={() => setEditing((v) => !v)}>
          {editing ? 'Fechar' : 'Ajustar'}
        </button>
        <button type="button" className="ip-link" onClick={() => unload.mutate()} disabled={unload.isPending}>
          Liberar
        </button>
      </div>
      <SplitBar gpuPercent={m.gpuPercent} />
      <div className="ip-sub mem-sub">
        {formatBytes(m.sizeVram)} na placa de vídeo{m.sizeRam > 0 ? ` · ${formatBytes(m.sizeRam)} na RAM` : ''}
        {m.chosenPercent !== null ? ` · escolhido: ${m.chosenPercent}%` : ' · automático'}
      </div>
      {editing && (
        <div className="mem-edit">
          <SplitSlider value={pct} max={100} onChange={setPct} neededBytes={m.size} />
          <div className="install-actions">
            <button
              type="button"
              className="primary-btn small-btn"
              disabled={apply.isPending}
              onClick={() => apply.mutate(pct)}
            >
              {apply.isPending ? 'Recarregando…' : 'Aplicar'}
            </button>
            <button
              type="button"
              className="ghost-btn small"
              disabled={apply.isPending}
              onClick={() => apply.mutate(null)}
            >
              Automático
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

const MODES: { value: MemoryMode; label: string; help: string }[] = [
  { value: 'gpuOnly', label: 'Desligado', help: 'Modelos só na placa de vídeo (mais rápido).' },
  { value: 'ask', label: 'Perguntar', help: 'Pergunta antes de usar a RAM quando um modelo não cabe.' },
  { value: 'allowRam', label: 'Ligado', help: 'Usa a RAM sempre que o modelo não couber (mais lento).' },
];

/** VRAM ⇄ RAM connector: mode switch + split of the model in use. */
function Connector({ status, currentModel }: { status: MemoryStatus; currentModel: string | null }) {
  const qc = useQueryClient();
  const setMode = useMutation({
    mutationFn: api.setMemoryMode,
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: qk.memory });
      void qc.invalidateQueries({ queryKey: qk.settings });
    },
  });
  const settings = useQuery({ queryKey: qk.settings, queryFn: api.getSettings });
  const chosen = currentModel ? (settings.data?.modelGpuPercent[currentModel] ?? null) : null;
  const loaded = status.loaded.find((m) => m.name === currentModel);
  const [pct, setPct] = useState<number>(chosen ?? loaded?.gpuPercent ?? 100);
  useEffect(() => setPct(chosen ?? loaded?.gpuPercent ?? 100), [chosen, loaded?.gpuPercent, currentModel]);
  const apply = useMutation({
    mutationFn: (p: number | null) => api.setModelGpuSplit(currentModel ?? '', p),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: qk.memory });
      void qc.invalidateQueries({ queryKey: qk.settings });
    },
  });
  const mode = status.mode;
  const on = mode !== 'gpuOnly';
  return (
    <div className="connector">
      <div className={`conn-diagram${on ? ' on' : ''}`}>
        <span className="conn-node">
          <Icon name="chip" size={14} /> Placa de vídeo
          <small>{formatMemory(status.vramTotal)}</small>
        </span>
        <span className="conn-link" aria-hidden="true">
          <i />
        </span>
        <span className="conn-node">
          <Icon name="sidebar" size={14} /> RAM
          <small>{formatMemory(status.ramTotal)}</small>
        </span>
      </div>
      <div className="seg-control" role="radiogroup" aria-label="Conectar placa de vídeo e RAM">
        {MODES.map((m) => (
          <button
            key={m.value}
            type="button"
            role="radio"
            aria-checked={mode === m.value}
            className={mode === m.value ? 'active' : ''}
            title={m.help}
            disabled={setMode.isPending}
            onClick={() => setMode.mutate(m.value)}
          >
            {m.label}
          </button>
        ))}
      </div>
      <div className="mem-sub">{MODES.find((m) => m.value === mode)?.help}</div>
      {on && currentModel && (
        <div className="mem-edit">
          <div className="ip-sub mem-sub">
            Divisão de <strong>{currentModel}</strong>
            {chosen === null ? ' · automática' : ''}
          </div>
          <SplitSlider value={pct} max={100} onChange={setPct} neededBytes={loaded?.size} />
          <div className="install-actions">
            <button
              type="button"
              className="primary-btn small-btn"
              disabled={apply.isPending}
              onClick={() => apply.mutate(pct)}
            >
              {apply.isPending ? 'Aplicando…' : 'Aplicar'}
            </button>
            <button
              type="button"
              className="ghost-btn small"
              disabled={apply.isPending}
              onClick={() => apply.mutate(null)}
            >
              Automático
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

function Memory() {
  const { data } = useQuery({ queryKey: qk.memory, queryFn: api.getMemoryStatus, refetchInterval: 4000 });
  const activeId = useUi((s) => s.activeConversationId);
  const modelOverride = useUi((s) => s.modelOverride);
  const usage = useQuery({
    queryKey: qk.context(activeId ?? '', modelOverride),
    queryFn: () => api.getContextUsage(activeId, modelOverride),
  });
  if (!data)
    return (
      <Section title="Memória">
        <div className="muted small">Lendo a memória…</div>
      </Section>
    );
  const dedicated = data.gpus.filter((g) => !g.integrated && g.total > 0);
  const loadedVram = data.loaded.reduce((a, m) => a + m.sizeVram, 0);
  const ramUsed = data.ramTotal - data.ramAvailable;
  return (
    <Section title="Memória">
      {dedicated.map((g) => {
        const used = g.free !== null ? g.total - g.free : loadedVram;
        return (
          <div key={g.name} className="mem-block">
            <div className="ip-ctx-top">
              <span>Memória de vídeo</span>
              <span>
                {formatBytes(used)} / {formatMemory(g.total)}
              </span>
            </div>
            <UsageBar used={used} total={g.total} />
            <div className="ip-sub mem-sub">{g.name.replace(/^NVIDIA |GeForce /g, '')}</div>
          </div>
        );
      })}
      {dedicated.length > 1 && (
        <div className="ip-sub mem-sub">
          {dedicated.length} placas unidas: os modelos podem usar {formatMemory(data.vramTotal)} juntas.
        </div>
      )}
      <div className="mem-block">
        <div className="ip-ctx-top">
          <span>Memória RAM</span>
          <span>
            {formatBytes(ramUsed)} / {formatMemory(data.ramTotal)}
          </span>
        </div>
        <UsageBar used={ramUsed} total={data.ramTotal} />
      </div>
      <Connector status={data} currentModel={usage.data?.runtime === 'ollama' ? usage.data.model : null} />
      {data.loaded.length === 0 ? (
        <div className="muted small">Nenhum modelo carregado. Eles são carregados quando você conversa.</div>
      ) : (
        data.loaded.map((m) => <ModelSplitRow key={m.name} m={m} />)
      )}
    </Section>
  );
}

function Outputs() {
  const activeId = useUi((s) => s.activeConversationId);
  const [showAll, setShowAll] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { data = [] } = useQuery({
    queryKey: qk.outputs(activeId ?? ''),
    queryFn: () => api.listOutputs(activeId),
    enabled: !!activeId,
  });
  const shown = showAll ? data : data.slice(0, 5);
  const run = (p: Promise<null>) => {
    setError(null);
    p.catch((e: unknown) => setError(errorMessage(e)));
  };
  return (
    <Section title="Saídas">
      {!activeId || data.length === 0 ? (
        <div className="muted small">Arquivos exportados desta conversa aparecem aqui.</div>
      ) : (
        <>
          {shown.map((o) => (
            <div key={o.id} className={`ip-row ip-file${o.exists ? '' : ' missing'}`}>
              <Icon name="file" size={16} />
              <button
                type="button"
                className="ip-label ip-file-name"
                title={o.exists ? `Abrir ${o.path}` : 'Arquivo movido ou apagado'}
                disabled={!o.exists}
                onClick={() => run(api.openOutput(o.id))}
              >
                {o.fileName}
              </button>
              {o.exists ? (
                <button
                  type="button"
                  className="icon-btn tiny"
                  aria-label="Mostrar na pasta"
                  title="Mostrar na pasta"
                  onClick={() => run(api.revealOutput(o.id))}
                >
                  <Icon name="folder" size={14} />
                </button>
              ) : (
                <span className="ip-sub">movido</span>
              )}
            </div>
          ))}
          {data.length > 5 && (
            <button type="button" className="ip-link" onClick={() => setShowAll((v) => !v)}>
              {showAll ? 'Mostrar menos' : 'Mostrar mais'}
            </button>
          )}
        </>
      )}
      {error && <div className="error-text">{error}</div>}
    </Section>
  );
}

export function InfoPanel() {
  return (
    <aside className="info-panel" aria-label="Painel de informações">
      <Environment />
      <Context />
      <Memory />
      <Outputs />
    </aside>
  );
}
