import { Alert, Platform, Pressable, ScrollView, StyleSheet, Text } from 'react-native';
import { router } from 'expo-router';
import type { AppSettings, InstalledModelView } from '@buro/shared-types';
import { useRemote } from '../lib/remote';
import { useTheme } from '../lib/theme';
import { Btn, Label, Row, Section, Segmented, Status, Toggle, useAction, useCallData } from '../components/ui';
import { PushToggle } from '../components/PushToggle';

const SCOPES: Record<string, string> = {
  settings: 'Configurações',
  models: 'Modelos',
  tasks: 'Tarefas e lembretes',
  memory: 'Memória',
  skills: 'Skills',
  conversations: 'Renomear, apagar e exportar conversas',
  browser: 'Navegador do BURO',
};

/** The computer's Settings sections, in the same order. */
const PAGES = [
  { href: '/models', title: 'Modelos', detail: 'Instalar, remover, recomendados' },
  { href: '/tasks', title: 'Tarefas', detail: 'Lembretes e tarefas agendadas' },
  { href: '/skills', title: 'Skills', detail: 'Ativar, criar e apagar' },
  { href: '/tools', title: 'Ferramentas (MCP)', detail: 'Servidores conectados no computador' },
  { href: '/memory', title: 'Memória', detail: 'O que o BURO lembra' },
  { href: '/agent', title: 'Agente', detail: 'O que faz sem perguntar e o registro' },
  { href: '/audio', title: 'Áudio', detail: 'Voz no computador e leitura em voz alta' },
  { href: '/privacy', title: 'Privacidade', detail: 'Internet, SearXNG e dados' },
  { href: '/advanced', title: 'Avançado', detail: 'Placa de vídeo, detalhes e catálogo' },
] as const;

/** The computer's side panel and browser panel. */
const PANELS = [
  { href: '/environment', title: 'Ambiente', detail: 'Hardware, motores e modelos na memória' },
  { href: '/outputs', title: 'Saídas', detail: 'Imagens, vídeos e arquivos gerados' },
  { href: '/browser', title: 'Navegador', detail: 'Ver e usar o navegador do BURO' },
] as const;

