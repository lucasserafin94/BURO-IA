import { useEffect, useState, type ReactNode } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type {
  CompactResult,
  ContextUsage,
  LoadedSplit,
  MemoryMode,
  MemoryStatus,
  Message,
  OutputView,
} from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { canPreview, DocumentPreview } from './DocumentPreview';
import { formatBytes, formatMemory } from '../lib/format';
import { useChat, useUi } from '../store/ui';
import { Icon } from './Icon';
import { SplitBar, SplitSlider } from './MemorySplit';
import { debugTurns, fmtMs, intentLabel, SOURCE_LABEL } from '../lib/route';
import { RouteDetails } from './RouteInfo';

function Section({
  title,
  right,
  children,
  defaultOpen = true,
}: {
  title: string;
  right?: ReactNode;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const [open, setOpen] = useState(defaultOpen);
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

/** 950 → "950", 8192 → "8,2k", 200000 → "200k", 1048576 → "1M", 1200000 → "1,2M". */
export const fmtTokens = (n: number) => {
  const short = (v: number, unit: string) => `${v.toFixed(1).replace('.', ',').replace(/,0$/, '')}${unit}`;
  if (n >= 999_950) return short(n / 1_000_000, 'M');
  if (n >= 1000) return short(n / 1000, 'k');
  return String(n);
};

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
    ...(u.summaryTokens > 0
      ? [
          seg(
            'summary',
            u.compaction?.cutoff ? 'Aviso de recomeço (sem resumo)' : 'Resumo das mensagens antigas',
            u.summaryTokens,
          ),
        ]
      : []),
    seg('system', 'Instruções do sistema', u.systemTokens),
    seg('reserved', 'Reservado para a resposta', u.reservedTokens),
    seg('free', 'Espaço livre', u.freeTokens),
  ];
}

function Environment() {
  const modelOverride = useUi((s) => s.modelOverride);
  const activeId = useUi((s) => s.activeConversationId);
  const runtimes = useQuery({ queryKey: qk.runtimes, queryFn: api.getRuntimeStatus, refetchInterval: 15_000 });
  const settingsQ = useQuery({ queryKey: qk.settings, queryFn: api.getSettings });
  const hw = useQuery({ queryKey: qk.hardware, queryFn: () => api.getHardwareProfile(false) });
  const usage = useQuery({
    queryKey: qk.context(activeId ?? '', modelOverride),
    queryFn: () => api.getContextUsage(activeId, modelOverride),
  });
  const engine = runtimes.data?.find((r) => r.kind === 'llamaCpp');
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
          engine?.installed ? `BURO${engine.running ? '' : ' (inicia ao conversar)'}` : 'Instalado com o 1º modelo'
        }
        action={<span className={`ip-dot${engine?.running ? ' on' : ''}`} aria-hidden="true" />}
      />
      <Row
        icon="sidebar"
        label="Modelo"
        value={usage.data?.modelName ?? usage.data?.model ?? 'nenhum instalado'}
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
    </Section>
  );
}

/** Share of the window, as "42%". */
/** Hover text of the window: who picked it. */
export function contextTitle(u: ContextUsage): string | undefined {
  if (!u.contextAuto) return undefined;
  if (u.runtime === 'cloud') {
    const max = u.modelMaxContext ? ` (${u.modelMaxContext.toLocaleString('pt-BR')} tokens)` : '';
    return `Na nuvem o BURO usa o máximo do modelo${max}, menos o espaço da resposta e uma margem; num modelo pago, até o que o limite de gasto cobre.`;
  }
  return 'Janela de contexto automática: o BURO escolhe pelo modelo';
}

const pctOf = (tokens: number, total: number) => `${Math.round((tokens / Math.max(total, 1)) * 100)}%`;

