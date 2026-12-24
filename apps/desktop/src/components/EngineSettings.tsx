import { useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { EngineProgress, EngineView, RuntimeStatus } from '@buro/shared-types';
import { api, ENGINE_EVENT, errorMessage } from '../lib/ipc';
import { formatBytes } from '../lib/format';

export const engineKey = ['engine-status'] as const;

function useEngineProgress(active: boolean): EngineProgress | null {
  const [p, setP] = useState<EngineProgress | null>(null);
  useEffect(() => {
    if (!active) {
      setP(null);
      return;
    }
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<EngineProgress>(ENGINE_EVENT, (e) => setP(e.payload)).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [active]);
  return p;
}

export function progressText(p: EngineProgress | null): string {
  if (!p || p.total === 0) return 'Preparando…';
  if (p.done >= p.total) return 'Conferindo e testando o motor novo…';
  const pct = Math.min(100, Math.round((p.done / p.total) * 100));
  return `Baixando… ${pct}% (${formatBytes(p.done)} de ${formatBytes(p.total)})`;
}

/**
 * Configurações → Avançado → Motor de IA: the version and variant that run,
 * "Procurar versão nova", switching variant and going back.
 */
export function EngineSettings({ runtime }: { runtime: RuntimeStatus | undefined }) {
  const qc = useQueryClient();
  const status = useQuery({ queryKey: engineKey, queryFn: api.engineStatus });
  const check = useMutation({ mutationFn: api.checkEngineUpdate });
  const done = (v: EngineView) => {
    qc.setQueryData(engineKey, v);
    void qc.invalidateQueries({ queryKey: ['runtimes'] });
    check.reset();
  };
  const install = useMutation({
    mutationFn: (v: { variant: string; latest: boolean }) => api.installEngine(v.variant, v.latest),
    onSuccess: done,
  });
  const back = useMutation({ mutationFn: api.rollbackEngine, onSuccess: done });
  const progress = useEngineProgress(install.isPending);
  const [chosen, setChosen] = useState('');
  const s = status.data;
  const current = s?.variants.find((v) => v.current);
  const busy = install.isPending || back.isPending;
  const err = install.error ?? back.error ?? check.error ?? status.error;
  const target = chosen || current?.id || '';

  return (
    <div className="engine-card">
      <div className="installed-row">
        <div>
          <div className="model-name">Motor do BURO (llama.cpp, embutido)</div>
          <div className="model-desc">
            {runtime?.running
              ? `Em execução · ${runtime.version ?? ''}`
              : s?.installed
                ? `Instalado · ${s.tag}${current ? ` (${current.label})` : ''} · inicia com a primeira mensagem`
                : 'Instalado junto com o primeiro modelo'}
          </div>
        </div>
      </div>
      {s?.installed && (
        <>
          <div className="engine-row">
            <button
              type="button"
              className="ghost-btn small"
              disabled={busy || check.isPending}
              onClick={() => check.mutate()}
            >
              {check.isPending ? 'Procurando…' : 'Procurar versão nova do motor'}
            </button>
            {check.data && !check.data.newer && (
              <span className="muted small">O motor já é o mais novo ({check.data.current}).</span>
            )}
          </div>
          {check.data?.newer && current && (
            <div className="notice-card engine-update">
              <div>
                <strong>llama.cpp {check.data.latest}</strong> está disponível (você usa a {check.data.current}).
                {check.data.size > 0 && ` Download de ${formatBytes(check.data.size)}.`}
              </div>
              <div className="muted small">
                Cada arquivo é conferido pelo código (sha256) publicado pelo GitHub e o motor novo só passa a valer se
                abrir neste computador. A versão atual fica guardada para voltar.
              </div>
              <button
                type="button"
                className="primary-btn small"
                disabled={busy}
                onClick={() => install.mutate({ variant: current.id, latest: true })}
              >
                Atualizar o motor para {check.data.latest}
              </button>
            </div>
          )}
          <div className="field-row">
            <label className="field-label" htmlFor="engine-variant">
              Tipo do motor
            </label>
            <select
              id="engine-variant"
              className="text-input small"
              value={target}
              disabled={busy}
              onChange={(e) => setChosen(e.target.value)}
            >
              {s.variants.map((v) => (
                <option key={v.id} value={v.id}>
                  {v.label}
                  {v.recommended ? ' (recomendado)' : ''}
                  {v.current ? ' · em uso' : ''}
                </option>
              ))}
            </select>
            <button
              type="button"
              className="ghost-btn small"
              disabled={busy || !target || target === current?.id}
              onClick={() => install.mutate({ variant: target, latest: false })}
            >
              Trocar
            </button>
          </div>
          <p className="field-help">
            {s.variants.find((v) => v.id === target)?.help}
            {target !== current?.id &&
              ` · download de ${formatBytes(s.variants.find((v) => v.id === target)?.size ?? 0)} (versão ${s.pinnedTag})`}
          </p>
          {s.previous && (
            <div className="engine-row">
              <button type="button" className="ghost-btn small" disabled={busy} onClick={() => back.mutate()}>
                Voltar para a versão anterior
              </button>
              <span className="muted small">{s.previous}</span>
            </div>
          )}
          {install.isPending && <div className="muted small">{progressText(progress)}</div>}
          {back.isPending && <div className="muted small">Voltando…</div>}
        </>
      )}
      {err && (
        <div className="error-text" role="alert">
          {errorMessage(err)}
        </div>
      )}
    </div>
  );
}

/** "Pacotes instalados": every engine BURO uses, its version and where its updates come from. */
export function Packages() {
  const { data = [] } = useQuery({ queryKey: ['packages'], queryFn: api.listPackages });
  return (
    <>
      <h3 className="sub">Pacotes instalados</h3>
      <ul className="api-models">
        {(data ?? []).map((p) => (
          <li key={p.name}>
            <b>{p.name}</b> <code>{p.version}</code>{' '}
            <span className="muted small">
              {p.purpose} · {p.installed ? 'instalado' : 'baixa no primeiro uso'} ·{' '}
              {p.ownUpdate ? 'atualize acima' : 'a versão vem com o BURO'}
            </span>
          </li>
        ))}
      </ul>
    </>
  );
}
