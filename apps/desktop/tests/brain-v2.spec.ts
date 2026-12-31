import { expect, test, type Page } from '@playwright/test';
// BRAIN-V2 deterministic test hooks: pure-module invariants (imported, no
// canvas) + live `window.__brainDebug` state + DOM disclosure. Never canvas
// pixels (docs/BRAIN-MAP-V2.md §6).
import { BRAIN_ATLAS_MANIFEST } from '../src/brain/brain-atlas.generated';
import { brainAtlas } from '../src/brain/atlas';
import {
  LAYOUT_VERSION,
  SATELLITES_MAX,
  SATELLITES_MIN,
  SCAFFOLD_DENSE_ITEMS,
  scaffoldPositions,
  somaSatelliteLayout,
} from '../src/brain/layout';
import {
  AMBIENT_MAX_EDGES,
  AMBIENT_MIN_EDGES,
  AMBIENT_PULSE_CAP,
  FOCUS_EDGE_CAP,
  FOCUS_PULSE_CAP,
  MODULE_ARC_CAP,
  ambientPulseEdges,
  ambientTarget,
  ambientWebEdges,
  focusEdges,
  selectionCascade,
} from '../src/brain/edges';
import type { GraphEdge, GraphNode } from '../src/types';

// ---------------------------------------------------------------------------
// Pure module invariants
// ---------------------------------------------------------------------------

const node = (id: string, region: GraphNode['region'] = 'temporal'): GraphNode => ({
  id,
  kind: 'fact',
  title: id,
  summary: '',
  status: 'unverified',
  confidence: 0.5,
  region,
  pos: [0.2, 0.1, 0.05],
  importance: 0.5,
  degree: 3,
  tags: [],
  filePath: null,
  sourceUrl: null,
  createdAt: 0,
  updatedAt: 0,
  accessCount: 0,
});

const edge = (id: number, source: string, target: string, weight = 0.5): GraphEdge => ({
  id,
  source,
  target,
  relation: 'similar_to',
  weight,
  semantic: false,
  note: null,
});

test('brain layout: one soma per item, 9–12 satellites, deterministic, filter-stable', () => {
  const atlas = brainAtlas();
  const nodes = Array.from({ length: 40 }, (_, i) =>
    node(`n${i}`, (['prefrontal', 'temporal', 'limbic', 'cerebellum'] as const)[i % 4]),
  );
  const a = somaSatelliteLayout(nodes, atlas);
  const b = somaSatelliteLayout(nodes, atlas);
  expect(a.layoutVersion).toBe(LAYOUT_VERSION);
  // One soma per real item, node order preserved.
  expect(a.soma.length / 3).toBe(nodes.length);
  expect([...a.soma]).toEqual([...b.soma]);
  // 9–12 satellites per soma, all finite, positions seeded from the node ID.
  for (const ring of a.rings) {
    expect(ring.count).toBeGreaterThanOrEqual(SATELLITES_MIN);
    expect(ring.count).toBeLessThanOrEqual(SATELLITES_MAX);
  }
  expect(a.satellites.length / 3).toBe(a.rings.reduce((s, r) => s + r.count, 0));
  expect([...a.satellites].every(Number.isFinite)).toBe(true);
  expect([...a.satellites]).toEqual([...b.satellites]);

  // Filtering hides neighbours without moving anything: a subset of the same
  // IDs produces byte-identical positions for the surviving items.
  const subset = somaSatelliteLayout([nodes[7], nodes[23]], atlas);
  const ringOf = (l: typeof a, i: number) => {
    const start = l.rings[i].start;
    return Array.from(l.satellites.slice(start * 3, (start + l.rings[i].count) * 3));
  };
  expect(ringOf(subset, 0)).toEqual(ringOf(a, 7));
  expect(ringOf(subset, 1)).toEqual(ringOf(a, 23));

  // Satellites branch tightly around their soma (never separate data points).
  for (let i = 0; i < nodes.length; i++) {
    const [sx, sy, sz] = [nodes[i].pos[0], nodes[i].pos[1], nodes[i].pos[2]];
    for (let j = 0; j < a.rings[i].count; j++) {
      const o = (a.rings[i].start + j) * 3;
      const d = Math.hypot(a.satellites[o] - sx, a.satellites[o + 1] - sy, a.satellites[o + 2] - sz);
      expect(d).toBeLessThan(0.16);
    }
  }
});

