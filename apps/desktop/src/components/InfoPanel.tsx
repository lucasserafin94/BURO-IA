import { useState, type ReactNode } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { ContextUsage } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { formatBytes, formatMemory } from '../lib/format';
import { useChat, useUi } from '../store/ui';
import { Icon } from './Icon';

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
          ollama?.running
            ? `Ollama ${ollama.version ?? ''}`.trim()
            : ollama?.installed
              ? 'Ollama parado'
              : 'Não instalado'
        }
        action={
          ollama && !ollama.running ? (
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

function Memory() {
  const qc = useQueryClient();
  const loaded = useQuery({ queryKey: qk.loaded, queryFn: api.getLoadedModels, refetchInterval: 5000 });
  const hw = useQuery({ queryKey: qk.hardware, queryFn: () => api.getHardwareProfile(false) });
  const gpu = hw.data?.profile.gpus.find((g) => !g.integrated && g.vramTotal);
  const unload = useMutation({
    mutationFn: api.unloadModel,
    onSettled: () => qc.invalidateQueries({ queryKey: qk.loaded }),
  });
  const models = loaded.data ?? [];
  const vramUsed = models.reduce((a, m) => a + m.sizeVram, 0);
  return (
    <Section title="Memória">
      {gpu?.vramTotal ? (
        <>
          <div className="ip-ctx-top">
            <span>Placa de vídeo</span>
            <span>
              {formatBytes(vramUsed)} / {formatMemory(gpu.vramTotal)}
            </span>
          </div>
          <div className="ip-bar">
            <span
              className="ip-seg seg-messages"
              style={{ width: `${Math.min(100, (vramUsed / gpu.vramTotal) * 100)}%` }}
            />
          </div>
        </>
      ) : null}
      {models.length === 0 && (
        <div className="muted small">Nenhum modelo carregado. Eles são carregados quando você conversa.</div>
      )}
      {models.map((m) => (
        <div key={m.name} className="ip-row">
          <Icon name="bolt" size={16} />
          <span className="ip-label">{m.name}</span>
          <span className="ip-value">{formatBytes(m.size)}</span>
          <button type="button" className="ip-link" onClick={() => unload.mutate(m.name)} disabled={unload.isPending}>
            Liberar
          </button>
        </div>
      ))}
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
