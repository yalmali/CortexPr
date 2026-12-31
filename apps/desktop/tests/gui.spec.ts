import { expect, test } from '@playwright/test';

// PLAYWRIGHT-1 first executable spec (red-proof):
// observed-billed must read "unknown", never a summed/0 value.
test('savings buckets: observed-billed is unknown, never 0', async ({ page }) => {
  await page.goto('/');
  const buckets = page.locator('.p3-savings-buckets');
  await expect(buckets).toBeVisible();
  await expect(buckets).toContainText('Observed billed');
  await expect(buckets).toContainText('unknown — no host import yet');
  await expect(buckets).not.toContainText('Observed billed: ~0');
});

// UX-USAGE-LITE: unknown state offers the copyable CLI command.
test('usage lite: copies `cortex usage` from savings card', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.goto('/');
  const btn = page.getByRole('button', { name: /cortex usage/i });
  await expect(btn).toBeVisible();
  await btn.click();
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  expect(copied).toContain('cortex usage');
});

test('context lab: expands why memories were included', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Context Lab' }).click();
  await page.getByLabel('Task', { exact: true }).fill('SQLite WAL busy timeout');
  await page.getByRole('button', { name: 'Build context pack' }).click();
  const explanation = page.locator('details').filter({ hasText: 'Why were these memories included?' });
  await explanation.locator('summary').click();
  await expect(explanation.getByText('Text match', { exact: false }).first()).toBeVisible();
});

// R16: persistent code navigator opens modules, selects a file, and backs out with Escape.
test('brain map code navigator: module, file inspector, Escape back', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  await page.locator('.legend-layers').getByRole('button', { name: 'Code', exact: true }).click();
  await expect(page.locator('.legend-code-count')).toContainText('6/6');
  const modules = page.locator('.code-modules .code-module');
  await expect(modules).toHaveCount(2);
  const crates = page.locator('.code-module', { hasText: 'crates/core/src' }).first();
  await crates.locator('.code-module-head').click();
  await expect(page.locator('.brain-crumbs')).toContainText('crates/core/src');
  await expect(crates.locator('.code-file-row')).toHaveCount(5);
  const storeRow = crates.locator('.code-file-row').filter({ hasText: 'store.rs' });
  await storeRow.click();
  const inspector = page.locator('.brain-inspector.code-inspector');
  await expect(inspector).toBeVisible();
  await expect(inspector).toContainText('File inspector');
  await expect(inspector).toContainText('crates/core/src/store.rs');
  const linked = inspector.locator('.code-insp-section', { hasText: 'Memories linked to this file' });
  await expect(linked.locator('.code-insp-row').first()).toBeVisible();
  await expect(storeRow).toHaveAttribute('aria-current', 'true');
  await expect(page.locator('.brain-crumbs')).toContainText('store.rs');
  await page.keyboard.press('Escape');
  await expect(inspector).toHaveCount(0);
  await expect(page.locator('.brain-crumbs')).toContainText('crates/core/src');
  await page.keyboard.press('Escape');
  await expect(page.locator('.brain-crumbs')).toHaveCount(0);
});

// R16: code link modes are Selected by default and drive the live link count.
test('brain map code edges: selected default, all, off', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  await page.locator('.legend-layers').getByRole('button', { name: 'Code', exact: true }).click();
  const edgeGroup = page.locator('.code-edge-modes');
  await expect(edgeGroup.getByRole('button', { name: 'Selected', exact: true })).toHaveAttribute(
    'aria-pressed',
    'true',
  );
  await expect(page.locator('.code-edge-count')).toContainText('0 of 5 links shown');
  await edgeGroup.getByRole('button', { name: 'All', exact: true }).click();
  // The module overview only draws links between folders; mock edges are all intra-folder.
  await expect(page.locator('.code-edge-count')).toContainText('0 of 5 links shown');
  const crates = page.locator('.code-module', { hasText: 'crates/core/src' }).first();
  await crates.locator('.code-module-head').click();
  await crates.locator('.code-file-row').filter({ hasText: 'store.rs' }).click();
  await edgeGroup.getByRole('button', { name: 'Selected', exact: true }).click();
  await expect(page.locator('.code-edge-count')).toContainText('3 of 5 links shown');
  await edgeGroup.getByRole('button', { name: 'Off', exact: true }).click();
  await expect(page.locator('.code-edge-count')).toContainText('0 of 5 links shown');
  const view = page.locator('.brain-view');
  await expect(view).toHaveAttribute('data-layer', 'code');
  // store.rs, its three linked files and the memory written about it.
  await expect(view).toHaveAttribute('data-scene-nodes', '5');
  await edgeGroup.getByRole('button', { name: 'All', exact: true }).click();
  await expect(page.locator('.code-edge-count')).toContainText('4 of 5 links shown');
});

