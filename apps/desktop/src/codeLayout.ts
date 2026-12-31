import type { CodeGraphEdge, CodeGraphFile, Region } from './types';
import {
  HRA_ANCHOR_EROSION,
  HRA_ENVELOPE,
  clampToHra,
  isInsideHra,
  worldAnchorFor,
} from './brain/world';

/** Directory-grouped code atlas layout. Pure, deterministic and finite: the same
 *  index always produces the same map, and every loop is bounded. Code nodes live
 *  in the ONE HRA brain volume (brain/world.ts) together with memory neurons —
 *  same envelope, same camera, no external rings. */

type Vec3 = [number, number, number];

export interface CodeModule {
  key: string;
  files: CodeGraphFile[];
  count: number;
  dominantLang: string;
  langs: Array<{ lang: string; count: number }>;
  lines: number;
  symbols: number;
}

export interface CodeNeighbor {
  file: CodeGraphFile;
  calls: number;
  imports: number;
  weight: number;
  /** Links from the selected file to this one (it uses the neighbour). */
  outgoing: number;
  /** Links from this neighbour to the selected file (it is used by it). */
  incoming: number;
}

export interface ModuleLink {
  source: string;
  target: string;
  calls: number;
  imports: number;
  /** Functions of the strongest file links in it. */
  names: string[];
}

/** Most folder groups the overview can label without the names colliding. */
export const CODE_MODULE_TARGET = 24;
/** A folder with more files than this is opened into its sub-folders. */
export const CODE_MODULE_SPLIT_FILES = 12;
/** Sub-folders smaller than this stay with their parent instead of becoming a dot. */
const CODE_MODULE_MIN_FILES = 3;
/** Neighbours drawn around a selected file until "All" links is chosen. */
export const EGO_NEIGHBOR_LIMIT = 28;
/** Pairwise relaxation is skipped above this size to keep layout instant. */
const RELAX_MAX_NODES = 160;

const GOLDEN_ANGLE = Math.PI * (3 - Math.sqrt(5));
const ROOT_KEY = '(root)';

export function baseName(path: string): string {
  const slash = path.lastIndexOf('/');
  return slash >= 0 ? path.slice(slash + 1) : path;
}

// ---------------------------------------------------------------------------
// Folder grouping
// ---------------------------------------------------------------------------

interface DirNode {
  path: string;
  own: CodeGraphFile[];
  children: Map<string, DirNode>;
  total: number;
}

interface DirGroup {
  dir: DirNode;
  /** Sub-folders still counted inside this group. */
  kept: DirNode[];
  total: number;
  open: boolean;
}

function buildDirTree(files: readonly CodeGraphFile[]): DirNode {
  const root: DirNode = { path: '', own: [], children: new Map(), total: 0 };
  for (const file of files) {
    let node = root;
    node.total++;
    const dirs = file.path.split('/').filter(Boolean).slice(0, -1);
    for (const name of dirs) {
      let child = node.children.get(name);
      if (!child) {
        child = {
          path: node.path ? `${node.path}/${name}` : name,
          own: [],
          children: new Map(),
          total: 0,
        };
        node.children.set(name, child);
      }
      child.total++;
      node = child;
    }
    node.own.push(file);
  }
  return root;
}

/** Skip folders that only wrap a single sub-folder (`packages/x/src` chains). */
function unwrap(dir: DirNode): DirNode {
  let node = dir;
  while (node.own.length === 0 && node.children.size === 1) {
    node = node.children.values().next().value as DirNode;
  }
  return node;
}

const partitionCache = new WeakMap<readonly CodeGraphFile[], Map<string, string>>();

/** Map every file to a folder group. The largest folders are opened first until
 *  the groups are small enough or the label budget is used, so a 10-file tool and
 *  a 2,000-file monorepo both end up with a readable number of modules. */
