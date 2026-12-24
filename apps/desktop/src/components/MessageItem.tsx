import { useEffect, useState, type ReactNode } from 'react';
import type { Message, MessageMeta, SettingsPatch } from '@buro/shared-types';
import { formatUsd } from '../lib/cloud';
import { ExternalLink, webHost } from './ExternalLink';
import { Markdown } from './Markdown';
import { Activity, formatElapsed, messageTime, VerificationBadge } from './Activity';
import { MemorySplitCard } from './MemorySplit';
import { DelegateLocalCard, DelegationBadge } from './Delegation';
import { ImageMessage, InstallCard, useAssetUrl } from './MediaMessages';
import { MediaConfirmCard } from './MediaConfirm';
import { selectDownloadFor, useDownloads, type StreamState } from '../store/ui';
import { DownloadProgress } from './models';
import { Icon } from './Icon';
import { splitThinking } from '../lib/think';
import { formatBytes, formatDuration } from '../lib/format';
import { api, errorMessage } from '../lib/ipc';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { continueChat, qk, sendChat } from '../lib/chat';
import { modelBadge } from '../lib/modelBadge';
import { routeOf } from '../lib/route';
import { useSettingsPatch } from '../lib/settings';
import { planExtras, speedText, wasCut } from '../lib/stats';
import { useUi } from '../store/ui';
import { useCanvas } from '../lib/canvas';
import { DiffView } from './DiffView';
import { ProjectChanges } from './ProjectMenu';
import { AnswerDocuments } from './DocumentPreview';
import { RouteRows } from './RouteInfo';

/** A settings change asked in the chat: nothing changes until the person confirms. */
function AppActionCard({ patch, label }: { patch: SettingsPatch; label: string }) {
  const qc = useQueryClient();
  const save = useSettingsPatch();
  const [state, setState] = useState<'idle' | 'busy' | 'done' | 'no'>('idle');
  const [error, setError] = useState<string | null>(null);
  const apply = async () => {
    setState('busy');
    try {
      await save.mutateAsync(patch);
      void qc.invalidateQueries({ queryKey: ['context'] });
      setState('done');
    } catch (e) {
      setError(errorMessage(e));
      setState('idle');
    }
  };
  if (state === 'done') {
    return (
      <div className="install-done-line">
        <Icon name="check" size={14} /> Feito: {label.charAt(0).toLowerCase() + label.slice(1)}.
      </div>
    );
  }
  if (state === 'no') return <div className="muted small">Ok, nada mudou.</div>;
  return (
    <div className="fix-action">
      <button type="button" className="primary-btn small" disabled={state === 'busy'} onClick={() => void apply()}>
        {label}
      </button>
      <button type="button" className="ghost-btn small" disabled={state === 'busy'} onClick={() => setState('no')}>
        Agora não
      </button>
      {error && (
        <span className="error-text" role="alert">
          {error}
        </span>
      )}
    </div>
  );
}

/** A stronger model for a question this one got wrong: answer again with
 *  it, installing it first when needed. Automatic when allowed. */