/** What is compacted, before and after, and the summary/undo controls. */
function Compacted({ u, conversationId }: { u: ContextUsage; conversationId: string }) {
  const qc = useQueryClient();
  const [open, setOpen] = useState(false);
  const c = u.compaction;
  const undo = useMutation({
    mutationFn: (id: string) => api.undoCompaction(conversationId, id),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: ['context'] });
      void qc.invalidateQueries({ queryKey: qk.messages(conversationId) });
    },
  });
  if (!c) return null;
  if (c.cutoff) {
    return (
      <div className="ip-compact">
        <div>
          <strong>Conversa recomeçada</strong>: {c.messageCount} mensagens anteriores fora do contexto, sem resumo.
        </div>
        <div className="ip-compact-actions">
          <button type="button" className="ip-link" disabled={undo.isPending} onClick={() => undo.mutate(c.id)}>
            {undo.isPending ? 'Desfazendo…' : 'Desfazer'}
          </button>
        </div>
        {undo.error && (
          <div className="error-text" role="alert">
            {errorMessage(undo.error)}
          </div>
        )}
      </div>
    );
  }
  const now = u.systemTokens + u.summaryTokens + u.messageTokens;
  return (
    <div className="ip-compact">
      <div>
        <strong>{c.messageCount} mensagens antigas compactadas</strong>
        {c.automatic ? ' (automático)' : ''}: ≈{fmtTokens(c.tokensBefore)} → ≈{fmtTokens(c.tokensAfter)} tokens.
      </div>
      <div>
        Uso sem compactar: {fmtTokens(u.uncompactedTokens)} ({pctOf(u.uncompactedTokens, u.contextWindow)}) · agora:{' '}
        {fmtTokens(now)} ({pctOf(now, u.contextWindow)}).
      </div>
      <div className="ip-compact-actions">
        <button type="button" className="ip-link" onClick={() => setOpen((v) => !v)} aria-expanded={open}>
          {open ? 'Esconder resumo' : 'Ver resumo'}
        </button>
        <button type="button" className="ip-link" disabled={undo.isPending} onClick={() => undo.mutate(c.id)}>
          {undo.isPending ? 'Desfazendo…' : 'Desfazer'}
        </button>
      </div>
      {undo.error && (
        <div className="error-text" role="alert">
          {errorMessage(undo.error)}
        </div>
      )}
      {open && <pre className="ip-summary">{c.summary}</pre>}
    </div>
  );
}

/** One model of the conversation: usage bar, compaction and "Compactar agora". */
function ContextMember({
  u,
  conversationId,
  titled,
  busy,
  result,
  onCompact,
}: {
  u: ContextUsage;
  conversationId: string | null;
  titled: boolean;
  busy: boolean;
  result: CompactResult | undefined;
  onCompact: () => void;
}) {
  const used = u.systemTokens + u.summaryTokens + u.messageTokens;
  const pct = Math.min(100, Math.round((used / Math.max(u.contextWindow, 1)) * 100));
  const segs = contextSegments(u);
  return (
    <div className="ip-member">
      {titled && <div className="ip-member-name">{u.modelName ?? u.model ?? 'Modelo'}</div>}
      <div className="ip-ctx-top">
        <strong>{pct}% usado</strong>
        <span title={contextTitle(u)}>
          {fmtTokens(used)} / {fmtTokens(u.contextWindow)}
          {u.contextAuto ? (u.runtime === 'cloud' ? ' · máximo do modelo' : ' · Automático') : ''}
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
      {conversationId && <Compacted u={u} conversationId={conversationId} />}
      {conversationId && (
        <div className="ip-compact-row">
          <button
            type="button"
            className="ghost-btn small"
            disabled={busy || !u.canCompact}
            title={
              u.canCompact
                ? 'Resume as mensagens antigas com o modelo da conversa; as recentes ficam inteiras'
                : 'Ainda não há mensagens antigas: as recentes ficam sempre inteiras'
            }
            onClick={onCompact}
          >
            <Icon name="bolt" size={13} /> {busy ? 'Compactando…' : 'Compactar agora'}
          </button>
        </div>
      )}
      {result && !result.compacted && result.message && <div className="ip-notes">{result.message}</div>}
      <div className="ip-notes">
        {u.messagesTotal > 0 && (
          <div>
            {u.compaction?.cutoff
              ? `${u.messagesIncluded} mensagens desde o recomeço; as ${u.compaction.messageCount} anteriores ficam de fora.`
              : u.compaction
                ? `${u.messagesIncluded} mensagens recentes inteiras + o resumo de ${u.compaction.messageCount} antigas.`
                : `${u.messagesIncluded} de ${u.messagesTotal} mensagens cabem na janela${
                    u.messagesIncluded < u.messagesTotal ? ' — as mais antigas ficam de fora' : ''
                  }.`}
          </div>
        )}
        <div>
          {u.autoPaused
            ? 'Compactação automática pausada nesta conversa: você desfez a última. "Compactar agora" volta a ligá-la.'
            : `Compacta sozinho quando passar de ${fmtTokens(u.autoCompactAt)} (80% da janela).`}
        </div>
        {u.lastMeasuredPromptTokens !== null && (
          <div>Última resposta: {fmtTokens(u.lastMeasuredPromptTokens)} tokens medidos pelo motor.</div>
        )}
        {u.modelMaxContext !== null && <div>O modelo suporta até {fmtTokens(u.modelMaxContext)} tokens.</div>}
        {u.estimated && <div className="muted">Valores estimados (≈3,5 caracteres por token).</div>}
      </div>
    </div>
  );
}

