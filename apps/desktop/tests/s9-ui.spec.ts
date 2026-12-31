import { readFileSync } from 'node:fs';
import { expect, test, type Page } from '@playwright/test';
import { parseOutline } from '../src/utils';

async function seedCapture(page: Page, title: string) {
  await page.evaluate(async (name) => {
    const load = new Function('return import("/src/mock.ts")') as () => Promise<{
      mockInvoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    }>;
    const mock = await load();
    await mock.mockInvoke('remember', {
      project: 'p_c0de0000demo0001',
      input: {
        kind: 'fact',
        status: 'unverified',
        title: name,
        content: `${name} body`,
        tags: [],
        evidenceIds: [],
        contradictsIds: [],
        capture: true,
      },
    });
  }, title);
}

test('waiting for you shows changes since Seen and Seen is explicit', async ({ page }) => {
  // An earlier visit; the first one of all is only the baseline.
  await page.addInitScript(() => {
    localStorage.getItem('cortex.seen.p_c0de0000demo0001') ??
      localStorage.setItem('cortex.seen.p_c0de0000demo0001', '1');
  });
  await page.goto('/');
  const waiting = page.getByRole('region', { name: 'Waiting for you' });
  const changes = waiting.locator('.next-changes');
  await expect(changes).toBeVisible();
  await expect(changes).toContainText('New memories: 8');
  await expect(changes).toContainText('New failed checks: 1');
  await expect(changes).toContainText('cargo test after WAL timeout edit');
  await expect(changes).toContainText('New checkpoints: 3');
  await expect(changes).toContainText('before WAL timeout fix');
  const titles = await changes.locator('.next-change-titles').first().textContent();
  expect(titles!.split(' · ').length).toBeLessThanOrEqual(3);
  expect(await page.evaluate(() => localStorage.getItem('cortex.seen.p_c0de0000demo0001'))).toBe('1');

  await waiting.getByRole('button', { name: 'Seen', exact: true }).click();
  await expect(changes).toHaveCount(0);
  const stored = await page.evaluate(() =>
    Number(localStorage.getItem('cortex.seen.p_c0de0000demo0001')),
  );
  expect(stored).toBeGreaterThan(0);
  await page.reload();
  await expect(page.getByRole('region', { name: 'Waiting for you' })).toBeVisible();
  await expect(page.locator('.next-changes')).toHaveCount(0);
});

test('review queue keys move, focus evidence, and ignore typing in fields', async ({ page }) => {
  await page.goto('/');
  await seedCapture(page, 'First capture');
  await seedCapture(page, 'Second capture');
  await page.getByRole('button', { name: /^Truth Ledger/ }).click();
  const panel = page.locator('.truth-review');
  const items = panel.locator('.truth-review-item');
  await expect(items).toHaveCount(2);
  await expect(panel.locator('.truth-review-keys')).toContainText('J/K move');

  await page.keyboard.press('j');
  await expect(items.nth(0)).toHaveClass(/is-active/);
  await expect(items.nth(0)).toBeFocused();
  await page.keyboard.press('j');
  await expect(items.nth(1)).toHaveClass(/is-active/);
  await page.keyboard.press('k');
  await expect(items.nth(0)).toHaveClass(/is-active/);
  await page.keyboard.press('e');
  await expect(panel.locator('select')).toBeFocused();

  const reason = panel.locator('input').first();
  await reason.focus();
  await page.keyboard.press('j');
  await page.keyboard.press('r');
  await expect(reason).toHaveValue('jr');
  await expect(items.nth(0)).toHaveClass(/is-active/);
  await expect(page.locator('.toast-error')).toHaveCount(0);
});

test('review queue approve and reject keep their reason and evidence checks', async ({ page }) => {
  await page.goto('/');
  await seedCapture(page, 'Approve capture');
  await seedCapture(page, 'Reject capture');
  await page.getByRole('button', { name: /^Truth Ledger/ }).click();
  const panel = page.locator('.truth-review');
  const items = panel.locator('.truth-review-item');
  const inputs = panel.locator('input');
  await expect(items).toHaveCount(2);

  await page.keyboard.press('j');
  await expect(items.nth(0)).toHaveClass(/is-active/);
  await page.keyboard.press('a');
  await expect(page.locator('.toast-error').last()).toContainText('A reason is required.');

  await inputs.nth(0).fill('verified manually');
  await items.nth(0).focus();
  await page.keyboard.press('a');
  await expect(page.locator('.toast-error').last()).toContainText(
    'Choose the kind of evidence to approve.',
  );

  await page.keyboard.press('e');
  await expect(panel.locator('select')).toBeFocused();
  await panel.locator('select').selectOption('user');
  await inputs.nth(1).fill('alice');
  await items.nth(0).focus();
  await page.keyboard.press('a');
  await expect(page.locator('.toast-success').last()).toContainText('Capture approved');
  await expect(items).toHaveCount(1);

  await page.keyboard.press('j');
  await expect(items.nth(0)).toHaveClass(/is-active/);
  await inputs.nth(0).fill('not trustworthy');
  await items.nth(0).focus();
  await page.keyboard.press('r');
  await expect(page.locator('.toast-success').last()).toContainText('Capture rejected');
  await expect(items).toHaveCount(0);
});