function EscalateCard({
  messageId,
  conversationId,
  meta,
}: {
  messageId: string;
  conversationId: string;
  meta: Extract<MessageMeta, { type: 'escalate' }>;
}) {
  const qc = useQueryClient();
  const [state, setState] = useState<'idle' | 'installing' | 'done' | 'no'>('idle');
  const [error, setError] = useState<string | null>(null);
  const download = useDownloads((s) => selectDownloadFor(s.byId, meta.modelRef));
  const upsert = useDownloads((s) => s.upsert);
  const answer = async () => {
    setState('done');
    await sendChat(qc, conversationId, meta.retry, meta.modelRef);
  };
  const go = async () => {
    setError(null);
    try {
      if (meta.installed) return await answer();
      setState('installing');
      upsert(await api.startModelDownload(meta.modelRef, meta.modelId));
    } catch (e) {
      setError(errorMessage(e));
      setState('idle');
    }
  };
  // Installed: answer again right away.
  useEffect(() => {
    if (state === 'installing' && download?.status === 'completed') void answer();
    if (state === 'installing' && download?.status === 'failed') {
      setError(download.error ?? 'O download falhou.');
      setState('idle');
    }
  }, [state, download?.status]); // eslint-disable-line react-hooks/exhaustive-deps
  // Allowed to act alone: once per card (a reload never repeats it).
  useEffect(() => {
    if (!meta.auto) return;
    const key = `buro.escalated.${messageId}`;
    try {
      if (sessionStorage.getItem(key)) return;
      sessionStorage.setItem(key, '1');
    } catch {
      return;
    }
    void go();
  }, []); // eslint-disable-line react-hooks/exhaustive-deps
  if (state === 'no') return <div className="muted small">Ok, continuo com o modelo atual.</div>;
  if (state === 'done') {
    return (
      <div className="install-done-line">
        <Icon name="check" size={14} /> Respondendo de novo com o {meta.modelName}.
      </div>
    );
  }
  if (state === 'installing') {
    return download ? <DownloadProgress d={download} /> : <div className="muted small">Começando o download…</div>;
  }
  return (
    <div className="fix-action">
      <button type="button" className="primary-btn small" onClick={() => void go()}>
        {meta.installed
          ? `Responder de novo com o ${meta.modelName}`
          : `Instalar o ${meta.modelName} (${formatBytes(meta.downloadSize)}) e responder de novo`}
      </button>
      <button type="button" className="ghost-btn small" onClick={() => setState('no')}>
        Agora não
      </button>
      {error && (
        <span className="error-text" role="alert">
          {error}
        </span>
      )}
    </div>
  );
}

/** One-click fix for a skill requirement, then the request runs again. */
function FixAction({ retry, conversationId }: { retry: string; conversationId: string }) {
  const qc = useQueryClient();
  const save = useSettingsPatch();
  const [state, setState] = useState<'idle' | 'busy' | 'done'>('idle');
  const [error, setError] = useState<string | null>(null);
  const go = async () => {
    setState('busy');
    try {
      await save.mutateAsync({ internet: 'full' });
      setState('done');
      await sendChat(qc, conversationId, retry, useUi.getState().modelOverride);
    } catch (e) {
      setError(errorMessage(e));
      setState('idle');
    }
  };
  return (
    <div className="fix-action">
      <button type="button" className="primary-btn small" disabled={state !== 'idle'} onClick={() => void go()}>
        {state === 'done' ? 'Internet Total ligada' : 'Ligar internet Total e continuar'}
      </button>
      {error && (
        <span className="error-text" role="alert">
          {error}
        </span>
      )}
    </div>
  );
}
import { speak, speechSupported, stopSpeaking } from '../lib/speak';

/** Copy / read aloud under a finished answer. */
/** A voice message: plays inline, by itself when it just arrived. */
function AudioMessage({ assetId, autoplay }: { assetId: string; autoplay?: boolean }) {
  const url = useAssetUrl(assetId);
  if (!url.data) return <div className="muted small">Preparando o áudio…</div>;
  return <audio className="voice-message" controls autoPlay={autoplay} src={url.data} />;
}

type VoiceState = 'idle' | 'choosing' | 'installing' | 'speaking' | 'playing';

/** "Ouvir": the system voice, or BURO's natural voice (installed once). The
 *  first click asks which one. */
function useVoice(conversationId: string, messageId: string, text: string) {
  const save = useSettingsPatch();
  const [state, setState] = useState<VoiceState>('idle');
  const [error, setError] = useState<string | null>(null);
  const [audio, setAudio] = useState<HTMLAudioElement | null>(null);
  const stop = () => {
    stopSpeaking();
    audio?.pause();
    setState('idle');
  };
  const playNeural = async () => {
    setState('speaking');
    const id = await api.speakMessage(conversationId, messageId);
    const data = await api.getAssetData(id);
    const a = new Audio(data);
    a.onended = () => setState('idle');
    setAudio(a);
    setState('playing');
    try {
      await a.play();
    } catch {
      // The browser's own reason is in English ("Failed to load because…").
      throw new Error(
        'Não consegui tocar o áudio. Tente de novo; se continuar, escolha a voz do sistema em Configurações → Áudio.',
      );
    }
  };
  const run = async (mode: 'system' | 'neural') => {
    setError(null);
    try {
      if (mode === 'system') {
        if (!speechSupported()) throw new Error('Este computador não tem vozes do sistema.');
        setState('playing');
        speak(text, () => setState('idle'));
        return;
      }
      const st = await api.ttsStatus();
      if (!st.ready) {
        if (!st.supported || !st.recommendedRef) throw new Error('Ainda não há voz natural para este computador.');
        setState('installing');
        await api.startModelDownload(st.recommendedRef, null);
        for (let i = 0; i < 600; i++) {
          await new Promise((r) => setTimeout(r, 1000));
          if ((await api.ttsStatus()).ready) break;
        }
      }
      await playNeural();
    } catch (e) {
      setError(errorMessage(e));
      setState('idle');
    }
  };
  const choose = async (mode: 'system' | 'neural') => {
    try {
      await save.mutateAsync({ speakMode: mode });
    } catch (e) {
      setError(errorMessage(e));
      return;
    }
    await run(mode);
  };
  const click = async () => {
    if (state === 'playing' || state === 'speaking') return stop();
    const s = await api.getSettings();
    if (!s.speakMode) return setState('choosing');
    await run(s.speakMode);
  };
  return { state, error, click, choose, cancelChoice: () => setState('idle') };
}

