import { useCallback, useEffect, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { api, errorMessage } from '../lib/ipc';
import { Recorder, toBase64, uiLanguage } from '../lib/recorder';
import { formatBytes } from '../lib/format';
import { selectDownloadFor, useDownloads } from '../store/ui';
import { Icon } from './Icon';

export type VoicePhase = 'idle' | 'installing' | 'recording' | 'transcribing';

export interface Voice {
  phase: VoicePhase;
  seconds: number;
  error: string | null;
  clearError: () => void;
  /** Install percentage while the speech system installs. */
  installPct: number | null;
  title: string;
  recorder: Recorder | null;
  /** Mic button: start, or stop and hand the text to `onText`. */
  toggle: () => Promise<void>;
  /** Stops and returns the transcript, without handing it to `onText`. */
  finish: () => Promise<string | null>;
}

/**
 * Voice input state. First use installs the speech system (then starts
 * recording by itself); stopping transcribes locally on the host.
 */
export function useVoice(onText: (text: string) => void): Voice {
  const qc = useQueryClient();
  const status = useQuery({ queryKey: ['speech-status'], queryFn: api.getSpeechStatus, staleTime: 30_000 });
  const [phase, setPhase] = useState<VoicePhase>('idle');
  const [error, setError] = useState<string | null>(null);
  const [seconds, setSeconds] = useState(0);
  const [installRef, setInstallRef] = useState<string | null>(null);
  const [recorder, setRecorder] = useState<Recorder | null>(null);
  const recorderRef = useRef<Recorder | null>(null);
  const download = useDownloads((s) => selectDownloadFor(s.byId, installRef));
  const upsert = useDownloads((s) => s.upsert);

  useEffect(() => {
    if (phase !== 'recording') return;
    setSeconds(0);
    const t = setInterval(() => setSeconds((s) => s + 1), 1000);
    return () => clearInterval(t);
  }, [phase]);

  useEffect(() => () => recorderRef.current?.cancel(), []);

  const startRecording = useCallback(async () => {
    try {
      const r = new Recorder();
      await r.start();
      recorderRef.current = r;
      setRecorder(r);
      setPhase('recording');
    } catch (e) {
      setPhase('idle');
      setError(
        e instanceof DOMException && e.name === 'NotAllowedError'
          ? 'O acesso ao microfone foi negado. Permita o microfone para o BURO nas configurações do sistema.'
          : `Não foi possível usar o microfone: ${errorMessage(e)}`,
      );
    }
  }, []);

  // When the speech system finishes installing, start listening.
  useEffect(() => {
    if (phase !== 'installing' || !download) return;
    if (download.status === 'completed') {
      void qc.invalidateQueries({ queryKey: ['speech-status'] });
      void startRecording();
    } else if (download.status === 'failed' || download.status === 'cancelled') {
      setPhase('idle');
      setError(download.error ?? 'A instalação do sistema de voz não terminou.');
    }
  }, [phase, download, qc, startRecording]);

  const finish = useCallback(async (): Promise<string | null> => {
    const r = recorderRef.current;
    recorderRef.current = null;
    setRecorder(null);
    if (!r) return null;
    setPhase('transcribing');
    try {
      const wav = await r.stop();
      if (wav.length < 16_000) {
        setError('Gravação curta demais.');
        return null;
      }
      const text = (await api.transcribeAudio(toBase64(wav), uiLanguage())).trim();
      if (!text) setError('Não entendi nada no áudio. Tente falar mais perto do microfone.');
      return text || null;
    } catch (e) {
      setError(errorMessage(e));
      return null;
    } finally {
      setPhase('idle');
    }
  }, []);

  const toggle = useCallback(async () => {
    setError(null);
    if (phase === 'recording') {
      const t = await finish();
      if (t) onText(t);
      return;
    }
    if (phase !== 'idle') return;
    const s = status.data ?? (await api.getSpeechStatus());
    if (!s.supported) {
      setError('O sistema de voz ainda não tem suporte para este computador.');
      return;
    }
    if (s.ready) return void startRecording();
    try {
      setPhase('installing');
      setInstallRef(s.recommendedRef);
      const d = await api.prepareSpeech();
      if (d) upsert(d);
      else void startRecording();
    } catch (e) {
      setPhase('idle');
      setError(errorMessage(e));
    }
  }, [phase, finish, onText, status.data, startRecording, upsert]);

  const installPct =
    download && download.totalBytes > 0 ? Math.round((download.completedBytes / download.totalBytes) * 100) : null;
  const title =
    phase === 'recording'
      ? 'Parar e colocar o texto na caixa'
      : phase === 'installing'
        ? 'Instalando o sistema de voz…'
        : phase === 'transcribing'
          ? 'Transcrevendo…'
          : status.data && !status.data.ready
            ? `Falar (instala o sistema de voz${status.data.recommendedSize ? `, ${formatBytes(status.data.recommendedSize)}` : ''})`
            : 'Falar';

  return {
    phase,
    seconds,
    error,
    clearError: () => setError(null),
    installPct,
    title,
    recorder,
    toggle,
    finish,
  };
}

const BARS = 48;

/** Live bars that grow with the voice, scrolling right to left. */
export function Waveform({ recorder, seconds }: { recorder: Recorder | null; seconds: number }) {
  const [levels, setLevels] = useState<number[]>(() => Array<number>(BARS).fill(0));
  useEffect(() => {
    if (!recorder) return;
    let raf = 0;
    let last = 0;
    const tick = (t: number) => {
      if (t - last > 60) {
        last = t;
        const l = recorder.level();
        setLevels((prev) => [...prev.slice(1), l]);
      }
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, [recorder]);
  return (
    <div className="waveform" role="status" aria-label="Gravando áudio">
      <span className="rec-dot" aria-hidden="true" />
      <div className="wave-bars" aria-hidden="true">
        {levels.map((l, i) => (
          <span key={i} className="wave-bar" style={{ height: `${Math.max(8, Math.round(l * 100))}%` }} />
        ))}
      </div>
      <span className="wave-time">
        {Math.floor(seconds / 60)}:{String(seconds % 60).padStart(2, '0')}
      </span>
    </div>
  );
}

export function MicButton({ voice, disabled }: { voice: Voice; disabled?: boolean }) {
  const { phase } = voice;
  return (
    <div className="mic-wrap">
      <button
        type="button"
        className={`icon-btn mic-btn ${phase}`}
        onClick={() => void voice.toggle()}
        disabled={disabled || phase === 'transcribing'}
        aria-label={voice.title}
        title={voice.title}
        aria-pressed={phase === 'recording'}
      >
        <Icon name={phase === 'recording' ? 'stop' : 'mic'} size={phase === 'recording' ? 14 : 18} />
        {phase === 'installing' && (
          <span className="mic-time">{voice.installPct !== null ? `${voice.installPct}%` : '…'}</span>
        )}
      </button>
      {voice.error && (
        <div className="mic-error" role="alert">
          {voice.error}
          <button type="button" className="icon-btn tiny" aria-label="Fechar" onClick={voice.clearError}>
            <Icon name="x" size={12} />
          </button>
        </div>
      )}
    </div>
  );
}
