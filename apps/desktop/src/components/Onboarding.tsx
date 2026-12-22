import { useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import type { Rating } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { useSettingsPatch } from '../lib/settings';
import { HardwareCard, ModelCard } from './models';
import { HuggingFaceBrowser } from './HuggingFace';
import { Logo } from './Icon';

type Step = 'hardware' | 'model';

const USABLE: Rating[] = ['excellent', 'good', 'compatible', 'slow'];

export function Onboarding() {
  const qc = useQueryClient();
  const [step, setStep] = useState<Step>('hardware');
  const [advanced, setAdvanced] = useState(false);

  const hw = useQuery({ queryKey: qk.hardware, queryFn: () => api.getHardwareProfile(true), staleTime: Infinity });
  const recs = useQuery({
    queryKey: qk.recommendations('CHAT'),
    queryFn: () => api.getRecommendations('CHAT'),
    enabled: step === 'model',
  });
  const installed = useQuery({ queryKey: qk.installed, queryFn: api.listInstalledModels, enabled: step === 'model' });

  const save = useSettingsPatch(() => void qc.invalidateQueries({ queryKey: qk.installed }));
  const finish = () => save.mutate({ onboardingCompleted: true });

  const hasChatModel = (installed.data ?? []).some((m) => m.capabilities.includes('CHAT'));
  const others = (recs.data?.others ?? []).filter((e) => advanced || USABLE.includes(e.recommendation.rating));

  return (
    <div className="onboarding">
      <div className="onb-inner">
        <div className="onb-brand">
          <Logo size={40} />
          <div>
            <h1>Bem-vindo ao BURO</h1>
            <p>
              Você diz o que quer fazer. O BURO encontra, instala e usa a IA certa — aqui no seu computador, sem nenhum
              outro programa.
            </p>
          </div>
        </div>

        <ol className="onb-steps" aria-label="Etapas">
          <li className={step === 'hardware' ? 'current' : 'done'}>Seu computador</li>
          <li className={step === 'model' ? 'current' : ''}>Primeiro modelo</li>
        </ol>

        {step === 'hardware' && (
          <section className="onb-section">
            <h2>Hardware detectado</h2>
            {hw.isLoading && <div className="loading-card">Analisando seu computador…</div>}
            {hw.error && <div className="error-text">{errorMessage(hw.error)}</div>}
            {hw.data && <HardwareCard hw={hw.data} />}
            <div className="onb-actions">
              <button type="button" className="primary-btn" disabled={!hw.data} onClick={() => setStep('model')}>
                Continuar
              </button>
            </div>
          </section>
        )}

        {step === 'model' && (
          <section className="onb-section">
            {save.error && (
              <div className="error-text" role="alert">
                Não consegui salvar: {errorMessage(save.error)}
              </div>
            )}
            {hasChatModel && (
              <div className="runtime-card ok">
                <p>Você já tem um modelo de conversa instalado. Pode começar agora ou instalar outro.</p>
                <div className="onb-actions">
                  <button type="button" className="primary-btn" onClick={() => finish()}>
                    Começar a conversar
                  </button>
                </div>
              </div>
            )}
            <h2>Escolha seu primeiro modelo</h2>
            <p className="muted">O motor de IA do BURO é instalado junto com ele, só na primeira vez.</p>
            {recs.isLoading && <div className="loading-card">Comparando modelos com o seu hardware…</div>}
            {recs.error && <div className="error-text">{errorMessage(recs.error)}</div>}
            {recs.data?.top && (
              <>
                <div className="section-label">Recomendado para este computador</div>
                <ModelCard entry={recs.data.top} featured advanced={advanced} onInstalled={() => finish()} />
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
                    <ModelCard key={e.descriptor.id} entry={e} advanced={advanced} onInstalled={() => finish()} />
                  ))}
                </div>
              </>
            )}
            <div className="section-label">Buscar outro modelo (Hugging Face)</div>
            <p className="muted">Inclui os sem censura. Cada arquivo mostra se cabe na sua placa de vídeo.</p>
            <HuggingFaceBrowser />
          </section>
        )}
      </div>
    </div>
  );
}
