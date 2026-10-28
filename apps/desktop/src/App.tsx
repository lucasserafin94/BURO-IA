export function App() {
  return (
    <main className="app-shell">
      <aside className="sidebar">
        <div className="brand">BURO AI</div>
        <button className="new-chat" type="button" disabled>
          + Nova conversa
        </button>
        <div className="sidebar-section">
          <span className="sidebar-label">Conversas</span>
          <p className="muted">O histórico será habilitado na Fase 1.</p>
        </div>
        <div className="sidebar-footer">
          <button type="button" className="settings" disabled>
            Configurações
          </button>
        </div>
      </aside>

      <section className="workspace">
        <div className="status-card">
          <span className="status-pill">FOUNDATION</span>
          <h1>BURO AI</h1>
          <p>
            Uma interface simples para uma infraestrutura local de IA
            multimodelo.
          </p>
          <div className="status-grid">
            <article>
              <strong>Agora</strong>
              <span>Shell desktop e arquitetura base.</span>
            </article>
            <article>
              <strong>Próximo</strong>
              <span>Hardware profiler, modelos locais e chat real.</span>
            </article>
          </div>
          <p className="muted">
            Este scaffold não simula funcionalidades ainda não implementadas.
          </p>
        </div>

        <div className="composer" aria-disabled="true">
          <span>O chat será ativado quando o runtime local estiver conectado.</span>
          <button type="button" disabled>
            Enviar
          </button>
        </div>
      </section>
    </main>
  );
}
