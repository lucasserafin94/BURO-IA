// Formatting for cloud models (prices in US dollars, pt-BR numbers).

import type { CloudModelCard, UsageBar } from '@buro/shared-types';

export const isCloudRef = (name: string | null | undefined): boolean => !!name && name.startsWith('cloud:');

/** "US$ 0,0042" for small amounts, "US$ 1,20" otherwise. */
export function formatUsd(v: number): string {
  const digits = v > 0 && v < 0.01 ? 4 : 2;
  return `US$ ${v.toLocaleString('pt-BR', { minimumFractionDigits: digits, maximumFractionDigits: digits })}`;
}

/** Short price for the model picker: what a million answer tokens cost. */
export function shortPrice(card: Pick<CloudModelCard, 'pricing'>): string {
  if (!card.pricing) return 'plano do provedor';
  if (card.pricing.inputPerMillion === 0 && card.pricing.outputPerMillion === 0) return 'grátis';
  return `~${formatUsd(card.pricing.outputPerMillion)}/1M saída`;
}

/** "1,6 tri" / "117 bi". */
export function sizeLabel(billions: number | null): string | null {
  if (billions == null) return null;
  const fmt = (v: number) => v.toLocaleString('pt-BR', { maximumFractionDigits: v < 10 ? 1 : 0 });
  return billions >= 1000 ? `${fmt(billions / 1000)} tri` : `${fmt(billions)} bi`;
}

/** "1M" / "262 mil". */
export function contextLabel(tokens: number | null): string | null {
  if (tokens == null) return null;
  return tokens >= 1_000_000 ? `${Math.round(tokens / 1_048_576)}M` : `${Math.round(tokens / 1000)} mil`;
}

export const CLOUD_PICKER_KEY = ['cloud-models', 'picker'] as const;

/** "reinicia seg. 02:30" (or the date when it is more than a week away). */
export function resetLabel(iso: string | null, now = new Date()): string | null {
  if (!iso) return null;
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return null;
  const time = d.toLocaleTimeString('pt-BR', { hour: '2-digit', minute: '2-digit' });
  const days = (d.getTime() - now.getTime()) / 86_400_000;
  const when =
    days < 6.5
      ? `${d.toLocaleDateString('pt-BR', { weekday: 'short' })} ${time}`
      : d.toLocaleDateString('pt-BR', { day: '2-digit', month: '2-digit' });
  return `reinicia ${when}`;
}

export function amountLabel(b: UsageBar): string {
  switch (b.unit) {
    case 'usd':
      return b.limit != null ? `${formatUsd(b.used)} de ${formatUsd(b.limit)}` : formatUsd(b.used);
    case 'percent':
      return `${Math.round(b.used)}% usado`;
    case 'requests':
      return b.limit != null ? `${Math.round(b.used)} de ${Math.round(b.limit)} pedidos` : `${Math.round(b.used)}`;
  }
}
