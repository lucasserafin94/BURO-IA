// "Áudio": voice recognition on the computer (for voice messages) and the
// voice this phone uses to read answers aloud.
import { useEffect, useState } from 'react';
import { ScrollView, StyleSheet } from 'react-native';
import * as Speech from 'expo-speech';
import type { SpeechStatus } from '@buro/shared-types';
import { Btn, Label, Row, Section, Status, useAction, useCallData } from '../components/ui';

export default function Audio() {
  const status = useCallData<SpeechStatus>('getSpeechStatus');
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