export function partitionCodeFiles(files: readonly CodeGraphFile[]): Map<string, string> {
  const cached = partitionCache.get(files);
  if (cached) return cached;

  const rootDir = unwrap(buildDirTree(files));
  const groups: DirGroup[] = [
    { dir: rootDir, kept: [...rootDir.children.values()], total: rootDir.total, open: true },
  ];
  for (;;) {
    const next = groups
      .filter(
        (g) =>
          g.open &&
          g.kept.length > 0 &&
          (g.dir === rootDir || g.total > CODE_MODULE_SPLIT_FILES),
      )
      .sort((a, b) => b.total - a.total || (a.dir.path < b.dir.path ? -1 : 1))[0];
    if (!next) break;
    next.open = false;
    const minFiles = next.dir === rootDir ? 1 : CODE_MODULE_MIN_FILES;
    const candidates = next.kept
      .filter((d) => d.total >= minFiles)
      .sort((a, b) => b.total - a.total || (a.path < b.path ? -1 : 1));
    const emptiesParent =
      next.dir.own.length === 0 && candidates.length === next.kept.length;
    const room = CODE_MODULE_TARGET - groups.length;
    const take = emptiesParent && candidates.length <= room + 1 ? candidates.length : Math.max(0, room);
    const promoted = new Set(candidates.slice(0, take));
    if (promoted.size === 0) continue;
    next.kept = next.kept.filter((d) => !promoted.has(d));
    for (const dir of promoted) {
      const inner = unwrap(dir);
      groups.push({
        dir: inner,
        kept: [...inner.children.values()],
        total: inner.total,
        open: true,
      });
      next.total -= dir.total;
    }
    if (next.total === 0) groups.splice(groups.indexOf(next), 1);
  }

  const out = new Map<string, string>();
  const assign = (dir: DirNode, key: string) => {
    for (const file of dir.own) out.set(file.id, key);
    for (const child of dir.children.values()) assign(child, key);
  };
  for (const group of groups) {
    const key = group.dir.path || ROOT_KEY;
    for (const file of group.dir.own) out.set(file.id, key);
    for (const child of group.kept) assign(child, key);
  }
  partitionCache.set(files, out);
  return out;
}

export function moduleKeyFor(files: readonly CodeGraphFile[], fileId: string): string {
  return partitionCodeFiles(files).get(fileId) ?? ROOT_KEY;
}

/** Path of a file inside its folder group, for list rows. */
export function pathInModule(path: string, moduleKey: string): string {
  return path.startsWith(`${moduleKey}/`) ? path.slice(moduleKey.length + 1) : path;
}

/** Group `files` using the partition of the full index, so filtering the list
 *  never renames or regroups a folder. */
export function buildCodeModules(
  files: readonly CodeGraphFile[],
  allFiles: readonly CodeGraphFile[] = files,
): CodeModule[] {
  const moduleOf = partitionCodeFiles(allFiles);
  const grouped = new Map<string, CodeGraphFile[]>();
  for (const file of files) {
    const key = moduleOf.get(file.id) ?? ROOT_KEY;
    const list = grouped.get(key);
    if (list) list.push(file);
    else grouped.set(key, [file]);
  }
  return [...grouped.entries()]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([key, list]) => {
      const sorted = [...list].sort((a, b) => a.path.localeCompare(b.path));
      const langCounts = new Map<string, number>();
      let lines = 0;
      let symbols = 0;
      for (const file of sorted) {
        langCounts.set(file.lang, (langCounts.get(file.lang) ?? 0) + 1);
        lines += file.lines;
        symbols += file.symbols;
      }
      const langs = [...langCounts.entries()]
        .map(([lang, count]) => ({ lang, count }))
        .sort((a, b) => b.count - a.count || a.lang.localeCompare(b.lang));
      return {
        key,
        files: sorted,
        count: sorted.length,
        dominantLang: langs[0]?.lang ?? 'file',
        langs,
        lines,
        symbols,
      };
    });
}

/** Roll file links up to folder → folder links (self-links dropped). */
export function moduleLinks(
  edges: readonly CodeGraphEdge[],
  moduleOf: ReadonlyMap<string, string>,
): ModuleLink[] {
  const agg = new Map<string, ModuleLink>();
  for (const edge of edges) {
    const source = moduleOf.get(edge.source);
    const target = moduleOf.get(edge.target);
    if (!source || !target || source === target) continue;
    const key = JSON.stringify([source, target]);
    const row = agg.get(key) ?? { source, target, calls: 0, imports: 0, names: [] };
    row.calls += edge.calls;
    row.imports += edge.imports;
    // The edges come strongest first.
    for (const name of edge.names) {
      if (row.names.length < 3 && !row.names.includes(name)) row.names.push(name);
    }
    agg.set(key, row);
  }
  return [...agg.values()].sort(
    (a, b) => a.source.localeCompare(b.source) || a.target.localeCompare(b.target),
  );
}

// ---------------------------------------------------------------------------
// 3D placement
// ---------------------------------------------------------------------------

/** Deterministic unit vector on a Fibonacci sphere: even, stable 3D coverage. */
function goldenSphere(index: number, count: number): Vec3 {
  const n = Math.max(1, count);
  if (n === 1) return [0, 0, 0];
  const y = 1 - (2 * (index + 0.5)) / n;
  const ring = Math.sqrt(Math.max(0, 1 - y * y));
  const theta = index * GOLDEN_ANGLE;
  return [Math.cos(theta) * ring, y, Math.sin(theta) * ring];
}