test('brain scaffold: ALWAYS on (sparse AND dense), atlas-sized, stride-thinned', () => {
  const atlas = brainAtlas();
  // The dim anatomical reference cloud is drawn for EVERY item count — the
  // old null-for->=80 rule hid the brain silhouette exactly on real
  // databases. Dense presence is asserted live in brain-world.spec.ts
  // (real-data-scale project) against SCAFFOLD_DENSE_ITEMS.
  expect(SCAFFOLD_DENSE_ITEMS).toBe(80);
  expect(scaffoldPositions(atlas).length / 3).toBe(16384);
  expect(scaffoldPositions(atlas, 1).length / 3).toBe(16384);
  // `stride` thins the cloud for the lowest adaptive tiers (fragment budget).
  expect(scaffoldPositions(atlas, 2).length / 3).toBe(16384 / 2);
  expect(scaffoldPositions(atlas, 4).length / 3).toBe(16384 / 4);
});

test('brain edges: ambient web clamp(1.5×items,120,600), ≤24 module arcs, focus ≤28, cascade ≤24', () => {
  expect(ambientTarget(10)).toBe(AMBIENT_MIN_EDGES);
  expect(ambientTarget(166)).toBe(249);
  expect(ambientTarget(10_000)).toBe(AMBIENT_MAX_EDGES);

  // 2,000 real edges + 60 weak module arcs: 600 strongest kept, arcs ≤24.
  const edges: GraphEdge[] = [];
  for (let i = 0; i < 2000; i++) edges.push(edge(i, `a${i}`, `b${i}`, 0.9));
  for (let i = 0; i < 60; i++) edges.push(edge(3000 + i, `module:x${i}`, `module:y${i}`, 0.01));
  const ambient = ambientWebEdges(edges, 2000);
  expect(ambient.length).toBeLessThanOrEqual(AMBIENT_MAX_EDGES);
  expect(ambient.filter((e) => e.source.startsWith('module:')).length).toBeLessThanOrEqual(
    MODULE_ARC_CAP,
  );
  // Small graphs keep everything they really have (no invented edges).
  const tiny = [edge(1, 'a', 'b'), edge(2, 'b', 'c'), edge(3, 'c', 'a')];
  expect(ambientWebEdges(tiny, 3)).toHaveLength(3);

  // Focus: 1-hop of the selection, capped at 28, both directions kept.
  const hub = 'hub';
  const spokes: GraphEdge[] = [];
  for (let i = 0; i < 60; i++) spokes.push(edge(i, hub, `out${i}`));
  for (let i = 0; i < 60; i++) spokes.push(edge(100 + i, `in${i}`, hub));
  const focus = focusEdges(spokes, hub);
  expect(focus).toHaveLength(FOCUS_EDGE_CAP);
  expect(focus.every((e) => e.source === hub || e.target === hub)).toBe(true);
  expect(focus.some((e) => e.source === hub)).toBe(true);
  expect(focus.some((e) => e.target === hub)).toBe(true);
  expect(focusEdges(spokes, 'nope')).toHaveLength(0);

  // Cascade: one clean 1-hop wave, outgoing cyan / incoming pink, ≤24 pulses.
  const cascade = selectionCascade(spokes, hub);
  expect(cascade.length).toBeLessThanOrEqual(FOCUS_PULSE_CAP);
  expect(cascade.length).toBeGreaterThan(0);
  for (const pulse of cascade) {
    expect(pulse.color).toBe(pulse.flow === 'out' ? '#38bdf8' : '#f472b6');
    expect(pulse.edge.source === hub || pulse.edge.target === hub).toBe(true);
  }

  // Ambient traffic ≤96, deterministic stride over the ambient web.
  const carriers = ambientPulseEdges(ambient);
  expect(carriers.length).toBeLessThanOrEqual(AMBIENT_PULSE_CAP);
  expect(ambientPulseEdges(tiny)).toHaveLength(3);
});

