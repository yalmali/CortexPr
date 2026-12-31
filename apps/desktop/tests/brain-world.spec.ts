import { expect, test, type Page } from '@playwright/test';
// BRAIN-WORLD invariants for the unified HRA redesign: one world, one camera.
// Pure-module checks (no canvas) + live `window.__brainDebug` methods
// (getCamera / getWorldAnchors / getDrawnPoints) for the cross-layer
// guarantees. Never canvas pixels.

import { brainAtlas } from '../src/brain/atlas';
import { SATELLITES_MAX, SATELLITES_MIN, SCAFFOLD_DENSE_ITEMS, somaSatelliteLayout } from '../src/brain/layout';
import {
  clampToAtlasBody,
  HRA_ANCHOR_EROSION,
  HRA_ENVELOPE,
  HRA_EROSION,
  hraRadius,
  insideAtlasBody,
  isInsideHra,
  mapMemoryToWorld,
  nearestAtlasSlot,
  worldSlotFor,
} from '../src/brain/world';
import {
  buildCodeModules,
  codeNeighbors,
  egoLayout,
  moduleFilesLayout,
  moduleLinks,
  moduleOverviewLayout,
  partitionCodeFiles,
  strongestNeighbors,
} from '../src/codeLayout';
import type { CodeGraphEdge, CodeGraphFile, GraphNode, Region } from '../src/types';

// ---------------------------------------------------------------------------
// Pure module invariants
// ---------------------------------------------------------------------------

const file = (path: string): CodeGraphFile => ({
  id: `code:${path}`,
  path,
  lang: 'rust',
  lines: 10,
  tokens: 10,
  symbols: 1,
  degree: 0,
  pos: [0, 0, 0],
});
const link = (source: string, target: string, calls = 1): CodeGraphEdge => ({
  source: `code:${source}`,
  target: `code:${target}`,
  calls,
  imports: 0,
  weight: 0.5,
  names: [],
  nameCount: 0,
});

/** Deterministic mulberry32 for test point clouds (same family as the app). */
function rng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a |= 0;
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

test('world: every theoretical brain_position coordinate maps inside the eroded HRA hull', () => {
  // The eight corners of the Rust clamp box + the region-ellipsoid extremes
  // + 500 seeded interior points: nothing may poke outside the brain.
  const corners: Array<[number, number, number]> = [];
  for (const x of [-1.05, 1.05]) {
    for (const y of [-0.92, 0.96]) {
      for (const z of [-1.08, 1.08]) corners.push([x, y, z]);
    }
  }
  const extremes: Array<[number, number, number]> = [
    [0.69, 0.61, 0.84], // union-hull corner (frontal/parietal/prefrontal extremes)
    [-0.69, -0.69, -0.84], // cerebellum/occipital extremes
    [0.55, 0.28, 0.42],
    [0, 0, 0],
  ];
  const rand = rng(0x5eed);
  const cloud: Array<[number, number, number]> = [...corners, ...extremes];
  for (let i = 0; i < 500; i++) {
    cloud.push([rand() * 2.1 - 1.05, rand() * 1.88 - 0.92, rand() * 2.16 - 1.08]);
  }
  for (const p of cloud) {
    const w = mapMemoryToWorld(p);
    expect(isInsideHra(w), `raw ${p} → world ${w}`).toBe(true);
    expect(hraRadius(w)).toBeLessThanOrEqual(HRA_EROSION + 1e-6);
  }
  // Deterministic and direction-preserving (hemisphere kept).
  const a = mapMemoryToWorld([0.8, 0.2, -0.5]);
  const b = mapMemoryToWorld([0.8, 0.2, -0.5]);
  expect(a).toEqual(b);
  expect(Math.sign(a[0])).toBe(1);
  expect(Math.sign(mapMemoryToWorld([-0.8, 0.2, -0.5])[0])).toBe(-1);
});

test('world: atlas body oracle + clampToAtlasBody repair fold-gap leaks', () => {
  // The envelope ellipsoid cannot see the FOLDED real-brain surface: points
  // can sit inside the ellipsoid yet in a gap OPEN TO THE OUTSIDE (fissure
  // mouths) — beyond the visible silhouette. The voxel body oracle (flood
  // fill of the sampled cloud) decides inside/outside honestly for any
  // camera; the clamp pulls outside points into the body and leaves every
  // inside point exactly where it was.
  const atlas = brainAtlas();
  const c = HRA_ENVELOPE.center;
  // Oracle sanity: slots are ON the body (walls), the center is interior,
  // and a far-away point is outside.
  expect(insideAtlasBody(c, atlas)).toBe(true);
  expect(insideAtlasBody([2.5, 2.5, 2.5], atlas)).toBe(false);
  let repaired = 0;
  let untouchedInner = 0;
  let untouchedDeep = 0;
  let untouchedInternal = 0;
  for (let i = 0; i < atlas.positions.length / 3; i += 97) {
    const q: [number, number, number] = [
      atlas.positions[i * 3],
      atlas.positions[i * 3 + 1],
      atlas.positions[i * 3 + 2],
    ];
    expect(insideAtlasBody(q, atlas), `slot ${i} lies on the body`).toBe(true);
    let nx = q[0] - c[0];
    let ny = q[1] - c[1];
    let nz = q[2] - c[2];
    const nLen = Math.hypot(nx, ny, nz) || 1;
    nx /= nLen;
    ny /= nLen;
    nz /= nLen;
    // 0.06 beyond the slot (past the BODY_WALL_R wall band): a fold-gap leak
    // when the oracle says outside.
    const leak: [number, number, number] = [
      q[0] + nx * 0.06,
      q[1] + ny * 0.06,
      q[2] + nz * 0.06,
    ];
    if (!insideAtlasBody(leak, atlas)) {
      const fixed = clampToAtlasBody([...leak] as [number, number, number], atlas);
      expect(
        insideAtlasBody(fixed, atlas),
        `leak ${leak} → ${fixed} must land inside the body`,
      ).toBe(true);
      expect(hraRadius(fixed), `repaired ${leak} → ${fixed} never moves outward`).toBeLessThanOrEqual(
        hraRadius(leak) + 1e-9,
      );
      repaired++;
    } else {
      // Beyond an INTERNAL structure surface (thalamus, ventricles…) is
      // still inside the brain: must stay untouched.
      expect(clampToAtlasBody([...leak] as [number, number, number], atlas)).toEqual(leak);
      untouchedInternal++;
    }
    // Just inside the local wall: untouched.
    const inner: [number, number, number] = [
      q[0] - nx * 0.02,
      q[1] - ny * 0.02,
      q[2] - nz * 0.02,
    ];
    if (insideAtlasBody(inner, atlas)) {
      expect(clampToAtlasBody([...inner] as [number, number, number], atlas)).toEqual(inner);
      untouchedInner++;
    }
    // Deep interior: inside the body and untouched.
    const deep: [number, number, number] = [
      c[0] + (q[0] - c[0]) * 0.3,
      c[1] + (q[1] - c[1]) * 0.3,
      c[2] + (q[2] - c[2]) * 0.3,
    ];
    expect(insideAtlasBody(deep, atlas), `deep ${deep}`).toBe(true);
    expect(clampToAtlasBody([...deep] as [number, number, number], atlas)).toEqual(deep);
    untouchedDeep++;
  }
  expect(repaired).toBeGreaterThan(20); // the repair is real, not vacuous
  expect(untouchedInner).toBeGreaterThan(50); // real safely-inside cases found
  expect(untouchedInternal).toBeGreaterThan(30); // internal structures ignored
  expect(untouchedDeep).toBeGreaterThan(100);
});

