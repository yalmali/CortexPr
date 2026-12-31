import { expect, test, type Page } from '@playwright/test';
import {
  BRAIN_ENVELOPE,
  CODE_MODULE_TARGET,
  EGO_NEIGHBOR_LIMIT,
  bothModulePosition,
  buildCodeModules,
  codeNeighbors,
  egoLayout,
  insideBrainEnvelope,
  moduleFilesLayout,
  moduleLinks,
  moduleOverviewLayout,
  partitionCodeFiles,
  strongestNeighbors,
} from '../src/codeLayout';
import { HRA_ENVELOPE, isInsideHra } from '../src/brain/world';
import type { CodeGraphEdge, CodeGraphFile } from '../src/types';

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

test('atlas groups: small projects keep their folders, large ones stay readable', () => {
  const small = [file('src/a.rs'), file('src/ui/b.rs'), file('tools/c.rs')];
  expect(buildCodeModules(small).map((m) => m.key)).toEqual(['src', 'tools']);

  // 30 packages x 4 folders x 5 files would be 120 labels at a fixed depth.
  const large: CodeGraphFile[] = [];
  for (let p = 0; p < 30; p++) {
    for (const dir of ['api', 'ui', 'db', 'jobs']) {
      for (let f = 0; f < 5; f++) large.push(file(`packages/p${p}/${dir}/f${f}.rs`));
    }
  }
  const modules = buildCodeModules(large);
  expect(modules.length).toBeLessThanOrEqual(CODE_MODULE_TARGET);
  expect(modules.length).toBeGreaterThan(10);
  expect(modules.reduce((n, m) => n + m.count, 0)).toBe(large.length);
});

test('atlas groups: filtering keeps the folder names of the full index', () => {
  const files = Array.from({ length: 20 }, (_, i) => file(`app/${i < 10 ? 'ui' : 'core'}/f${i}.rs`));
  const only = files.slice(0, 1);
  expect(buildCodeModules(only, files).map((m) => m.key)).toEqual(['app/ui']);
});

test('atlas layout: deterministic, finite and linked folders end up closer', () => {
  const files = ['a', 'b', 'c', 'd', 'e', 'f'].map((d) => file(`${d}/x.rs`));
  const edges = [link('a/x.rs', 'f/x.rs', 40)];
  const place = () =>
    moduleOverviewLayout(
      buildCodeModules(files),
      moduleLinks(edges, partitionCodeFiles(files)),
    );
  const pos = place();
  expect([...pos.entries()]).toEqual([...place().entries()]);
  expect([...pos.values()].flat().every(Number.isFinite)).toBe(true);
  const dist = (p: string, q: string) => {
    const [a, b] = [pos.get(p)!, pos.get(q)!];
    return Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
  };
  const others = ['b', 'c', 'd', 'e'].map((k) => dist('a', k));
  expect(dist('a', 'f')).toBeLessThan(others.reduce((s, d) => s + d, 0) / others.length);
});

