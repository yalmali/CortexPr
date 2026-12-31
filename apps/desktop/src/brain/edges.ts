// BRAIN-V2 pure edge selection. The drawn link budget comes from
// docs/BRAIN-MAP-V2.md §4:
//   overview ambient web  = clamp(round(1.5 × items), 120, 600) strongest real
//                           edges + ≤24 module arcs,
//   focus                 = ≤28 edges (1-hop of the selected node),
//   selection cascade     = one clean 1-hop wave, outgoing cyan / incoming
//                           pink (FLOW_COLOR), ≤24 focus pulses.
// Pure and deterministic so the DOM link counter can use the exact same
// functions as the renderer — the shown count always matches the drawn layer.

import { FLOW_COLOR } from '../theme';
import type { GraphEdge } from '../types';

export const AMBIENT_MIN_EDGES = 120;
export const AMBIENT_MAX_EDGES = 600;
export const MODULE_ARC_CAP = 24;
export const FOCUS_EDGE_CAP = 28;
export const AMBIENT_PULSE_CAP = 96;
export const FOCUS_PULSE_CAP = 24;

/** Ambient web target for `itemCount` real items on screen. */
export function ambientTarget(itemCount: number): number {
  const target = Math.round(1.5 * Math.max(0, itemCount));
  return Math.min(AMBIENT_MAX_EDGES, Math.max(AMBIENT_MIN_EDGES, target));
}

function isModuleArc(edge: GraphEdge): boolean {
  return edge.source.startsWith('module:') || edge.target.startsWith('module:');
}

/** Strongest-first ordering that stays stable across re-renders. */
function strongestFirst(a: GraphEdge, b: GraphEdge): number {
  const wa = (a.weight ?? 0) + (isModuleArc(a) ? 0.5 : 0);
  const wb = (b.weight ?? 0) + (isModuleArc(b) ? 0.5 : 0);
  return wb - wa || a.id - b.id || (a.source < b.source ? -1 : 1);
}

/**
 * The ambient web: up to `ambientTarget(items)` strongest real edges. Module
 * arcs (folder→folder) ride along up to MODULE_ARC_CAP because they carry the
 * structure of the whole index even when weak.
 */
export function ambientWebEdges(
  edges: readonly GraphEdge[],
  itemCount: number,
): GraphEdge[] {
  if (edges.length === 0) return [];
  const moduleArcs = edges.filter(isModuleArc).sort(strongestFirst).slice(0, MODULE_ARC_CAP);
  const real = edges.filter((e) => !isModuleArc(e)).sort(strongestFirst);
  const room = Math.max(0, ambientTarget(itemCount) - moduleArcs.length);
  const keptReal = real.slice(0, room);
  const out = [...moduleArcs, ...keptReal].sort((a, b) => a.id - b.id);
  return out;
}

/**
 * 1-hop edges of `selectedId`, capped at FOCUS_EDGE_CAP, strongest first but
 * never dropping a direction entirely (a hub should still show what it needs).
 */
export function focusEdges(
  edges: readonly GraphEdge[],
  selectedId: string | null,
): GraphEdge[] {
  if (!selectedId) return [];
  const hops = edges.filter((e) => e.source === selectedId || e.target === selectedId);
  if (hops.length <= FOCUS_EDGE_CAP) return [...hops].sort(strongestFirst);
  const outgoing = hops.filter((e) => e.source === selectedId);
  const incoming = hops.filter((e) => e.target === selectedId);
  const half = Math.floor(FOCUS_EDGE_CAP / 2);
  const takeOut = Math.min(outgoing.length, Math.max(half, FOCUS_EDGE_CAP - incoming.length));
  const keep = new Set<GraphEdge>([
    ...outgoing.slice(0, takeOut),
    ...incoming.slice(0, FOCUS_EDGE_CAP - takeOut),
  ]);
  return hops.filter((e) => keep.has(e)).sort(strongestFirst);
}

export interface CascadePulse {
  edge: GraphEdge;
  /** 'out' travels away from the selected node (cyan), 'in' towards it (pink). */
  flow: 'out' | 'in';
  color: string;
}

/**
 * The one-shot 1-hop selection cascade: ≤FOCUS_PULSE_CAP pulses, outgoing
 * colored with FLOW_COLOR.out, incoming with FLOW_COLOR.in.
 */
export function selectionCascade(
  edges: readonly GraphEdge[],
  selectedId: string | null,
): CascadePulse[] {
  if (!selectedId) return [];
  const hops = focusEdges(edges, selectedId);
  if (hops.length <= FOCUS_PULSE_CAP) {
    return hops.map((edge) => {
      const flow = edge.source === selectedId ? 'out' : 'in';
      return { edge, flow, color: flow === 'out' ? FLOW_COLOR.out : FLOW_COLOR.in };
    });
  }
  // Balanced split when the 1-hop neighbourhood exceeds the pulse cap.
  const outgoing = hops.filter((e) => e.source === selectedId);
  const incoming = hops.filter((e) => e.target === selectedId);
  const half = Math.floor(FOCUS_PULSE_CAP / 2);
  const takeOut = Math.min(outgoing.length, Math.max(half, FOCUS_PULSE_CAP - incoming.length));
  return [
    ...outgoing.slice(0, takeOut).map<CascadePulse>((edge) => ({ edge, flow: 'out', color: FLOW_COLOR.out })),
    ...incoming.slice(0, FOCUS_PULSE_CAP - takeOut).map<CascadePulse>((edge) => ({ edge, flow: 'in', color: FLOW_COLOR.in })),
  ];
}

/**
 * Ambient pulse carrier edges: the strongest ambient edges, deterministically
 * interleaved so both ends of the graph carry some signal traffic. ≤96.
 */
export function ambientPulseEdges(
  ambient: readonly GraphEdge[],
  cap = AMBIENT_PULSE_CAP,
): GraphEdge[] {
  if (ambient.length <= cap) return [...ambient];
  const out: GraphEdge[] = [];
  const stride = Math.ceil(ambient.length / cap);
  for (let i = 0; i < ambient.length && out.length < cap; i += stride) {
    out.push(ambient[i]);
  }
  return out;
}
