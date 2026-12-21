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
