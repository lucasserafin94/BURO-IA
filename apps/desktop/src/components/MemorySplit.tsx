import { useState } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import type { Message, MessageMeta } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { formatBytes } from '../lib/format';
import { Icon } from './Icon';
import { Markdown } from './Markdown';

type SplitMeta = Extract<MessageMeta, { type: 'memorySplit' }>;

/** Rough, honest speed hint for a GPU share. */
export function speedHint(gpuPercent: number): string {
  if (gpuPercent >= 100) return 'Velocidade máxima (só placa de vídeo)';
  if (gpuPercent >= 85) return 'Um pouco mais lento';
  if (gpuPercent >= 60) return 'Mais lento';
  if (gpuPercent >= 30) return 'Bem mais lento';
  return 'Muito lento (quase tudo na RAM)';
}

/** Two-tone bar: GPU share vs RAM share. */
export function SplitBar({ gpuPercent }: { gpuPercent: number }) {
  return (
    <div className="split-bar" aria-hidden="true">
      <span className="split-gpu" style={{ width: `${gpuPercent}%` }} />
      <span className="split-ram" style={{ width: `${100 - gpuPercent}%` }} />
    </div>
  );
}

/** Slider choosing how much of a model stays on the GPU. */
export function SplitSlider({
  value,
  max,
  onChange,
  neededBytes,
}: {
  value: number;
  max: number;
  onChange: (v: number) => void;
  neededBytes?: number;
}) {
  const gpuBytes = neededBytes ? (neededBytes * value) / 100 : null;
  return (
    <div className="split-slider">
      <SplitBar gpuPercent={value} />
      <div className="split-legend">
        <span>
          <i className="dot-gpu" /> Placa de vídeo {value}%{gpuBytes !== null ? ` · ${formatBytes(gpuBytes)}` : ''}
        </span>
        <span>
          <i className="dot-ram" /> RAM {100 - value}%
          {neededBytes ? ` · ${formatBytes(neededBytes - (gpuBytes ?? 0))}` : ''}
        </span>
      </div>
      <input
        type="range"
        min={5}
        max={Math.max(5, max)}
        step={1}
        value={value}
        onChange={(e) => onChange(Number(e.target.value))}
        aria-label="Porcentagem do modelo na placa de vídeo"
      />
      <div className="split-hint">{speedHint(value)}</div>
    </div>
  );
}

/** "This model doesn't fit in VRAM — use RAM too?" card in the chat. */
export function MemorySplitCard({ message, meta }: { message: Message; meta: SplitMeta }) {
  const qc = useQueryClient();
  const [pct, setPct] = useState(meta.suggestedPercent);
  const [error, setError] = useState<string | null>(null);
  const resolve = useMutation({
    mutationFn: (neverAsk: boolean) => api.resolveMemorySplit(meta.pendingId, meta.model, pct, neverAsk),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: qk.settings });
      void qc.invalidateQueries({ queryKey: ['memory'] });
    },
    onError: (e) => setError(errorMessage(e)),
  });
  const decline = useMutation({
    mutationFn: (always: boolean) => api.declineMemorySplit(meta.pendingId, always),
    onSuccess: () => void qc.invalidateQueries({ queryKey: qk.settings }),
    onError: (e) => setError(errorMessage(e)),
  });
  const declined = meta.status === 'declined' || decline.isSuccess;
  const done = meta.status === 'resumed' || resolve.isSuccess;
  const busy = resolve.isPending || decline.isPending;
  return (
    <div className="msg notice install-card">
      <Icon name="chip" size={16} />
      <div className="install-body">
        <Markdown text={message.content} />
        <div className="split-facts">
          <span>Modelo: {meta.model}</span>
          <span>Precisa de ≈ {formatBytes(meta.neededBytes)}</span>
          <span>Livre na placa de vídeo: {formatBytes(meta.vramBytes)}</span>
          <span>RAM livre: {formatBytes(meta.ramAvailable)}</span>
        </div>
        {meta.status === 'branched' ? (
          <div className="install-done-line muted-line">
            Este pedido ficou na conversa original. Para fazê-lo aqui, envie a mensagem de novo.
          </div>
        ) : declined ? (
          <div className="install-done-line muted-line">Sem RAM: o pedido foi cancelado.</div>
        ) : done ? (
          <div className="install-done-line">
            <Icon name="check" size={14} /> Usando {meta.chosenPercent ?? pct}% na placa de vídeo e o resto na RAM.
          </div>
        ) : (
          <>
            <SplitSlider value={pct} max={meta.suggestedPercent} onChange={setPct} neededBytes={meta.neededBytes} />
            <div className="install-actions">
              <button type="button" className="primary-btn" disabled={busy} onClick={() => resolve.mutate(false)}>
                Usar RAM também e continuar
              </button>
              <button
                type="button"
                className="ghost-btn"
                disabled={busy}
                onClick={() => resolve.mutate(true)}
                title="Não perguntar de novo: usar a RAM sempre que precisar"
              >
                Sempre usar RAM se precisar
              </button>
              <button
                type="button"
                className="ghost-btn"
                disabled={busy}
                onClick={() => decline.mutate(false)}
                title="Não colocar nada na RAM e sugerir um modelo que caiba na placa de vídeo"
              >
                Não usar RAM
              </button>
            </div>
          </>
        )}
        {error && (
          <div className="error-text" role="alert">
            {error}
          </div>
        )}
      </div>
    </div>
  );
}
