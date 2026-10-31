import { useEffect } from 'react';
import { ActivityIndicator, Image, Pressable, StyleSheet, Text, View } from 'react-native';
import { useVideoPlayer, VideoView } from 'expo-video';
import type { AssetInfo } from '../lib/chat';
import { useRemote } from '../lib/remote';
import { useTheme } from '../lib/theme';

const MB = 1024 * 1024;
/** Images up to this size load by themselves; bigger files on tap. */
const AUTO_LOAD = 4 * MB;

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
    return asset.kind === 'video' ? (
      <Video uri={data.uri} />
    ) : (
      <Image source={{ uri: data.uri }} style={styles.media} resizeMode="contain" accessibilityLabel={asset.name} />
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
  media: { width: '100%', aspectRatio: 1, borderRadius: 10, marginTop: 6 },
  placeholder: { padding: 16, borderRadius: 10, alignItems: 'center', gap: 6, marginTop: 6 },
});