/** Deterministic radial jitter in [0, 1) so the cloud reads as a volume. */
function radialJitter(index: number): number {
  return ((index * 0.6180339887) % 1 + 1) % 1;
}

interface RelaxOptions {
  radii: Vec3;
  /** Smallest on-screen spacing (world units, x and y) from the home camera. */
  gap: [number, number];
  /** Extra per-point rule, such as staying on one side. */
  constrain?: (point: Vec3, index: number) => void;
}

/** Bounded relaxation around the origin: linked points drift together, points
 *  that would hide each other from the home camera move apart, and everything
 *  stays inside the ellipsoid. No randomness, so the map never shuffles. */
function relax(points: Vec3[], links: Array<[number, number, number]>, options: RelaxOptions): void {
  const n = points.length;
  if (n < 2 || n > RELAX_MAX_NODES) return;
  const { radii, gap, constrain } = options;
  const steps = n <= 40 ? 160 : 70;
  const move: Vec3[] = points.map(() => [0, 0, 0]);
  for (let step = 0; step < steps; step++) {
    const cool = 1 - step / steps;
    for (const m of move) m[0] = m[1] = m[2] = 0;
    for (let i = 0; i < n; i++) {
      for (let j = i + 1; j < n; j++) {
        const a = points[i];
        const b = points[j];
        const dx = a[0] - b[0];
        const dy = a[1] - b[1];
        const dz = a[2] - b[2];
        const d2 = dx * dx + dy * dy + dz * dz + 0.004;
        const push = (0.0016 / d2) * cool;
        move[i][0] += dx * push;
        move[i][1] += dy * push;
        move[i][2] += dz * push;
        move[j][0] -= dx * push;
        move[j][1] -= dy * push;
        move[j][2] -= dz * push;
        // On-screen overlap: labels are wide, so x needs more room than y.
        const sx = dx / gap[0];
        const sy = dy / gap[1];
        const s = Math.hypot(sx, sy);
        if (s < 1) {
          const f = (1 - s) * 0.22;
          const ux = s > 1e-4 ? sx / s : i % 2 === 0 ? 0.6 : -0.6;
          const uy = s > 1e-4 ? sy / s : 0.8;
          move[i][0] += ux * f * gap[0];
          move[i][1] += uy * f * gap[1];
          move[j][0] -= ux * f * gap[0];
          move[j][1] -= uy * f * gap[1];
        }
      }
    }
    for (const [i, j, w] of links) {
      const pull = 0.035 * w * cool;
      for (let k = 0; k < 3; k++) {
        const d = points[j][k] - points[i][k];
        move[i][k] += d * pull;
        move[j][k] -= d * pull;
      }
    }
    for (let i = 0; i < n; i++) {
      const p = points[i];
      for (let k = 0; k < 3; k++) p[k] += Math.max(-0.08, Math.min(0.08, move[i][k]));
      const r = Math.hypot(p[0] / radii[0], p[1] / radii[1], p[2] / radii[2]);
      if (r > 1) for (let k = 0; k < 3; k++) p[k] /= r;
      constrain?.(p, i);
    }
  }
}

function indexLinks(
  ids: readonly string[],
  links: Iterable<{ source: string; target: string; calls: number; imports: number }>,
): Array<[number, number, number]> {
  const index = new Map(ids.map((id, i) => [id, i]));
  const rows = new Map<string, [number, number, number]>();
  let max = 0;
  for (const link of links) {
    const a = index.get(link.source);
    const b = index.get(link.target);
    if (a === undefined || b === undefined || a === b) continue;
    const key = a < b ? `${a}:${b}` : `${b}:${a}`;
    const row = rows.get(key) ?? [Math.min(a, b), Math.max(a, b), 0];
    row[2] += link.calls + link.imports;
    max = Math.max(max, row[2]);
    rows.set(key, row);
  }
  const scale = Math.log1p(max) || 1;
  return [...rows.values()].map(([a, b, w]) => [a, b, Math.log1p(w) / scale]);
}

/** The ONE brain volume every layer shares: the HRA atlas normalization
 *  (brain/world.ts) — x ±0.72, y [-0.72, 0.64], z ±0.86, as an ellipsoid
 *  centered at [0, -0.04, 0]. Kept as an alias for existing imports/tests. */
export const BRAIN_ENVELOPE = HRA_ENVELOPE;

/** True when `point` lies inside (or on) the HRA brain hull. */
export function insideBrainEnvelope(point: Vec3, tolerance = 1e-4): boolean {
  return isInsideHra(point, tolerance);
}

