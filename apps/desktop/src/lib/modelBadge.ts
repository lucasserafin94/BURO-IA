// Which model wrote an answer, for the line above every assistant message.

import type { InstalledModelView } from '@buro/shared-types';
import { isCloudRef } from './cloud';

export interface ModelBadgeInfo {
  name: string;
  cloud: boolean;
}

/**
 * "Gemma 3 12B" for `llamacpp:gemma3-12b/q4_k_m` when it is installed,
 * otherwise a readable form of the reference ("gemma3-12b",
 * "deepseek-v4-pro" for `cloud:openrouter/deepseek/deepseek-v4-pro`).
 * `cloud` comes from the recorded locality or the runtime while streaming.
 */
export function modelBadge(
  model: string | null | undefined,
  where: { locality?: 'LOCAL' | 'CLOUD' | null; runtime?: string | null },
  installed: Pick<InstalledModelView, 'name' | 'displayName'>[] = [],
): ModelBadgeInfo | null {
  if (!model) return null;
  const cloud = where.locality ? where.locality === 'CLOUD' : where.runtime === 'cloud' || isCloudRef(model);
  const known = installed.find((m) => m.name === model)?.displayName;
  if (known) return { name: known, cloud };
  const name = isCloudRef(model)
    ? model.slice('cloud:'.length).split('/').pop()
    : model.replace(/^[a-zA-Z]+:/, '').split('/')[0];
  return { name: name || model, cloud };
}
