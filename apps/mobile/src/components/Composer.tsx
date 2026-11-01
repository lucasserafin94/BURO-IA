import { useEffect, useState } from 'react';
import {
  ActivityIndicator,
  Alert,
  Keyboard,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  TextInput,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import * as DocumentPicker from 'expo-document-picker';
import * as ImagePicker from 'expo-image-picker';
import { AudioModule, RecordingPresets, setAudioModeAsync, useAudioRecorder, useAudioRecorderState } from 'expo-audio';
import type { AttachmentRef } from '@buro/protocol';
import { CallError, useRemote } from '../lib/remote';
import { MAX_FILE_BYTES, kindOf, readBytes } from '../lib/files';
import { useTheme } from '../lib/theme';

interface Picked {
  name: string;
  kind: AttachmentRef['kind'];
  bytes: Uint8Array;
}

export function Composer({
  connected,
  busy,
  onSend,
  onStop,
}: {
  connected: boolean;
  busy: boolean;
  onSend: (text: string, attachments: AttachmentRef[]) => boolean;
  onStop: () => void;
}) {
  const t = useTheme();
  const insets = useSafeAreaInsets();
  // With the keyboard open the gesture bar is under it: no gap above the keys.
  const [keyboard, setKeyboard] = useState(false);
  useEffect(() => {
    const show = Keyboard.addListener('keyboardDidShow', () => setKeyboard(true));
    const hide = Keyboard.addListener('keyboardDidHide', () => setKeyboard(false));
    return () => {
      show.remove();
      hide.remove();
    };
  }, []);
  const { upload, call } = useRemote();
  const [text, setText] = useState('');
  const [files, setFiles] = useState<Picked[]>([]);
  const [working, setWorking] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const recorder = useAudioRecorder(RecordingPresets.HIGH_QUALITY);
  const rec = useAudioRecorderState(recorder);

  const add = async (uri: string, name: string, mime?: string | null) => {
    const bytes = await readBytes(uri);
    if (bytes.length > MAX_FILE_BYTES) {
      setError(`${name} é grande demais (máximo 50 MB).`);
      return;
    }
    setFiles((f) => [...f, { name, kind: kindOf(name, mime), bytes }].slice(0, 10));
  };

  const pickPhoto = async () => {
    const r = await ImagePicker.launchImageLibraryAsync({ mediaTypes: ['images'], quality: 0.8 });
    if (r.canceled) return;
    for (const a of r.assets) await add(a.uri, a.fileName ?? `foto-${Date.now()}.jpg`, a.mimeType);
  };

  const takePhoto = async () => {
    const perm = await ImagePicker.requestCameraPermissionsAsync();
    if (!perm.granted) {
      setError('Sem acesso à câmera. Libere nas configurações do celular.');
      return;
    }
    const r = await ImagePicker.launchCameraAsync({ mediaTypes: ['images'], quality: 0.8 });
    if (r.canceled) return;
    for (const a of r.assets) await add(a.uri, a.fileName ?? `foto-${Date.now()}.jpg`, a.mimeType);
  };

  const pickFile = async () => {
    const r = await DocumentPicker.getDocumentAsync({ multiple: true, copyToCacheDirectory: true });
    if (r.canceled) return;
    for (const a of r.assets) await add(a.uri, a.name, a.mimeType);
  };

  const attach = () => {
    setError(null);
    if (Platform.OS === 'web') {
      void pickFile();
      return;
    }
    Alert.alert('Enviar ao computador', 'O arquivo vai cifrado e o BURO lê no computador.', [
      { text: 'Tirar foto', onPress: () => void takePhoto() },
      { text: 'Foto da galeria', onPress: () => void pickPhoto() },
      { text: 'Arquivo (PDF, texto, áudio…)', onPress: () => void pickFile() },
      { text: 'Cancelar', style: 'cancel' },
    ]);
  };

  const send = async () => {
    const body = text.trim();
    if (!body && files.length === 0) return;
    setError(null);
    try {
      const refs: AttachmentRef[] = [];
      for (const f of files) {
        setWorking(`Enviando ${f.name}…`);
        refs.push(await upload(f.bytes, f.name, f.kind));
      }
      if (onSend(body, refs)) {
        setText('');
        setFiles([]);
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setWorking(null);
    }
  };

  /** Voice message: recorded here, transcribed on the computer, sent as text. */
  const voice = async () => {
    setError(null);
    if (rec.isRecording) {
      await recorder.stop();
      const uri = recorder.uri;
      if (!uri) return;
      try {
        setWorking('Enviando áudio…');
        const bytes = await readBytes(uri);
        const ref = await upload(bytes, `voz-${Date.now()}.m4a`, 'audio');
        setWorking('Transcrevendo no computador…');
        let r: { text: string };
        try {
          r = await call<{ text: string }>('transcribeUpload', { uploadId: ref.uploadId });
        } catch (e) {
          if (e instanceof CallError && e.code === 'no_model') {
            await call('prepareSpeech');
            setError('O reconhecimento de voz está sendo instalado no computador. Grave de novo em alguns minutos.');
            return;
          }
          throw e;
        }
        const spoken = r.text.trim();
        if (!spoken) {
          setError('Não entendi o áudio. Tente de novo.');
          return;
        }
        // Like the computer's microphone: the text lands in the box to review.
        setText((cur) => (cur.trim() ? `${cur.trim()} ${spoken}` : spoken));
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        setWorking(null);
      }
      return;
    }
    const perm = await AudioModule.requestRecordingPermissionsAsync();
    if (!perm.granted) {
      setError('Sem acesso ao microfone. Libere nas configurações do celular.');
      return;
    }
    await setAudioModeAsync({ playsInSilentMode: true, allowsRecording: true });
    await recorder.prepareToRecordAsync();
    recorder.record();
  };

  const canSend = connected && !working && (text.trim().length > 0 || files.length > 0);
  return (
    <View style={{ backgroundColor: t.bgElev, borderTopWidth: StyleSheet.hairlineWidth, borderColor: t.border }}>
      {files.length ? (
        <View style={styles.chips}>
          {files.map((f, i) => (
            <Pressable
              key={`${f.name}-${i}`}
              onPress={() => setFiles((all) => all.filter((_, j) => j !== i))}
              style={[styles.chip, { backgroundColor: t.bgSunken }]}
              accessibilityLabel={`Remover ${f.name}`}
            >
              <Text style={{ color: t.text, fontSize: 12 }} numberOfLines={1}>
                {f.name} ✕
              </Text>
            </Pressable>
          ))}
        </View>
      ) : null}
      {working || rec.isRecording ? (
        <View style={styles.status}>
          {working ? <ActivityIndicator size="small" /> : null}
          <Text style={{ color: rec.isRecording ? t.danger : t.textSoft }}>
            {rec.isRecording ? `Gravando… ${Math.round(rec.durationMillis / 1000)} s — toque ■ para enviar` : working}
          </Text>
        </View>
      ) : null}
      {error ? <Text style={[styles.status, { color: t.danger }]}>{error}</Text> : null}
      <View style={[styles.row, { paddingBottom: 8 + (keyboard ? 0 : insets.bottom) }]}>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="Anexar"
          disabled={!connected || !!working}
          onPress={attach}
          style={[styles.icon, { borderColor: t.border }]}
        >
          <Text style={{ color: t.text, fontSize: 20 }}>📎</Text>
        </Pressable>
        <TextInput
          value={text}
          onChangeText={setText}
          placeholder={connected ? 'Mensagem para o BURO' : 'Sem conexão com o computador'}
          placeholderTextColor={t.textFaint}
          editable={connected && !rec.isRecording}
          multiline
          style={[styles.input, { color: t.text }]}
          accessibilityLabel="Mensagem"
        />
        {busy ? (
          <Pressable
            accessibilityRole="button"
            onPress={onStop}
            style={[styles.send, { borderColor: t.border, borderWidth: 1 }]}
          >
            <Text style={{ color: t.text }}>Parar</Text>
          </Pressable>
        ) : text.trim() || files.length ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Enviar"
            disabled={!canSend}
            onPress={() => void send()}
            style={[styles.send, { backgroundColor: canSend ? t.accent : t.bgSunken }]}
          >
            <Text style={{ color: t.accentText, fontWeight: '600' }}>Enviar</Text>
          </Pressable>
        ) : (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={rec.isRecording ? 'Parar e enviar áudio' : 'Gravar mensagem de voz'}
            disabled={!connected || !!working}
            onPress={() => void voice()}
            style={[styles.send, { backgroundColor: rec.isRecording ? t.danger : t.accent }]}
          >
            <Text style={{ color: t.accentText, fontWeight: '700' }}>{rec.isRecording ? '■' : '🎤'}</Text>
          </Pressable>
        )}
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'flex-end', padding: 8, gap: 8 },
  icon: { width: 40, height: 40, borderRadius: 10, borderWidth: 1, alignItems: 'center', justifyContent: 'center' },
  input: { flex: 1, maxHeight: 140, fontSize: 15, paddingHorizontal: 8, paddingVertical: 8 },
  send: { paddingVertical: 10, paddingHorizontal: 16, borderRadius: 10, minWidth: 48, alignItems: 'center' },
  chips: { flexDirection: 'row', flexWrap: 'wrap', gap: 6, paddingHorizontal: 10, paddingTop: 8 },
  chip: { paddingHorizontal: 10, paddingVertical: 4, borderRadius: 12, maxWidth: 220 },
  status: { flexDirection: 'row', gap: 8, alignItems: 'center', paddingHorizontal: 12, paddingTop: 8 },
});