test('world: HRA anchors are deterministic, region-bucketed and inside the eroded hull', () => {
  const atlas = brainAtlas();
  const temporal = atlas.buckets.find(
    (b) => atlas.regionIds[b.start] === 2, /* temporal = REGIONS[2] */
  );
  expect(temporal).toBeTruthy();
  const slot = worldSlotFor('some-module-key', 'temporal');
  expect(slot.slot).toBeGreaterThanOrEqual(temporal!.start);
  expect(slot.slot).toBeLessThan(temporal!.start + temporal!.count);
  expect(slot.region).toBe('temporal');
  expect(worldSlotFor('some-module-key', 'temporal')).toEqual(slot);

  const rand = rng(9);
  for (let i = 0; i < 500; i++) {
    const id = `mod-${Math.floor(rand() * 1e9)}`;
    const region = (['prefrontal', 'frontal', 'temporal', 'parietal', 'occipital', 'limbic', 'cerebellum', null] as Array<Region | null>)[
      Math.floor(rand() * 8)
    ];
    const anchor = worldSlotFor(id, region).pos;
    expect(isInsideHra(anchor), `${id} ${region} → ${anchor}`).toBe(true);
    expect(hraRadius(anchor)).toBeLessThanOrEqual(HRA_ANCHOR_EROSION + 1e-6);
  }
});

test('world: satellites of extreme somas stay 100% inside the HRA hull', () => {
  const atlas = brainAtlas();
  // Somas at every eroded corner of the world, as memory nodes AND as module
  // nodes (module satellite rings spread widest).
  const corners: Array<[number, number, number]> = [];
  for (const x of [-1.05, 0, 1.05]) {
    for (const y of [-0.92, 0.02, 0.96]) {
      for (const z of [-1.08, 0, 1.08]) {
        corners.push(mapMemoryToWorld([x, y, z]));
      }
    }
  }
  const node = (id: string, pos: [number, number, number], layer?: 'module'): GraphNode => ({
    id,
    kind: 'fact',
    title: id,
    summary: '',
    status: 'unverified',
    confidence: 0.5,
    region: 'temporal',
    pos,
    importance: 1,
    degree: 3,
    tags: [],
    filePath: null,
    sourceUrl: null,
    createdAt: 0,
    updatedAt: 0,
    accessCount: 0,
    layer,
  });
  const nodes = corners.flatMap((pos, i) => [
    node(`mem-${i}`, pos),
    node(`mod-${i}`, pos, 'module'),
  ]);
  const layout = somaSatelliteLayout(nodes, atlas);
  expect(layout.satellites.length / 3).toBeGreaterThanOrEqual(
    SATELLITES_MIN * nodes.length,
  );
  expect(layout.satellites.length / 3).toBeLessThanOrEqual(SATELLITES_MAX * nodes.length);
  const sat: Array<[number, number, number]> = [];
  for (let i = 0; i < layout.satellites.length; i += 3) {
    sat.push([layout.satellites[i], layout.satellites[i + 1], layout.satellites[i + 2]]);
  }
  // 100% containment — the guarantee the redesign owes the user.
  for (const p of sat) expect(isInsideHra(p), `satellite ${p}`).toBe(true);
  for (let i = 0; i < nodes.length; i++) {
    const soma: [number, number, number] = [
      layout.soma[i * 3], layout.soma[i * 3 + 1], layout.soma[i * 3 + 2],
    ];
    expect(isInsideHra(soma), `soma ${nodes[i].id}`).toBe(true);
  }
});

test('world: code layouts (overview, folder lobe, ego lens) stay inside the HRA hull', () => {
  const files: CodeGraphFile[] = [];
  for (let d = 0; d < 24; d++) {
    for (let f = 0; f < 5; f++) files.push(file(`packages/p${d}/src/f${f}.rs`));
  }
  const modules = buildCodeModules(files);
  const overview = moduleOverviewLayout(modules, []);
  for (const p of overview.values()) {
    expect(isInsideHra(p), `overview ${p}`).toBe(true);
    expect(hraRadius(p)).toBeLessThanOrEqual(HRA_ANCHOR_EROSION + 1e-6);
  }
  // Both-layer dots share the overview map — the wrapper agrees.
  const both = moduleOverviewLayout(modules, moduleLinks([], partitionCodeFiles(files)));
  expect([...both.entries()]).toEqual([...overview.entries()]);

  const bigFolder = Array.from({ length: 60 }, (_, i) => file(`wide/f${i}.rs`));
  const withAnchor = moduleFilesLayout(bigFolder, [], overview.get('packages/p0') ?? [0.4, 0, 0.2]);
  for (const p of withAnchor.values()) expect(isInsideHra(p), `lobe ${p}`).toBe(true);
  for (const p of moduleFilesLayout(bigFolder, []).values()) {
    expect(isInsideHra(p)).toBe(true);
  }

  const hub = file('hub.rs');
  const egoFiles = [hub];
  const edges: CodeGraphEdge[] = [];
  for (let i = 0; i < 60; i++) {
    egoFiles.push(file(`user${i}.rs`));
    edges.push(link(`user${i}.rs`, 'hub.rs', 60 - i));
  }
  const byId = new Map(egoFiles.map((f) => [f.id, f]));
  const ego = egoLayout(
    'code:hub.rs',
    strongestNeighbors(codeNeighbors('code:hub.rs', edges, byId)),
    ['m0', 'm1'],
  );
  for (const p of ego.values()) expect(isInsideHra(p), `ego ${p}`).toBe(true);
});

// ---------------------------------------------------------------------------
// Live invariants through window.__brainDebug
// ---------------------------------------------------------------------------

interface CameraDebug {
  position: number[];
  target: number[];
  quaternion: number[];
  matrixWorld: number[];
  matrixWorldInverse: number[];
  projectionMatrix: number[];
  width: number;
  height: number;
  fov: number;
}

/** Column-major mat4 × vec4 (three.js toArray order). */
function matMulVec(m: number[], v: number[]): number[] {
  const out = [0, 0, 0, 0];
  for (let i = 0; i < 4; i++) {
    out[i] = m[i] * v[0] + m[4 + i] * v[1] + m[8 + i] * v[2] + m[12 + i] * v[3];
  }
  return out;
}

/** Screen-space bbox of the whole HRA atlas cloud under `cam`. */
function silhouetteBBox(
  cam: { matrixWorldInverse: number[]; projectionMatrix: number[] },
  w: number,
  h: number,
): { x1: number; y1: number; x2: number; y2: number } {
  const atlas = brainAtlas();
  let x1 = Infinity;
  let y1 = Infinity;
  let x2 = -Infinity;
  let y2 = -Infinity;
  for (let i = 0; i < atlas.positions.length / 3; i++) {
    const v = matMulVec(cam.matrixWorldInverse, [
      atlas.positions[i * 3],
      atlas.positions[i * 3 + 1],
      atlas.positions[i * 3 + 2],
      1,
    ]);
    const c = matMulVec(cam.projectionMatrix, v);
    const x = ((c[0] / c[3]) * 0.5 + 0.5) * w;
    const y = ((-c[1] / c[3]) * 0.5 + 0.5) * h;
    if (x < x1) x1 = x;
    if (x > x2) x2 = x;
    if (y < y1) y1 = y;
    if (y > y2) y2 = y;
  }
  return { x1, y1, x2, y2 };
}

