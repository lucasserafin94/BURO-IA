import { useEffect, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { api, errorMessage } from '../lib/ipc';
import {
  listVoices,
  preferredRate,
  preferredVoiceName,
  setPreferredRate,
  setPreferredVoice,
  speak,
  speechSupported,
  stopSpeaking,
  voicesReady,
} from '../lib/speak';
import { Icon } from './Icon';

const memoriesKey = ['memories'] as const;

/** Long-term memory: what BURO keeps across conversations. */
export function MemorySettings() {
  const qc = useQueryClient();
  const { data = [], error } = useQuery({ queryKey: memoriesKey, queryFn: api.listMemories });
  const [draft, setDraft] = useState('');
  const add = useMutation({
    mutationFn: api.addMemory,
    onSuccess: () => {
      setDraft('');
      void qc.invalidateQueries({ queryKey: memoriesKey });
    },
  });
  const remove = useMutation({
    mutationFn: api.deleteMemory,
    onSuccess: () => void qc.invalidateQueries({ queryKey: memoriesKey }),
  });
  return (
    <div className="settings-body">
      <h2>Memória</h2>
      <p className="field-help">
        Fatos que você pediu para o BURO lembrar em todas as conversas. Na conversa, diga &quot;lembre que…&quot; para
        guardar ou &quot;esqueça que…&quot; para apagar. Fica só neste computador; nada é guardado sem você pedir.
      </p>
      <form
        className="memory-add"
        onSubmit={(e) => {
          e.preventDefault();
          if (draft.trim()) add.mutate(draft);
        }}
      >
        <input
          type="text"
          value={draft}
          maxLength={500}
          placeholder="Ex.: Meu nome é Lucas e prefiro respostas curtas"
          onChange={(e) => setDraft(e.target.value)}
          aria-label="Novo item de memória"
        />
        <button type="submit" className="primary-btn small" disabled={!draft.trim() || add.isPending}>
          Guardar
        </button>
      </form>
      {add.error && <div className="error-text">{errorMessage(add.error)}</div>}
      {error && <div className="error-text">{errorMessage(error)}</div>}
      {data.length === 0 ? (
        <div className="muted small">Nada guardado ainda.</div>
      ) : (
        <ul className="memory-list">
          {data.map((m) => (
            <li key={m.id}>
              <span>{m.content}</span>
              <span className="muted small">{new Date(m.createdAt).toLocaleDateString('pt-BR')}</span>
              <button
                type="button"
                className="icon-btn"
                aria-label={`Apagar: ${m.content}`}
                onClick={() => remove.mutate(m.id)}
              >
                <Icon name="x" size={14} />
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

const DECISION_LABEL: Record<string, string> = {
  allowed: 'automático',
  approved_by_user: 'você autorizou',
  denied_by_user: 'você negou',
  denied_by_policy: 'bloqueado',
};

const ACTION_LABEL: Record<string, string> = {
  FilesystemRead: 'Ler arquivos',
  FilesystemWrite: 'Criar/alterar arquivo',
  FilesystemDelete: 'Apagar (Lixeira)',
  ShellExecute: 'Comando no terminal',
  NetworkInternet: 'Pesquisa na web',
  BrowserNavigate: 'Abrir página',
};

/** What the agent can do, how it is protected, and what it did. */
export function AgentSettings() {
  const { data = [], error } = useQuery({
    queryKey: ['audit'],
    queryFn: () => api.listAuditLog(100),
  });
  const agent = data.filter((e) => e.actor === 'agent' && e.action in ACTION_LABEL);
  return (
    <div className="settings-body">
      <h2>Agente no computador</h2>
      <p className="field-help">
        Peça na conversa, por exemplo &quot;liste os arquivos da pasta Downloads&quot; ou &quot;rode o comando
        ipconfig&quot;. O agente usa um modelo local com suporte a ferramentas e cada ação passa pelo motor de
        permissões:
      </p>
      <ul className="agent-rules">
        <li>
          <b>Ler arquivos</b>: automático, exceto pastas do sistema e de senhas/chaves (sempre bloqueadas).
        </li>
        <li>
          <b>Criar ou alterar arquivos, rodar comandos</b>: pede sua autorização (uma vez ou para a conversa).
        </li>
        <li>
          <b>Apagar</b>: pede toda vez e manda para a Lixeira.
        </li>
        <li>
          <b>Internet</b>: segue o botão do globo (desligada, limitada ou total).
        </li>
      </ul>
      <h3 className="sub">Atividade recente</h3>
      {error && <div className="error-text">{errorMessage(error)}</div>}
      {agent.length === 0 ? (
        <div className="muted small">O agente ainda não fez nada.</div>
      ) : (
        <table className="audit-table">
          <tbody>
            {agent.map((e) => (
              <tr key={e.id}>
                <td className="muted small">{new Date(e.at).toLocaleString('pt-BR')}</td>
                <td>{ACTION_LABEL[e.action] ?? e.action}</td>
                <td className="audit-target" title={e.target ?? ''}>
                  {e.target}
                </td>
                <td className={`audit-decision ${e.decision}`}>{DECISION_LABEL[e.decision] ?? e.decision}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}

/** Voice input status and read-aloud preferences. */
export function AudioSettings() {
  const speech = useQuery({ queryKey: ['speech-status'], queryFn: api.getSpeechStatus });
  const [voices, setVoices] = useState<SpeechSynthesisVoice[]>(() => listVoices());
  const [voice, setVoice] = useState(preferredVoiceName() ?? '');
  const [rate, setRate] = useState(preferredRate());
  const [testing, setTesting] = useState(false);
  useEffect(() => {
    void voicesReady().then(setVoices);
    return () => stopSpeaking();
  }, []);
  return (
    <div className="settings-body">
      <h2>Áudio</h2>
      <h3 className="sub">Voz para texto</h3>
      <p className="field-help">
        {speech.data?.ready
          ? 'Pronto: clique no microfone da caixa de mensagem para ditar. A transcrição é feita neste computador.'
          : speech.data?.supported
            ? 'O modelo de voz é instalado no primeiro clique no microfone.'
            : 'A transcrição de voz não está disponível neste sistema.'}
      </p>
      <h3 className="sub">Ler respostas em voz alta</h3>
      {!speechSupported() || voices.length === 0 ? (
        <p className="field-help">Nenhuma voz do sistema foi encontrada neste computador.</p>
      ) : (
        <>
          <p className="field-help">
            Use o botão <b>Ouvir</b> embaixo de cada resposta. As vozes são as do sistema; nada sai do computador.
          </p>
          <div className="field">
            <div className="field-label">Voz</div>
            <select
              value={voice}
              onChange={(e) => {
                setVoice(e.target.value);
                setPreferredVoice(e.target.value);
              }}
            >
              <option value="">Automática</option>
              {voices.map((v) => (
                <option key={v.name} value={v.name}>
                  {v.name} ({v.lang})
                </option>
              ))}
            </select>
          </div>
          <div className="field">
            <div className="field-label">Velocidade: {rate.toFixed(1)}×</div>
            <input
              type="range"
              min={0.6}
              max={1.8}
              step={0.1}
              value={rate}
              onChange={(e) => {
                const r = Number(e.target.value);
                setRate(r);
                setPreferredRate(r);
              }}
            />
          </div>
          <button
            type="button"
            className="ghost-btn small"
            onClick={() => {
              if (testing) {
                stopSpeaking();
                setTesting(false);
              } else {
                setTesting(true);
                speak('Olá! Eu sou o BURO, rodando inteiro no seu computador.', () => setTesting(false));
              }
            }}
          >
            <Icon name="mic" size={14} /> {testing ? 'Parar' : 'Testar voz'}
          </button>
        </>
      )}
    </div>
  );
}
