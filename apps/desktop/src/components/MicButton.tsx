import { useEffect, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { api, errorMessage } from '../lib/ipc';
import { Recorder, toBase64, uiLanguage } from '../lib/recorder';
import { formatBytes } from '../lib/format';
import { selectDownloadFor, useDownloads } from '../store/ui';
import { Icon } from './Icon';

type Phase = 'idle' | 'installing' | 'recording' | 'transcribing';

/**
 * Voice input. First click installs the speech system if needed (then
 * starts recording by itself); next click stops and transcribes locally.
 */
export function MicButton({ onText, disabled }: { onText: (text: string) => void; disabled?: boolean }) {
  const qc = useQueryClient();
  const status = useQuery({ queryKey: ['speech-status'], queryFn: api.getSpeechStatus, staleTime: 30_000 });
  const [phase, setPhase] = useState<Phase>('idle');
  const [error, setError] = useState<string | null>(null);
  const [seconds, setSeconds] = useState(0);
  const [installRef, setInstallRef] = useState<string | null>(null);
  const recorder = useRef<Recorder | null>(null);
  const download = useDownloads((s) => selectDownloadFor(s.byId, installRef));
  const upsert = useDownloads((s) => s.upsert);

  useEffect(() => {
    if (phase !== 'recording') return;
    setSeconds(0);
    const t = setInterval(() => setSeconds((s) => s + 1), 1000);
    return () => clearInterval(t);
  }, [phase]);

  useEffect(() => () => recorder.current?.cancel(), []);

  const startRecording = async () => {
    try {
      const r = new Recorder();
      await r.start();
      recorder.current = r;
      setPhase('recording');
    } catch (e) {
      setPhase('idle');
      setError(
        e instanceof DOMException && e.name === 'NotAllowedError'
          ? 'O acesso ao microfone foi negado. Permita o microfone para o BURO nas configurações do sistema.'
          : `Não foi possível usar o microfone: ${errorMessage(e)}`,
      );
    }
  };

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
  }, [phase, download, qc]);

  const stopAndTranscribe = async () => {
    const r = recorder.current;
    recorder.current = null;
    if (!r) return;
    setPhase('transcribing');
    try {
      const wav = await r.stop();
      if (wav.length < 16_000) {
        setError('Gravação curta demais.');
        return;
      }
      const text = await api.transcribeAudio(toBase64(wav), uiLanguage());
      if (text.trim()) onText(text.trim());
      else setError('Não entendi nada no áudio. Tente falar mais perto do microfone.');
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setPhase('idle');
    }
  };

  const click = async () => {
    setError(null);
    if (phase === 'recording') return void stopAndTranscribe();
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
  };

  const pct =
    download && download.totalBytes > 0 ? Math.round((download.completedBytes / download.totalBytes) * 100) : null;
  const title =
    phase === 'recording'
      ? 'Parar e transcrever'
      : phase === 'installing'
        ? 'Instalando o sistema de voz…'
        : phase === 'transcribing'
          ? 'Transcrevendo…'
          : status.data && !status.data.ready
            ? `Falar (instala o sistema de voz${status.data.recommendedSize ? `, ${formatBytes(status.data.recommendedSize)}` : ''})`
            : 'Falar';

  return (
    <div className="mic-wrap">
      <button
        type="button"
        className={`icon-btn mic-btn ${phase}`}
        onClick={() => void click()}
        disabled={disabled || phase === 'transcribing'}
        aria-label={title}
        title={title}
        aria-pressed={phase === 'recording'}
      >
        <Icon name={phase === 'recording' ? 'stop' : 'mic'} size={phase === 'recording' ? 14 : 18} />
        {phase === 'recording' && (
          <span className="mic-time">
            {Math.floor(seconds / 60)}:{String(seconds % 60).padStart(2, '0')}
          </span>
        )}
        {phase === 'installing' && <span className="mic-time">{pct !== null ? `${pct}%` : '…'}</span>}
        {phase === 'transcribing' && <span className="typing" />}
      </button>
      {error && (
        <div className="mic-error" role="alert">
          {error}
          <button type="button" className="icon-btn tiny" aria-label="Fechar" onClick={() => setError(null)}>
            <Icon name="x" size={12} />
          </button>
        </div>
      )}
    </div>
  );
}