// evaluate() must return plain data — never the hook object itself (its
// methods cannot cross the structured-clone boundary).
async function debugState(
  page: Page,
): Promise<
  | {
      ready?: boolean;
      selectedId?: string | null;
      realItems?: number;
      somaPoints?: number;
      satellitePoints?: number;
    }
  | null
> {
  return page.evaluate(() => {
    const h = (window as unknown as { __brainDebug?: { getState?: () => unknown } }).__brainDebug;
    return h?.getState
      ? (h.getState() as {
          ready?: boolean;
          selectedId?: string | null;
          realItems?: number;
          somaPoints?: number;
          satellitePoints?: number;
        })
      : null;
  });
}

async function debugCamera(page: Page): Promise<CameraDebug | null> {
  return page.evaluate(() => {
    const h = (window as unknown as { __brainDebug?: { getCamera?: () => unknown } }).__brainDebug;
    return h?.getCamera ? (h.getCamera() as CameraDebug) : null;
  });
}

async function debugAnchors(page: Page): Promise<Record<string, number[]>> {
  return (
    (await page.evaluate(() => {
      const h = (window as unknown as { __brainDebug?: { getWorldAnchors?: () => unknown } })
        .__brainDebug;
      return h?.getWorldAnchors ? (h.getWorldAnchors() as Record<string, number[]>) : null;
    })) ?? {}
  );
}

async function debugPoints(page: Page): Promise<number[]> {
  return (
    (await page.evaluate(() => {
      const h = (window as unknown as { __brainDebug?: { getDrawnPoints?: () => unknown } })
        .__brainDebug;
      return h?.getDrawnPoints ? (h.getDrawnPoints() as number[]) : null;
    })) ?? []
  );
}

async function debugScaffold(page: Page): Promise<number[]> {
  return (
    (await page.evaluate(() => {
      const h = (window as unknown as { __brainDebug?: { getScaffoldPoints?: () => unknown } })
        .__brainDebug;
      return h?.getScaffoldPoints ? (h.getScaffoldPoints() as number[]) : null;
    })) ?? []
  );
}

async function waitFrames(page: Page, frames = 1): Promise<void> {
  await page.evaluate(
    (count: number) =>
      new Promise<void>((resolve) => {
        let left = count;
        const step = () => (--left <= 0 ? resolve() : requestAnimationFrame(step));
        requestAnimationFrame(step);
      }),
    frames,
  );
}

async function openBrain(page: Page, reduced = true): Promise<void> {
  await page.emulateMedia({ reducedMotion: reduced ? 'reduce' : 'no-preference' });
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  await expect(page.locator('.brain-view')).not.toHaveAttribute('data-scene-nodes', '0');
  await expect
    .poll(async () => (await debugState(page))?.ready)
    .toBe(true);
}

async function switchLayer(page: Page, name: 'Memory' | 'Code' | 'Both'): Promise<void> {
  await page.locator('.legend-layers').getByRole('button', { name, exact: true }).click();
  const layer = name === 'Memory' ? 'memory' : name === 'Code' ? 'code' : 'both';
  await expect(page.locator('.brain-view')).toHaveAttribute('data-layer', layer);
  await expect
    .poll(async () => {
      const expected = Number(
        await page.locator('.brain-view').getAttribute('data-scene-nodes'),
      );
      const state = await debugState(page);
      if (!state || !state.ready || state.realItems !== expected) return false;
      const keys = Object.keys(await debugAnchors(page));
      if (layer === 'memory') {
        return keys.every((id) => !id.startsWith('module:') && !id.startsWith('code:'));
      }
      if (layer === 'code') {
        return keys.every((id) => id.startsWith('module:') || id.startsWith('code:'));
      }
      return (
        keys.some((id) => id.startsWith('module:') || id.startsWith('code:')) &&
        keys.some((id) => !id.startsWith('module:') && !id.startsWith('code:'))
      );
    })
    .toBe(true);
}