function Context() {
  const qc = useQueryClient();
  const activeId = useUi((s) => s.activeConversationId);
  const modelOverride = useUi((s) => s.modelOverride);
  const openSettings = useUi((s) => s.openSettings);
  const streaming = useChat((s) => (activeId ? !!s.streams[activeId]?.assistantId : false));
  const [results, setResults] = useState<Record<string, CompactResult>>({});
  useEffect(() => setResults({}), [activeId]);
  const { data, error } = useQuery({
    queryKey: qk.contextMembers(activeId ?? '', modelOverride),
    queryFn: () => api.getConversationContext(activeId, modelOverride),
    refetchInterval: streaming ? 3000 : false,
  });
  const compact = useMutation({
    mutationFn: (member: string | null) => api.compactContext(activeId ?? '', modelOverride, member),
    onSuccess: (rs, member) =>
      setResults((old) => {
        const next = { ...old };
        rs.forEach((r, i) => {
          const key = r.compaction?.member ?? member ?? data?.members[i]?.member ?? 'main';
          next[key] = r;
        });
        return next;
      }),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: ['context'] });
      if (activeId) void qc.invalidateQueries({ queryKey: qk.messages(activeId) });
    },
  });
  if (error)
    return (
      <Section title="Contexto">
        <div className="error-text" role="alert">
          {errorMessage(error)}
        </div>
      </Section>
    );
  if (!data)
    return (
      <Section title="Contexto">
        <div className="muted small">Calculando…</div>
      </Section>
    );
  const many = data.members.length > 1;
  return (
    <Section
      title="Contexto"
      right={
        <span className="ip-head-actions">
          {many && activeId && (
            <button type="button" className="ip-link" disabled={compact.isPending} onClick={() => compact.mutate(null)}>
              Compactar todos
            </button>
          )}
          <button type="button" className="ip-link" onClick={() => openSettings('advanced')}>
            Ajustar
          </button>
        </span>
      }
    >
      {data.members.map((u) => (
        <ContextMember
          key={u.member}
          u={u}
          conversationId={activeId}
          titled={many}
          busy={compact.isPending && (compact.variables === null || compact.variables === u.member)}
          result={results[u.member] ?? results.main}
          onCompact={() => compact.mutate(u.member)}
        />
      ))}
      {compact.error && (
        <div className="error-text" role="alert">
          {errorMessage(compact.error)}
        </div>
      )}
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
          Cada modelo de conversa usa uma placa só: até {formatMemory(data.vramTotal)}.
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
      <Connector status={data} currentModel={usage.data?.runtime === 'llamaCpp' ? (usage.data.model ?? null) : null} />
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
  const [preview, setPreview] = useState<OutputView | null>(null);
  const { data = [] } = useQuery({
    queryKey: qk.outputs(activeId ?? ''),
    queryFn: () => api.listOutputs(activeId),
    enabled: !!activeId,
  });
  const shown = showAll ? data : data.slice(0, 5);
  const run = (p: Promise<unknown>) => {
    setError(null);
    p.catch((e: unknown) => setError(errorMessage(e)));
  };
  return (
    <Section title="Saídas">
      {!activeId || data.length === 0 ? (
        <div className="muted small">
          Códigos, arquivos, imagens, vídeos e áudios que o BURO gerar nesta conversa aparecem aqui, prontos para
          baixar.
        </div>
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
              {o.exists && canPreview(o.fileName) && (
                <button
                  type="button"
                  className="icon-btn tiny"
                  aria-label={`Ver ${o.fileName}`}
                  title="Ver aqui"
                  onClick={() => setPreview(o)}
                >
                  <Icon name="eye" size={14} />
                </button>
              )}
              {o.exists && (
                <button
                  type="button"
                  className="icon-btn tiny"
                  aria-label={`Baixar ${o.fileName}`}
                  title="Baixar (salvar uma cópia)"
                  onClick={() => run(api.saveAssetCopy(o.id, o.fileName))}
                >
                  <Icon name="download" size={14} />
                </button>
              )}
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
      {error && (
        <div className="error-text" role="alert">
          {error}
        </div>
      )}
      {preview && <DocumentPreview output={preview} onClose={() => setPreview(null)} />}
    </Section>
  );
}

/** "Depuração": how the last turns of the conversation were routed, the running one included. */
export function Debug() {
  const activeId = useUi((s) => s.activeConversationId);
  const live = useChat((s) => (activeId ? s.streams[activeId] : undefined));
  const { data: messages = [] } = useQuery<Message[]>({
    queryKey: qk.messages(activeId ?? ''),
    queryFn: () => api.getMessages(activeId ?? ''),
    enabled: !!activeId,
  });
  const [open, setOpen] = useState<string | null>(null);
  const turns = debugTurns(messages);
  const liveRoute =
    live?.route && live.assistantId && !turns.some((t) => t.message.id === live.assistantId) ? live.route : null;
  return (
    <Section title="Depuração" defaultOpen={false}>
      {!activeId || (turns.length === 0 && !liveRoute) ? (
        <div className="ip-notes">Ainda não há respostas roteadas nesta conversa.</div>
      ) : (
        <ul className="debug-turns">
          {liveRoute && (
            <li className="debug-turn live">
              <div className="debug-turn-head">
                <span className="badge local">agora</span> {intentLabel(liveRoute.intent)} ·{' '}
                {SOURCE_LABEL[liveRoute.source]} · {fmtMs(liveRoute.routingMs)}
              </div>
              <RouteDetails route={liveRoute} />
            </li>
          )}
          {turns.map((t) => {
            const expanded = open === t.message.id;
            return (
              <li key={t.message.id} className="debug-turn">
                <button
                  type="button"
                  className="debug-turn-head ip-link"
                  aria-expanded={expanded}
                  onClick={() => setOpen(expanded ? null : t.message.id)}
                >
                  {intentLabel(t.route.intent)} · {SOURCE_LABEL[t.route.source]} · {t.route.confidence}%
                </button>
                {t.question && <div className="debug-turn-q muted">“{t.question}”</div>}
                {expanded && <RouteDetails route={t.route} />}
              </li>
            );
          })}
        </ul>
      )}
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
      <Debug />
    </aside>
  );
}
