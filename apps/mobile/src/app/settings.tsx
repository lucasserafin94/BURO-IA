import { Alert, Platform, Pressable, ScrollView, StyleSheet, Text } from 'react-native';
import { router } from 'expo-router';
import type { AgentPermissions, AppSettings, InstalledModelView, InternetAccess } from '@buro/shared-types';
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
  conversations: 'Renomear e apagar conversas',
};

const PAGES = [
  { href: '/tasks', title: 'Tarefas e lembretes' },
  { href: '/memory', title: 'Memória' },
  { href: '/models', title: 'Modelos' },
  { href: '/skills', title: 'Skills' },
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

      <Section title="Funções do computador">
        {PAGES.map((p, i) => (
          <Pressable key={p.href} onPress={() => router.push(p.href)} accessibilityRole="button">
            <Row last={i === PAGES.length - 1}>
              <Label title={p.title} />
              <Text style={{ color: t.textFaint }}>›</Text>
            </Row>
          </Pressable>
        ))}
      </Section>

      <Status loading={!s && !settings.error} error={settings.error ?? action.error} />
      {s ? (
        <>
          <Section title="Internet">
            <Row last>
              <Label
                title="Acesso à internet do BURO"
                detail="Desligada: nada sai do computador. Ligar pede biometria no celular."
              />
            </Row>
            <Row last>
              <Segmented<InternetAccess>
                value={s.internet}
                onChange={(v) => void update({ internet: v })}
                options={[
                  { value: 'off', label: 'Desligada' },
                  { value: 'limited', label: 'Limitada' },
                  { value: 'full', label: 'Total' },
                ]}
              />
            </Row>
          </Section>

          <Section title="Agente no computador">
            <Row last>
              <Label
                title="O que o agente faz sem perguntar"
                detail="Perguntar: toda ação pede autorização. Edições: cria e edita arquivos sozinho; apagar e comandos ainda perguntam. Tudo: nada pergunta (instalar e pagar sempre perguntam). Liberar mais pede biometria."
              />
            </Row>
            <Row last>
              <Segmented<AgentPermissions>
                value={s.agentPermissions}
                onChange={(v) => void update({ agentPermissions: v })}
                options={[
                  { value: 'ask', label: 'Perguntar' },
                  { value: 'allowEdits', label: 'Edições' },
                  { value: 'allowAll', label: 'Tudo' },
                ]}
              />
            </Row>
          </Section>

          <Section title="Modelos">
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
            <Row last>
              <Label title="Janela de contexto" detail="Maior lembra mais da conversa e usa mais memória de vídeo." />
            </Row>
            <Row last>
              <Segmented<string>
                value={String(s.contextWindow)}
                onChange={(v) => void update({ contextWindow: Number(v) })}
                options={['4096', '8192', '16384', '32768'].map((v) => ({ value: v, label: `${Number(v) / 1024}k` }))}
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