/** Scale a point radially into the HRA hull without changing its angle. */
function clampToBrain(point: Vec3): Vec3 {
  return clampToHra(point);
}

/** Relaxation radii for module anchors: the HRA radii eroded by the anchor
 *  margin, so a relaxed module dot and its whole satellite ring stay inside
 *  the hull. */
const ANCHOR_RADII: Vec3 = [
  HRA_ENVELOPE.radii[0] * HRA_ANCHOR_EROSION,
  HRA_ENVELOPE.radii[1] * HRA_ANCHOR_EROSION,
  HRA_ENVELOPE.radii[2] * HRA_ANCHOR_EROSION,
];

/** Code layer overview: every folder at its canonical HRA atlas anchor
 *  (deterministic per module key — the same dot in Both), relaxed so linked
 *  folders drift closer without ever leaving the eroded hull. */
export function moduleOverviewLayout(
  modules: readonly CodeModule[],
  links: readonly ModuleLink[],
): Map<string, Vec3> {
  const n = modules.length;
  if (n === 1) {
    return new Map([[modules[0].key, worldAnchorFor(`module:${modules[0].key}`)]]);
  }
  const center = HRA_ENVELOPE.center;
  const points = modules.map((m): Vec3 => {
    const anchor = worldAnchorFor(`module:${m.key}`);
    return [anchor[0] - center[0], anchor[1] - center[1], anchor[2] - center[2]];
  });
  relax(points, indexLinks(modules.map((m) => m.key), links), {
    radii: ANCHOR_RADII,
    gap: [0.36, 0.2],
  });
  return new Map(
    modules.map((m, i) => {
      const p: Vec3 = [
        center[0] + points[i][0],
        center[1] + points[i][1],
        center[2] + points[i][2],
      ];
      return [m.key, clampToBrain(p)];
    }),
  );
}

/** Both layer: a module dot sits at its canonical HRA atlas anchor — the same
 *  coordinates the Code overview shows (BrainMap feeds Both from
 *  moduleOverviewLayout so shared items never move between layers). */
export function bothModulePosition(id: string, region: Region | null = null): Vec3 {
  return worldAnchorFor(id, region);
}

/** How deep a folder's file-lobe anchor sits (normalized): 0.6 + a 0.26 lobe
 *  stays inside the hull on every axis (y: 0.6·0.68 + 0.208 < 0.68). */
const FILE_LOBE_ANCHOR_EROSION = 0.6;
const FILE_LOBE_MAX = 0.26;

/** Files of one folder group as a 3D lobe around the module's own HRA anchor,
 *  linked files closer. Passing the module's overview anchor keeps the lobe
 *  where the folder dot lives, so opening a folder never teleports the eye. */
export function moduleFilesLayout(
  files: readonly CodeGraphFile[],
  edges: readonly CodeGraphEdge[] = [],
  anchor?: Vec3,
): Map<string, Vec3> {
  const n = files.length;
  if (n === 0) return new Map();
  const center = HRA_ENVELOPE.center;
  const base: Vec3 = anchor
    ? clampToHra([anchor[0], anchor[1], anchor[2]], FILE_LOBE_ANCHOR_EROSION)
    : [center[0] + 0.14, center[1] + 0.17, center[2] + 0.06];
  if (n === 1) return new Map([[files[0].id, base]]);
  const lobe = Math.min(FILE_LOBE_MAX, 0.09 + 0.032 * Math.sqrt(n));
  const radii: Vec3 = [lobe, lobe * 0.8, lobe * 0.9];
  const points = files.map((_, i): Vec3 => {
    const [sx, sy, sz] = goldenSphere(i, n);
    const depth = 0.68 + 0.32 * radialJitter(i);
    return [sx * radii[0] * depth, sy * radii[1] * depth, sz * radii[2] * depth];
  });
  const gap: [number, number] = n <= 40 ? [0.2, 0.13] : [0.1, 0.08];
  relax(points, indexLinks(files.map((f) => f.id), edges), {
    radii,
    gap,
    constrain: (p) => {
      const global: Vec3 = [base[0] + p[0], base[1] + p[1], base[2] + p[2]];
      clampToBrain(global);
      p[0] = global[0] - base[0];
      p[1] = global[1] - base[1];
      p[2] = global[2] - base[2];
    },
  });
  return new Map(
    files.map((f, i) => {
      const p: Vec3 = [
        base[0] + points[i][0],
        base[1] + points[i][1],
        base[2] + points[i][2],
      ];
      return [f.id, clampToBrain(p)];
    }),
  );
}

