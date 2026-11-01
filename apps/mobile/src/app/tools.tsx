import { ScrollView, StyleSheet, Text } from 'react-native';
import type { McpServerSummary, McpServerState, McpToolRisk } from '@buro/shared-types';
import { useTheme } from '../lib/theme';
import { Btn, Label, Row, Section, Status, useCallData } from '../components/ui';

const STATE: Record<McpServerState, string> = {
  stopped: 'Parado',
  installing: 'Instalando no computador…',
  starting: 'Conectando…',
  running: 'Conectado',
  failed: 'Com erro',
};

const RISK: Record<McpToolRisk, string> = {
  read: 'só lê',
  write: 'altera',
  destructive: 'pode apagar',
};

/** MCP servers connected on the computer. Adding servers, tokens and
 * permissions stay on the computer; here the person sees what the agent can
 * use. Approvals of these tools arrive in the chat like any other. */
export default function Tools() {
  const t = useTheme();
  const list = useCallData<McpServerSummary[]>('listMcpServers');
  const servers = list.data ?? [];
  return (
    <ScrollView contentContainerStyle={styles.body}>
      <Text style={{ color: t.textSoft, marginBottom: 14 }}>
        Servidores MCP dão ao agente ferramentas novas (banco de dados, pastas, GitHub, Notion). Para adicionar um
        servidor, guardar um token ou mudar permissões, use Configurações → Ferramentas no computador. Cada ação pede
        autorização como as outras, inclusive aqui no celular.
      </Text>
      <Status loading={!list.data && !list.error} error={list.error} />
      {list.data && servers.length === 0 ? (
        <Text style={{ color: t.textSoft }}>Nenhum servidor conectado no computador.</Text>
      ) : null}
      {servers.map((s) => (
        <Section key={s.id} title={s.name}>
          <Row>
            <Label
              title={s.enabled ? STATE[s.state] : 'Desativado'}
              detail={[s.description, s.needsInternet ? 'só com a internet ligada' : null, s.message]
                .filter(Boolean)
                .join(' · ')}
            />
          </Row>
          {s.tools.map((tool, i) => (
            <Row key={tool.name} last={i === s.tools.length - 1}>
              <Label
                title={`${tool.name} · ${RISK[tool.risk]}`}
                detail={[
                  tool.policy === 'off' ? 'desligada' : tool.policy === 'allow' ? 'sem perguntar' : 'pergunta',
                  tool.description,
                ]
                  .filter(Boolean)
                  .join(' · ')}
              />
            </Row>
          ))}
        </Section>
      ))}
      <Btn title="Atualizar" kind="ghost" onPress={() => void list.reload()} />
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  body: { padding: 16, paddingBottom: 40 },
});
