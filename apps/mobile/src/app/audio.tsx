// "Áudio": voice recognition on the computer (for voice messages) and the
// voice this phone uses to read answers aloud.
import { useEffect, useState } from 'react';
import { ScrollView, StyleSheet } from 'react-native';
import * as Speech from 'expo-speech';
import type { AppSettings, SpeechStatus } from '@buro/shared-types';
import { Btn, Label, Row, Section, Segmented, Status, useAction, useCallData } from '../components/ui';

export default function Audio() {
  const status = useCallData<SpeechStatus>('getSpeechStatus');
  const settings = useCallData<AppSettings>('getSettings');
  const tts = useCallData<{
    supported: boolean;
    ready: boolean;
    recommendedRef: string | null;
    recommendedName: string | null;
    recommendedSize: number | null;
  }>('getTtsStatus');
  const installVoice = async () => {
    const ref = tts.data?.recommendedRef;
    if (!ref) return;
    if ((await action.run('startModelDownload', { modelRef: ref, modelId: null }, '')) !== null) {
      setTimeout(() => void tts.reload(), 5000);
    }
  };
  const action = useAction();
  const [voices, setVoices] = useState<Speech.Voice[]>([]);
  const s = status.data;

  useEffect(() => {
    void Speech.getAvailableVoicesAsync().then((v) => setVoices(v.filter((x) => x.language.startsWith('pt'))));
  }, []);

  const install = async () => {
    if ((await action.run('prepareSpeech', {}, '')) !== null) void status.reload();
  };

  return (
    <ScrollView contentContainerStyle={styles.body}>
      <Status loading={!s && !status.error} error={status.error ?? action.error} />
      {s ? (
        <Section title="Reconhecimento de voz (no computador)">
          <Row last>
            <Label
              title={s.ready ? 'Instalado' : s.supported ? 'Não instalado' : 'Indisponível neste computador'}
              detail={
                s.ready
                  ? 'Suas mensagens de voz são transcritas no computador, sem internet.'
                  : `${s.recommendedName ?? 'Whisper'}${s.recommendedSize ? ` · ${Math.round(s.recommendedSize / 1024 ** 2)} MB` : ''}`
              }
            />
            {!s.ready && s.supported ? <Btn title="Instalar" onPress={() => void install()} /> : null}
          </Row>
        </Section>
      ) : null}
      {tts.data ? (
        <Section title="Voz natural (no computador)">
          <Row last>
            <Label
              title={
                tts.data.ready ? 'Instalada' : tts.data.supported ? 'Não instalada' : 'Indisponível neste computador'
              }
              detail={
                tts.data.ready
                  ? '"Ouvir" e "me mande um áudio" usam esta voz; o áudio é feito no computador.'
                  : `${tts.data.recommendedName ?? 'Voz Piper'}${tts.data.recommendedSize ? ` · ${Math.round(tts.data.recommendedSize / 1024 ** 2)} MB` : ''}`
              }
            />
            {!tts.data.ready && tts.data.supported && tts.data.recommendedRef ? (
              <Btn title="Instalar" onPress={() => void installVoice()} disabled={action.busy} />
            ) : null}
          </Row>
        </Section>
      ) : null}
      {settings.data ? (
        <Section title="Respostas em áudio (feitas no computador)">
          <Row last>
            <Label
              title="Voz das respostas"
              detail='Quando você pede "me mande um áudio": voz do sistema ou voz natural (Piper), gerada no computador.'
            />
          </Row>
          <Row last>
            <Segmented<string>
              value={settings.data.speakMode ?? 'system'}
              onChange={async (v) => {
                const r = await action.run<AppSettings>('updateSettings', { speakMode: v }, '');
                if (r) settings.setData(r);
              }}
              options={[
                { value: 'system', label: 'Sistema' },
                { value: 'neural', label: 'Natural' },
              ]}
            />
          </Row>
        </Section>
      ) : null}
      <Section title="Leitura em voz alta (neste celular)">
        <Row last>
          <Label
            title={voices.length ? `${voices.length} vozes em português` : 'Voz padrão do celular'}
            detail='O botão "Ouvir" nas respostas usa a voz do próprio celular.'
          />
          <Btn title="Testar" kind="ghost" onPress={() => Speech.speak('Olá! Eu sou o BURO.', { language: 'pt-BR' })} />
        </Row>
      </Section>
    </ScrollView>
  );
}

const styles = StyleSheet.create({ body: { padding: 16, paddingBottom: 48 } });