/** 1-hop lens: the selected file in the middle, files that use it on the left,
 *  files it uses on the right (strongest closest), linked memories above. */
export function egoLayout(
  selectedId: string,
  neighbors: readonly CodeNeighbor[],
  memoryIds: readonly string[] = [],
): Map<string, Vec3> {
  const center: Vec3 = [0, 0.13, 0.08];
  const out = new Map<string, Vec3>([[selectedId, center]]);
  const sides = [
    { sign: -1, rows: neighbors.filter((n) => n.incoming > n.outgoing) },
    { sign: 1, rows: neighbors.filter((n) => n.incoming <= n.outgoing) },
  ];
  const radii: Vec3 = [0.52, 0.3, 0.44];
  for (const { sign, rows } of sides) {
    const n = rows.length;
    const points = rows.map((_, i): Vec3 => {
      const t = (i + 0.5) / n;
      const along = 1 - 0.78 * t;
      const ring = Math.sqrt(1 - along * along);
      const theta = i * GOLDEN_ANGLE + (sign > 0 ? 0 : Math.PI / 3);
      const depth = 0.66 + 0.34 * t;
      return [
        sign * along * radii[0] * depth,
        Math.sin(theta) * ring * radii[1] * depth,
        Math.cos(theta) * ring * radii[2] * depth,
      ];
    });
    relax(points, [], {
      radii,
      gap: n <= 20 ? [0.24, 0.13] : [0.12, 0.08],
      constrain: (p) => {
        if (p[0] * sign < 0.17) p[0] = 0.17 * sign;
        if (memoryIds.length > 0 && p[1] > 0.34) p[1] = 0.34;
        const global: Vec3 = [center[0] + p[0], center[1] + p[1], center[2] + p[2]];
        clampToBrain(global);
        p[0] = global[0] - center[0];
        p[1] = global[1] - center[1];
        p[2] = global[2] - center[2];
      },
    });
    rows.forEach((row, i) => {
      const p = points[i];
      const global: Vec3 = [center[0] + p[0], center[1] + p[1], center[2] + p[2]];
      out.set(row.file.id, clampToBrain(global));
    });
  }
  memoryIds.forEach((id, i) => {
    const offset = i - (memoryIds.length - 1) / 2;
    const satellite: Vec3 = [
      center[0] + offset * 0.22,
      center[1] + 0.36 + (i % 2) * 0.06,
      center[2] + 0.08 - Math.abs(offset) * 0.08,
    ];
    out.set(id, clampToBrain(satellite));
  });
  return out;
}

/** Direct callers/callees of one file, strongest first and path-stable. */
export function codeNeighbors(
  fileId: string,
  edges: readonly CodeGraphEdge[],
  byId: ReadonlyMap<string, CodeGraphFile>,
): CodeNeighbor[] {
  const rows = new Map<string, CodeNeighbor>();
  for (const edge of edges) {
    const outgoing = edge.source === fileId;
    const otherId = outgoing ? edge.target : edge.target === fileId ? edge.source : null;
    if (!otherId || otherId === fileId) continue;
    const file = byId.get(otherId);
    if (!file) continue;
    const row = rows.get(otherId) ?? {
      file, calls: 0, imports: 0, weight: 0, outgoing: 0, incoming: 0,
    };
    row.calls += edge.calls;
    row.imports += edge.imports;
    row.weight = Math.max(row.weight, edge.weight);
    if (outgoing) row.outgoing += edge.calls + edge.imports;
    else row.incoming += edge.calls + edge.imports;
    rows.set(otherId, row);
  }
  return [...rows.values()].sort(
    (a, b) =>
      b.calls + b.imports - (a.calls + a.imports) ||
      b.weight - a.weight ||
      a.file.path.localeCompare(b.file.path),
  );
}

/** Keep the strongest neighbours, but never drop one direction entirely: a hub
 *  with 80 callers should still show what it depends on. */
export function strongestNeighbors(
  rows: readonly CodeNeighbor[],
  limit = EGO_NEIGHBOR_LIMIT,
): CodeNeighbor[] {
  if (rows.length <= limit) return [...rows];
  const uses = rows.filter((r) => r.incoming <= r.outgoing);
  const usedBy = rows.filter((r) => r.incoming > r.outgoing);
  const half = Math.floor(limit / 2);
  const takeUses = Math.min(uses.length, Math.max(half, limit - usedBy.length));
  const keep = new Set([...uses.slice(0, takeUses), ...usedBy.slice(0, limit - takeUses)]);
  return rows.filter((r) => keep.has(r));
}