/** "Regenerar" (last answer only) and "Ramificar daqui", under a message. */
function HistoryActions({
  busy,
  onRegenerate,
  onFork,
}: {
  busy: boolean;
  onRegenerate?: () => void;
  onFork?: () => void;
}) {
  return (
    <>
      {onRegenerate && (
        <button
          type="button"
          className="ghost-btn small"
          disabled={busy}
          onClick={onRegenerate}
          title="Responde de novo à sua última mensagem; esta resposta fica guardada em outra versão"
        >
          <Icon name="sparkle" size={13} /> Regenerar
        </button>
      )}
      {onFork && (
        <button
          type="button"
          className="ghost-btn small"
          onClick={onFork}
          title="Cria uma nova conversa com as mensagens até aqui; esta fica como está"
        >
          <Icon name="copy" size={13} /> Ramificar daqui
        </button>
      )}
    </>
  );
}

/** A message you wrote: "Editar" sends it again (what there was becomes another version). */
function UserMessage({
  message,
  busy,
  keepsEffects,
  onEdit,
  onFork,
}: {
  message: Message;
  busy: boolean;
  keepsEffects: boolean;
  onEdit?: (text: string) => void;
  onFork?: () => void;
}) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(message.content);
  const hasFiles = message.meta?.type === 'attachments' && message.meta.items.length > 0;
  const canSend = !busy && (draft.trim() !== '' || hasFiles);
  const submit = () => {
    if (!canSend || !onEdit) return;
    setEditing(false);
    onEdit(draft);
  };
  return (
    <div className="msg user">
      {message.meta?.type === 'attachments' && (
        <div className="file-chips sent">
          {message.meta.items.map((f) => (
            <span key={f.id} className={`file-chip kind-${f.kind}`} title={f.name}>
              <Icon name={f.kind === 'audio' ? 'mic' : 'file'} size={13} />
              <span className="file-chip-name">{f.name}</span>
            </span>
          ))}
        </div>
      )}
      {message.meta?.type === 'attachments' &&
        message.meta.items.map((f) =>
          f.transcript ? (
            <details key={`t-${f.id}`} className="file-transcript">
              <summary>O que ouvi em {f.name}</summary>
              <p>{f.transcript}</p>
            </details>
          ) : null,
        )}
      {editing ? (
        <div className="msg-edit">
          <textarea
            aria-label="Editar mensagem"
            value={draft}
            autoFocus
            rows={Math.min(10, Math.max(2, draft.split('\n').length))}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape') setEditing(false);
              if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
                e.preventDefault();
                submit();
              }
            }}
          />
          <div className="answer-actions">
            <button type="button" className="primary-btn small" disabled={!canSend} onClick={submit}>
              Enviar
            </button>
            <button type="button" className="ghost-btn small" onClick={() => setEditing(false)}>
              Cancelar
            </button>
            <span className="muted small">O texto de agora e as respostas ficam guardados em outra versão.</span>
          </div>
          {keepsEffects && (
            <div className="muted small">
              Lembretes, tarefas e memórias criados depois desta mensagem continuam salvos; se o novo texto pedir o
              mesmo, eles serão criados de novo. Veja em Tarefas e em Configurações → Memória.
            </div>
          )}
        </div>
      ) : (
        <div className="bubble">{message.content}</div>
      )}
      {!editing && (onEdit || onFork) && (
        <div className="answer-actions">
          {onEdit && (
            <button
              type="button"
              className="ghost-btn small"
              disabled={busy}
              onClick={() => {
                setDraft(message.content);
                setEditing(true);
              }}
            >
              <Icon name="edit" size={13} /> Editar
            </button>
          )}
          <HistoryActions busy={busy} onFork={onFork} />
        </div>
      )}
      {!editing && <MessageTime message={message} />}
    </div>
  );
}

