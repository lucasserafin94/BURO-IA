// Small building blocks for the screens that use the computer's functions.
import { useCallback, useEffect, useState, type ReactNode } from 'react';
import { ActivityIndicator, Pressable, StyleSheet, Switch, Text, View } from 'react-native';
import type { RemoteMethod } from '@buro/protocol';
import { CallError, useRemote } from '../lib/remote';
import { verifyUser } from '../lib/verify';
import { useTheme } from '../lib/theme';

/** Loads data from the computer; `reload` after a change. */
export function useCallData<T>(method: RemoteMethod, args?: Record<string, unknown>) {
  const call = useRemote((s) => s.call);
  const connected = useRemote((s) => s.connection.kind === 'connected');
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const key = JSON.stringify(args ?? {});
  const reload = useCallback(async () => {
    try {
      setData(await call<T>(method, args));
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [call, method, key]);
  useEffect(() => {
    if (connected) void reload();
  }, [connected, reload]);
  return { data, error, reload, setData };
}

/**
 * Runs a change on the computer. When it answers "verification_required"
 * (internet on, deleting…), asks for Face ID / biometrics and retries.
 */
export function useAction() {
  const call = useRemote((s) => s.call);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = useCallback(
    async <T,>(method: RemoteMethod, args: Record<string, unknown>, prompt: string): Promise<T | null> => {
      setBusy(true);
      setError(null);
      // Functions with no result (delete, cancel…) answer null: still a success.
      const ok = (v: T) => (v ?? (true as T)) as T;
      try {
        try {
          return ok(await call<T>(method, args));
        } catch (e) {
          if (!(e instanceof CallError) || e.code !== 'verification_required') throw e;
          const problem = await verifyUser(prompt);
          if (problem) {
            setError(problem);
            return null;
          }
          return ok(await call<T>(method, args, true));
        }
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
        return null;
      } finally {
        setBusy(false);
      }
    },
    [call],
  );
  return { run, busy, error };
}

export function Section({ title, children }: { title: string; children: ReactNode }) {
  const t = useTheme();
  return (
    <View style={styles.section}>
      <Text style={[styles.h, { color: t.text }]}>{title}</Text>
      <View style={[styles.card, { backgroundColor: t.bgElev, borderColor: t.border }]}>{children}</View>
    </View>
  );
}

export function Row({ children, last }: { children: ReactNode; last?: boolean }) {
  const t = useTheme();
  return (
    <View style={[styles.row, !last && { borderBottomWidth: StyleSheet.hairlineWidth, borderColor: t.border }]}>
      {children}
    </View>
  );
}

export function Label({ title, detail }: { title: string; detail?: string | null }) {
  const t = useTheme();
  return (
    <View style={{ flex: 1, gap: 2 }}>
      <Text style={{ color: t.text, fontSize: 15 }}>{title}</Text>
      {detail ? <Text style={{ color: t.textFaint, fontSize: 12 }}>{detail}</Text> : null}
    </View>
  );
}

export function Toggle({ value, onChange, label }: { value: boolean; onChange: (v: boolean) => void; label: string }) {
  return <Switch value={value} onValueChange={onChange} accessibilityLabel={label} />;
}

export function Btn({
  title,
  onPress,
  kind = 'primary',
  disabled,
}: {
  title: string;
  onPress: () => void;
  kind?: 'primary' | 'ghost' | 'danger';
  disabled?: boolean;
}) {
  const t = useTheme();
  const bg = kind === 'primary' ? t.accent : 'transparent';
  const fg = kind === 'primary' ? t.accentText : kind === 'danger' ? t.danger : t.text;
  return (
    <Pressable
      accessibilityRole="button"
      disabled={disabled}
      onPress={onPress}
      style={[
        styles.btn,
        { backgroundColor: bg, borderColor: kind === 'danger' ? t.danger : t.border, opacity: disabled ? 0.5 : 1 },
      ]}
    >
      <Text style={{ color: fg, fontWeight: '600', fontSize: 14 }}>{title}</Text>
    </Pressable>
  );
}

export function Segmented<T extends string>({
  value,
  options,
  onChange,
}: {
  value: T;
  options: { value: T; label: string }[];
  onChange: (v: T) => void;
}) {
  const t = useTheme();
  return (
    <View style={[styles.seg, { borderColor: t.border }]}>
      {options.map((o) => (
        <Pressable
          key={o.value}
          accessibilityRole="button"
          accessibilityState={{ selected: o.value === value }}
          onPress={() => onChange(o.value)}
          style={[styles.segItem, o.value === value && { backgroundColor: t.accent }]}
        >
          <Text style={{ color: o.value === value ? t.accentText : t.text, fontSize: 13 }}>{o.label}</Text>
        </Pressable>
      ))}
    </View>
  );
}

export function Status({ loading, error }: { loading?: boolean; error?: string | null }) {
  const t = useTheme();
  if (error) return <Text style={{ color: t.danger, padding: 12 }}>{error}</Text>;
  if (loading) return <ActivityIndicator style={{ margin: 16 }} />;
  return null;
}

const styles = StyleSheet.create({
  section: { gap: 6, marginBottom: 18 },
  h: { fontSize: 13, fontWeight: '700', textTransform: 'uppercase', letterSpacing: 0.5, paddingHorizontal: 4 },
  card: { borderRadius: 12, borderWidth: StyleSheet.hairlineWidth, overflow: 'hidden' },
  row: { flexDirection: 'row', alignItems: 'center', gap: 10, paddingHorizontal: 14, paddingVertical: 12 },
  btn: { paddingVertical: 8, paddingHorizontal: 14, borderRadius: 10, borderWidth: 1, alignItems: 'center' },
  seg: { flexDirection: 'row', borderWidth: 1, borderRadius: 10, overflow: 'hidden' },
  segItem: { paddingVertical: 7, paddingHorizontal: 10 },
});
