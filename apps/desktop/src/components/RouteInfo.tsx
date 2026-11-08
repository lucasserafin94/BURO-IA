import type { RouteRecord } from '@buro/shared-types';
import { SOURCE_LABEL, fmtMs, intentLabel, shortcutLabel } from '../lib/route';

/** The route of a turn as `<dt>/<dd>` rows (inside a `<dl>`). */
export function RouteRows({ route }: { route: RouteRecord }) {
  return (
    <>
      <dt>Rota</dt>
      <dd>
        {intentLabel(route.intent)} · confiança {route.confidence}%
      </dd>
      <dt>Decidido por</dt>
      <dd>
        {SOURCE_LABEL[route.source] ?? route.source}
        {route.shortcut ? ` — ${shortcutLabel(route.shortcut)}` : ''}
      </dd>
      {route.skill && (
        <>
          <dt>Skill</dt>
          <dd>{route.skill}</dd>
        </>
      )}
      {route.mcp && (
        <>
          <dt>Servidor MCP</dt>
          <dd>{route.mcp}</dd>
        </>
      )}
      {route.arbiter && (
        <>
          <dt>Árbitro</dt>
          <dd>
            {intentLabel(route.arbiter.intent)} · {route.arbiter.confidence}%{' '}
            {route.arbiter.used ? '(mudou a rota)' : '(não mudou a rota)'}
          </dd>
        </>
      )}
      {route.tools.length > 0 && (
        <>
          <dt>Ferramentas</dt>
          <dd>
            <ul className="route-tools">
              {route.tools.map((t, i) => (
                <li key={`${t.name}-${i}`} className={t.ok ? 'ok' : 'failed'}>
                  {t.ok ? '✓' : '✗'} {t.name}
                </li>
              ))}
            </ul>
          </dd>
        </>
      )}
      <dt>Tempos</dt>
      <dd>
        roteamento {fmtMs(route.routingMs)}
        {route.firstTokenMs !== undefined ? ` · primeiro token ${fmtMs(route.firstTokenMs)}` : ''}
      </dd>
    </>
  );
}

/** A route on its own (the "Depuração" panel). */
export function RouteDetails({ route }: { route: RouteRecord }) {
  return (
    <dl className="msg-details route-details">
      <RouteRows route={route} />
    </dl>
  );
}