function AnswerActions({
  text,
  conversationId,
  messageId,
  children,
}: {
  text: string;
  conversationId: string;
  messageId: string;
  /** More actions on the same row ("Regenerar", "Ramificar daqui"). */
  children?: ReactNode;
}) {
  const [copied, setCopied] = useState(false);
  const voice = useVoice(conversationId, messageId, text);
  return (
    <div className="answer-actions">
      <button
        type="button"
        className="ghost-btn small"
        onClick={() => {
          void navigator.clipboard.writeText(text).then(() => {
            setCopied(true);
            setTimeout(() => setCopied(false), 1800);
          });
        }}
      >
        <Icon name={copied ? 'check' : 'file'} size={13} /> {copied ? 'Copiado' : 'Copiar'}
      </button>
      <button
        type="button"
        className="ghost-btn small"
        aria-pressed={voice.state === 'playing'}
        disabled={voice.state === 'installing'}
        onClick={() => void voice.click()}
      >
        <Icon name="mic" size={13} />{' '}
        {voice.state === 'installing'
          ? 'Instalando a voz…'
          : voice.state === 'speaking'
            ? 'Preparando…'
            : voice.state === 'playing'
              ? 'Parar'
              : 'Ouvir'}
      </button>
      {voice.state === 'choosing' && (
        <div className="voice-choice" role="dialog" aria-label="Escolher a voz">
          <div className="small">Com qual voz eu falo?</div>
          <button type="button" className="primary-btn small" onClick={() => void voice.choose('neural')}>
            Voz natural do BURO (instala uma vez, ~85 MB)
          </button>
          <button type="button" className="ghost-btn small" onClick={() => void voice.choose('system')}>
            Voz simples do sistema
          </button>
          <button type="button" className="ghost-btn small" onClick={voice.cancelChoice}>
            Cancelar
          </button>
          <div className="muted small">Você pode trocar depois em Configurações → Áudio.</div>
        </div>
      )}
      <button
        type="button"
        className="ghost-btn small"
        title="Abrir esta resposta no Canvas para editar e pedir mudanças"
        onClick={() => {
          useUi.getState().setBrowserOpen(false);
          useCanvas.getState().openWith(conversationId, text);
        }}
      >
        <Icon name="edit" size={13} /> Canvas
      </button>
      {children}
      {voice.error && (
        <span className="error-text" role="alert">
          {voice.error}
        </span>
      )}
    </div>
  );
}
import type { AgentStep, ApprovalRequest } from '@buro/shared-types';

export function StepImage({ id }: { id: string }) {
  const url = useAssetUrl(id);
  if (!url.data) return null;
  return (
    <button type="button" className="step-shot" onClick={() => void api.openOutput(id)} title="Abrir captura">
      <img src={url.data} alt="Captura de tela da página" />
    </button>
  );
}

function AgentSteps({ steps, conversationId }: { steps: AgentStep[]; conversationId: string }) {
  if (steps.length === 0) return null;
  return (
    <>
      <button type="button" className="ghost-btn small" onClick={() => useUi.getState().showActivity(conversationId)}>
        Ver atividade
      </button>
      <ol className="agent-steps">
        {steps.map((s) => (
          <li key={s.stepId} className={s.ok === undefined ? 'running' : s.ok ? 'ok' : 'failed'} title={s.detail}>
            <Icon name={s.ok === undefined ? 'chevronRight' : s.ok ? 'check' : 'info'} size={13} />
            <span>{s.summary}</span>
            {s.images?.map((id) => (
              <StepImage key={id} id={id} />
            ))}
            {s.diff && <DiffView diff={s.diff} />}
          </li>
        ))}
      </ol>
    </>
  );
}