test('brain atlas: CBRN manifest is honest about its source and license', () => {
  const atlas = brainAtlas();
  expect(atlas.positions.length / 3).toBe(16384);
  expect(atlas.regionIds.length).toBe(16384);
  expect(atlas.buckets.reduce((s, b) => s + b.count, 0)).toBe(16384);
  expect(atlas.buckets).toHaveLength(7);
  expect([...atlas.positions].every(Number.isFinite)).toBe(true);

  const m = BRAIN_ATLAS_MANIFEST;
  // The shipped atlas must be the real HRA/NIH GLB derivative — never the
  // procedural fallback wearing a mesh-derived label.
  expect(m.source).toBe('nih-3d:3DPX-020960:2104502');
  expect(m.sourceSha256).toBe('2b9ad5b53e40e9f0936da74f7be38d2eed15604e26358c3870a0ea13499b9a35');
  expect(m.sourceBytes).toBe(11_977_312);
  // GLB totals vs the sampled subset are reported separately and honestly:
  // the generator excludes degenerate triangles before area-weighted sampling.
  expect(m.sourceTotalTriangles).toBe(656_268);
  expect(m.sourceTotalVertices).toBe(324_855);
  expect(m.sampledNondegenerateTriangles).toBe(656_266);
  expect(m.sourceTotalTriangles).toBeGreaterThanOrEqual(m.sampledNondegenerateTriangles);
  expect(m.license).toBe('CC BY 4.0');
  expect(m.licenseChain).toBe('Allen → HRA v1.3 → Cortex');
  expect(m.attribution).toContain('Kristen Browne');
  expect(m.attribution).toContain('Heidi Schlehlein');
  expect(m.attribution).toContain('3D Reference Organ for Brain, Male v1.3');
  expect(m.attribution).toContain('https://doi.org/10.48539/HBM929.XKCL.339');
  expect(m.attribution).toContain('Accessed on December 15, 2023.');
  expect(m.noEndorsement.toLowerCase()).toContain('endorse');
  expect(m.modificationNotice.length).toBeGreaterThan(20);
  // A hash must exist, be a real sha256, and describe the shipped bytes.
  expect(m.sha256).toMatch(/^[0-9a-f]{64}$/);
  expect(m.bytes).toBeGreaterThan(100_000);
});

// ---------------------------------------------------------------------------
// Live scene state via window.__brainDebug
// ---------------------------------------------------------------------------

interface DebugState {
  rendererVersion: string;
  ready: boolean;
  realItems: number;
  somaPoints: number;
  satellitePoints: number;
  ambientEdges: number;
  focusEdges: number;
  ambientPulses: number;
  focusPulses: number;
  selectedId: string | null;
  selectionHop: number;
  fps: number;
  frameMs: number;
  pixelRatio: number;
  qualityTier: string;
  bloom: { strength: number; radius: number; threshold: number; enabled: boolean } | null;
  toneMapping: string;
  atlasSource: string;
  atlasHash: string;
  rendererString: string;
  drawCalls: number;
  triangles: number;
  reducedMotion: boolean;
  layoutVersion: string;
  depthOccluderVisible: boolean;
}

const DEBUG_KEYS = [
  'rendererVersion', 'ready', 'realItems', 'somaPoints', 'satellitePoints',
  'ambientEdges', 'focusEdges', 'ambientPulses', 'focusPulses', 'selectedId',
  'selectionHop', 'fps', 'frameMs', 'pixelRatio', 'qualityTier', 'bloom',
  'toneMapping', 'atlasSource', 'atlasHash', 'rendererString', 'drawCalls',
  'triangles', 'reducedMotion', 'layoutVersion', 'depthOccluderVisible',
].sort();

async function getDebug(page: Page): Promise<DebugState | null> {
  return page.evaluate(() => {
    const hook = (window as unknown as { __brainDebug?: { getState?: () => unknown } }).__brainDebug;
    return hook?.getState ? (hook.getState() as DebugState) : null;
  });
}

async function openBrain(page: Page): Promise<void> {
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  await expect(page.locator('.brain-view')).not.toHaveAttribute('data-scene-nodes', '0');
  await expect
    .poll(async () => (await getDebug(page))?.ready)
    .toBe(true);
}

