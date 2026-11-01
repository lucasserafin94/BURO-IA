import { useEffect, useState } from 'react';
import { ActivityIndicator, Image, Platform, Pressable, StyleSheet, Text, View } from 'react-native';
import { useVideoPlayer, VideoView } from 'expo-video';
import type { AssetInfo } from '../lib/chat';
import { useRemote } from '../lib/remote';
import { useTheme } from '../lib/theme';

const MB = 1024 * 1024;
/** Images up to this size load by themselves; bigger files on tap. */
const AUTO_LOAD = 4 * MB;

/** Saves or shares the file from this phone (gallery, WhatsApp, Drive…). */
export async function share(uri: string, name: string) {
  if (Platform.OS === 'web') {
    const a = document.createElement('a');
    a.href = uri;
    a.download = name;
    a.click();
    return;
  }
  let fileUri = uri;
  if (uri.startsWith('data:')) {
    // Images arrive as data: URIs; sharing needs a file.
    const { File, Paths } = await import('expo-file-system');
    const { fromBase64 } = await import('@buro/protocol');
    const f = new File(Paths.cache, `${Date.now()}-${name.replace(/[^\w.-]/g, '_') || 'imagem.png'}`);
    f.create();
    f.write(fromBase64(uri.slice(uri.indexOf(',') + 1)));
    fileUri = f.uri;
  }
  const Sharing = await import('expo-sharing');
  await Sharing.shareAsync(fileUri, { dialogTitle: name });
}

function Actions({ asset, uri }: { asset: AssetInfo; uri: string }) {
  const t = useTheme();
  const call = useRemote((s) => s.call);
  const [note, setNote] = useState<string | null>(null);
  return (
    <View style={styles.actions}>
      <Pressable accessibilityRole="button" onPress={() => void share(uri, asset.name)}>
        <Text style={{ color: t.accentStrong, fontSize: 13 }}>Salvar / compartilhar</Text>
      </Pressable>
      <Pressable
        accessibilityRole="button"
        onPress={() =>
          void call('openOutput', { id: asset.assetId }).then(
            () => setNote('Aberto no computador'),
            (e) => setNote(e instanceof Error ? e.message : String(e)),
          )
        }
      >
        <Text style={{ color: t.textFaint, fontSize: 13 }}>Abrir no computador</Text>
      </Pressable>
      {note ? <Text style={{ color: t.textFaint, fontSize: 12 }}>{note}</Text> : null}
    </View>
  );
}

function Video({ uri }: { uri: string }) {
  const player = useVideoPlayer(uri);
  return <VideoView style={styles.media} player={player} nativeControls contentFit="contain" />;
}

/** An image or video made on the computer, fetched through the encrypted channel. */
export function AssetView({ asset }: { asset: AssetInfo }) {
  const t = useTheme();
  const data = useRemote((s) => s.assets[asset.assetId]);
  const load = useRemote((s) => s.loadAsset);
  const auto = asset.kind === 'image' && asset.size <= AUTO_LOAD;

  useEffect(() => {
    if (auto && !data) load(asset.assetId, asset.kind, asset.name);
  }, [auto, data, load, asset]);

  if (data?.status === 'ready' && data.uri) {
    return (
      <View>
        {asset.kind === 'video' ? (
          <Video uri={data.uri} />
        ) : (
          <Image source={{ uri: data.uri }} style={styles.media} resizeMode="contain" accessibilityLabel={asset.name} />
        )}
        <Actions asset={asset} uri={data.uri} />
      </View>
    );
  }
  if (data?.status === 'loading') {
    const pct = data.total ? Math.round((100 * data.received) / data.total) : 0;
    return (
      <View style={[styles.placeholder, { backgroundColor: t.bgSunken }]}>
        <ActivityIndicator />
        <Text style={{ color: t.textSoft }}>Trazendo do computador… {pct}%</Text>
      </View>
    );
  }
  return (
    <Pressable
      accessibilityRole="button"
      onPress={() => load(asset.assetId, asset.kind, asset.name)}
      style={[styles.placeholder, { backgroundColor: t.bgSunken }]}
    >
      <Text style={{ color: t.text }}>
        {asset.kind === 'video' ? 'Vídeo' : 'Imagem'} · {(asset.size / MB).toFixed(1)} MB
      </Text>
      <Text style={{ color: t.accentStrong }}>{data?.status === 'error' ? 'Tentar de novo' : 'Baixar'}</Text>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  actions: { flexDirection: 'row', flexWrap: 'wrap', gap: 16, marginTop: 6 },
  media: { width: '100%', aspectRatio: 1, borderRadius: 10, marginTop: 6 },
  placeholder: { padding: 16, borderRadius: 10, alignItems: 'center', gap: 6, marginTop: 6 },
});
