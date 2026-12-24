// "Agente": what the agent may do without asking, and the audit log.
import { ScrollView, StyleSheet, Text } from 'react-native';
import type { AgentPermissions, AppSettings, AuditEntry } from '@buro/shared-types';
import { useTheme } from '../lib/theme';
import { Label, Row, Section, Segmented, Status, Toggle, useAction, useCallData } from '../components/ui';
import { useState } from 'react';

// Same words as the computer's Agente screen.
const DECISION: Record<string, string> = {
  allowed: 'automático',
  approved_by_user: 'você autorizou',
  approved_by_mode: 'autorizado pelo modo',
  denied_by_user: 'você negou',
  denied_by_policy: 'bloqueado',
  denied: 'negado',
  failed: 'falhou',
};
const ACTION: Record<string, string> = {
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
  McpRead: 'Ferramenta MCP (leitura)',
  McpWrite: 'Ferramenta MCP (altera)',
  McpDestructive: 'Ferramenta MCP (pode apagar)',
};

export default function Agent() {
  const t = useTheme();
  const settings = useCallData<AppSettings>('getSettings');
  const audit = useCallData<AuditEntry[]>('listAuditLog', { limit: 100 });
  const action = useAction();
  const s = settings.data;
  // Like the computer: the agent's actions by default; all entries on demand.
  const [everything, setEverything] = useState(false);
  const entries = (audit.data ?? []).filter((e) => everything || e.actor === 'agent');

  const setMode = async (v: AgentPermissions) => {
    const r = await action.run<AppSettings>(
      'updateSettings',
      { agentPermissions: v },
      'Confirme para o agente agir com menos perguntas',
    );
    if (r) settings.setData(r);
  };

  return (
    <ScrollView contentContainerStyle={styles.body}>
      <Status loading={!s && !settings.error} error={settings.error ?? action.error} />
      {s ? (
        <Section title="O que o agente faz sem perguntar">
          <Row last>
            <Label
              title={
                s.agentPermissions === 'ask'
                  ? 'Toda ação que muda algo pede autorização.'
                  : s.agentPermissions === 'allowEdits'
                    ? 'Cria e edita arquivos e usa sites sozinho; apagar e comandos perguntam.'
                    : 'Faz tudo sem perguntar (instalar e pagar sempre perguntam).'
              }
              detail="Pastas do sistema e as pastas principais nunca podem ser apagadas. Liberar mais pede biometria."
            />
          </Row>
          <Row last>
            <Segmented<AgentPermissions>
              value={s.agentPermissions}
              onChange={(v) => void setMode(v)}
              options={[
                { value: 'ask', label: 'Perguntar' },
                { value: 'allowEdits', label: 'Edições' },
                { value: 'allowAll', label: 'Tudo' },
              ]}
            />
          </Row>
        </Section>
      ) : null}
      <Section title="Registro de ações">
        <Row>
          <Label title="Mostrar tudo" detail="Também conexões, celulares e mudanças de configuração." />
          <Toggle label="Mostrar tudo" value={everything} onChange={setEverything} />
        </Row>
        <Status error={audit.error} />
        {entries.length === 0 && audit.data ? (
          <Row last>
            <Label title="Nada registrado ainda." />
          </Row>
        ) : null}
        {entries.map((e, i, all) => (
          <Row key={e.id} last={i === all.length - 1}>
            <Label
              title={`${ACTION[e.action] ?? e.action}${e.target ? ` · ${e.target}` : ''}`}
              detail={`${new Date(e.at).toLocaleString('pt-BR', { dateStyle: 'short', timeStyle: 'short' })} · ${e.actor} · ${DECISION[e.decision] ?? e.decision}`}
            />
          </Row>
        ))}
      </Section>
      <Text style={{ color: t.textFaint, fontSize: 12 }}>
        Tudo o que o agente e os celulares fazem no computador fica neste registro.
      </Text>
    </ScrollView>
  );
}

const styles = StyleSheet.create({ body: { padding: 16, paddingBottom: 48 } });
