// "Saídas": everything BURO made on the computer (images, videos,
// transcripts, exported texts), viewed or shared from the phone.
import { ScrollView, StyleSheet, Text, View } from 'react-native';
import { router } from 'expo-router';
import type { OutputView } from '@buro/shared-types';
import { useTheme } from '../lib/theme';
import { AssetView } from '../components/AssetView';
import { AnswerFiles } from '../components/MessageExtras';
import { Btn, Status, useCallData } from '../components/ui';

export default function Outputs() {
  const t = useTheme();
  const list = useCallData<OutputView[]>('listOutputs', {});
  const items = (list.data ?? []).filter((o) => o.exists);
  return (
    <ScrollView contentContainerStyle={styles.body}>
      <Status loading={!list.data && !list.error} error={list.error} />
      {list.data && !items.length ? <Text style={{ color: t.textSoft }}>Nada gerado ainda.</Text> : null}
      {items.map((o) => {
        const media = o.kind === 'image' || o.kind === 'video';
        return (
          <View key={o.id} style={[styles.item, { backgroundColor: t.bgElev, borderColor: t.border }]}>
            <Text style={{ color: t.text, fontWeight: '600' }} numberOfLines={1}>
              {o.fileName}
            </Text>
            <Text style={{ color: t.textFaint, fontSize: 12 }}>
              {new Date(o.createdAt).toLocaleString('pt-BR', { dateStyle: 'short', timeStyle: 'short' })}
              {o.size ? ` · ${(o.size / 1024 ** 2).toFixed(1)} MB` : ''}
            </Text>
            {media ? (
              <AssetView asset={{ assetId: o.id, kind: o.kind, name: o.fileName, size: o.size ?? 0 }} />
            ) : (
              <AnswerFiles meta={{ type: 'answer', files: [{ assetId: o.id, name: o.fileName }] }} />
            )}
            <Btn
              title="Abrir a conversa"
              kind="ghost"
              onPress={() => router.push({ pathname: '/chat/[id]', params: { id: o.conversationId } })}
            />
          </View>
        );
      })}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  body: { padding: 12, gap: 12, paddingBottom: 40 },
  item: { padding: 12, borderRadius: 12, borderWidth: StyleSheet.hairlineWidth, gap: 6 },
});