test('brain v2 debug: one soma per real item, satellites 9–12, capped edges and pulses, ACES budget', async ({
  page,
}) => {
  test.setTimeout(60_000);
  await openBrain(page);
  const state = (await getDebug(page))!;
  const view = page.locator('.brain-view');
  const sceneNodes = Number(await view.getAttribute('data-scene-nodes'));

  // Exactly the documented debug contract — no decorative leftovers.
  const keys = await page.evaluate(() =>
    Object.keys((window as unknown as { __brainDebug: { getState: () => object } }).__brainDebug.getState()).sort(),
  );
  expect(keys).toEqual(DEBUG_KEYS);

  // One soma per real item; satellites are 9–12 per soma and never items.
  expect(state.realItems).toBe(sceneNodes);
  expect(state.somaPoints).toBe(state.realItems);
  expect(state.satellitePoints).toBeGreaterThanOrEqual(SATELLITES_MIN * state.realItems);
  expect(state.satellitePoints).toBeLessThanOrEqual(SATELLITES_MAX * state.realItems);
  expect(state.realItems).toBeGreaterThan(0);

  // Link and pulse budgets.
  expect(state.ambientEdges).toBeLessThanOrEqual(AMBIENT_MAX_EDGES);
  expect(state.ambientEdges).toBe(Number(await view.getAttribute('data-ambient-edges')));
  expect(state.ambientEdges).toBeGreaterThan(0);
  expect(state.ambientPulses).toBeLessThanOrEqual(AMBIENT_PULSE_CAP);
  expect(state.ambientPulses).toBeGreaterThan(0);
  expect(state.focusPulses).toBeLessThanOrEqual(FOCUS_PULSE_CAP);
  expect(Number(await view.getAttribute('data-pulses'))).toBe(
    state.ambientPulses + state.focusPulses,
  );

  // Rendering budget: ACES tone mapping + the mandated bloom numbers.
  expect(state.toneMapping).toBe('ACESFilmic');
  expect(state.bloom).toMatchObject({ strength: 0.32, radius: 0.5, threshold: 0.9 });
  expect(['high', 'medium', 'low', 'low-power']).toContain(state.qualityTier);
  if (state.qualityTier === 'low-power') expect(state.bloom?.enabled).toBe(false);
  else expect(state.bloom?.enabled).toBe(true);

  // The instanced icosahedron mesh is gone: points + fat lines only. R16 drew
  // 640k triangles for the same fixture; v2 must sit far below that (the
  // depth-only occluder shell adds ~1.3k when visible).
  expect(state.triangles).toBeLessThan(20_000);
  expect(state.drawCalls).toBeGreaterThan(0);

  // P1 depth-only occluder: on for the memory brain by default.
  expect(state.depthOccluderVisible).toBe(true);

  // Atlas + layout provenance matches the generated manifest.
  expect(state.atlasSource).toBe(BRAIN_ATLAS_MANIFEST.source);
  expect(state.atlasSource).toBe(await view.getAttribute('data-atlas-source'));
  expect(state.atlasHash).toBe(BRAIN_ATLAS_MANIFEST.sha256);
  expect(state.layoutVersion).toBe(LAYOUT_VERSION);
  expect(state.layoutVersion).toBe(await view.getAttribute('data-layout-version'));
  expect(state.rendererVersion).toBe('187');
  expect(state.reducedMotion).toBe(false);
  expect(state.rendererString.length).toBeGreaterThan(0);
});

test('brain v2 selection: one clean 1-hop cascade, focus ≤28, hop state, unmount deletes the hook', async ({
  page,
}) => {
  test.setTimeout(60_000);
  await openBrain(page);
  const before = (await getDebug(page))!;
  expect(before.selectedId).toBeNull();
  expect(before.selectionHop).toBe(0);
  expect(before.focusPulses).toBe(0);

  // Select a linked memory through the search spine (the primary way in).
  await page.getByLabel('Search memories').fill('store.rs');
  await page.getByRole('option', { name: /store\.rs/i }).first().click();
  await expect
    .poll(async () => (await getDebug(page))?.selectedId ?? null)
    .not.toBeNull();
  const selected = (await getDebug(page))!;
  expect(selected.selectionHop).toBe(1);
  expect(selected.focusEdges).toBeGreaterThan(0);
  expect(selected.focusEdges).toBeLessThanOrEqual(FOCUS_EDGE_CAP);
  expect(selected.focusPulses).toBeGreaterThan(0);
  expect(selected.focusPulses).toBeLessThanOrEqual(FOCUS_PULSE_CAP);

  // Leaving the Brain Map must remove the debug hook entirely.
  await page.getByRole('button', { name: 'Overview', exact: true }).click();
  await expect
    .poll(async () => await getDebug(page))
    .toBeNull();
});

