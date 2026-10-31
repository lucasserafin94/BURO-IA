import { useEffect, useState } from 'react';
import { Text } from 'react-native';
import { useRemote } from '../lib/remote';
import { pushProblem, setupPush } from '../lib/push';
import { getItem, setItem } from '../lib/storage';
import { useTheme } from '../lib/theme';
import { Label, Row, Section, Toggle } from './ui';

export const PUSH_KEY = 'buro.push';

/** Registers (or removes) this phone's push token on the computer. */
export async function syncPush(call: ReturnType<typeof useRemote.getState>['call']): Promise<string | null> {
  if ((await getItem(PUSH_KEY)) !== 'on') return null;
  const s = await setupPush();
  if (!s.ok) return pushProblem(s);
  await call('setPushToken', { token: s.token });
  return null;
}

export function PushToggle() {
  const t = useTheme();
  const call = useRemote((s) => s.call);
  const [on, setOn] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    void getItem(PUSH_KEY).then((v) => setOn(v === 'on'));
  }, []);

  const change = async (v: boolean) => {
    setProblem(null);
    try {
      if (v) {
        const s = await setupPush();
        if (!s.ok) {
          setProblem(pushProblem(s));
          return;
        }
        await call('setPushToken', { token: s.token });
      } else {
        await call('setPushToken', { token: null });
      }
      await setItem(PUSH_KEY, v ? 'on' : 'off');
      setOn(v);
    } catch (e) {
      setProblem(e instanceof Error ? e.message : String(e));
    }
  };

  return (
    <Section title="Notificações">
      <Row last>
        <Label
          title="Avisar com o app fechado"
          detail="Resposta pronta, autorização pedida e lembretes. O aviso não leva o conteúdo da conversa."
        />
        <Toggle label="Notificações" value={on} onChange={(v) => void change(v)} />
      </Row>
      {problem ? <Text style={{ color: t.danger, padding: 12 }}>{problem}</Text> : null}
    </Section>
  );
}