test('recent folders open with one click and the path field still works', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem(
      'cortex.recentPaths',
      JSON.stringify(['/home/demo/projects/pulse-billing']),
    );
  });
  await page.goto('/');
  await page.getByRole('button', { name: 'Switch project' }).click();
  await page.getByRole('button', { name: 'Add project' }).click();
  await expect(page.getByRole('dialog')).toBeVisible();
  await page.getByRole('button', { name: '/home/demo/projects/pulse-billing' }).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(page.locator('.project-name').first()).toHaveText('pulse-billing');

  await page.getByRole('button', { name: 'Switch project' }).click();
  await page.getByRole('button', { name: 'Add project' }).click();
  await page.getByLabel('Folder path').fill('/home/demo/projects/typed-one');
  await page.getByRole('button', { name: 'Open project' }).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(page.locator('.project-name').first()).toHaveText('Typed One');
});

test('checkpoint purpose and severity colours are explained', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Checkpoints', exact: true }).click();
  await expect(page.locator('.cp-explainer')).toContainText(
    'A checkpoint saves your workspace before a risky edit',
  );
  await page.getByRole('button', { name: 'Workspace', exact: true }).click();
  await expect(
    page.getByText('Badge colour shows severity: red is high, amber is medium, blue is low.'),
  ).toBeVisible();
});

test('brain map labels hovered memories next to their points', async ({ page }) => {
  test.setTimeout(60_000);
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  await page.locator('.legend-layers').getByRole('button', { name: 'Memory', exact: true }).click();
  const list = page.locator('.memory-list');
  await list.locator('summary').click();
  const row = list.locator('button').first();
  const title = await row.getAttribute('title');
  await row.hover();
  const label = page.locator('.brain-node-label-memory').filter({ hasText: title! });
  await expect(label).toBeVisible();
  await row.click();
  await expect(page.locator('.brain-selected-chip')).toContainText(title!);
});

test('locate is offered only while the selected memory has a point', async ({ page }) => {
  test.setTimeout(60_000);
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  await page.getByLabel('Search memories').fill('SQLite');
  await page.getByRole('option', { name: /store\.rs/i }).first().click();
  await expect(page.locator('.brain-inspector')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Locate in brain' })).toHaveCount(1);
  await page.locator('.legend-layers').getByRole('button', { name: 'Code', exact: true }).click();
  await expect(page.locator('.brain-inspector')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Locate in brain' })).toHaveCount(0);
});

test('code inspector uses singular English counts', async ({ page }) => {
  test.setTimeout(60_000);
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/');
  await page.getByRole('button', { name: 'Brain Map', exact: true }).click();
  await page.locator('.legend-layers').getByRole('button', { name: 'Code', exact: true }).click();
  const crates = page.locator('.code-module', { hasText: 'crates/core/src' }).first();
  await crates.locator('.code-module-head').click();
  await crates.locator('.code-file-row').filter({ hasText: 'store.rs' }).click();
  const inspector = page.locator('.brain-inspector.code-inspector');
  await expect(inspector).toBeVisible();
  await expect(inspector).toContainText('6 calls · 1 import');
  await expect(inspector).toContainText('4,888 lines');
  await expect(inspector).not.toContainText('imports: 1');
  await expect(inspector).not.toContainText('1 imports');
});

test('outline omission hint is parsed and counted locally', () => {
  const parsed = parseOutline(
    '10-12 fn one()\n20-22 fn two()\n… 60 more symbol(s); raise limit (max 200) or narrow path\n',
  );
  expect(parsed.lines).toEqual(['10-12 fn one()', '20-22 fn two()']);
  expect(parsed.omitted).toBe(60);
  expect(parseOutline('no indexed symbols for this path; run code action=index or check the path')).toEqual({
    lines: [],
    omitted: 0,
  });
  const dictionary = readFileSync(new URL('../src/i18n.tsx', import.meta.url), 'utf8');
  expect(dictionary).toContain("'code.outlineNotShown': 'Not shown: {count} symbols'");
  expect(dictionary).toContain("'code.outlineNotShownOne': 'Not shown: {count} symbol'");
  expect(dictionary).toContain("'code.callCountOne': '{count} call'");
  expect(dictionary).toContain("'code.importCountOne': '{count} import'");
  expect(dictionary).toContain("'code.lineCountOne': '{count} line'");
  expect(dictionary).toContain("'code.symbolCountOne': '{count} symbol'");
  expect(dictionary).toContain("'code.tokenCountOne': '{count} token'");
});
