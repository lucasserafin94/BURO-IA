import { useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { api, errorMessage, VOICE_EVENT } from '../lib/ipc';
import { Recorder, toBase64, uiLanguage } from '../lib/recorder';

type Phase = 'listening' | 'transcribing' | 'error';

/** How long an error stays on screen before the pill closes. */
const ERROR_MS = 3500;

/**
 * The "teclado de voz" pill: a small always-on-top window that records while
 * the person talks. Ctrl+Alt+Espaço again (or "Inserir") transcribes locally
 * and BURO types the text where the cursor was.
 */
export function VoicePill() {
  const [phase, setPhase] = useState<Phase>('listening');
  const [error, setError] = useState<string | null>(null);
  const rec = useRef<Recorder | null>(null);
  const finishing = useRef(false);

  const fail = (e: unknown) => {
    setError(errorMessage(e));
    setPhase('error');
    setTimeout(() => void api.voiceKeyboardCancel(), ERROR_MS);
  };

  const finish = async () => {
    if (finishing.current) return;
    finishing.current = true;
    setPhase('transcribing');
    try {
      const r = rec.current;
      if (!r) throw new Error('A gravação não começou.');
      const wav = await r.stop();
      const text = await api.transcribeAudio(toBase64(wav), uiLanguage());
      await api.voiceKeyboardType(text);
    } catch (e) {
      fail(e);
    }
  };

  useEffect(() => {
    const r = new Recorder();
    rec.current = r;
    r.start().catch(fail);
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void listen<{ state: string }>(VOICE_EVENT, (e) => {
      if (e.payload.state === 'stop') void finish();
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        r.cancel();
        void api.voiceKeyboardCancel();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => {
      disposed = true;
      unlisten?.();
      window.removeEventListener('keydown', onKey);
    };
    // Mounted once per pill window.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <div className={`voice-pill voice-${phase}`} role="status" aria-live="polite">
      <span className="voice-dot" aria-hidden="true" />
      <span className="voice-text">
        {phase === 'listening' && 'Ouvindo… Ctrl+Alt+Espaço para inserir'}
        {phase === 'transcribing' && 'Transcrevendo…'}
        {phase === 'error' && (error ?? 'Não deu certo.')}
      </span>
      {phase === 'listening' && (
        <button type="button" className="voice-btn" onClick={() => void finish()}>
          Inserir
        </button>
      )}
      <button
        type="button"
        className="voice-btn"
        aria-label="Cancelar o ditado"
        onClick={() => {
          rec.current?.cancel();
          void api.voiceKeyboardCancel();
        }}
      >
        ×
      </button>
    </div>
  );
}
