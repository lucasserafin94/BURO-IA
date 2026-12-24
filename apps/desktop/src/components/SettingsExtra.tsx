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
import { qk } from '../lib/chat';
import { useSettingsPatch } from '../lib/settings';
import { Icon } from './Icon';

/** Languages offered for what is spoken to BURO (whisper codes). */
const SPEECH_LANGUAGES: [string, string][] = [
  ['pt', 'Português'],
  ['en', 'Inglês'],
  ['es', 'Espanhol'],
  ['auto', 'Detectar sozinho'],
];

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
      {add.error && (
        <div className="error-text" role="alert">
          {errorMessage(add.error)}
        </div>
      )}
      {error && (
        <div className="error-text" role="alert">
          {errorMessage(error)}
        </div>
      )}
      {remove.error && (
        <div className="error-text" role="alert">
          {errorMessage(remove.error)}
        </div>
      )}
      {data.length === 0 ? (
        !error && <div className="muted small">Nada guardado ainda.</div>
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
  approved_by_mode: 'autorizado pelo modo',
  denied_by_user: 'você negou',
  denied_by_policy: 'bloqueado',
};

const ACTION_LABEL: Record<string, string> = {
  FilesystemRead: 'Ler arquivos',
  FilesystemWrite: 'Criar/alterar arquivo',
  FilesystemDelete: 'Apagar (Lixeira)',
  ShellExecute: 'Comando no terminal',
  ShellRead: 'Consulta no terminal (só leitura)',
  SoftwareInstall: 'Instalar programa',
  AppLaunch: 'Abrir programa',
  InputSimulation: 'Simular teclado/mouse',
  HiddenCommand: 'Script ou comando oculto',
  ClipboardRead: 'Ler área de transferência',
  ClipboardWrite: 'Copiar para a área de transferência',
  ScreenCapture: 'Capturar a tela',
  WindowList: 'Ver janelas abertas',
  ChatHistoryRead: 'Ler outras conversas',
  WindowControl: 'Mover/minimizar janela',
  WindowClose: 'Fechar janela',
  NetworkInternet: 'Pesquisa na web',
  BrowserNavigate: 'Abrir página',
  BrowserInput: 'Clicar/digitar em site',
  BrowserDownload: 'Baixar arquivo de site',
  McpRead: 'Ferramenta MCP (leitura)',
  McpWrite: 'Ferramenta MCP (altera)',
  McpDestructive: 'Ferramenta MCP (pode apagar)',
};

/**
 * Target shown for an audit entry. Older typing entries carry the typed
 * text (`[5] ← "…"`), which may be a password: only the field is shown.
 */
export function auditTarget(action: string, target: string | null): string {
  if (!target) return '';
  if (action !== 'BrowserInput') return target;
  const i = target.indexOf(' ← ');
  return i === -1 ? target : `campo ${target.slice(0, i)}`;
}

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
          <b>Criar ou alterar arquivos, usar sites, rodar comandos</b>: pede sua autorização (uma vez ou para a
          conversa), a não ser que o modo escolhido no chat autorize.
        </li>
        <li>
          <b>Apagar</b>: manda para a Lixeira; pede toda vez, exceto no modo &quot;Autorizar tudo&quot;.
        </li>
        <li>
          <b>Instalar programas</b> (catálogo oficial do Windows, winget): pede toda vez, mesmo com &quot;Autorizar
          tudo&quot;. Programas pagos continuam precisando da sua conta.
        </li>
        <li>
          <b>Abrir programas</b> instalados (pelo nome do Menu Iniciar): pede toda vez, exceto no modo &quot;Autorizar
          tudo&quot;.
        </li>
        <li>
          <b>Digitar ou clicar em outros programas</b> (teclado ou mouse simulado): pede toda vez, mesmo com
          &quot;Autorizar tudo&quot;. Antes de cada tecla o BURO confere se a janela aprovada ainda está na frente e
          para se não estiver; nunca digita na própria janela nem em telas de senha do Windows.
        </li>
        <li>
          <b>Ler a área de transferência, capturar a tela e fechar janelas</b> (só no Windows): pede toda vez, mesmo com
          &quot;Autorizar tudo&quot;. Copiar um texto para a área de transferência é como criar um arquivo; trazer,
          minimizar ou maximizar uma janela, como abrir um programa; ver a lista de janelas abertas pede uma vez por
          conversa.
        </li>
        <li>
          <b>Internet</b>: segue o botão do globo (desligada, limitada ou total).
        </li>
      </ul>
      <h3 className="sub">Atividade recente</h3>
      {error && (
        <div className="error-text" role="alert">
          {errorMessage(error)}
        </div>
      )}
      {agent.length === 0 ? (
        !error && <div className="muted small">O agente ainda não fez nada.</div>
      ) : (
        <table className="audit-table">
          <tbody>
            {agent.map((e) => (
              <tr key={e.id}>
                <td className="muted small">{new Date(e.at).toLocaleString('pt-BR')}</td>
                <td>{ACTION_LABEL[e.action] ?? e.action}</td>
                <td className="audit-target" title={auditTarget(e.action, e.target)}>
                  {auditTarget(e.action, e.target)}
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
  const tts = useQuery({ queryKey: ['tts-status'], queryFn: api.ttsStatus, refetchInterval: 3000 });
  const settings = useQuery({ queryKey: qk.settings, queryFn: api.getSettings });
  const setMode = useSettingsPatch();
  const setListening = useSettingsPatch();
  const installVoice = useMutation({
    mutationFn: () =>
      tts.data?.recommendedRef ? api.startModelDownload(tts.data.recommendedRef, null) : Promise.resolve(null),
  });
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
      {settings.data && (
        <>
          <div className="field">
            <div>
              <div className="field-label">Teclado de voz em qualquer programa</div>
              <div className="field-help">
                Aperte <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Espaço</kbd> em qualquer janela, fale e aperte de novo: o
                BURO transcreve neste computador e digita o texto onde está o cursor. Nunca digita em campos de senha.
                {!speech.data?.ready && ' Instale antes o modelo de voz (clique uma vez no microfone do chat).'}
              </div>
            </div>
            <input
              type="checkbox"
              className="switch"
              checked={settings.data.voiceKeyboard}
              onChange={(e) => setListening.mutate({ voiceKeyboard: e.target.checked })}
              aria-label="Teclado de voz em qualquer programa"
            />
          </div>
          <div className="field">
            <label className="field-label" htmlFor="speech-language">
              Idioma da fala
            </label>
            <select
              id="speech-language"
              value={settings.data.speechLanguage}
              disabled={setListening.isPending}
              onChange={(e) => setListening.mutate({ speechLanguage: e.target.value })}
            >
              {SPEECH_LANGUAGES.some(([v]) => v === settings.data.speechLanguage) ? null : (
                <option value={settings.data.speechLanguage}>{settings.data.speechLanguage}</option>
              )}
              {SPEECH_LANGUAGES.map(([v, label]) => (
                <option key={v} value={v}>
                  {label}
                </option>
              ))}
            </select>
            <p className="field-help">
              Usado nos áudios do celular e nos arquivos de áudio anexados. O microfone desta tela segue o idioma do
              sistema.
            </p>
          </div>
          <label className="toggle-inline">
            <input
              type="checkbox"
              checked={settings.data.speechFixNames}
              disabled={setListening.isPending}
              onChange={(e) => setListening.mutate({ speechFixNames: e.target.checked })}
            />
            Corrigir nomes técnicos com o modelo
          </label>
          <p className="field-help">
            Depois de transcrever, o modelo local já carregado corrige só nomes como Claude Code, ChatGPT ou API. Se ele
            mudar mais do que isso, fica o texto original. Nunca usa a nuvem.
          </p>
          {setListening.error && (
            <div className="error-text" role="alert">
              {errorMessage(setListening.error)}
            </div>
          )}
        </>
      )}
      <h3 className="sub">Voz das respostas</h3>
      <p className="field-help">
        Usada no botão <b>Ouvir</b> e quando você pede &quot;me mande um áudio&quot;. Tudo é gerado neste computador.
      </p>
      <div className="remote-actions">
        <label className="toggle-inline">
          <input
            type="radio"
            name="speak-mode"
            checked={settings.data?.speakMode === 'neural'}
            onChange={() => setMode.mutate({ speakMode: 'neural' })}
          />
          Voz natural do BURO
        </label>
        <label className="toggle-inline">
          <input
            type="radio"
            name="speak-mode"
            checked={settings.data?.speakMode === 'system'}
            onChange={() => setMode.mutate({ speakMode: 'system' })}
          />
          Voz simples do sistema
        </label>
      </div>
      {setMode.error && (
        <div className="error-text" role="alert">
          {errorMessage(setMode.error)}
        </div>
      )}
      <p className="field-help">
        {tts.data?.ready
          ? 'Voz natural instalada.'
          : tts.data?.supported
            ? `A voz natural ainda não está instalada (${tts.data.recommendedName ?? 'voz'}, cerca de ${Math.round((tts.data.recommendedSize ?? 0) / 1e6)} MB).`
            : 'A voz natural ainda não está disponível neste sistema.'}
      </p>
      {tts.data && !tts.data.ready && tts.data.supported && (
        <button
          type="button"
          className="ghost-btn small"
          disabled={installVoice.isPending || installVoice.isSuccess}
          onClick={() => installVoice.mutate()}
        >
          {installVoice.isSuccess ? 'Instalando (veja o progresso em Modelos)…' : 'Instalar a voz natural'}
        </button>
      )}
      <h3 className="sub">Voz simples do sistema</h3>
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