/** Like browser permission prompts, "Autorizar" only works a moment after
 * the card appears, so an Enter meant for the composer cannot approve. */
const APPROVE_DELAY_MS = 1000;

function ApprovalCard({ req }: { req: ApprovalRequest }) {
  const [busy, setBusy] = useState(false);
  const [armed, setArmed] = useState(false);
  useEffect(() => {
    const t = setTimeout(() => setArmed(true), APPROVE_DELAY_MS);
    return () => clearTimeout(t);
  }, []);
  const answer = (a: 'once' | 'conversation' | 'deny') => {
    setBusy(true);
    void api.respondApproval(req.approvalId, a);
  };
  const danger = req.risk === 'DESTRUCTIVE' || req.risk === 'PRIVILEGED';
  return (
    <div className={`approval-card${danger ? ' danger' : ''}`} role="alertdialog" aria-label="Confirmar ação">
      <div className="approval-title">{danger ? 'Confirme esta ação' : 'Posso fazer isto?'}</div>
      {req.afterInjection && (
        <div className="approval-warning">
          Atenção: nesta tarefa a IA leu um texto de fora (página, arquivo, ferramenta ou skill) que pode dar ordens a
          ela. Confira se foi você quem pediu isto.
        </div>
      )}
      <div>{req.summary}</div>
      {req.origin && req.origin !== 'BURO' && <div className="approval-origin">Ferramenta de: {req.origin}</div>}
      <code className="approval-target">{req.target}</code>
      {req.diff && <DiffView diff={req.diff} />}
      <div className="approval-actions">
        <button type="button" className="primary-btn small" disabled={busy || !armed} onClick={() => answer('once')}>
          Autorizar
        </button>
        {req.canAllowConversation && (
          <button
            type="button"
            className="ghost-btn small"
            disabled={busy || !armed}
            onClick={() => answer('conversation')}
          >
            Autorizar nesta conversa
          </button>
        )}
        <button type="button" className="ghost-btn small" disabled={busy} onClick={() => answer('deny')}>
          Negar
        </button>
      </div>
    </div>
  );
}

interface Props {
  message: Message;
  /** Live text while streaming (overrides stored content). */
  liveText?: string;
  streaming?: boolean;
  showDetails: boolean;
  /** Stream state of the conversation (for progress of long jobs). */
  stream?: StreamState;
  /** Guru: which model of the team wrote this ("@qwen · Qwen3 8B · local"). */
  author?: string;
  /** The conversation is answering: history actions wait. */
  historyBusy?: boolean;
  /** "Regenerar" (only on the last answer). */
  onRegenerate?: () => void;
  /** "Editar" (only on your messages). */
  onEdit?: (text: string) => void;
  /** Messages after this one created tasks, reminders or memories (they are not undone by "Editar"). */
  editKeepsEffects?: boolean;
  /** "Ramificar daqui". */
  onFork?: () => void;
}

function Thinking({ text, open }: { text: string; open: boolean }) {
  const [expanded, setExpanded] = useState(false);
  if (!text) return null;
  return (
    <div className="thinking">
      <button type="button" className="thinking-toggle" aria-expanded={expanded} onClick={() => setExpanded((v) => !v)}>
        <Icon name={expanded ? 'chevronDown' : 'chevronRight'} size={14} />
        {open ? 'Pensando…' : 'Raciocínio'}
      </button>
      {expanded && <div className="thinking-body">{text}</div>}
    </div>
  );
}

/** The size limit ended the answer: says so and, on the last answer, offers the rest. */
function CutAnswer({ message, busy, canContinue }: { message: Message; busy: boolean; canContinue: boolean }) {
  const qc = useQueryClient();
  return (
    <div className="msg-flag cut">
      A resposta foi cortada pelo limite de tamanho.
      {canContinue && (
        <button
          type="button"
          className="ghost-btn small"
          disabled={busy}
          onClick={() => void continueChat(qc, message, useUi.getState().modelOverride)}
        >
          Continuar
        </button>
      )}
    </div>
  );
}

/** How much of the current step is done, in percent, when the backend counts it. */
function progressPercent(stream: StreamState | undefined): number | null {
  const { current, total } = stream?.progress ?? {};
  return current != null && total ? Math.min(100, Math.round((100 * current) / total)) : null;
}

