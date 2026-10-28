import { useEffect, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { AppSettings, Rating } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { HardwareCard, ModelCard } from './models';
import { Logo } from './Icon';

type Step = 'hardware' | 'runtime' | 'model';

const USABLE: Rating[] = ['excellent', 'good', 'compatible', 'slow'];

export function Onboarding({ settings }: { settings: AppSettings }) {
  const qc = useQueryClient();
  const [step, setStep] = useState<Step>('hardware');
  const [advanced, setAdvanced] = useState(false);
  const [runtimeError, setRuntimeError] = useState<string | null>(null);

  const hw = useQuery({ queryKey: qk.hardware, queryFn: () => api.getHardwareProfile(true), staleTime: Infinity });
  const runtimes = useQuery({ queryKey: qk.runtimes, queryFn: api.getRuntimeStatus, enabled: step !== 'hardware' });
  const ollama = runtimes.data?.find((r) => r.kind === 'ollama');
  const recs = useQuery({
    queryKey: qk.recommendations('CHAT'),
    queryFn: () => api.getRecommendations('CHAT'),
    enabled: step === 'model',
  });
  const installed = useQuery({ queryKey: qk.installed, queryFn: api.listInstalledModels, enabled: step === 'model' });

  const startRuntime = useMutation({
    mutationFn: () => api.startRuntime('ollama'),
    onSuccess: () => {
      setRuntimeError(null);
      void qc.invalidateQueries({ queryKey: qk.runtimes });
    },
    onError: (e) => setRuntimeError(errorMessage(e)),
  });

  const finish = useMutation({
    mutationFn: () => api.updateSettings({ ...settings, onboardingCompleted: true }),
    onSuccess: (s) => {
      qc.setQueryData(qk.settings, s);
      void qc.invalidateQueries({ queryKey: qk.installed });
    },
  });

  useEffect(() => {
    if (step === 'runtime' && ollama?.running) setStep('model');
  }, [step, ollama?.running]);

  const hasChatModel = (installed.data ?? []).some((m) => m.capabilities.includes('CHAT'));
  const others = (recs.data?.others ?? []).filter((e) => advanced || USABLE.includes(e.recommendation.rating));

  return (
    <div className="onboarding">
      <div className="onb-inner">
        <div className="onb-brand">
          <Logo size={40} />
          <div>
            <h1>Bem-vindo ao BURO</h1>
            <p>Você diz o que quer fazer. O BURO encontra, instala e usa a IA certa — aqui no seu computador.</p>
          </div>
        </div>

        <ol className="onb-steps" aria-label="Etapas">
          <li className={step === 'hardware' ? 'current' : 'done'}>Seu computador</li>
          <li className={step === 'runtime' ? 'current' : step === 'model' ? 'done' : ''}>Motor de IA</li>
          <li className={step === 'model' ? 'current' : ''}>Primeiro modelo</li>
        </ol>

        {step === 'hardware' && (
          <section className="onb-section">
            <h2>Hardware detectado</h2>
            {hw.isLoading && <div className="loading-card">Analisando seu computador…</div>}
            {hw.error && <div className="error-text">{errorMessage(hw.error)}</div>}
            {hw.data && <HardwareCard hw={hw.data} />}
            <div className="onb-actions">
              <button type="button" className="primary-btn" disabled={!hw.data} onClick={() => setStep('runtime')}>
                Continuar
              </button>
            </div>
          </section>
        )}

        {step === 'runtime' && (
          <section className="onb-section">
            <h2>Motor de IA local</h2>
            {runtimes.isLoading && <div className="loading-card">Procurando o motor de IA…</div>}
            {ollama && !ollama.installed && (
              <div className="runtime-card">
                <p>
                  O BURO usa o <strong>Ollama</strong>, um motor gratuito e de código aberto, para rodar modelos no seu
                  computador. Instale uma vez — depois o BURO cuida de tudo.
                </p>
                <div className="onb-actions">
                  <button type="button" className="primary-btn" onClick={() => void api.openRuntimeDownload('ollama')}>
                    Baixar o Ollama
                  </button>
                  <button type="button" className="ghost-btn" onClick={() => void runtimes.refetch()}>
                    Já instalei — verificar
                  </button>
                </div>
              </div>
            )}
            {ollama && ollama.installed && !ollama.running && (
              <div className="runtime-card">
                <p>O motor de IA está instalado, mas não está em execução.</p>
                <div className="onb-actions">
                  <button
                    type="button"
                    className="primary-btn"
                    disabled={startRuntime.isPending}
                    onClick={() => startRuntime.mutate()}
                  >
                    {startRuntime.isPending ? 'Iniciando…' : 'Iniciar motor de IA'}
                  </button>
                </div>
                {runtimeError && <div className="error-text">{runtimeError}</div>}
              </div>
            )}
          </section>
        )}

        {step === 'model' && (
          <section className="onb-section">
            {hasChatModel && (
              <div className="runtime-card ok">
                <p>Você já tem um modelo de conversa instalado. Pode começar agora ou instalar outro.</p>
                <div className="onb-actions">
                  <button type="button" className="primary-btn" onClick={() => finish.mutate()}>
                    Começar a conversar
                  </button>
                </div>
              </div>
            )}
            <h2>Escolha seu primeiro modelo</h2>
            {recs.isLoading && <div className="loading-card">Comparando modelos com o seu hardware…</div>}
            {recs.error && <div className="error-text">{errorMessage(recs.error)}</div>}
            {recs.data?.top && (
              <>
                <div className="section-label">Recomendado para este computador</div>
                <ModelCard entry={recs.data.top} featured advanced={advanced} onInstalled={() => finish.mutate()} />
              </>
            )}
            {recs.data && !recs.data.top && (
              <div className="runtime-card">
                <p>Nenhum modelo do catálogo cabe confortavelmente neste computador. Veja as opções abaixo.</p>
              </div>
            )}
            {others.length > 0 && (
              <>
                <div className="section-label row">
                  <span>Outras opções compatíveis</span>
                  <label className="toggle-inline">
                    <input type="checkbox" checked={advanced} onChange={(e) => setAdvanced(e.target.checked)} />
                    Avançado
                  </label>
                </div>
                <div className="model-list">
                  {others.map((e) => (
                    <ModelCard
                      key={e.descriptor.id}
                      entry={e}
                      advanced={advanced}
                      onInstalled={() => finish.mutate()}
                    />
                  ))}
                </div>
              </>
            )}
          </section>
        )}
      </div>
    </div>
  );
}
