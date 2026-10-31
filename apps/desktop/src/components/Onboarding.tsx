import { useEffect, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { listen } from '@tauri-apps/api/event';
import type { AppSettings, Rating, RuntimeInstallProgress } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { HardwareCard, ModelCard } from './models';
import { Logo } from './Icon';

type Step = 'hardware' | 'runtime' | 'model';

const USABLE: Rating[] = ['excellent', 'good', 'compatible', 'slow'];

// One-click install exists only on Windows (see runtime_install.rs).
const IS_WINDOWS = navigator.userAgent.includes('Windows');

function installLabel(p: RuntimeInstallProgress): string {
  const gb = (n: number) => (n / 1e9).toFixed(1).replace('.', ',');
  switch (p.stage) {
    case 'downloading':
      return p.total ? `Baixando o Ollama: ${gb(p.received)} de ${gb(p.total)} GB` : 'Baixando o Ollama…';
    case 'verifying':
      return 'Conferindo a assinatura digital do instalador…';
    case 'installing':
      return 'Instalando o Ollama (pode levar alguns minutos)…';
    case 'starting':
      return 'Iniciando o motor de IA…';
  }
}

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

  const [installProgress, setInstallProgress] = useState<RuntimeInstallProgress | null>(null);
  useEffect(() => {
    const off = listen<RuntimeInstallProgress>('buro://runtime-install', (e) => setInstallProgress(e.payload));
    return () => {
      void off.then((f) => f());
    };
  }, []);
  const installRuntime = useMutation({
    mutationFn: api.installRuntime,
    onMutate: () => {
      setRuntimeError(null);
      setInstallProgress({ stage: 'downloading', received: 0, total: null });
    },
    onSuccess: () => void qc.invalidateQueries({ queryKey: qk.runtimes }),
    onError: (e) => setRuntimeError(errorMessage(e)),
    onSettled: () => setInstallProgress(null),
  });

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
                  O BURO tem um <strong>motor de IA próprio</strong> (llama.cpp), instalado junto com o primeiro modelo
                  — não precisa instalar mais nada. Se você prefere o <strong>Ollama</strong>, ele também funciona.
                </p>
                {installRuntime.isPending && installProgress ? (
                  <div className="install-progress">
                    <div>{installLabel(installProgress)}</div>
                    {installProgress.stage === 'downloading' && installProgress.total ? (
                      <progress value={installProgress.received} max={installProgress.total} />
                    ) : (
                      <progress />
                    )}
                  </div>
                ) : (
                  <div className="onb-actions">
                    <button type="button" className="primary-btn" onClick={() => setStep('model')}>
                      Usar o motor do BURO
                    </button>
                    {IS_WINDOWS && (
                      <button type="button" className="ghost-btn" onClick={() => installRuntime.mutate()}>
                        Instalar o Ollama
                      </button>
                    )}
                    <button type="button" className="ghost-btn" onClick={() => void api.openRuntimeDownload('ollama')}>
                      {IS_WINDOWS ? 'Ollama pelo site' : 'Baixar o Ollama'}
                    </button>
                    <button type="button" className="ghost-btn" onClick={() => void runtimes.refetch()}>
                      Já instalei — verificar
                    </button>
                  </div>
                )}
                {runtimeError && <div className="error-text">{runtimeError}</div>}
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