export default function Settings() {
  const t = useTheme();
  const { host, connection, unpair } = useRemote();
  const settings = useCallData<AppSettings>('getSettings');
  const models = useCallData<InstalledModelView[]>('listInstalledModels');
  const perms = useCallData<{ scopes: { scope: string; allowed: boolean }[] }>('getPermissions');
  const action = useAction();
  const s = settings.data;
  const chatModels = (models.data ?? []).filter((m) => m.runtime === 'llamaCpp');

  const update = async (patch: Partial<AppSettings>) => {
    const r = await action.run<AppSettings>(
      'updateSettings',
      patch as Record<string, unknown>,
      'Confirme para mudar esta configuração no computador',
    );
    if (r) settings.setData(r);
  };

  const forget = async () => {
    await unpair();
    router.replace('/pair');
  };
  const confirm = () => {
    const msg = 'Este celular deixa de acessar o computador. Para voltar, pareie de novo com um QR code.';
    if (Platform.OS === 'web') {
      if (globalThis.confirm?.(msg)) void forget();
      return;
    }
    Alert.alert('Desparear?', msg, [
      { text: 'Cancelar', style: 'cancel' },
      { text: 'Desparear', style: 'destructive', onPress: () => void forget() },
    ]);
  };

  return (
    <ScrollView contentContainerStyle={styles.body}>
      <Section title="Computador">
        <Row last>
          <Label
            title={host?.hostName ?? '—'}
            detail={
              connection.kind === 'connected'
                ? `Conectado · BURO ${connection.host.appVersion}${connection.host.capabilities.length ? ` · ${connection.host.capabilities.join(', ')}` : ''}`
                : connection.kind === 'host_offline'
                  ? 'Desligado ou sem internet'
                  : 'Conectando…'
            }
          />
        </Row>
      </Section>

      {(
        [
          ['Configurações do computador', PAGES],
          ['Painéis', PANELS],
        ] as const
      ).map(([title, pages]) => (
        <Section key={title} title={title}>
          {pages.map((p, i) => (
            <Pressable key={p.href} onPress={() => router.push(p.href)} accessibilityRole="button">
              <Row last={i === pages.length - 1}>
                <Label title={p.title} detail={p.detail} />
                <Text style={{ color: t.textFaint, fontSize: 18 }}>›</Text>
              </Row>
            </Pressable>
          ))}
        </Section>
      ))}

      <Status loading={!s && !settings.error} error={settings.error ?? action.error} />
      {s ? (
        <>
          <Section title="Geral">
            <Row>
              <Label
                title="Escolher o modelo sozinho"
                detail="O BURO usa o melhor modelo instalado para cada pedido."
              />
              <Toggle
                label="Escolher o modelo sozinho"
                value={s.autoMode}
                onChange={(v) => void update({ autoMode: v })}
              />
            </Row>
            {!s.autoMode
              ? chatModels.map((m) => (
                  <Pressable key={m.name} onPress={() => void update({ chatModel: m.name })} accessibilityRole="button">
                    <Row>
                      <Label title={m.displayName} detail={m.quantization} />
                      <Text style={{ color: t.accentStrong }}>{s.chatModel === m.name ? '●' : '○'}</Text>
                    </Row>
                  </Pressable>
                ))
              : null}
            <Row>
              <Label
                title="Instalar automaticamente o que faltar"
                detail="Ex.: um modelo de imagem quando você pede uma imagem. Ligar pede biometria."
              />
              <Toggle
                label="Instalar automaticamente"
                value={s.autoInstall}
                onChange={(v) => void update({ autoInstall: v })}
              />
            </Row>
            <Row>
              <Label
                title="Modo sem censura"
                detail="Respostas diretas sobre qualquer assunto, sem sermões; imagens e vídeos seguem o pedido. Continua sem inventar fatos. Ligar pede biometria."
              />
              <Toggle
                label="Modo sem censura"
                value={s.uncensoredMode}
                onChange={(v) => void update({ uncensoredMode: v })}
              />
            </Row>
            <Row last>
              <Label
                title="Janela de contexto"
                detail="Modelos do computador: maior lembra mais da conversa e usa mais memória de vídeo. Na nuvem o BURO usa o máximo do modelo."
              />
            </Row>
            <Row last>
              <Segmented<string>
                value={String(s.contextWindow)}
                onChange={(v) => void update({ contextWindow: Number(v) })}
                options={['0', '4096', '8192', '16384', '32768', '65536', '131072'].map((v) => ({
                  value: v,
                  label: v === '0' ? 'Auto' : `${Number(v) / 1024}k`,
                }))}
              />
            </Row>
          </Section>
        </>
      ) : null}

      <PushToggle />

      <Section title="O que este celular pode fazer">
        {(perms.data?.scopes ?? []).map((p, i, all) => (
          <Row key={p.scope} last={i === all.length - 1}>
            <Label title={SCOPES[p.scope] ?? p.scope} />
            <Text style={{ color: p.allowed ? t.ok : t.danger }}>{p.allowed ? 'Permitido' : 'Bloqueado'}</Text>
          </Row>
        ))}
      </Section>
      <Text style={{ color: t.textFaint, fontSize: 12, marginBottom: 18 }}>
        Mude as permissões no computador: Configurações → Conexões → App BURO no celular. Conversar e pedir ações ao
        agente é sempre permitido, e cada ação no computador pede autorização.
      </Text>

      <Section title="Segurança">
        <Row last>
          <Label
            title="Cifrado de ponta a ponta"
            detail="O relay só repassa dados que não consegue ler. O celular não roda IA nem executa nada: toda resposta e toda ação acontecem no computador."
          />
        </Row>
      </Section>
      <Btn title="Desparear este celular" kind="danger" onPress={confirm} />
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  body: { padding: 16, paddingBottom: 48 },
});
