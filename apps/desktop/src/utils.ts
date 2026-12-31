import type { KeyboardEvent } from 'react';
import type { JsonValue } from './types';

export function cx(...parts: Array<string | false | null | undefined>): string {
  return parts.filter(Boolean).join(' ');
}

export function clamp(v: number, min: number, max: number): number {
  if (!Number.isFinite(v)) return min;
  return Math.min(max, Math.max(min, v));
}

// UX-5: known backend (English) errors get a localized headline; raw
// detail is preserved by callers. Unknown errors pass through unchanged.
export function errorHeadline<K extends string>(detail: string, t: (key: K) => string): string {
  const map: Array<[string, string]> = [
    ['Please enter a folder path', 'error.pathEmpty'],
    ['Folder path is too long', 'error.pathTooLong'],
    ['internal state lock was poisoned', 'error.internal'],
    ['background task failed', 'error.backgroundTask'],
    ['Revoke currently supports only OpenCode', 'error.revokeOnly'],
    ['Provide a symbol id or a file path', 'error.symbolNeeded'],
  ];
  for (const [needle, key] of map) {
    if (detail.includes(needle)) return t(key as K);
  }
  return detail;
}

export function normalizeError(err: unknown): string {
  if (typeof err === 'string') return err;
  if (err instanceof Error) return err.message;
  if (err && typeof err === 'object' && 'message' in err) {
    const m = (err as { message?: unknown }).message;
    if (typeof m === 'string') return m;
  }
  try {
    return JSON.stringify(err);
  } catch {
    return 'Unknown error';
  }
}

/** An error for the screen when no headline of its own stands next to it. */
export function userError<K extends string>(err: unknown, t: (key: K, vars?: Record<string, string | number>) => string): string {
  const detail = normalizeError(err);
  const headline = errorHeadline(detail, t);
  return headline === detail ? t('error.unknown' as K, { detail }) : headline;
}

export function hexToRgba(hex: string, alpha: number): string {
  const clean = hex.trim().replace(/^#/, '');
  const full =
    clean.length === 3
      ? clean
          .split('')
          .map((c) => c + c)
          .join('')
      : clean;
  if (!/^[0-9a-fA-F]{6}$/.test(full)) return `rgba(139,148,176,${alpha})`;
  const num = Number.parseInt(full, 16);
  const r = (num >> 16) & 255;
  const g = (num >> 8) & 255;
  const b = num & 255;
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

export function shortId(id: string): string {
  const tail = id.includes('_') ? id.slice(id.indexOf('_') + 1) : id;
  return tail.slice(0, 8);
}

export function truncate(text: string, max: number): string {
  if (!Number.isFinite(max)) return max > 0 ? text : '';
  if (max <= 0) return '';
  if (text.length <= max) return text;
  const cut = text.slice(0, Math.max(0, Math.floor(max) - 1));
  // Do not leave half of an emoji behind.
  return `${cut.replace(/[\uD800-\uDBFF]$/, '').trimEnd()}…`;
}

/** Arrow, Home and End keys on a tab list: move the focus and open that tab. */
export function onTabListKey(event: KeyboardEvent<HTMLElement>): void {
  const tabs = [...event.currentTarget.querySelectorAll<HTMLElement>('[role="tab"]')];
  const at = tabs.indexOf(document.activeElement as HTMLElement);
  const last = tabs.length - 1;
  const next = { ArrowRight: at < last ? at + 1 : 0, ArrowLeft: at > 0 ? at - 1 : last, Home: 0, End: last }[
    event.key
  ];
  if (at < 0 || next === undefined) return;
  event.preventDefault();
  tabs[next].focus();
  tabs[next].click();
}

const RECENT_PATHS_KEY = 'cortex.recentPaths';

export function readRecentPaths(limit = 5): string[] {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(RECENT_PATHS_KEY) ?? '[]');
    return Array.isArray(raw)
      ? raw.filter((x): x is string => typeof x === 'string').slice(0, limit)
      : [];
  } catch {
    return [];
  }
}

export function rememberRecentPath(path: string, limit = 5): string[] {
  const next = [path, ...readRecentPaths(limit).filter((x) => x !== path)].slice(0, limit);
  try {
    localStorage.setItem(RECENT_PATHS_KEY, JSON.stringify(next));
  } catch {
    /* storage unavailable */
  }
  return next;
}

/** Split a code_outline response into symbol rows and its omitted-symbol count. */
export function parseOutline(text: string): { lines: string[]; omitted: number } {
  const trimmed = text.trim();
  if (!trimmed) return { lines: [], omitted: 0 };
  const lines = trimmed.split('\n');
  if (lines.length === 1 && /^no indexed symbols\b/i.test(lines[0])) {
    return { lines: [], omitted: 0 };
  }
  const last = lines[lines.length - 1].trim();
  const match = /^…\s+(\d+)\s+more symbol\(s\)/i.exec(last);
  if (!match) return { lines, omitted: 0 };
  lines.pop();
  return { lines, omitted: Number(match[1]) };
}