test('atlas containment: module, file and ego layouts stay inside the brain envelope', () => {
  const files: CodeGraphFile[] = [];
  for (let d = 0; d < 24; d++) {
    for (let f = 0; f < 5; f++) files.push(file(`packages/p${d}/src/f${f}.rs`));
  }
  const modules = buildCodeModules(files);
  const overview = moduleOverviewLayout(modules, []);
  expect([...overview.values()].every((p) => insideBrainEnvelope(p))).toBe(true);

  const bigFolder = Array.from({ length: 60 }, (_, i) => file(`wide/f${i}.rs`));
  const lobe = moduleFilesLayout(bigFolder, []);
  expect([...lobe.values()].every((p) => insideBrainEnvelope(p))).toBe(true);

  const hub = file('hub.rs');
  const egoFiles = [hub];
  const edges: CodeGraphEdge[] = [];
  for (let i = 0; i < 60; i++) {
    egoFiles.push(file(`user${i}.rs`));
    edges.push(link(`user${i}.rs`, 'hub.rs', 60 - i));
  }
  egoFiles.push(file('dep.rs'));
  edges.push(link('hub.rs', 'dep.rs', 1));
  const byId = new Map(egoFiles.map((f) => [f.id, f]));
  const ego = egoLayout(
    'code:hub.rs',
    strongestNeighbors(codeNeighbors('code:hub.rs', edges, byId)),
    ['m0', 'm1', 'm2', 'm3', 'm4', 'm5'],
  );
  expect([...ego.values()].every((p) => insideBrainEnvelope(p))).toBe(true);

  // All mode can exceed the 160-node relaxation cap; containment still holds
  // and callers keep their left side.
  const wideFiles = [hub];
  const wideEdges: CodeGraphEdge[] = [];
  for (let i = 0; i < 200; i++) {
    wideFiles.push(file(`wide-user${i}.rs`));
    wideEdges.push(link(`wide-user${i}.rs`, 'hub.rs', 1));
  }
  const wideById = new Map(wideFiles.map((f) => [f.id, f]));
  const wideEgo = egoLayout(
    'code:hub.rs',
    codeNeighbors('code:hub.rs', wideEdges, wideById),
    ['m0'],
  );
  expect([...wideEgo.values()].every((p) => insideBrainEnvelope(p))).toBe(true);
  expect(wideEgo.get('code:wide-user0.rs')![0]).toBeLessThan(wideEgo.get('code:hub.rs')![0]);

  const oneModule = buildCodeModules([file('only/x.rs')]);
  expect(insideBrainEnvelope(moduleOverviewLayout(oneModule, []).get('only')!)).toBe(true);
  expect(insideBrainEnvelope(moduleFilesLayout([file('only/x.rs')]).get('code:only/x.rs')!)).toBe(true);
  expect(BRAIN_ENVELOPE.radii.every((v) => Number.isFinite(v) && v > 0)).toBe(true);

  // Unified HRA world (redesign §1): the envelope IS the HRA atlas hull, and
  // 100% of Code-layer points — overview, folder lobes, the ego lens and the
  // Both-layer module anchors — stay inside it. No external rings, ever.
  expect(BRAIN_ENVELOPE).toEqual(HRA_ENVELOPE);
  expect([...overview.values()].every((p) => isInsideHra(p))).toBe(true);
  expect([...lobe.values()].every((p) => isInsideHra(p))).toBe(true);
  expect([...ego.values()].every((p) => isInsideHra(p))).toBe(true);
  expect([...wideEgo.values()].every((p) => isInsideHra(p))).toBe(true);
  for (const m of modules) {
    expect(isInsideHra(bothModulePosition(`module:${m.key}`))).toBe(true);
  }
  // A folder's file lobe around a module anchor stays inside too.
  const anchoredLobe = moduleFilesLayout(bigFolder, [], overview.get('packages/p0')!);
  expect([...anchoredLobe.values()].every((p) => isInsideHra(p))).toBe(true);
});

test('atlas lens: users on the left, dependencies on the right, hubs keep both', () => {
  const files = [file('hub.rs')];
  const edges: CodeGraphEdge[] = [];
  for (let i = 0; i < 60; i++) {
    files.push(file(`user${i}.rs`));
    edges.push(link(`user${i}.rs`, 'hub.rs', 60 - i));
  }
  files.push(file('dep.rs'));
  edges.push(link('hub.rs', 'dep.rs', 1));
  const byId = new Map(files.map((f) => [f.id, f]));
  const shown = strongestNeighbors(codeNeighbors('code:hub.rs', edges, byId));
  expect(shown).toHaveLength(EGO_NEIGHBOR_LIMIT);
  expect(shown.map((n) => n.file.path)).toContain('dep.rs');
  const pos = egoLayout('code:hub.rs', shown);
  const hubX = pos.get('code:hub.rs')![0];
  expect(pos.get('code:dep.rs')![0]).toBeGreaterThan(hubX);
  expect(pos.get('code:user0.rs')![0]).toBeLessThan(hubX);
});

async function openCode(page: Page) {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  await page.locator('.legend-layers').getByRole('button', { name: 'Code', exact: true }).click();
  await expect(page.locator('.brain-node-label-module').first()).toBeVisible();
}