/** "Gemma 3 12B · LOCAL" above an answer: which model wrote it, always shown. */
function ModelLine({
  model,
  locality,
  runtime,
}: {
  model?: string | null;
  locality?: 'LOCAL' | 'CLOUD' | null;
  runtime?: string | null;
}) {
  const { data: installed } = useQuery({ queryKey: qk.installed, queryFn: api.listInstalledModels });
  const info = modelBadge(model, { locality, runtime }, installed ?? []);
  if (!info) return null;
  return (
    <div className="msg-author msg-model" title={model ?? undefined}>
      {info.name}{' '}
      {info.cloud ? <span className="badge cloud">☁ NUVEM</span> : <span className="badge local">LOCAL</span>}
    </div>
  );
}

function Details({ message }: { message: Message }) {
  const e = message.execution;
  if (!e) return null;
  const speed = speedText(message, e);
  const { engine } = planExtras(e.plan);
  const route = routeOf(message);
  return (
    <dl className="msg-details">
      {e.model && (
        <>
          <dt>Modelo</dt>
          <dd>{e.model}</dd>
        </>
      )}
      {e.runtime && (
        <>
          <dt>Runtime</dt>
          <dd>{e.runtime}</dd>
        </>
      )}
      {engine && (
        <>
          <dt>Motor</dt>
          <dd>{engine}</dd>
        </>
      )}
      <dt>Execução</dt>
      <dd>
        {e.locality === 'LOCAL' ? (
          <span className="badge local">LOCAL</span>
        ) : (
          <span className="badge cloud">☁ NUVEM</span>
        )}
      </dd>
      {e.locality === 'CLOUD' && (
        <>
          <dt>Custo</dt>
          <dd>{e.costUsd != null ? `≈ ${formatUsd(e.costUsd)}` : 'pelo plano do provedor'}</dd>
        </>
      )}
      {e.completionTokens !== null && (
        <>
          <dt>Tokens</dt>
          <dd>
            {e.promptTokens ?? '—'} entrada · {e.completionTokens} saída
          </dd>
        </>
      )}
      {speed && (
        <>
          <dt>Velocidade</dt>
          <dd>{speed}</dd>
        </>
      )}
      <dt>Latência</dt>
      <dd>
        {formatDuration(e.latencyMs)}
        {e.firstTokenMs !== null ? ` (primeiro token ${formatDuration(e.firstTokenMs)})` : ''}
      </dd>
      {e.error && (
        <>
          <dt>Erro</dt>
          <dd>{e.error}</dd>
        </>
      )}
      {route && <RouteRows route={route} />}
    </dl>
  );
}

/** The "Contexto compactado" line: progress while it runs, then the summary and undo. */
function CompactionLine({
  conversationId,
  meta,
}: {
  conversationId: string;
  meta: Extract<MessageMeta, { type: 'compaction' }>;
}) {
  const qc = useQueryClient();
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (meta.status === 'running') {
    return <Activity label={meta.progress || 'Resumindo as mensagens antigas'} since={null} />;
  }
  // A cutoff ("Começar do zero aqui") has no summary, only the undo.
  const cutoff = meta.cutoff === true;
  if ((!meta.summary && !cutoff) || !meta.compactionId) return null;
  const id = meta.compactionId;
  const undo = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.undoCompaction(conversationId, id);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
      void qc.invalidateQueries({ queryKey: qk.messages(conversationId) });
      void qc.invalidateQueries({ queryKey: ['context'] });
    }
  };
  return (
    <div className="compaction-line">
      <div className="compaction-actions">
        {!cutoff && (
          <button type="button" className="ip-link" onClick={() => setOpen((v) => !v)} aria-expanded={open}>
            {open ? 'Esconder resumo' : 'Ver resumo'}
          </button>
        )}
        {meta.status === 'active' && (
          <button type="button" className="ip-link" disabled={busy} onClick={() => void undo()}>
            {busy ? 'Desfazendo…' : 'Desfazer'}
          </button>
        )}
        {meta.status === 'superseded' && <span className="muted">Substituído por uma compactação mais nova.</span>}
        {!cutoff && meta.tokensBefore !== undefined && meta.tokensAfter !== undefined && (
          <span className="muted">
            ≈{meta.tokensBefore.toLocaleString('pt-BR')} → ≈{meta.tokensAfter.toLocaleString('pt-BR')} tokens
          </span>
        )}
      </div>
      {error && (
        <div className="error-text" role="alert">
          {error}
        </div>
      )}
      {open && <pre className="compaction-summary">{meta.summary}</pre>}
    </div>
  );
}

