import type { TKey } from './i18n';
import { formatNumber } from './utils';

type T = (key: TKey, vars?: Record<string, string | number>) => string;

/** "6 calls · 1 import" */
export function linkCounts(calls: number, imports: number, t: T, lang: string): string {
  const parts: string[] = [];
  if (calls > 0) {
    parts.push(t(calls === 1 ? 'code.callCountOne' : 'code.callCount', { count: formatNumber(calls, lang) }));
  }
  if (imports > 0) {
    parts.push(t(imports === 1 ? 'code.importCountOne' : 'code.importCount', { count: formatNumber(imports, lang) }));
  }
  return parts.join(' · ');
}

/** Which functions make the link; empty when it is an import only. */
export function linkNames(names: readonly string[], nameCount: number, t: T, lang: string): string {
  if (names.length === 0) return '';
  const listed = names.join(', ');
  const more = nameCount - names.length;
  return more > 0
    ? t('code.linkCallsMore', { names: listed, count: formatNumber(more, lang) })
    : t('code.linkCalls', { names: listed });
}