test('atlas hover: pointing at a file row fades unrelated files', async ({ page }) => {
  await openCode(page);
  const crates = page.locator('.code-module', { hasText: 'crates/core/src' }).first();
  await crates.locator('.code-module-head').click();
  await expect(page.locator('.brain-node-label-code').first()).toBeVisible();
  await crates.locator('.code-file-row').filter({ hasText: 'context.rs' }).hover();
  // context.rs only calls util.rs: the other three files step back.
  await expect(page.locator('.brain-node-label-code.is-dim')).toHaveCount(3);
  await page.locator('.brain-heading').hover();
  await expect(page.locator('.brain-node-label-code.is-dim')).toHaveCount(0);
});

test('atlas memories: a file shows its linked memory, which opens in the brain', async ({ page }) => {
  await openCode(page);
  const crates = page.locator('.code-module', { hasText: 'crates/core/src' }).first();
  await expect(crates.locator('.code-module-head .brain-memory-badge')).toBeVisible();
  await crates.locator('.code-module-head').click();
  await crates.locator('.code-file-row').filter({ hasText: 'store.rs' }).click();
  await expect(page.locator('.code-flow-key').first()).toContainText('Used by');
  const memory = page.locator('.brain-node-label-memory');
  await expect(memory).toBeVisible();
  await memory.click();
  await expect(page.locator('.brain-view')).toHaveAttribute('data-layer', 'both');
  await expect(page.locator('.brain-view')).toHaveAttribute('data-touches', '1');
  await expect(page.locator('.brain-inspector')).toBeVisible();
  // The memory and its folder are both framed between the navigator and the
  // Inspector; a wrong camera shift would throw the whole brain off screen.
  // Read all rects in one evaluate: sequential boundingBox round trips can
  // exceed the poll timeout when headless WebGL keeps the main thread busy.
  await expect
    .poll(
      () =>
        page.evaluate(() => {
          const rect = (el: Element | null) => {
            if (!el) return null;
            const r = el.getBoundingClientRect();
            return r.width > 0 && r.height > 0 ? { x: r.left, y: r.top, w: r.width, h: r.height } : null;
          };
          const left = rect(document.querySelector('.brain-legend'));
          const right = rect(document.querySelector('.brain-inspector'));
          const dock = rect(document.querySelector('.brain-dock'));
          const chip = rect(document.querySelector('.brain-selected-chip'));
          const folder = Array.from(document.querySelectorAll('.brain-node-label-module')).find((el) =>
            el.textContent?.includes('core/src'),
          );
          const folderRect = rect(folder ?? null);
          if (!left || !right || !dock || !chip || !folderRect) return false;
          const inLane = (b: { x: number; y: number; w: number; h: number }) =>
            b.x >= left.x + left.w && b.x + b.w <= right.x && b.y > 130 && b.y + b.h <= dock.y;
          return inLane(chip) && inLane(folderRect);
        }),
      { timeout: 15_000 },
    )
    .toBe(true);
});

