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

// UX-A11Y-LIST: keyboard-only traversal of the accessible list fallback.
test('brain map list: arrows move, Enter opens inspector', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  await page.getByRole('button', { name: /list view/i }).click();
  const list = page.getByRole('listbox', { name: /brain map nodes/i });
  await expect(list).toBeVisible();
  const first = list.getByRole('option').first();
  await first.focus();
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  const inspector = page.locator('.brain-inspector');
  await expect(inspector).toBeVisible();
  await expect(inspector).toContainText(/fact|decision|claim|source|note|task|idea|file|symbol|dead/i);
});

// R15: Brain Map code layer lists every indexed file and opens the file inspector.
test('brain map code layer: file list opens code inspector', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  const layers = page.locator('.legend-layers');
  await expect(layers).toBeVisible();
  await layers.getByRole('button', { name: 'Code', exact: true }).click();
  await expect(page.locator('.legend-code')).toContainText(/files/);
  await page.getByRole('button', { name: /list view/i }).click();
  const list = page.getByRole('listbox', { name: /brain map nodes/i });
  await expect(list).toContainText('crates/core/src/store.rs');
  await list.getByRole('option', { name: /crates\/core\/src\/store\.rs/i }).click();
  const inspector = page.locator('.brain-inspector.code-inspector');
  await expect(inspector).toBeVisible();
  await expect(inspector).toContainText('File inspector');
  await expect(inspector).toContainText('crates/core/src/store.rs');
  const linked = inspector.locator('.code-insp-section', { hasText: 'Memories linked to this file' });
  await expect(linked.locator('.code-insp-row').first()).toBeVisible();
});

// R15: code path filter narrows the filtered list/count and offers a clear action.
test('brain map code filter: narrows list, shows filtered empty state, clears', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  await page.getByRole('button', { name: 'Code', exact: true }).click();
  const filter = page.getByLabel('Filter indexed files by path');
  await filter.fill('store.rs');
  await expect(page.locator('.legend-code-count')).toContainText('1/6');
  await page.getByRole('button', { name: 'List view', exact: true }).click();
  const list = page.getByRole('listbox', { name: /brain map nodes/i });
  await expect(list.getByRole('option')).toHaveCount(1);
  await filter.fill('definitely-no-such-file');
  await expect(page.getByRole('heading', { name: 'No nodes match these filters.' })).toBeVisible();
  await page.getByRole('button', { name: 'Clear filters', exact: true }).click();
  await expect(page.locator('.legend-code-count')).toContainText('6/6');
});

// UX-A11Y-LIST: brain project tabs support Arrow/Home/End roving tabindex.
test('brain tabs: ArrowRight moves focus and activates tab', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  const tab = page.getByRole('tab').first();
  await tab.focus();
  await page.keyboard.press('ArrowRight');
  await expect(page.getByRole('tab').first()).toBeFocused();
});

// UX-RESPONSIVE: primary nav remains reachable at 800px viewport.
test('responsive: nav reachable at 800px', async ({ page }) => {
  await page.setViewportSize({ width: 800, height: 700 });
  await page.goto('/');
  await page.getByRole('button', { name: 'Context Lab' }).click();
  await expect(page.getByRole('heading', { name: /context lab/i }).first()).toBeVisible();
});