test('brain v2 reduced motion: zero moving pulses, static focus still drawn', async ({ page }) => {
  test.setTimeout(60_000);
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  await expect(page.locator('.brain-view')).not.toHaveAttribute('data-scene-nodes', '0');
  await expect
    .poll(async () => {
      const s = await getDebug(page);
      return s && s.ready ? s : null;
    })
    .toBeTruthy();
  const still = (await getDebug(page))!;
  expect(still.reducedMotion).toBe(true);
  expect(still.ambientPulses).toBe(0);
  expect(still.focusPulses).toBe(0);
  expect(Number(await page.locator('.brain-view').getAttribute('data-pulses'))).toBe(0);

  // A selection still lights its 1-hop focus edges — just nothing that moves.
  await page.getByLabel('Search memories').fill('store.rs');
  await page.getByRole('option', { name: /store\.rs/i }).first().click();
  const selected = (await getDebug(page))!;
  expect(selected.focusEdges).toBeGreaterThan(0);
  expect(selected.focusPulses).toBe(0);
});

// ---------------------------------------------------------------------------
// Navigator disclosure (EN + TR) and rows
// ---------------------------------------------------------------------------

test('brain v2 x-ray: the dock toggle hides the depth-only shell; Code layer never shows it', async ({
  page,
}) => {
  test.setTimeout(60_000);
  await openBrain(page);
  // Both layer = memory brain: shell visible until x-ray is on.
  await expect
    .poll(async () => (await getDebug(page))?.depthOccluderVisible)
    .toBe(true);
  await page.getByRole('button', { name: /x-ray/i }).click();
  await expect
    .poll(async () => (await getDebug(page))?.depthOccluderVisible)
    .toBe(false);
  await page.getByRole('button', { name: /x-ray/i }).click();
  await expect
    .poll(async () => (await getDebug(page))?.depthOccluderVisible)
    .toBe(true);

  // Code layer: the occluder would hide the code atlas itself — never on.
  await page.locator('.legend-layers').getByRole('button', { name: 'Code', exact: true }).click();
  await expect
    .poll(async () => (await getDebug(page))?.depthOccluderVisible)
    .toBe(false);
});

test('brain v2 navigator: satellite note, region + folder rows, search on top (EN)', async ({
  page,
}) => {
  await openBrain(page);
  await expect(page.locator('.navigator-note')).toHaveText(
    'Small points are visual satellites, not data items.',
  );
  // Regions and folders share one scroll column under the search field.
  const legend = page.locator('.brain-legend');
  await expect(legend.locator('.legend-item')).toHaveCount(7);
  await expect(legend.locator('.code-module')).toHaveCount(2);
  const search = page.getByLabel('Filter indexed files by path');
  await expect(search).toBeVisible();
  const searchBox = await search.boundingBox();
  const modulesBox = await page.locator('.code-modules').boundingBox();
  expect(searchBox!.y).toBeLessThan(modulesBox!.y);
  // All displayed counts stay real item counts: the folder rows carry the
  // indexed file counts, region rows the memory counts.
  await expect(page.locator('.legend-code-count')).toContainText(/^\d+\/\d+$/);
});

test('brain v2 navigator: satellite note in Turkish', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('cortex.lang', 'tr'));
  await page.goto('/');
  await page.getByRole('button', { name: 'Beyin Haritası', exact: true }).click();
  await expect(page.locator('.brain-view')).not.toHaveAttribute('data-scene-nodes', '0');
  await expect(page.locator('.navigator-note')).toHaveText(
    'Küçük noktalar görsel uydulardır, veri kaydı değildir.',
  );
});
