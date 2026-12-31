// BRAIN-V2 pure layout: one soma per real item plus 9–12 seeded satellite
// anchors around it (visual branching, NOT data records — see the note the UI
// shows in both locales). Deterministic from the node ID alone, so positions
// never move when filters hide neighbouring items, and satellites are anchored
// to real gyral slots sampled from the generated CBRN atlas.
//
// v3: somas arrive in the ONE HRA world (brain/world.ts) — mapped memory
// positions or HRA atlas anchors — and satellites branch tangentially/inward
// from the soma's radius vector and are hard-clamped into the HRA hull, so
// 100% of drawn points stay inside the visible brain silhouette.

import type { BrainAtlas } from './atlas';
import { clampToAtlasBody, clampToHra, HRA_ENVELOPE, hashId } from './world';
import type { GraphNode } from '../types';

export { hashId } from './world';

export const LAYOUT_VERSION = 'brain-v3.1';

/** Satellites per soma: seeded 9–12 (spec §2: "9–12 micro-point satellites"). */
export const SATELLITES_MIN = 9;
export const SATELLITES_MAX = 12;

/** Density threshold: at/above this many real items the dim anatomical
 *  scaffold switches to the denser, dimmer tuning (see `rebuildScaffold`)
 *  so the reference anatomy never competes with a busy real graph. Below it
 *  the brighter sparse tuning keeps an almost-empty project legible. */
export const SCAFFOLD_DENSE_ITEMS = 80;

const PRIME = 2654435761; // Knuth multiplicative hash constant