test('atlas narrow: chips, labels and crumbs stay clear of the panels', async ({ page }) => {
  test.setTimeout(60_000);
  for (const [width, height] of [
    [1024, 768],
    [800, 700],
  ] as const) {
    await page.setViewportSize({ width, height });
    await openCode(page);
    const crates = page.locator('.code-module', { hasText: 'crates/core/src' }).first();
    await crates.locator('.code-module-head').click();
    await crates.locator('.code-file-row').filter({ hasText: 'store.rs' }).click();
    await expect(page.locator('.brain-inspector')).toBeVisible();
    const layout = async () =>
      page.evaluate(() => {
        const rect = (sel: string) => {
          const el = document.querySelector(sel) as HTMLElement | null;
          if (!el || el.offsetParent === null) return null;
          const r = el.getBoundingClientRect();
          return { x1: r.left, y1: r.top, x2: r.right, y2: r.bottom };
        };
        const hit = (a: any, b: any) =>
          Boolean(a && b && a.x1 < b.x2 && a.x2 > b.x1 && a.y1 < b.y2 && a.y2 > b.y1);
        const legend = rect('.brain-legend');
        const inspector = rect('.brain-inspector');
        const chip = rect('.brain-selected-chip');
        const crumbs = rect('.brain-crumbs');
        const labels = Array.from(document.querySelectorAll('.brain-node-label'))
          .filter((el) => (el as HTMLElement).style.display !== 'none' && el.getBoundingClientRect().width > 0)
          .map((el) => el.getBoundingClientRect())
          .map((r) => ({ x1: r.left, y1: r.top, x2: r.right, y2: r.bottom }));
        return {
          chipClear: !hit(chip, legend) && !hit(chip, inspector),
          labelsClear: labels.every((l) => !hit(l, legend) && !hit(l, inspector)),
          crumbsClear: !hit(crumbs, legend),
          labels: labels.length,
        };
      });
    await expect
      .poll(async () => {
        const l = await layout();
        return l.chipClear && l.labelsClear && l.crumbsClear;
      })
      .toBe(true);

    // Both: Overview memory selection frames the linked folder + chip in the lane.
    await page.locator('.legend-layers').getByRole('button', { name: 'Both', exact: true }).click();
    await page.getByRole('button', { name: 'Overview', exact: true }).click();
    await page.getByRole('button', { name: 'Open store.rs — SQLite memory store' }).click();
    await expect(page.locator('.brain-view')).toHaveAttribute('data-touches', '1');
    await expect(page.locator('.brain-inspector')).toBeVisible();
    await expect
      .poll(async () => {
        const box = await page.evaluate(() => {
          const rect = (sel: string) => {
            const el = document.querySelector(sel) as HTMLElement | null;
            if (!el || el.offsetParent === null) return null;
            const r = el.getBoundingClientRect();
            return { x1: r.left, y1: r.top, x2: r.right, y2: r.bottom };
          };
          const hit = (a: any, b: any) =>
            Boolean(a && b && a.x1 < b.x2 && a.x2 > b.x1 && a.y1 < b.y2 && a.y2 > b.y1);
          const legend = rect('.brain-legend');
          const inspector = rect('.brain-inspector');
          const chip = rect('.brain-selected-chip');
          const labels = Array.from(document.querySelectorAll('.brain-node-label-module'))
            .filter((el) => (el as HTMLElement).style.display !== 'none' && el.getBoundingClientRect().width > 0)
            .map((el) => el.getBoundingClientRect())
            .map((r) => ({ x1: r.left, y1: r.top, x2: r.right, y2: r.bottom }));
          return {
            chipClear: !hit(chip, legend) && !hit(chip, inspector),
            labelsClear: labels.every((l) => !hit(l, legend) && !hit(l, inspector)),
            visibleLabels: labels.length,
          };
        });
        return box.chipClear && box.labelsClear && box.visibleLabels > 0;
      })
      .toBe(true);
    await page.goto('about:blank');
  }
});

test('atlas filter: remaining folders do not move', async ({ page }) => {
  await openCode(page);
  const label = page.locator('.brain-node-label-module', { hasText: 'core/src' });
  const before = await label.boundingBox();
  await page.getByLabel('Filter indexed files by path').fill('store.rs');
  await expect(page.locator('.brain-node-label-module')).toHaveCount(1);
  await expect(label).toBeVisible();
  const after = await label.boundingBox();
  expect(Math.abs(before!.y - after!.y)).toBeLessThan(2);
});

test('atlas panel: link control stays in view and labels do not block zoom', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await openCode(page);
  await page.locator('.legend-layers').getByRole('button', { name: 'Both', exact: true }).click();
  await expect(page.locator('.code-edge-modes')).toBeInViewport({ ratio: 1 });
  await page.locator('.legend-layers').getByRole('button', { name: 'Code', exact: true }).click();
  const labels = page.locator('.brain-node-label-module');
  await expect(labels).toHaveCount(2);
  await page.waitForTimeout(400);
  const spread = async () => {
    const [a, b] = [await labels.nth(0).boundingBox(), await labels.nth(1).boundingBox()];
    return Math.hypot(a!.x - b!.x, a!.y - b!.y);
  };
  const before = await spread();
  await labels.first().hover();
  await page.mouse.wheel(0, -600);
  await expect.poll(spread).toBeGreaterThan(before + 5);
});