export function parseTags(input: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of input.split(',')) {
    const tag = raw.trim().toLowerCase();
    if (tag && !seen.has(tag)) {
      seen.add(tag);
      out.push(tag);
    }
  }
  return out;
}

export function parseFiles(input: string): string[] {
  return input
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean);
}

export function safeHttpUrl(url: string | null | undefined): string | null {
  if (!url) return null;
  try {
    const parsed = new URL(url);
    if (parsed.protocol === 'http:' || parsed.protocol === 'https:') return parsed.toString();
  } catch {
    /* not a URL */
  }
  return null;
}

export function localeOf(lang: string): string {
  return lang === 'tr' ? 'tr-TR' : 'en-US';
}

export function formatNumber(n: number, lang: string): string {
  return new Intl.NumberFormat(localeOf(lang)).format(n);
}

/** `ratio` 0.15 is "15%" in English and "%15" in Turkish. */
export function formatPercent(ratio: number, lang: string): string {
  return new Intl.NumberFormat(localeOf(lang), { style: 'percent', maximumFractionDigits: 0 }).format(ratio);
}

export function formatCompact(n: number, lang: string): string {
  if (Math.abs(n) < 10000) return formatNumber(n, lang);
  return new Intl.NumberFormat(localeOf(lang), {
    notation: 'compact',
    maximumFractionDigits: 1,
  }).format(n);
}

export function formatBytes(bytes: number, lang = 'en'): string {
  if (!Number.isFinite(bytes) || bytes < 1) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  const i = Math.max(
    0,
    Math.min(units.length - 1, Math.floor(Math.log(bytes) / Math.log(1024))),
  );
  const value = bytes / 1024 ** i;
  const digits = value >= 100 || i === 0 ? 0 : value >= 10 ? 1 : 2;
  return `${new Intl.NumberFormat(localeOf(lang), {
    maximumFractionDigits: digits,
    minimumFractionDigits: i === 0 ? 0 : digits > 1 ? 1 : 0,
  }).format(value)} ${units[i]}`;
}

export function formatRelative(ts: number, lang: string, now = Date.now()): string {
  if (!Number.isFinite(ts) || !Number.isFinite(now)) return '';
  const diffSec = Math.round((ts - now) / 1000);
  const abs = Math.abs(diffSec);
  const rtf = new Intl.RelativeTimeFormat(localeOf(lang), { numeric: 'auto' });
  if (abs < 45) return rtf.format(0, 'second');
  if (abs < 3600) return rtf.format(Math.round(diffSec / 60), 'minute');
  if (abs < 86400) return rtf.format(Math.round(diffSec / 3600), 'hour');
  if (abs < 86400 * 30) return rtf.format(Math.round(diffSec / 86400), 'day');
  if (abs < 86400 * 365) return rtf.format(Math.round(diffSec / (86400 * 30)), 'month');
  return rtf.format(Math.round(diffSec / (86400 * 365)), 'year');
}

export function formatDateTime(ts: number, lang: string): string {
  try {
    return new Intl.DateTimeFormat(localeOf(lang), {
      dateStyle: 'medium',
      timeStyle: 'short',
    }).format(new Date(ts));
  } catch {
    return new Date(ts).toLocaleString();
  }
}

export function formatTime(ts: number, lang: string): string {
  try {
    return new Intl.DateTimeFormat(localeOf(lang), { timeStyle: 'short' }).format(new Date(ts));
  } catch {
    return new Date(ts).toLocaleTimeString();
  }
}

export async function copyText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    /* fall through to legacy path */
  }
  try {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.setAttribute('readonly', '');
    ta.style.position = 'fixed';
    ta.style.top = '0';
    ta.style.left = '-9999px';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.focus();
    ta.select();
    const ok = document.execCommand('copy');
    document.body.removeChild(ta);
    return ok;
  } catch {
    return false;
  }
}

export function prettyJson(value: JsonValue | null | undefined): string {
  if (value === null || value === undefined) return '';
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

export function isEmptyMeta(value: JsonValue | null | undefined): boolean {
  if (value === null || value === undefined) return true;
  if (typeof value === 'object' && !Array.isArray(value) && Object.keys(value).length === 0) {
    return true;
  }
  return false;
}

export function greetingPart(hour: number): 'morning' | 'afternoon' | 'evening' | 'night' {
  if (hour < 5) return 'night';
  if (hour < 12) return 'morning';
  if (hour < 18) return 'afternoon';
  return 'evening';
}

export function percent(part: number, total: number): number {
  if (!Number.isFinite(part) || !Number.isFinite(total) || total <= 0) return 0;
  return clamp((part / total) * 100, 0, 100);
}