/** Deterministic PRNG (mulberry32) — same family as the rest of the app. */
export function mulberry32(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a |= 0;
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

export interface SatelliteRing {
  /** Index of the first satellite of this node in the satellite buffers. */
  start: number;
  count: number;
}

export interface SomaSatelliteLayout {
  /** Soma positions (one per node, node order preserved). */
  soma: Float32Array;
  /** Satellite positions, grouped per node via `rings`. */
  satellites: Float32Array;
  /** Per-node satellite ranges (length = nodes.length). */
  rings: SatelliteRing[];
  layoutVersion: string;
}

interface RegionSlotRange {
  start: number;
  count: number;
}

function regionRanges(atlas: BrainAtlas, region: string): RegionSlotRange[] {
  const index = ['prefrontal', 'frontal', 'temporal', 'parietal', 'occipital', 'limbic', 'cerebellum'].indexOf(region);
  if (index < 0) return [];
  const bucket = atlas.buckets.find((b) => b.regionId === index);
  return bucket ? [{ start: bucket.start, count: bucket.count }] : [];
}

/**
 * Compute soma + satellite positions for the given nodes.
 *
 * Each satellite is placed at `soma + direction * distance` where the direction
 * is sampled from a *gyral slot* of the atlas bucket matching the node's
 * region (mirrored to the soma's own hemisphere so the branching follows the
 * local fold texture) and the distance is seeded per node — small enough to
 * read as dendritic branching around the soma, never as separate data points.
 */
export function somaSatelliteLayout(nodes: readonly GraphNode[], atlas: BrainAtlas): SomaSatelliteLayout {
  const soma = new Float32Array(nodes.length * 3);
  const rings: SatelliteRing[] = [];
  const satPositions: number[] = [];

  nodes.forEach((node, i) => {
    soma[i * 3] = node.pos[0];
    soma[i * 3 + 1] = node.pos[1];
    soma[i * 3 + 2] = node.pos[2];

    const seed = hashId(`brain-v2-sat|${node.id}`);
    const rand = mulberry32(seed);
    const count = SATELLITES_MIN + Math.floor(rand() * (SATELLITES_MAX - SATELLITES_MIN + 1));
    const start = satPositions.length / 3;

    const ranges = regionRanges(atlas, node.region);
    const slotTotal = ranges.reduce((s, r) => s + r.count, 0);

    for (let j = 0; j < count; j++) {
      let dx: number;
      let dy: number;
      let dz: number;
      if (slotTotal > 0) {
        // Deterministic gyral slot for this (node, satellite) pair.
        const slotIndex = (Math.imul(seed ^ (j + 1), PRIME) >>> 0) % slotTotal;
        let bucket = ranges[0];
        let local = slotIndex;
        for (const r of ranges) {
          if (local < r.count) {
            bucket = r;
            break;
          }
          local -= r.count;
        }
        const slot = bucket.start + local;
        let sx = atlas.positions[slot * 3];
        const sy = atlas.positions[slot * 3 + 1];
        const sz = atlas.positions[slot * 3 + 2];
        // Mirror the slot into the soma's hemisphere so branching follows the
        // local fold direction.
        if (sx * node.pos[0] < 0) sx = -sx;
        const len = Math.hypot(sx, sy, sz) || 1;
        dx = sx / len;
        dy = sy / len;
        dz = sz / len;
      } else {
        // Fallback (unknown region): seeded unit vector.
        const theta = rand() * Math.PI * 2;
        const phiCos = rand() * 2 - 1;
        const phiSin = Math.sqrt(Math.max(0, 1 - phiCos * phiCos));
        dx = phiSin * Math.cos(theta);
        dy = phiSin * Math.sin(theta);
        dz = phiCos;
      }
      // Satellite distance from the soma: tight, seeded, importance-aware.
      // Modules (folders) branch a little wider so their file clouds read.
      const isModule = node.layer === 'module';
      const base = isModule ? 0.052 : 0.03;
      const spread = base + rand() * (isModule ? 0.055 : 0.028) + Math.min(0.012, node.importance * 0.012);
      // Tangential/inward placement: strip the outward radial component of
      // the gyral direction against the ellipsoid normal at the soma's own
      // radius vector, so a satellite on the hull-side of a shallow soma
      // hugs the fold instead of poking through the brain surface. A purely
      // outward direction flips straight inward. The final clampToHra is the
      // hard guarantee: isInsideHra(satellite) holds for 100% of satellites.
      const c = HRA_ENVELOPE.center;
      const rr = HRA_ENVELOPE.radii;
      const nx = node.pos[0] / (rr[0] * rr[0]);
      const ny = (node.pos[1] - c[1]) / (rr[1] * rr[1]);
      const nz = node.pos[2] / (rr[2] * rr[2]);
      const nLen = Math.hypot(nx, ny, nz);
      let ux = dx;
      let uy = dy;
      let uz = dz;
      if (nLen > 1e-6) {
        const onx = nx / nLen;
        const ony = ny / nLen;
        const onz = nz / nLen;
        const dot = dx * onx + dy * ony + dz * onz;
        if (dot > 0) {
          ux = dx - onx * dot;
          uy = dy - ony * dot;
          uz = dz - onz * dot;
        }
        const tLen = Math.hypot(ux, uy, uz);
        if (tLen < 1e-3) {
          // The gyral direction was purely outward: branch straight inward.
          ux = -onx;
          uy = -ony;
          uz = -onz;
        } else {
          ux /= tLen;
          uy /= tLen;
          uz /= tLen;
        }
      }
      const satellite: [number, number, number] = [
        node.pos[0] + ux * spread,
        node.pos[1] + uy * spread,
        node.pos[2] + uz * spread,
      ];
      // clampToHra is the hard envelope guarantee (isInsideHra holds for
      // 100% of satellites); clampToAtlasBody then repairs the fold-gap leak
      // the envelope cannot see — a satellite that crossed a fissure wall of
      // the FOLDED real-brain surface slides back onto the wall's inner side
      // so no bright point ever reads outside the visible silhouette.
      clampToHra(satellite);
      clampToAtlasBody(satellite, atlas);
      satPositions.push(satellite[0], satellite[1], satellite[2]);
    }
    rings.push({ start, count });
  });

  return {
    soma,
    satellites: new Float32Array(satPositions),
    rings,
    layoutVersion: LAYOUT_VERSION,
  };
}

/**
 * Scaffold positions for the dim anatomical reference cloud: the atlas slots
 * themselves, ALWAYS drawn — sparse and dense graphs alike — so the brain
 * form never disappears exactly when a project has real data (the defect
 * this replaces: returning null for ≥80 items hid the silhouette on real
 * databases, leaving only the small data points). Every point stays a plain
 * anatomical reference — never pickable, never a record. `stride` thins the
 * cloud for the lowest adaptive quality tiers so fragment cost stays bounded
 * on software rasterizers.
 */
export function scaffoldPositions(atlas: BrainAtlas, stride = 1): Float32Array {
  const total = atlas.positions.length / 3;
  const step = Math.max(1, stride);
  const out: number[] = [];
  for (let i = 0; i < total; i += step) {
    out.push(atlas.positions[i * 3], atlas.positions[i * 3 + 1], atlas.positions[i * 3 + 2]);
  }
  return new Float32Array(out);
}
