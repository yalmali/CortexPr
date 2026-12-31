// ONE HRA WORLD — the single canonical brain volume every layer shares.
//
// Root causes this module fixes (measured on the real DB, see the redesign
// brief): memory somas used raw `brain_position()` theoretical coordinates
// (X ±1.05, Y [-0.92, 0.96], Z ±1.08) while the visible brain silhouette is
// the HRA atlas normalized to {x ±0.72, y [-0.72, 0.64], z ±0.86} — 26.4% of
// memory somas landed outside it; the Both layer drew module dots on an
// external tilted ring (radius 0.86–0.88, 85% outside); the Code layer used a
// separate golden-sphere ellipsoid (center [0, 0.17, -0.02]). From now on
// every scene node — memory, code module, file, ego, Both-layer module dot —
// is placed in THIS volume, so all three layers are visibility filters of the
// exact same world.
//
// The envelope mirrors `apps/desktop/scripts/gen-brain-atlas.mjs:40`
// (ENVELOPE = { x: 0.72, yMin: -0.72, yMax: 0.64, z: 0.86 }): as an
// axis-aligned ellipsoid that box is center y = (-0.72 + 0.64) / 2 = -0.04,
// radius y = (0.64 + 0.72) / 2 = 0.68.

import { brainAtlas, type BrainAtlas } from './atlas';
import type { Region } from '../types';

type Vec3 = [number, number, number];

/** The canonical brain volume: the HRA atlas normalization box as an
 *  axis-aligned ellipsoid (x ±0.72, y [-0.72, 0.64], z ±0.86). */
export const HRA_ENVELOPE = {
  center: [0, -0.04, 0] as Vec3,
  radii: [0.72, 0.68, 0.86] as Vec3,
};

/** Theoretical clamp box of the Rust `brain_position()` coordinates. */
const SRC_BOX = { x: 1.05, yMin: -0.92, yMax: 0.96, z: 1.08 };
const SRC_Y_CENTER = (SRC_BOX.yMin + SRC_BOX.yMax) / 2; // 0.02
const SRC_Y_HALF = (SRC_BOX.yMax - SRC_BOX.yMin) / 2; // 0.94

/** Erosion for memory somas: 0.88 keeps every soma (and its 9–12 satellites,
 *  spread ≤ 0.07) inside the hull even when a satellite points straight
 *  outward — 0.88·0.68 + 0.07 = 0.668 < 0.68 on the tightest (y) axis. */
export const HRA_EROSION = 0.88;

/** Erosion for code module/file anchors: module satellite rings spread up to
 *  0.119, so 0.82·0.68 + 0.119 = 0.677 < 0.68 still fits on the tightest
 *  axis. `moduleFilesLayout` pulls its lobe anchor deeper still (see
 *  codeLayout.ts). */
export const HRA_ANCHOR_EROSION = 0.82;

/** 32-bit string hash (FNV-1a, deterministic across runs/machines). Kept in
 *  sync with brain/layout.ts by re-exporting there. */
