import type { NodeKind, Region } from './types';

export const REGIONS: Region[] = [
  'prefrontal',
  'frontal',
  'temporal',
  'parietal',
  'occipital',
  'limbic',
  'cerebellum',
];

export const REGION_COLOR: Record<Region, string> = {
  prefrontal: '#8b5cf6',
  frontal: '#f472b6',
  temporal: '#22d3ee',
  parietal: '#3b82f6',
  occipital: '#f59e0b',
  limbic: '#f43f5e',
  cerebellum: '#10b981',
};

/** Approximate visual centre of each region inside the 3D brain volume. */
export const REGION_ANCHOR: Record<Region, [number, number, number]> = {
  prefrontal: [0, 0.36, 0.74],
  frontal: [0, 0.5, 0.34],
  temporal: [0, -0.14, 0.06],
  parietal: [0, 0.56, -0.3],
  occipital: [0, 0.14, -0.78],
  limbic: [0, -0.06, -0.06],
  cerebellum: [0, -0.64, -0.66],
};

export const KINDS: NodeKind[] = [
  'fact',
  'decision',
  'dead_end',
  'file',
  'symbol',
  'source',
  'claim',
  'idea',
  'task',
  'note',
];

export const KIND_REGION: Record<NodeKind, Region> = {
  decision: 'prefrontal',
  task: 'prefrontal',
  idea: 'frontal',
  fact: 'temporal',
  source: 'temporal',
  file: 'parietal',
  symbol: 'parietal',
  dead_end: 'limbic',
  claim: 'occipital',
  note: 'cerebellum',
};

/** Mirrors `NodeKind::default_status` in cortex-core. */
export const KIND_DEFAULT_STATUS: Record<NodeKind, string> = {
  fact: 'unverified',
  decision: 'accepted',
  dead_end: 'confirmed',
  file: 'current',
  symbol: 'current',
  source: 'retrieved',
  claim: 'hypothesis',
  idea: 'proposed',
  task: 'open',
  note: 'unverified',
};

/** Mirrors `NodeKind::allowed_statuses` in cortex-core. */
export const KIND_STATUSES: Record<NodeKind, string[]> = {
  fact: ['verified', 'unverified', 'derived', 'refuted'],
  decision: ['proposed', 'accepted', 'superseded'],
  dead_end: ['confirmed', 'suspected'],
  file: ['current', 'stale', 'missing'],
  symbol: ['current', 'stale', 'missing'],
  source: ['retrieved', 'unreachable', 'paywalled', 'suspicious'],
  claim: ['verified', 'derived', 'hypothesis', 'refuted'],
  idea: ['proposed', 'exploring', 'validated', 'parked', 'rejected'],
  task: ['open', 'in_progress', 'done', 'blocked'],
  note: ['unverified', 'verified', 'hypothesis'],
};

/** Mirrors `default_confidence` so the slider starts from a sensible value. */
export function defaultConfidence(kind: NodeKind, status: string): number {
  switch (status) {
    case 'verified':
      return 0.95;
    case 'derived':
      return 0.75;
    case 'confirmed':
      return 0.9;
    case 'accepted':
      return 0.85;
    case 'refuted':
    case 'rejected':
    case 'superseded':
    case 'unreachable':
    case 'suspicious':
    case 'missing':
      return 0.9;
    case 'current':
    case 'retrieved':
    case 'done':
      return 0.8;
    case 'hypothesis':
    case 'suspected':
    case 'exploring':
    case 'open':
      return 0.4;
    case 'proposed':
    case 'parked':
    case 'blocked':
    case 'stale':
    case 'paywalled':
      return 0.5;
    default:
      return kind === 'fact' || kind === 'claim' ? 0.45 : 0.6;
  }
}

export type Tone = 'success' | 'danger' | 'warn' | 'info' | 'cyan' | 'violet' | 'muted' | 'neutral';

const STATUS_TONE: Record<string, Tone> = {
  verified: 'success',
  confirmed: 'success',
  validated: 'success',
  done: 'success',
  retrieved: 'cyan',
  derived: 'cyan',
  indexed: 'cyan',
  current: 'info',
  accepted: 'violet',
  in_progress: 'violet',
  exploring: 'violet',
  unverified: 'warn',
  hypothesis: 'warn',
  suspected: 'warn',
  proposed: 'warn',
  open: 'warn',
  parked: 'muted',
  refuted: 'danger',
  rejected: 'danger',
  superseded: 'danger',
  missing: 'danger',
  unreachable: 'danger',
  suspicious: 'danger',
  blocked: 'danger',
  stale: 'danger',
  paywalled: 'danger',
};

export function statusTone(status: string): Tone {
  return STATUS_TONE[status] ?? 'neutral';
}

export function kindRegion(kind: NodeKind): Region {
  return KIND_REGION[kind];
}

export function kindColor(kind: NodeKind): string {
  return REGION_COLOR[KIND_REGION[kind]];
}

export function regionColor(region: string): string {
  return REGION_COLOR[region as Region] ?? '#8b94b0';
}

/** File-node colours by indexed language (matches Code Graph conventions). */
export const LANG_COLOR: Record<string, string> = {
  rust: '#fb923c',
  typescript: '#38bdf8',
  tsx: '#22d3ee',
  'javascript': '#facc15',
  python: '#4ade80',
  markdown: '#f472b6',
  json: '#94a3b8',
  toml: '#a78bfa',
  css: '#f472b6',
};

export function langColor(lang: string): string {
  return LANG_COLOR[lang.toLowerCase()] ?? '#a78bfa';
}

/** Edge colours by explicit relation; semantic edges use a faint indigo. */
export const RELATION_COLOR: Record<string, string> = {
  supports: '#34d399',
  contradicts: '#fb7185',
  derived_from: '#a78bfa',
  supersedes: '#f59e0b',
  references: '#60a5fa',
  relates_to: '#93c5fd',
  part_of: '#818cf8',
  blocks: '#fb923c',
  fixes: '#22d3ee',
  dead_end_for: '#f43f5e',
  touches: '#38bdf8',
  similar_to: '#4f7cff',
  calls: '#38bdf8',
  imports: '#a78bfa',
};

/** Code link direction, seen from the focused file or folder. */
export const FLOW_COLOR = { out: '#38bdf8', in: '#f472b6' } as const;

export function relationColor(relation: string): string {
  return RELATION_COLOR[relation] ?? '#93c5fd';
}

export const SECTION_COLOR: Record<string, string> = {
  facts: '#22d3ee',
  decisions: '#8b5cf6',
  dead_ends: '#f43f5e',
  files: '#3b82f6',
  claims: '#f59e0b',
  ideas: '#f472b6',
};

export const SECTION_ORDER = ['facts', 'decisions', 'dead_ends', 'files', 'claims', 'ideas'];

export const SUPPORT_RELATIONS = new Set(['supports']);
export const CONTRADICTION_RELATIONS = new Set(['contradicts']);