// R16: Both layer keeps memory + modules; selecting a linked memory draws one touch bridge.
test('brain map both layer: linked memory shows one touch bridge and module navigator', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  const view = page.locator('.brain-view');
  await page.locator('.legend-layers').getByRole('button', { name: 'Both', exact: true }).click();
  await expect(view).toHaveAttribute('data-layer', 'both');
  await expect(view).toHaveAttribute('data-touches', '0');
  await expect(page.locator('.code-modules .code-module')).toHaveCount(2);
  const search = page.getByLabel('Search memories');
  await search.fill('store.rs');
  await page.getByRole('option', { name: /store\.rs/i }).first().click();
  await expect(view).toHaveAttribute('data-touches', '1');
  await expect(page.locator('.brain-inspector')).toBeVisible();
  // Picking a file in the persistent navigator switches to Code and opens its inspector.
  const crates = page.locator('.code-module', { hasText: 'crates/core/src' }).first();
  await crates.locator('.code-module-head').click();
  await crates.locator('.code-file-row').filter({ hasText: 'store.rs' }).click();
  await expect(view).toHaveAttribute('data-layer', 'code');
  await expect(page.locator('.brain-inspector.code-inspector')).toBeVisible();
});

// R16: selecting a linked memory from Overview opens Both with one touch bridge,
// even when the persisted link mode is All (Off hides the bridge explicitly).
test('brain map both layer: Overview memory selection shows the touch bridge', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  await page.locator('.code-edge-modes').getByRole('button', { name: 'All', exact: true }).click();
  await page.getByRole('button', { name: 'Overview', exact: true }).click();
  await page.getByRole('button', { name: 'Open store.rs — SQLite memory store' }).click();
  const view = page.locator('.brain-view');
  await expect(view).toHaveAttribute('data-layer', 'both');
  await expect(view).toHaveAttribute('data-touches', '1');
  await expect(page.locator('.brain-inspector')).toContainText('crates/core/src/store.rs');
  await page.locator('.code-edge-modes').getByRole('button', { name: 'Off', exact: true }).click();
  await expect(view).toHaveAttribute('data-touches', '0');
});

// R16: code path filter narrows modules/files and offers a clear action.
test('brain map code filter: narrows list, shows filtered empty state, clears', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  await page.locator('.legend-layers').getByRole('button', { name: 'Code', exact: true }).click();
  const filter = page.getByLabel('Filter indexed files by path');
  await filter.fill('store.rs');
  await expect(page.locator('.legend-code-count')).toContainText('1/6');
  await expect(page.locator('.code-module')).toHaveCount(1);
  await expect(page.locator('.code-file-row')).toHaveCount(1);
  await expect(page.locator('.code-file-row')).toContainText('store.rs');
  await filter.fill('definitely-no-such-file');
  await expect(page.getByRole('heading', { name: 'No nodes match these filters.' })).toBeVisible();
  await page.getByRole('button', { name: 'Clear filters', exact: true }).click();
  await expect(page.locator('.legend-code-count')).toContainText('6/6');
  await expect(page.locator('.code-module')).toHaveCount(2);
});

// R16: `/` focuses the code search when not typing in another field.
test('brain map keyboard: slash focuses code search', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  await page.locator('.legend-layers').getByRole('button', { name: 'Code', exact: true }).click();
  await page.locator('body').click({ position: { x: 5, y: 5 } });
  await page.keyboard.press('/');
  await expect(page.getByLabel('Filter indexed files by path')).toBeFocused();
});

// UX-A11Y-LIST: brain project tabs support Arrow/Home/End roving tabindex.
test('brain tabs: ArrowRight moves focus and activates tab', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  await page.locator('.brain-tab-add').click();
  await page.locator('#brain-tab-menu').getByRole('menuitem').first().click();
  const tabs = page.locator('.brain-tab-main');
  await expect(tabs).toHaveCount(2);
  await tabs.first().click();
  await tabs.first().focus();
  await page.keyboard.press('ArrowRight');
  await expect(tabs.nth(1)).toBeFocused();
  await expect(tabs.nth(1)).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Home');
  await expect(tabs.first()).toHaveAttribute('aria-selected', 'true');
});

// UX-RESPONSIVE: primary nav remains reachable at 800px viewport.
test('responsive: nav reachable at 800px', async ({ page }) => {
  await page.setViewportSize({ width: 800, height: 700 });
  await page.goto('/');
  await page.getByRole('button', { name: 'Context Lab' }).click();
  await expect(page.getByRole('heading', { name: /context lab/i }).first()).toBeVisible();
});