test('brain world: 100% of drawn points are inside the HRA silhouette in every layer', async ({
  page,
}) => {
  test.setTimeout(60_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  await openBrain(page, false);

  // Grid hash over the atlas surface cloud for nearest-surface queries: the
  // ellipsoid hull alone would allow points in the bounding-box corners the
  // real HRA mesh never fills (cerebellum underside); requiring every point
  // to hug the actual surface cloud closes that gap.
  const atlas = brainAtlas();
  const cell = 0.12;
  const grid = new Map<string, number[]>();
  const keyOf = (x: number, y: number, z: number) =>
    `${Math.floor(x / cell)}:${Math.floor(y / cell)}:${Math.floor(z / cell)}`;
  for (let i = 0; i < atlas.positions.length / 3; i++) {
    const k = keyOf(atlas.positions[i * 3], atlas.positions[i * 3 + 1], atlas.positions[i * 3 + 2]);
    const list = grid.get(k);
    if (list) list.push(i);
    else grid.set(k, [i]);
  }
  const nearestSurface = (p: ArrayLike<number>): number => {
    let best = Infinity;
    const cx = Math.floor(p[0] / cell);
    const cy = Math.floor(p[1] / cell);
    const cz = Math.floor(p[2] / cell);
    for (let dx = -2; dx <= 2; dx++) {
      for (let dy = -2; dy <= 2; dy++) {
        for (let dz = -2; dz <= 2; dz++) {
          const list = grid.get(`${cx + dx}:${cy + dy}:${cz + dz}`);
          if (!list) continue;
          for (const i of list) {
            const d = Math.hypot(
              atlas.positions[i * 3] - p[0],
              atlas.positions[i * 3 + 1] - p[1],
              atlas.positions[i * 3 + 2] - p[2],
            );
            if (d < best) best = d;
          }
        }
      }
    }
    return best;
  };

  for (const name of ['Both', 'Memory', 'Code'] as const) {
    await switchLayer(page, name);
    const points = await debugPoints(page);
    expect(points.length, `${name} layer drew points`).toBeGreaterThanOrEqual(3);
    let outside = 0;
    let farFromSurface = 0;
    for (let i = 0; i < points.length; i += 3) {
      const p: [number, number, number] = [points[i], points[i + 1], points[i + 2]];
      if (!isInsideHra(p)) outside++;
      if (nearestSurface(p) > 0.12) farFromSurface++;
    }
    expect(outside, `${name}: ${outside}/${points.length / 3} points outside the brain hull`).toBe(0);
    expect(
      farFromSurface,
      `${name}: ${farFromSurface}/${points.length / 3} points floating away from the brain body`,
    ).toBe(0);
  }
});

test('brain world: layer switches never move the camera (same position, quaternion, matrix)', async ({
  page,
}) => {
  test.setTimeout(60_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  await openBrain(page); // reduced motion: camera starts at HOME, no intro tween
  const read = async () => {
    const cam = (await debugCamera(page))!;
    return {
      position: cam.position,
      target: cam.target,
      quaternion: cam.quaternion,
      matrixWorld: cam.matrixWorld,
    };
  };
  const both = await read();
  await switchLayer(page, 'Memory');
  expect(await read()).toEqual(both);
  await switchLayer(page, 'Code');
  expect(await read()).toEqual(both);
  await switchLayer(page, 'Both');
  expect(await read()).toEqual(both);

  // Fixed panel state WITH the Inspector open: selecting a memory in Both
  // refits the lane once (panel change), then switching to Memory — where the
  // selection survives and the Inspector stays open — must not move the
  // camera at all.
  await page.getByLabel('Search memories').fill('SQLite');
  await page.getByRole('option', { name: /store\.rs/i }).first().click();
  await expect(page.locator('.brain-inspector')).toBeVisible();
  await expect
    .poll(async () => (await read()).position)
    .not.toEqual(both.position);
  // The canvas resize triggers a second, debounced refit; let it finish.
  await page.waitForTimeout(900);
  const withInspector = await read();
  await switchLayer(page, 'Memory');
  await expect(page.locator('.brain-inspector')).toBeVisible();
  expect(await read()).toEqual(withInspector);
});

test('brain world: shared items keep the same anchor in every layer', async ({ page }) => {
  test.setTimeout(60_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  await openBrain(page);
  const both = await debugAnchors(page);
  await switchLayer(page, 'Memory');
  const memory = await debugAnchors(page);
  expect(Object.keys(memory).length).toBeGreaterThan(0);
  for (const [id, pos] of Object.entries(memory)) {
    expect(both[id], `memory ${id} moved between Both and Memory`).toEqual(pos);
  }
  await switchLayer(page, 'Code');
  const code = await debugAnchors(page);
  const moduleIds = Object.keys(code).filter((id) => id.startsWith('module:'));
  expect(moduleIds.length).toBeGreaterThan(0);
  for (const id of moduleIds) {
    expect(both[id], `module ${id} moved between Both and Code`).toEqual(code[id]);
  }
});

test('brain world: auto-rotate is off by default (WCAG 2.2.2)', async ({ page }) => {
  test.setTimeout(60_000);
  await openBrain(page, false);
  const rotate = page.getByRole('button', { name: 'Auto-rotate' });
  await expect(rotate).toHaveAttribute('aria-pressed', 'false');
});

test('brain world: camera presets work and Fit Brain frames the hull inside the safe area', async ({
  page,
}) => {
  test.setTimeout(60_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  await openBrain(page); // reduced motion: presets land instantly (no tween)
  const before = (await debugCamera(page))!;

  await page.getByRole('button', { name: 'Camera views' }).click();
  await expect(page.locator('.dock-preset-menu')).toBeVisible();
  await page.getByRole('menuitem', { name: 'Lateral L' }).click();
  await expect
    .poll(async () => (await debugCamera(page))!.position[0])
    .toBeLessThan(-1.5);
  const lateral = (await debugCamera(page))!;
  expect(Math.abs(lateral.position[0])).toBeGreaterThan(Math.abs(lateral.position[2]));

  await page.getByRole('button', { name: 'Camera views' }).click();
  await page.getByRole('menuitem', { name: 'Superior' }).click();
  await expect
    .poll(async () => (await debugCamera(page))!.position[1])
    .toBeGreaterThan(1.5);

  await page.getByRole('button', { name: 'Camera views' }).click();
  await page.getByRole('menuitem', { name: 'Anterior' }).click();
  await expect
    .poll(async () => (await debugCamera(page))!.position[2])
    .toBeGreaterThan(1.5);

  const beforeFit = (await debugCamera(page))!;
  await page.getByRole('button', { name: 'Camera views' }).click();
  await page.getByRole('menuitem', { name: 'Fit brain' }).click();
  await expect
    .poll(async () => (await debugCamera(page))!.position)
    .not.toEqual(beforeFit.position);

  // Project the six HRA envelope extremes with the engine's own matrices and
  // require them inside the panel-safe rectangle (navigator left, dock/hint
  // bottom, header top) — the brain must never hide under a panel.
  const data = await page.evaluate(() => {
    const h = (window as unknown as { __brainDebug?: { getCamera?: () => unknown } }).__brainDebug;
    const cam = h?.getCamera ? (h.getCamera() as CameraDebug) : null;
    const canvas = document.querySelector('.brain-scene-mount') as HTMLElement;
    const base = canvas.getBoundingClientRect();
    const rectOf = (sel: string) => {
      const el = document.querySelector(sel) as HTMLElement | null;
      if (!el || el.offsetParent === null) return null;
      const r = el.getBoundingClientRect();
      return {
        left: r.left - base.left,
        right: r.right - base.left,
        top: r.top - base.top,
        bottom: r.bottom - base.top,
      };
    };
    return {
      cam,
      legend: rectOf('.brain-legend'),
      dock: rectOf('.brain-dock'),
      hint: rectOf('.brain-hint'),
      header: rectOf('.brain-top-left'),
      canvasW: base.width,
      canvasH: base.height,
    };
  });
  expect(data.cam).toBeTruthy();
  expect(data.legend).toBeTruthy();
  const mulMat = (m: number[], v: number[]): number[] => {
    const out = [0, 0, 0, 0];
    for (let i = 0; i < 4; i++) {
      out[i] = m[i] * v[0] + m[4 + i] * v[1] + m[8 + i] * v[2] + m[12 + i] * v[3];
    }
    return out;
  };
  const project = (p: [number, number, number]) => {
    const v = mulMat(data.cam!.matrixWorldInverse, [p[0], p[1], p[2], 1]);
    const c = mulMat(data.cam!.projectionMatrix, v);
    return {
      x: ((c[0] / c[3]) * 0.5 + 0.5) * data.canvasW,
      y: ((-c[1] / c[3]) * 0.5 + 0.5) * data.canvasH,
    };
  };
  const c = HRA_ENVELOPE.center;
  const r = HRA_ENVELOPE.radii;
  const extremes: Array<[number, number, number]> = [
    [c[0] + r[0], c[1], c[2]], [c[0] - r[0], c[1], c[2]],
    [c[0], c[1] + r[1], c[2]], [c[0], c[1] - r[1], c[2]],
    [c[0], c[1], c[2] + r[2]], [c[0], c[1], c[2] - r[2]],
  ];
  const left = data.legend!.right + 4;
  const top = (data.header?.bottom ?? 0) + 4;
  const bottom = Math.min(data.dock?.top ?? data.canvasH, data.hint?.top ?? data.canvasH) - 4;
  const right = data.canvasW - 4;
  expect(right - left).toBeGreaterThan(300);
  expect(bottom - top).toBeGreaterThan(300);
  for (const e of extremes) {
    const s = project(e);
    expect(
      s.x >= left && s.x <= right && s.y >= top && s.y <= bottom,
      `extreme ${e} projected to (${s.x.toFixed(0)}, ${s.y.toFixed(0)}) outside safe lane [${left.toFixed(0)}..${right.toFixed(0)}]x[${top.toFixed(0)}..${bottom.toFixed(0)}]`,
    ).toBe(true);
  }
  // The preset actually moved the camera from the home view.
  expect(data.cam!.position).not.toEqual(before.position);
});

test('brain navigator: APG tree keyboard (arrows, Home/End, expand/collapse, type-ahead)', async ({
  page,
}) => {
  test.setTimeout(60_000);
  await openBrain(page);
  await switchLayer(page, 'Code');
  const first = page.locator('.code-module-head').first();
  await first.focus();
  await expect(first).toBeFocused();

  // ArrowDown moves to the next folder row.
  await page.keyboard.press('ArrowDown');
  const second = page.locator('.code-module-head').nth(1);
  await expect(second).toBeFocused();

  // Home/End.
  await page.keyboard.press('End');
  await expect(page.locator('.code-module-head').last()).toBeFocused();
  await page.keyboard.press('Home');
  await expect(first).toBeFocused();

  // ArrowRight expands the collapsed folder (aria-expanded true, rows appear).
  await expect(first).toHaveAttribute('aria-expanded', 'false');
  await page.keyboard.press('ArrowRight');
  await expect(first).toHaveAttribute('aria-expanded', 'true');
  await expect(page.locator('.code-file-row').first()).toBeVisible();

  // ArrowRight again descends into the first file row.
  await page.keyboard.press('ArrowRight');
  await expect(page.locator('.code-file-row').first()).toBeFocused();

  // ArrowLeft from a file row returns to its folder; ArrowLeft collapses it.
  await page.keyboard.press('ArrowLeft');
  await expect(first).toBeFocused();
  await page.keyboard.press('ArrowLeft');
  await expect(first).toHaveAttribute('aria-expanded', 'false');

  // Type-ahead: 'c' jumps from the first folder to the one starting with "c".
  await page.keyboard.press('c');
  const crates = page.locator('.code-module-head').filter({ hasText: 'crates/core' });
  await expect(crates).toBeFocused();
});

test('brain inspector: Locate frames the selection without changing layer; Why disclosure opens', async ({
  page,
}) => {
  test.setTimeout(60_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  await openBrain(page);
  await switchLayer(page, 'Code');
  const folder = page.locator('.code-module', { hasText: 'crates/core/src' }).first();
  await folder.locator('.code-module-head').click();
  await folder.locator('.code-file-row').filter({ hasText: 'store.rs' }).click();
  await expect(page.locator('.brain-inspector')).toBeVisible();

  // Why is this here? — folder, rendered coordinate, HRA-nearest slot, links,
  // layer chips. No region: it came out the same for every file.
  const why = page.locator('.brain-why');
  await expect(why).toBeVisible();
  await why.locator('summary').click();
  await expect(why.locator('.brain-why-rows > div')).toHaveCount(3);
  await expect(why.locator('.brain-why-chip')).toHaveCount(2);

  // Locate: from a preset camera (Lateral L fits the whole brain in the
  // inspector-safe lane, ~4.7 units out), clicking Locate re-frames the
  // selected item at the focus distance (~3.05) with the controls target on
  // the node's own anchor — and the layer never changes.
  const framing = async () => {
    const cam = await debugCamera(page);
    const anchors = await debugAnchors(page);
    const sel = (await debugState(page))?.selectedId;
    if (!cam || !sel) return { targetDist: Infinity, camDist: Infinity };
    const a = anchors[sel];
    if (!a) return { targetDist: Infinity, camDist: Infinity };
    return {
      targetDist: Math.hypot(cam.target[0] - a[0], cam.target[1] - a[1], cam.target[2] - a[2]),
      camDist: Math.hypot(cam.position[0] - a[0], cam.position[1] - a[1], cam.position[2] - a[2]),
    };
  };
  await page.getByRole('button', { name: 'Camera views' }).click();
  await page.getByRole('menuitem', { name: 'Lateral L' }).click();
  await expect
    .poll(async () => (await framing()).camDist)
    .toBeGreaterThan(4);
  await page.getByRole('button', { name: 'Locate in brain' }).click();
  await expect
    .poll(async () => (await framing()).camDist)
    .toBeLessThan(3.4);
  const framed = await framing();
  // focusNode aims the node at the lane center (≈0.11 world units for this
  // lane) so the lens clears the Inspector.
  expect(framed.targetDist).toBeLessThan(0.15);
  await expect(page.locator('.brain-view')).toHaveAttribute('data-layer', 'code');
});

test('brain world: Inspector open/close refits the lane — silhouette and labels stay clear of panels', async ({
  page,
}) => {
  test.setTimeout(60_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  await openBrain(page);

  interface SceneMeasure {
    cam: CameraDebug | null;
    w: number;
    h: number;
    legend: { x1: number; y1: number; x2: number; y2: number } | null;
    inspector: { x1: number; y1: number; x2: number; y2: number } | null;
    dock: { x1: number; y1: number; x2: number; y2: number } | null;
    hint: { x1: number; y1: number; x2: number; y2: number } | null;
    header: { x1: number; y1: number; x2: number; y2: number } | null;
    headerRight: { x1: number; y1: number; x2: number; y2: number } | null;
    labels: Array<{ x1: number; y1: number; x2: number; y2: number }>;
  }

  const scene = async (): Promise<SceneMeasure> =>
    page.evaluate(() => {
      const h = (window as unknown as { __brainDebug?: { getCamera?: () => unknown } })
        .__brainDebug;
      const cam = h?.getCamera
        ? (h.getCamera() as {
            position: number[];
            target: number[];
            quaternion: number[];
            matrixWorld: number[];
            matrixWorldInverse: number[];
            projectionMatrix: number[];
          })
        : null;
      const view = document.querySelector('.brain-view') as HTMLElement;
      const mount = view.querySelector('.brain-scene-mount') as HTMLElement;
      const base = mount.getBoundingClientRect();
      const rectOf = (sel: string) => {
        const el = view.querySelector(sel) as HTMLElement | null;
        if (!el || el.offsetParent === null) return null;
        const r = el.getBoundingClientRect();
        return r.width > 0 && r.height > 0
          ? {
              x1: r.left - base.left,
              y1: r.top - base.top,
              x2: r.right - base.left,
              y2: r.bottom - base.top,
            }
          : null;
      };
      const labels = Array.from(
        mount.querySelectorAll('.brain-region-label, .brain-node-label, .brain-selected-chip'),
      )
        .filter((el) => {
          const he = el as HTMLElement;
          return he.style.display !== 'none' && he.getBoundingClientRect().width > 0;
        })
        .map((el) => {
          const r = el.getBoundingClientRect();
          return {
            x1: r.left - base.left,
            y1: r.top - base.top,
            x2: r.right - base.left,
            y2: r.bottom - base.top,
          };
        });
      return {
        cam,
        w: base.width,
        h: base.height,
        legend: rectOf('.brain-legend'),
        inspector: rectOf('.brain-inspector'),
        dock: rectOf('.brain-dock'),
        hint: rectOf('.brain-hint'),
        header: rectOf('.brain-top-left'),
        headerRight: rectOf('.brain-top-right'),
        labels,
      };
    });

  const check = async () => {
    const m = await scene();
    expect(m.cam).toBeTruthy();
    expect(m.legend).toBeTruthy();
    const lane = {
      left: m.legend!.x2 + 4,
      right: m.inspector ? m.inspector.x1 - 4 : m.w - 4,
      top: Math.max(m.header!.y2, m.headerRight!.y2) + 4,
      bottom: Math.min(m.dock?.y1 ?? m.h, m.hint?.y1 ?? m.h) - 4,
    };
    const bb = silhouetteBBox(m.cam!, m.w, m.h);
    const panels = [m.legend, m.inspector, m.dock, m.hint, m.header, m.headerRight].filter(
      (p): p is NonNullable<typeof p> => p !== null,
    );
    const overlaps = m.labels.filter((l) =>
      panels.some((p) => l.x1 < p.x2 - 1 && l.x2 > p.x1 + 1 && l.y1 < p.y2 - 1 && l.y2 > p.y1 + 1),
    );
    const distance = Math.hypot(
      m.cam!.position[0] - m.cam!.target[0],
      m.cam!.position[1] - m.cam!.target[1],
      m.cam!.position[2] - m.cam!.target[2],
    );
    return { lane, bb, overlaps, cam: m.cam!, distance, inspectorOpen: Boolean(m.inspector) };
  };

  const expectInLane = (r: Awaited<ReturnType<typeof check>>, label: string) => {
    expect(r.bb.x1, `${label}: silhouette left ${r.bb.x1.toFixed(0)} < lane ${r.lane.left.toFixed(0)}`).toBeGreaterThanOrEqual(r.lane.left - 2);
    expect(r.bb.x2, `${label}: silhouette right beyond lane`).toBeLessThanOrEqual(r.lane.right + 2);
    expect(r.bb.y1, `${label}: silhouette top above lane`).toBeGreaterThanOrEqual(r.lane.top - 2);
    expect(r.bb.y2, `${label}: silhouette bottom below lane`).toBeLessThanOrEqual(r.lane.bottom + 2);
    expect(r.overlaps.length, `${label}: label–panel overlaps`).toBe(0);
  };

  // Default (Both, no Inspector): whole silhouette in the wide lane.
  const closed = await check();
  expect(closed.inspectorOpen).toBe(false);
  expectInLane(closed, 'no-inspector');

  // Select a memory (search spine): the Inspector opens and the lane narrows —
  // the camera refits (distance + target only, orientation preserved).
  await page.getByLabel('Search memories').fill('SQLite');
  await page.getByRole('option', { name: /store\.rs/i }).first().click();
  await expect(page.locator('.brain-inspector')).toBeVisible();
  await expect
    .poll(async () => {
      const m = await check();
      return m.inspectorOpen && m.distance > closed.distance;
    })
    .toBe(true);
  const open = await check();
  expect(open.inspectorOpen).toBe(true);
  expect(open.lane.right).toBeLessThan(closed.lane.right - 100);
  expectInLane(open, 'inspector-open');
  for (let i = 0; i < 4; i++) {
    expect(
      Math.abs(open.cam.quaternion[i] - closed.cam.quaternion[i]),
      'refit preserved the view orientation',
    ).toBeLessThan(1e-6);
  }
  expect(open.distance).toBeGreaterThan(closed.distance);

  // Close the Inspector: the fit restores to the wide lane (closer camera).
  await page.locator('.brain-inspector .detail-head .icon-btn').last().click();
  await expect
    .poll(async () => {
      const m = await check();
      return !m.inspectorOpen && m.distance < open.distance - 0.1;
    })
    .toBe(true);
  const restored = await check();
  expect(restored.inspectorOpen).toBe(false);
  expectInLane(restored, 'inspector-closed-restore');
  expect(restored.distance).toBeLessThan(open.distance - 0.1);
});

test('brain why: the disclosed slot is the HRA-nearest slot of the RENDERED position', async ({
  page,
}) => {
  test.setTimeout(60_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  await openBrain(page); // Both default

  const whyState = async () => {
    const rows = await page.locator('.brain-why-rows > div').allTextContents();
    const anchors = await debugAnchors(page);
    const sel = (await debugState(page))?.selectedId ?? null;
    return { rows, sel, pos: sel ? anchors[sel] ?? null : null };
  };

  // A memory: drawn at its mapMemoryToWorld coordinate. The disclosure must
  // derive its slot from THAT position, not from an independent
  // worldSlotFor(id) that may describe a different slot.
  await page.getByLabel('Search memories').fill('SQLite');
  await page.getByRole('option', { name: /store\.rs/i }).first().click();
  await expect(page.locator('.brain-inspector')).toBeVisible();
  await expect.poll(async () => (await debugState(page))?.selectedId).toBeTruthy();
  await page.locator('.brain-why summary').click();
  const mem = await whyState();
  expect(mem.sel).toBeTruthy();
  expect(mem.pos, 'the selected memory is drawn in Both').toBeTruthy();
  const nearMem = nearestAtlasSlot([mem.pos![0], mem.pos![1], mem.pos![2]]);
  expect(nearMem.slot).toBeGreaterThanOrEqual(0);
  const memText = mem.rows.join('\n');
  expect(memText).toContain('HRA-nearest slot');
  expect(memText, `disclosed slot must be #${nearMem.slot + 1} of the rendered position`).toContain(
    `#${nearMem.slot + 1}`,
  );
  expect(memText).toContain(`(${mem.pos!.map((v) => v.toFixed(2)).join(', ')})`);

  // A code file: drawn at its ego-lens position in the Code layer.
  await page.getByLabel('Search memories').fill('');
  await page.locator('.brain-inspector .detail-head .icon-btn').last().click();
  await expect(page.locator('.brain-inspector')).toHaveCount(0);
  await switchLayer(page, 'Code');
  const folder = page.locator('.code-module', { hasText: 'crates/core/src' }).first();
  await folder.locator('.code-module-head').click();
  await folder.locator('.code-file-row').filter({ hasText: 'store.rs' }).click();
  await expect(page.locator('.brain-inspector')).toBeVisible();
  await expect
    .poll(async () => {
      const w = await whyState();
      return Boolean(w.sel?.startsWith('code:') && w.pos);
    })
    .toBe(true);
  await page.locator('.brain-why summary').click();
  const code = await whyState();
  expect(code.sel).toMatch(/^code:/);
  expect(code.pos, 'the selected file is drawn in the Code ego lens').toBeTruthy();
  const nearCode = nearestAtlasSlot([code.pos![0], code.pos![1], code.pos![2]]);
  const codeText = code.rows.join('\n');
  expect(codeText, `disclosed slot must be #${nearCode.slot + 1} of the rendered position`).toContain(
    `#${nearCode.slot + 1}`,
  );
  expect(codeText).toContain(`(${code.pos!.map((v) => v.toFixed(2)).join(', ')})`);
});

test('brain why: the cross-layer chip views the selected item in the target layer', async ({
  page,
}) => {
  test.setTimeout(60_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  await openBrain(page);
  await switchLayer(page, 'Code');
  const folder = page.locator('.code-module', { hasText: 'crates/core/src' }).first();
  await folder.locator('.code-module-head').click();
  await expect
    .poll(async () =>
      Object.keys(await debugAnchors(page)).some((id) =>
        id.endsWith('crates/core/src/store.rs'),
      ),
    )
    .toBe(true);

  // Selected item state + where it projects, against the live lane.
  const itemState = async (id?: string | null) => {
    return page.evaluate((wantId: string | null) => {
      const h = (window as unknown as {
        __brainDebug?: {
          getCamera?: () => unknown;
          getWorldAnchors?: () => unknown;
          getState?: () => unknown;
        };
      }).__brainDebug;
      const cam = h?.getCamera
        ? (h.getCamera() as {
            matrixWorldInverse: number[];
            projectionMatrix: number[];
          })
        : null;
      const anchors = h?.getWorldAnchors
        ? (h.getWorldAnchors() as Record<string, number[]>)
        : {};
      const sel = h?.getState
        ? ((h.getState() as { selectedId?: string | null }).selectedId ?? null)
        : null;
      const view = document.querySelector('.brain-view') as HTMLElement;
      const mount = view.querySelector('.brain-scene-mount') as HTMLElement;
      const base = mount.getBoundingClientRect();
      const rectOf = (sel2: string) => {
        const el = view.querySelector(sel2) as HTMLElement | null;
        if (!el || el.offsetParent === null) return null;
        const r = el.getBoundingClientRect();
        return r.width > 0 && r.height > 0
          ? { x1: r.left - base.left, y1: r.top - base.top, x2: r.right - base.left, y2: r.bottom - base.top }
          : null;
      };
      const legend = rectOf('.brain-legend');
      const inspector = rectOf('.brain-inspector');
      const header = rectOf('.brain-top-left');
      const headerRight = rectOf('.brain-top-right');
      const id = wantId ?? sel;
      return {
        cam,
        sel,
        pos: id ? anchors[id] ?? null : null,
        lane: {
          x1: (legend?.x2 ?? 12) + 4,
          x2: inspector ? inspector.x1 - 4 : base.width - 4,
          y1: Math.max(header?.y2 ?? 12, headerRight?.y2 ?? 12) + 4,
          y2: base.height - 12,
        },
        w: base.width,
        h: base.height,
      };
    }, id ?? null);
  };
  const projectInto = (
    m: Awaited<ReturnType<typeof itemState>>,
  ): { x: number; y: number } => {
    const v = matMulVec(m.cam!.matrixWorldInverse, [m.pos![0], m.pos![1], m.pos![2], 1]);
    const c = matMulVec(m.cam!.projectionMatrix, v);
    return {
      x: ((c[0] / c[3]) * 0.5 + 0.5) * m.w,
      y: ((-c[1] / c[3]) * 0.5 + 0.5) * m.h,
    };
  };
  const expectInLane = (m: Awaited<ReturnType<typeof itemState>>, label: string) => {
    const s = projectInto(m);
    expect(s.x, `${label}: item left of the lane`).toBeGreaterThanOrEqual(m.lane.x1 - 6);
    expect(s.x, `${label}: item right of the lane`).toBeLessThanOrEqual(m.lane.x2 + 6);
    expect(s.y, `${label}: item above the lane`).toBeGreaterThanOrEqual(m.lane.y1 - 6);
    expect(s.y, `${label}: item below the lane`).toBeLessThanOrEqual(m.lane.y2 + 6);
  };
  const itemInLane = async () => {
    const m = await itemState();
    if (!m.sel || !m.pos || !m.cam) return false;
    const s = projectInto(m);
    return (
      s.x >= m.lane.x1 - 6 &&
      s.x <= m.lane.x2 + 6 &&
      s.y >= m.lane.y1 - 6 &&
      s.y <= m.lane.y2 + 6
    );
  };

  // Reference coordinate: the file's position in the Code FOLDER view (before
  // any selection) — the deterministic lobe slot every layer must agree on.
  const storeId = Object.keys(await debugAnchors(page)).find((id) =>
    id.endsWith('crates/core/src/store.rs'),
  );
  expect(storeId, 'store.rs is on screen in the folder view').toBeTruthy();
  const folderPos = (await itemState(storeId)).pos;
  expect(folderPos).toBeTruthy();

  // Select the file (ego lens + Inspector).
  await folder.locator('.code-file-row').filter({ hasText: 'store.rs' }).click();
  await expect(page.locator('.brain-inspector')).toBeVisible();
  await expect.poll(async () => (await debugState(page))?.selectedId).toBe(storeId);

  // "View same item in Both": the chip must switch layer, keep the item
  // SELECTED, draw it as the bridge node AT ITS CODE FOLDER-LOBE COORDINATES
  // (one world, one coordinate per item) and frame it inside the panel lane.
  await page.locator('.brain-why summary').click();
  await page.locator('.brain-why-chip', { hasText: 'Both' }).click();
  await expect(page.locator('.brain-view')).toHaveAttribute('data-layer', 'both');
  await expect(page.locator('.brain-inspector')).toBeVisible();
  await expect
    .poll(async () => (await debugState(page))?.selectedId)
    .toBe(storeId);
  await expect.poll(itemInLane).toBe(true);
  const both = await itemState();
  expect(both.sel).toBe(storeId);
  expect(both.pos, 'the selected file is drawn in Both as the bridge node').toBeTruthy();
  expect(both.pos, 'the Both bridge uses the file’s Code folder-lobe coordinates').toEqual(
    folderPos,
  );
  expectInLane(both, 'Both bridge');

  // Back to Code via the chip: still selected, drawn (ego lens for a selected
  // file), in the lane.
  await page.locator('.brain-why-chip', { hasText: 'Code' }).click();
  await expect(page.locator('.brain-view')).toHaveAttribute('data-layer', 'code');
  await expect
    .poll(async () => (await debugState(page))?.selectedId)
    .toBe(storeId);
  await expect.poll(itemInLane).toBe(true);
  const back = await itemState();
  expect(back.sel).toBe(storeId);
  expect(back.pos, 'the selected file is drawn in the Code ego lens').toBeTruthy();
  expectInLane(back, 'Code ego');
});

test('brain dense graph: dim anatomy ALWAYS on, counters truthful, scaffold non-pickable, 100% containment', async ({
  page,
}) => {
  test.setTimeout(90_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  await openBrain(page); // demo project — sparse (fewer than SCAFFOLD_DENSE_ITEMS)

  // ---- sparse graph: scaffold present + anatomy note + truthful counters.
  const note = page.locator('.navigator-note-anatomy');
  await expect(note).toBeVisible();
  await expect(note).toHaveText(/reference anatomy, not data/i);
  const sparseState = await debugState(page);
  const sparseScaffold = await debugScaffold(page);
  const sparseDrawn = await debugPoints(page);
  expect(sparseState?.realItems ?? 0).toBeGreaterThan(0);
  expect(sparseState?.realItems ?? 0).toBeLessThan(SCAFFOLD_DENSE_ITEMS);
  expect(sparseScaffold.length / 3, 'sparse scaffold is drawn').toBeGreaterThan(0);
  expect(sparseState?.somaPoints).toBe(sparseState?.realItems);
  expect(sparseDrawn.length / 3).toBe(
    (sparseState?.somaPoints ?? 0) + (sparseState?.satellitePoints ?? 0),
    'scaffold is excluded from the drawn data points',
  );

  // ---- switch to the real-data-scale project (247 nodes / 955 edges).
  await page.locator('.project-trigger').click();
  await page.getByRole('menuitemradio', { name: /atlas-dense-247/ }).click();
  await expect(page.locator('.project-trigger .project-name')).toHaveText('atlas-dense-247');
  await expect
    .poll(async () => {
      const state = await debugState(page);
      if (!state || (state.realItems ?? 0) < 247) return false;
      const scaffold = await debugScaffold(page);
      const drawn = await debugPoints(page);
      return (
        scaffold.length > 0 &&
        drawn.length / 3 ===
          (state.somaPoints ?? 0) + (state.satellitePoints ?? 0)
      );
    })
    .toBe(true);
  await waitFrames(page, 2);

  // ---- dense graph: the dim HRA anatomy must STILL be there.
  await expect(note).toBeVisible();
  await expect(note).toHaveText(/reference anatomy, not data/i);
  const denseState = await debugState(page);
  const denseScaffold = await debugScaffold(page);
  const denseDrawn = await debugPoints(page);
  expect(denseState?.realItems ?? 0).toBeGreaterThanOrEqual(247);
  expect(
    denseScaffold.length / 3,
    'dense scaffold is drawn — the anatomy never disappears on real data',
  ).toBeGreaterThan(0);
  // Truthful counters: realItems/somaPoints/satellitePoints count DATA only.
  expect(denseState?.somaPoints).toBe(denseState?.realItems);
  expect(denseState?.satellitePoints ?? 0).toBeGreaterThan(0);
  expect(denseDrawn.length / 3).toBe(
    (denseState?.somaPoints ?? 0) + (denseState?.satellitePoints ?? 0),
    'scaffold is excluded from the drawn data points (dense)',
  );
  expect(denseScaffold.length).not.toBe(denseDrawn.length);

  // 100% of the drawn bright points stay inside the HRA silhouette.
  let outside = 0;
  for (let i = 0; i < denseDrawn.length; i += 3) {
    if (!isInsideHra([denseDrawn[i], denseDrawn[i + 1], denseDrawn[i + 2]])) outside++;
  }
  expect(outside, 'dense drawn points outside the HRA silhouette').toBe(0);

  // ---- the scaffold is NOT pickable: click a visible scaffold-only spot.
  // Find a front-facing atlas slot (on the camera-facing hemisphere, so the
  // depth occluder is not hiding it) whose screen position is far from every
  // node projection AND from every clickable DOM label, then click it: the
  // pick walk (nodes only) must find nothing.
  const target = await page.evaluate(() => {
    const h = (window as unknown as {
      __brainDebug?: {
        getCamera?: () => unknown;
        getWorldAnchors?: () => unknown;
        getScaffoldPoints?: () => unknown;
      };
    }).__brainDebug;
    if (!h?.getCamera || !h?.getScaffoldPoints) return null;
    const cam = h.getCamera() as {
      position: number[];
      matrixWorldInverse: number[];
      projectionMatrix: number[];
    };
    const anchors = (h.getWorldAnchors?.() ?? {}) as Record<string, number[]>;
    const scaffold = h.getScaffoldPoints() as number[];
    const canvas = document.querySelector('.brain-canvas') as HTMLCanvasElement | null;
    if (!canvas) return null;
    const rect = canvas.getBoundingClientRect();
    const project = (p: number[]) => {
      const v = [0, 0, 0, 0];
      const m = cam.matrixWorldInverse;
      for (let i = 0; i < 4; i++) {
        v[i] = m[i] * p[0] + m[4 + i] * p[1] + m[8 + i] * p[2] + m[12 + i];
      }
      const c = [0, 0, 0, 0];
      const pm = cam.projectionMatrix;
      for (let i = 0; i < 4; i++) {
        c[i] = pm[i] * v[0] + pm[4 + i] * v[1] + pm[8 + i] * v[2] + pm[12 + i] * v[3];
      }
      return { x: ((c[0] / c[3]) * 0.5 + 0.5) * rect.width, y: ((-c[1] / c[3]) * 0.5 + 0.5) * rect.height };
    };
    const nodePts = Object.values(anchors).map((p) => project(p));
    const center = [0, -0.04, 0];
    const camPos = cam.position;
    const labelRects = Array.from(
      document.querySelectorAll('.brain-view .brain-node-label, .brain-view .brain-region-label, .brain-view .brain-selected-chip'),
    )
      .filter((el) => {
        const he = el as HTMLElement;
        return he.offsetParent !== null && he.getBoundingClientRect().width > 0;
      })
      .map((el) => el.getBoundingClientRect());
    let best: { x: number; y: number; minDist: number } | null = null;
    for (let i = 0; i < scaffold.length; i += 3) {
      const p = [scaffold[i], scaffold[i + 1], scaffold[i + 2]];
      // front-facing hemisphere only (visible in front of the occluder)
      const nx = p[0] - center[0];
      const ny = p[1] - center[1];
      const nz = p[2] - center[2];
      const vx = camPos[0] - p[0];
      const vy = camPos[1] - p[1];
      const vz = camPos[2] - p[2];
      if (nx * vx + ny * vy + nz * vz <= 0) continue;
      const s = project(p);
      if (s.x < 8 || s.y < 8 || s.x > rect.width - 8 || s.y > rect.height - 8) continue;
      let minDist = Infinity;
      for (const n of nodePts) {
        const d = Math.hypot(n.x - s.x, n.y - s.y);
        if (d < minDist) minDist = d;
      }
      if (minDist < 30) continue; // pick walk slop: HIT_RADIUS 18 (+6 module)
      const inLabel = labelRects.some(
        (r) => s.x >= r.left - 4 && s.x <= r.right + 4 && s.y >= r.top - 4 && s.y <= r.bottom + 4,
      );
      if (inLabel) continue;
      if (!best || minDist > best.minDist) best = { x: s.x, y: s.y, minDist };
    }
    if (!best) return null;
    return { clientX: rect.left + best.x, clientY: rect.top + best.y, minDist: best.minDist };
  });
  expect(target, 'a visible scaffold-only spot exists on the dense brain').toBeTruthy();
  expect(target!.minDist).toBeGreaterThanOrEqual(30);
  await page.mouse.click(target!.clientX, target!.clientY);
  await waitFrames(page, 1);
  expect((await debugState(page))?.selectedId ?? null).toBeNull();
  await expect(page.locator('.brain-inspector')).toHaveCount(0);

  // 100% of drawn bright points project INSIDE the visible atlas silhouette
  // (per-row screen extents of the atlas cloud under the live camera) in
  // every layer — the visual invariant `clampToAtlasBody` guarantees. Tolerance
  // 6 px covers the ~0.022 atlas sample spacing at the silhouette edges.
  const projectPt = (cam: CameraDebug, p: number[]) => {
    const v = matMulVec(cam.matrixWorldInverse, [p[0], p[1], p[2], 1]);
    const c = matMulVec(cam.projectionMatrix, v);
    return { x: ((c[0] / c[3]) * 0.5 + 0.5) * cam.width, y: ((-c[1] / c[3]) * 0.5 + 0.5) * cam.height };
  };
  for (const name of ['Memory', 'Code', 'Both'] as const) {
    await switchLayer(page, name);
    const m = await page.evaluate(() => {
      const h = (window as unknown as {
        __brainDebug?: { getCamera?: () => unknown; getDrawnPoints?: () => unknown };
      }).__brainDebug;
      const cam = h?.getCamera
        ? (h.getCamera() as {
            matrixWorldInverse: number[];
            projectionMatrix: number[];
            width: number;
            height: number;
          })
        : null;
      const drawn = h?.getDrawnPoints ? (h.getDrawnPoints() as number[]) : [];
      return { cam, drawn };
    });
    expect(m.cam).toBeTruthy();
    const cam = m.cam!;
    const atlas = brainAtlas();
    const rows = new Map<number, [number, number]>();
    for (let i = 0; i < atlas.positions.length / 3; i++) {
      const s = projectPt(cam, [
        atlas.positions[i * 3],
        atlas.positions[i * 3 + 1],
        atlas.positions[i * 3 + 2],
      ]);
      const y = Math.round(s.y);
      const row = rows.get(y);
      if (!row) rows.set(y, [s.x, s.x]);
      else {
        if (s.x < row[0]) row[0] = s.x;
        if (s.x > row[1]) row[1] = s.x;
      }
    }
    const ys = [...rows.keys()];
    const y1 = Math.min(...ys);
    const y2 = Math.max(...ys);
    // Outline band at screen row y: the union of the extents of the
    // neighbouring rows — a single integer row jumps by 60+ px where the
    // outline runs diagonally, which would flag perfectly-placed surface
    // points (measured: violators hugged their wall with side ≈ 0).
    const band = (y: number): [number, number] | null => {
      let bx1 = Infinity;
      let bx2 = -Infinity;
      for (let dy = -2; dy <= 2; dy++) {
        const row = rows.get(y + dy);
        if (row) {
          if (row[0] < bx1) bx1 = row[0];
          if (row[1] > bx2) bx2 = row[1];
        }
      }
      return bx1 === Infinity ? null : [bx1, bx2];
    };
    let outside = 0;
    expect(m.drawn.length / 3, `${name}: dense layer draws data points`).toBeGreaterThan(0);
    for (let i = 0; i + 2 < m.drawn.length; i += 3) {
      const s = projectPt(cam, [m.drawn[i], m.drawn[i + 1], m.drawn[i + 2]]);
      const b = band(Math.round(s.y));
      if (!b || s.y < y1 - 2 || s.y > y2 + 2 || s.x < b[0] - 6 || s.x > b[1] + 6) {
        outside++;
      }
    }
    expect(outside, `${name}: dense drawn points outside the atlas silhouette`).toBe(0);
  }
});