export function hashId(id: string): number {
  let h = 0x811c9dc5;
  for (let i = 0; i < id.length; i++) {
    h ^= id.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  return h >>> 0;
}

/** Normalized radius of `point` in the HRA ellipsoid (≤ 1 ⇒ inside). */
export function hraRadius(point: Vec3): number {
  const { center, radii } = HRA_ENVELOPE;
  return Math.hypot(
    (point[0] - center[0]) / radii[0],
    (point[1] - center[1]) / radii[1],
    (point[2] - center[2]) / radii[2],
  );
}

/** True when `point` lies inside (or on) the HRA brain hull. */
export function isInsideHra(point: Vec3, tolerance = 1e-4): boolean {
  const r = hraRadius(point);
  return Number.isFinite(r) && r <= 1 + tolerance;
}

/** Radially clamp `point` into the hull (scaled by `limit` ≤ 1) in place,
 *  preserving its direction from the envelope center. */
export function clampToHra(point: Vec3, limit = 1): Vec3 {
  const { center } = HRA_ENVELOPE;
  const r = hraRadius(point);
  if (r > limit) {
    const k = limit / r;
    point[0] = center[0] + (point[0] - center[0]) * k;
    point[1] = center[1] + (point[1] - center[1]) * k;
    point[2] = center[2] + (point[2] - center[2]) * k;
  }
  return point;
}

/**
 * Map a Rust `brain_position()` coordinate into the HRA world.
 *
 * Affine per-axis scale from the theoretical clamp box into the envelope box,
 * then a radial erosion to `HRA_EROSION` so the whole outer shell of the
 * region-ellipsoid union (whose corners exceed any centered ellipsoid) lands
 * ON the eroded hull instead of outside the brain. Deterministic and
 * direction-preserving: a node keeps its hemisphere and its region direction.
 * The final `clampToAtlasBody` repairs the residual fold-gap leak the
 * envelope erosion cannot see (points inside the ellipsoid but just outside
 * the FOLDED atlas surface — fissures/sulci).
 */
export function mapMemoryToWorld(pos: Vec3): Vec3 {
  const { center, radii } = HRA_ENVELOPE;
  const sx = radii[0] / SRC_BOX.x;
  const sy = radii[1] / SRC_Y_HALF;
  const sz = radii[2] / SRC_BOX.z;
  let x = pos[0] * sx;
  let y = center[1] + (pos[1] - SRC_Y_CENTER) * sy;
  let z = pos[2] * sz;
  // Radial erosion: squash the union-hull shell onto the eroded ellipsoid.
  const r = Math.hypot(x / radii[0], (y - center[1]) / radii[1], z / radii[2]);
  if (r > HRA_EROSION) {
    const k = HRA_EROSION / r;
    x *= k;
    y = center[1] + (y - center[1]) * k;
    z *= k;
  }
  return clampToAtlasBody([x, y, z]);
}

export interface WorldSlot {
  /** Index of the atlas surface slot this anchor is derived from. */
  slot: number;
  /** Region bucket the slot was drawn from (null ⇒ hash-chosen bucket). */
  region: Region | null;
  /** Anchor position in the HRA world. */
  pos: Vec3;
}

/**
 * Deterministic HRA atlas slot for one item id: a seeded hash picks a slot
 * from the region's atlas bucket (hash-chosen bucket when the region is
 * unknown), eroded toward the center with a seeded depth jitter (0.5–0.82)
 * so the anchor cloud reads as a volume while staying deep enough that the
 * item's 9–12 satellites always fit inside the hull. The same id always gets
 * the same coordinates — in every layer, under any filter.
 */
export function worldSlotFor(
  id: string,
  region: Region | null,
  atlas: BrainAtlas = brainAtlas(),
): WorldSlot {
  const seed = hashId(`hra-anchor|${id}`);
  const buckets = atlas.buckets;
  let bucket = region ? buckets.find((b) => atlasRegionName(atlas, b.regionId) === region) : undefined;
  if (!bucket || bucket.count === 0) {
    const viable = buckets.filter((b) => b.count > 0);
    bucket = viable.length > 0 ? viable[seed % viable.length] : undefined;
  }
  if (!bucket) {
    // Degenerate atlas (no buckets at all): deterministic eroded center point.
    return { slot: -1, region, pos: clampToHra([0.1, 0.06, 0.1], 0.5) };
  }
  const slot = bucket.start + (seed >>> 8) % bucket.count;
  const raw: Vec3 = [atlas.positions[slot * 3], atlas.positions[slot * 3 + 1], atlas.positions[slot * 3 + 2]];
  // Seeded depth: 0.5 + jitter keeps anchors off a single hollow shell while
  // capping the erosion at HRA_ANCHOR_EROSION (satellite-spread safety).
  let depth = 0.5;
  if (bucket.count > 1) {
    depth = 0.5 + (((seed >>> 16) % 1024) / 1024) * (HRA_ANCHOR_EROSION - 0.5);
  }
  const pos: Vec3 = [
    HRA_ENVELOPE.center[0] + (raw[0] - HRA_ENVELOPE.center[0]) * depth,
    HRA_ENVELOPE.center[1] + (raw[1] - HRA_ENVELOPE.center[1]) * depth,
    HRA_ENVELOPE.center[2] + (raw[2] - HRA_ENVELOPE.center[2]) * depth,
  ];
  clampToHra(pos, HRA_ANCHOR_EROSION);
  return { slot, region: atlasRegionName(atlas, bucket.regionId), pos };
}

/** HRA-world anchor for one item id — the coordinates every layer shares. */
export function worldAnchorFor(
  id: string,
  region: Region | null = null,
  atlas: BrainAtlas = brainAtlas(),
): Vec3 {
  return worldSlotFor(id, region, atlas).pos;
}

export interface NearestAtlasSlot {
  /** Index of the closest atlas surface slot. */
  slot: number;
  /** Region bucket that slot belongs to. */
  region: Region | null;
  /** World-space distance from the query point to that slot. */
  distance: number;
}

/** Uniform grid over one atlas cloud (built once per atlas instance). */
const atlasGrids = new WeakMap<BrainAtlas, { cell: number; grid: Map<string, number[]> }>();

function atlasGridFor(atlas: BrainAtlas): { cell: number; grid: Map<string, number[]> } {
  let built = atlasGrids.get(atlas);
  if (!built) {
    const cell = 0.2;
    const grid = new Map<string, number[]>();
    for (let i = 0; i < atlas.positions.length / 3; i++) {
      const k = `${Math.floor(atlas.positions[i * 3] / cell)}:${Math.floor(atlas.positions[i * 3 + 1] / cell)}:${Math.floor(atlas.positions[i * 3 + 2] / cell)}`;
      const list = grid.get(k);
      if (list) list.push(i);
      else grid.set(k, [i]);
    }
    built = { cell, grid };
    atlasGrids.set(atlas, built);
  }
  return built;
}

/**
 * The HRA atlas slot closest to a RENDERED world position — the honest
 * provenance answer for items that are not placed ON a slot (memory somas are
 * affine-mapped by `mapMemoryToWorld`; ego-lens files sit at lens positions).
 * Disclosures must report THIS slot for the position actually drawn, never an
 * independent `worldSlotFor(id)` that may describe somewhere else.
 */
export function nearestAtlasSlot(pos: Vec3, atlas: BrainAtlas = brainAtlas()): NearestAtlasSlot {
  const { cell, grid } = atlasGridFor(atlas);
  const range = 4; // ±0.8 world units — covers any interior point of the hull
  const cx = Math.floor(pos[0] / cell);
  const cy = Math.floor(pos[1] / cell);
  const cz = Math.floor(pos[2] / cell);
  let best = -1;
  let bestD2 = Infinity;
  for (let dx = -range; dx <= range; dx++) {
    for (let dy = -range; dy <= range; dy++) {
      for (let dz = -range; dz <= range; dz++) {
        const list = grid.get(`${cx + dx}:${cy + dy}:${cz + dz}`);
        if (!list) continue;
        for (const i of list) {
          const ex = atlas.positions[i * 3] - pos[0];
          const ey = atlas.positions[i * 3 + 1] - pos[1];
          const ez = atlas.positions[i * 3 + 2] - pos[2];
          const d2 = ex * ex + ey * ey + ez * ez;
          if (d2 < bestD2) {
            bestD2 = d2;
            best = i;
          }
        }
      }
    }
  }
  if (best < 0) {
    // Guaranteed fallback (query far outside the grid): one linear scan.
    for (let i = 0; i < atlas.positions.length / 3; i++) {
      const ex = atlas.positions[i * 3] - pos[0];
      const ey = atlas.positions[i * 3 + 1] - pos[1];
      const ez = atlas.positions[i * 3 + 2] - pos[2];
      const d2 = ex * ex + ey * ey + ez * ez;
      if (d2 < bestD2) {
        bestD2 = d2;
        best = i;
      }
    }
  }
  return {
    slot: best,
    region: best >= 0 ? atlasRegionName(atlas, atlas.regionIds[best]) : null,
    distance: Math.sqrt(bestD2),
  };
}

// ---------------------------------------------------------------------------
// Volumetric atlas body: the FOLDED brain interior, as a voxel occupancy
// grid flood-filled from outside. This is the honest inside/outside oracle
// for a real (non-convex) brain surface sampled as a point cloud — wall
// normals and envelope erosion cannot see sulci and fissure mouths.
// ---------------------------------------------------------------------------

/** Voxel edge of the body grid. Must stay well below the ~0.023 atlas sample
 *  spacing so the sampled surface is watertight after wall dilation. */
const BODY_CELL = 0.025;
/** A voxel is WALL when its center lies this close to an atlas slot: thick
 *  enough to seal sample gaps AND the seams between the 283 sampled
 *  substructures (verified empirically: 0.035 let the flood leak between
 *  internal structures and mark deep-interior points outside, which would
 *  churn real data), thin enough that wide fissure mouths stay open. */
const BODY_WALL_R = 0.045;

interface AtlasBody {
  x0: number;
  y0: number;
  z0: number;
  nx: number;
  ny: number;
  nz: number;
  /** 0 = interior (flood-unreached, incl. walls), 1 = outside-reachable. */
  outside: Uint8Array;
}

const atlasBodies = new WeakMap<BrainAtlas, AtlasBody>();

/** Build (once per atlas instance) the voxel body: stamp walls around every
 *  slot, flood-fill emptiness inward from the grid boundary, then every
 *  unreached voxel is brain interior. Sealed sulci and the spaces between
 *  internal structures (thalamus, ventricles) are interior — only gaps open
 *  to the outside (fissure mouths, the notch between lobes) are outside. */
function atlasBodyFor(atlas: BrainAtlas): AtlasBody {
  let body = atlasBodies.get(atlas);
  if (body) return body;
  const n = atlas.positions.length / 3;
  let minX = Infinity;
  let minY = Infinity;
  let minZ = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  let maxZ = -Infinity;
  for (let i = 0; i < n; i++) {
    const x = atlas.positions[i * 3];
    const y = atlas.positions[i * 3 + 1];
    const z = atlas.positions[i * 3 + 2];
    if (x < minX) minX = x;
    if (x > maxX) maxX = x;
    if (y < minY) minY = y;
    if (y > maxY) maxY = y;
    if (z < minZ) minZ = z;
    if (z > maxZ) maxZ = z;
  }
  // Pad by the wall radius + two cells so the flood has a guaranteed outside
  // shell around the whole cloud.
  const pad = BODY_WALL_R + 2 * BODY_CELL;
  const x0 = minX - pad;
  const y0 = minY - pad;
  const z0 = minZ - pad;
  const nx = Math.ceil((maxX + pad - x0) / BODY_CELL);
  const ny = Math.ceil((maxY + pad - y0) / BODY_CELL);
  const nz = Math.ceil((maxZ + pad - z0) / BODY_CELL);
  // 1 = wall, 0 = empty (interior or outside, decided by the flood).
  const vox = new Uint8Array(nx * ny * nz);
  const stamp = Math.ceil(BODY_WALL_R / BODY_CELL);
  const wallR2 = BODY_WALL_R * BODY_WALL_R;
  for (let i = 0; i < n; i++) {
    const px = atlas.positions[i * 3];
    const py = atlas.positions[i * 3 + 1];
    const pz = atlas.positions[i * 3 + 2];
    const cx = Math.floor((px - x0) / BODY_CELL);
    const cy = Math.floor((py - y0) / BODY_CELL);
    const cz = Math.floor((pz - z0) / BODY_CELL);
    for (let dx = -stamp; dx <= stamp; dx++) {
      const gx = cx + dx;
      if (gx < 0 || gx >= nx) continue;
      const vx = x0 + (gx + 0.5) * BODY_CELL - px;
      for (let dy = -stamp; dy <= stamp; dy++) {
        const gy = cy + dy;
        if (gy < 0 || gy >= ny) continue;
        const vy = y0 + (gy + 0.5) * BODY_CELL - py;
        for (let dz = -stamp; dz <= stamp; dz++) {
          const gz = cz + dz;
          if (gz < 0 || gz >= nz) continue;
          const vz = z0 + (gz + 0.5) * BODY_CELL - pz;
          if (vx * vx + vy * vy + vz * vz <= wallR2) vox[(gx * ny + gy) * nz + gz] = 1;
        }
      }
    }
  }
  // Flood-fill emptiness from the grid boundary (6-face seeds) — reachable
  // emptiness is OUTSIDE; unreached emptiness is brain interior.
  const outside = new Uint8Array(nx * ny * nz);
  const queue = new Int32Array(nx * ny * nz);
  let qHead = 0;
  let qTail = 0;
  const seed = (idx: number) => {
    if (vox[idx] === 0 && outside[idx] === 0) {
      outside[idx] = 1;
      queue[qTail++] = idx;
    }
  };
  for (let gx = 0; gx < nx; gx++) {
    for (let gy = 0; gy < ny; gy++) {
      seed((gx * ny + gy) * nz);
      seed((gx * ny + gy) * nz + nz - 1);
    }
  }
  for (let gx = 0; gx < nx; gx++) {
    for (let gz = 0; gz < nz; gz++) {
      seed((gx * ny) * nz + gz);
      seed((gx * ny + ny - 1) * nz + gz);
    }
  }
  for (let gy = 0; gy < ny; gy++) {
    for (let gz = 0; gz < nz; gz++) {
      seed(gy * nz + gz);
      seed(((nx - 1) * ny + gy) * nz + gz);
    }
  }
  while (qHead < qTail) {
    const idx = queue[qHead++];
    const gz = idx % nz;
    const t = (idx - gz) / nz;
    const gy = t % ny;
    const gx = (t - gy) / ny;
    if (gx > 0) seed(idx - ny * nz);
    if (gx < nx - 1) seed(idx + ny * nz);
    if (gy > 0) seed(idx - nz);
    if (gy < ny - 1) seed(idx + nz);
    if (gz > 0) seed(idx - 1);
    if (gz < nz - 1) seed(idx + 1);
  }
  body = { x0, y0, z0, nx, ny, nz, outside };
  atlasBodies.set(atlas, body);
  return body;
}

/**
 * True when `pos` is inside the FOLDED atlas brain body (walls + interior of
 * the union of all sampled HRA substructures, with sealed sulci interior and
 * open fissure mouths outside). Camera-independent — a point inside the body
 * projects inside the visible silhouette from every view, up to the ~0.023
 * sample spacing at the outline.
 */
export function insideAtlasBody(pos: Vec3, atlas: BrainAtlas = brainAtlas()): boolean {
  const b = atlasBodyFor(atlas);
  const gx = Math.floor((pos[0] - b.x0) / BODY_CELL);
  const gy = Math.floor((pos[1] - b.y0) / BODY_CELL);
  const gz = Math.floor((pos[2] - b.z0) / BODY_CELL);
  if (gx < 0 || gy < 0 || gz < 0 || gx >= b.nx || gy >= b.ny || gz >= b.nz) return false;
  return b.outside[(gx * b.ny + gy) * b.nz + gz] === 0;
}

/**
 * Repair the one leak the envelope erosion cannot see: the HRA surface is a
 * FOLDED real brain (fissures, sulci), so a point can be inside the
 * HRA_ENVELOPE ellipsoid yet hover in a gap that is open to the outside —
 * just beyond the visible brain silhouette (measured on a real-data-scale
 * dense graph: 11–25 drawn points and their edges poked up to ~70 px outside
 * the outline around fold mouths). Such a point is pulled toward the
 * envelope center in 0.01 steps until it enters the body — the brain is a
 * thick blob around the center, so the crossing is short and the direction
 * is safe. Points already inside the body (the overwhelmingly common case,
 * including everything near INTERNAL structure surfaces) are returned
 * untouched; the lookup is one voxel read.
 */
export function clampToAtlasBody(pos: Vec3, atlas: BrainAtlas = brainAtlas()): Vec3 {
  if (insideAtlasBody(pos, atlas)) return pos;
  const c = HRA_ENVELOPE.center;
  let x = pos[0];
  let y = pos[1];
  let z = pos[2];
  for (let step = 0; step < 80; step++) {
    let ux = c[0] - x;
    let uy = c[1] - y;
    let uz = c[2] - z;
    const len = Math.hypot(ux, uy, uz);
    if (len < 1e-6) break;
    ux /= len;
    uy /= len;
    uz /= len;
    x += ux * 0.01;
    y += uy * 0.01;
    z += uz * 0.01;
    if (insideAtlasBody([x, y, z], atlas)) {
      pos[0] = x;
      pos[1] = y;
      pos[2] = z;
      return pos;
    }
  }
  return pos; // outside the grid entirely (never observed): leave as-is
}

/** Map a UI region name to the atlas region-table id (order of REGIONS). */
function atlasRegionName(_atlas: BrainAtlas, regionId: number): Region | null {
  const order: Region[] = [
    'prefrontal', 'frontal', 'temporal', 'parietal', 'occipital', 'limbic', 'cerebellum',
  ];
  return order[regionId] ?? null;
}
