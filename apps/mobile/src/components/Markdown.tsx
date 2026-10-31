import { Platform, StyleSheet, Text, View } from 'react-native';
import { parseMarkdown, type Inline } from '../lib/markdown';
import { useTheme } from '../lib/theme';

const mono = Platform.select({ ios: 'Menlo', default: 'monospace' });

export function Markdown({ text }: { text: string }) {
  const t = useTheme();
  const inline = (parts: Inline[]) =>
    parts.map((p, i) => (
      <Text
        key={i}
        style={[
          p.bold && { fontWeight: '700' },
          p.italic && { fontStyle: 'italic' },
          p.code && { fontFamily: mono, backgroundColor: t.bgSunken, fontSize: 13 },
        ]}
      >
        {p.text}
      </Text>
    ));
  return (
    <View style={{ gap: 6 }}>
      {parseMarkdown(text).map((b, i) => {
        switch (b.kind) {
          case 'code':
            return (
              <Text key={i} selectable style={[styles.code, { backgroundColor: t.bgSunken, color: t.text }]}>
                {b.text}
              </Text>
            );
          case 'h':
            return (
              <Text
                key={i}
                selectable
                style={[styles.text, { color: t.text, fontWeight: '700', fontSize: b.level <= 2 ? 18 : 16 }]}
              >
                {inline(b.inline)}
              </Text>
            );
          case 'li':
            return (
              <View key={i} style={styles.li}>
                <Text style={[styles.text, { color: t.textSoft }]}>{b.marker}</Text>
                <Text selectable style={[styles.text, { color: t.text, flex: 1 }]}>
                  {inline(b.inline)}
                </Text>
              </View>
            );
          case 'p':
            return (
              <Text key={i} selectable style={[styles.text, { color: t.text }]}>
                {inline(b.inline)}
              </Text>
            );
        }
      })}
    </View>
  );
}

const styles = StyleSheet.create({
  text: { fontSize: 15, lineHeight: 21 },
  li: { flexDirection: 'row', gap: 6, paddingLeft: 4 },
  code: { fontFamily: mono, fontSize: 12.5, padding: 10, borderRadius: 8 },
});