export function MessageItem({
  message,
  liveText,
  streaming,
  showDetails,
  stream,
  author,
  historyBusy = false,
  onRegenerate,
  onEdit,
  editKeepsEffects = false,
  onFork,
}: Props) {
  const meta = message.meta;
  const history = !streaming && (onRegenerate || onFork) && (
    <HistoryActions busy={historyBusy} onRegenerate={onRegenerate} onFork={onFork} />
  );
  if (meta?.type === 'memorySplit') {
    return <MemorySplitCard message={message} meta={meta} />;
  }
  if (meta?.type === 'installRequired') {
    return <InstallCard message={message} meta={meta} />;
  }
  if (meta?.type === 'delegateLocal') {
    return <DelegateLocalCard message={message} meta={meta} />;
  }
  if (meta?.type === 'confirmMedia') {
    return <MediaConfirmCard message={message} meta={meta} busy={historyBusy} />;
  }
  if (meta?.type === 'image' || meta?.type === 'video') {
    const card = (
      <ImageMessage message={message} meta={meta} stream={stream} showDetails={showDetails} busy={historyBusy} />
    );
    if (!history || meta.status === 'generating') return card;
    return (
      <>
        {card}
        <div className="answer-actions history-row">{history}</div>
      </>
    );
  }
  if (message.role === 'user') {
    return (
      <UserMessage
        message={message}
        busy={historyBusy}
        keepsEffects={editKeepsEffects}
        onEdit={onEdit}
        onFork={onFork}
      />
    );
  }
  if (message.role === 'notice') {
    return (
      <div className="msg notice">
        <Icon name="info" size={16} />
        <div className="notice-body">
          <Markdown text={message.content} />
          {meta?.type === 'fix' && <FixAction retry={meta.retry} conversationId={message.conversationId} />}
          {meta?.type === 'appAction' && <AppActionCard patch={meta.patch} label={meta.label} />}
          {meta?.type === 'escalate' && (
            <EscalateCard messageId={message.id} conversationId={message.conversationId} meta={meta} />
          )}
          {meta?.type === 'audio' && <AudioMessage assetId={meta.assetId} autoplay={meta.autoplay} />}
          {meta?.type === 'compaction' && <CompactionLine conversationId={message.conversationId} meta={meta} />}
          {meta?.type === 'task' && (
            <button type="button" className="ghost-btn small" onClick={() => useUi.getState().openSettings('tasks')}>
              <Icon name="bolt" size={13} /> Ver tarefas
            </button>
          )}
          {meta?.type === 'browser' && (
            <button type="button" className="ghost-btn small" onClick={() => useUi.getState().setBrowserOpen(true)}>
              <Icon name="globe" size={13} /> Mostrar navegador
            </button>
          )}
          {history && <div className="answer-actions">{history}</div>}
        </div>
      </div>
    );
  }
  const content = liveText ?? message.content;
  const { thinking, answer, thinkingOpen } = splitThinking(content);
  return (
    <div className="msg assistant">
      {author ? (
        <div className="msg-author">{author}</div>
      ) : streaming ? (
        <ModelLine model={stream?.model} runtime={stream?.runtime} />
      ) : (
        <ModelLine model={message.execution?.model} locality={message.execution?.locality} />
      )}
      {streaming && stream ? (
        <AgentSteps steps={stream.steps} conversationId={message.conversationId} />
      ) : (
        meta?.type === 'agent' && <AgentSteps steps={meta.steps} conversationId={message.conversationId} />
      )}
      {!streaming && meta?.type === 'agent' && (
        <>
          {meta.verification && <VerificationBadge result={meta.verification} />}
          <AnswerDocuments conversationId={message.conversationId} messageId={message.id} />
          <ProjectChanges conversationId={message.conversationId} messageId={message.id} />
        </>
      )}
      {streaming && stream?.approval && <ApprovalCard req={stream.approval} />}
      {(!streaming || answer) && <Thinking text={thinking} open={false} />}
      {streaming && !answer && stream && stream.doneStages.length > 0 && (
        <ul className="stages-done" aria-label="Etapas concluídas">
          {stream.doneStages.map((st, i) => (
            <li key={i}>
              <Icon name="check" size={13} /> {st.label}
              <span className="activity-time">{formatElapsed(st.ms)}</span>
            </li>
          ))}
        </ul>
      )}
      {streaming && !answer && (
        <Activity
          label={stream?.progress?.label || (thinkingOpen || thinking ? 'Pensando' : 'Preparando a resposta')}
          since={stream?.progressAt ?? stream?.startedAt ?? null}
          percent={progressPercent(stream)}
        />
      )}
      {answer && <Markdown text={answer} live={streaming} />}
      {streaming && answer && <span className="cursor" aria-hidden="true" />}
      {!streaming && message.status === 'complete' && wasCut(message.execution) && (
        // Without a word of answer (it was all reasoning) there is nothing
        // to continue; "Regenerar" stays. After a newer message, only the note.
        <CutAnswer message={message} busy={historyBusy} canContinue={!!answer && !!onRegenerate} />
      )}
      {!streaming && message.status === 'cancelled' && <div className="msg-flag">Resposta interrompida</div>}
      {!streaming && message.status === 'error' && (
        <div className="msg-flag error">
          {/rate limited by the provider|\b429\b/i.test(
            message.execution?.error ?? (meta?.type === 'agent' ? (meta.error ?? '') : ''),
          )
            ? 'O provedor atingiu o limite de requisições (HTTP 429). Aguarde ou escolha outro modelo.'
            : 'A resposta falhou'}
        </div>
      )}
      {meta?.type === 'answer' && meta.sources.length > 0 && !streaming && (
        <div className="sources">
          <div className="sources-title">
            <Icon name="globe" size={13} /> Fontes
          </div>
          <ol>
            {meta.sources.map((s) => (
              <li key={s.index} title={s.url}>
                <span className="source-idx">{s.index}</span>
                <ExternalLink url={s.url} text={s.title} className="source-title">
                  {s.title}
                </ExternalLink>
                <span className="source-host">{webHost(s.url)?.replace(/^www\./, '') ?? s.url}</span>
              </li>
            ))}
          </ol>
        </div>
      )}
      {meta?.type === 'answer' && !streaming && (meta.files?.length ?? 0) > 0 && (
        <div className="answer-files">
          {meta.files?.map((f) => (
            <span key={f.assetId} className="file-chip">
              <Icon name="file" size={13} />
              <span className="file-chip-name">{f.name}</span>
              <button type="button" className="ghost-btn small" onClick={() => void api.openOutput(f.assetId)}>
                Abrir
              </button>
              <button type="button" className="ghost-btn small" onClick={() => void api.revealOutput(f.assetId)}>
                Pasta
              </button>
            </span>
          ))}
        </div>
      )}
      {meta?.type === 'agent' && meta.delegation && meta.delegation.verdict !== 'running' && !streaming && (
        <DelegationBadge message={message} delegation={meta.delegation} />
      )}
      {meta?.type === 'answer' && meta.skill && !streaming && (
        <div className="skill-tag muted small">
          <Icon name="bolt" size={12} /> Skill: {meta.skill}
        </div>
      )}
      {!streaming && answer && message.status === 'complete' ? (
        <AnswerActions text={answer} conversationId={message.conversationId} messageId={message.id}>
          {history}
        </AnswerActions>
      ) : (
        history && <div className="answer-actions">{history}</div>
      )}
      {!streaming && <MessageTime message={message} />}
      {showDetails && !streaming && <Details message={message} />}
    </div>
  );
}

/** "14:32" under your message; "14:32 · 12 s" (time to answer) under an answer. */
function MessageTime({ message }: { message: Message }) {
  const latency = message.role === 'assistant' ? message.execution?.latencyMs : null;
  const text = messageTime(message.createdAt, latency);
  if (!text) return null;
  const full = new Date(message.createdAt).toLocaleString('pt-BR');
  return (
    <div
      className="msg-time"
      title={latency != null ? `Enviada em ${full}; respondeu em ${formatElapsed(latency)}` : full}
    >
      {text}
    </div>
  );
}
