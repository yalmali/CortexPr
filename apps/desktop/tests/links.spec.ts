import { expect, test, type Page } from '@playwright/test';
import { moduleLinks } from '../src/codeLayout';

/** The example project has no link between folders: add one without an import. */
async function openCode(page: Page, lang: 'en' | 'tr') {
  await page.route('**/src/mock.ts*', async (route) => {
    const response = await route.fetch();
    const body = await response.text();
    const start = 'const defs = [';
    expect(body).toContain(start);
    await route.fulfill({
      response,
      body: body.replace(
        start,
        `${start}["apps/desktop/src/views/Overview.tsx", "crates/core/src/store.rs", 9, 0, ["load", "stats", "open", "ping"]],`,
      ),
    });
  });
  await page.addInitScript((l) => localStorage.setItem('cortex.lang', l), lang);
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/');
  await page.getByRole('button', { name: lang === 'tr' ? 'Beyin Haritası' : 'Brain Map', exact: true }).click();
  await page.locator('.legend-layer-btn').nth(1).click();
}

const folder = (page: Page, name: string) =>
  page.locator('.code-module', { hasText: name }).first().locator('.code-module-head');

test('a file link says which functions make it and how it was found', async ({ page }) => {
  await openCode(page, 'en');
  await folder(page, 'crates/core/src').click();
  await page.locator('.code-file-row').filter({ hasText: 'store.rs' }).click();
  const row = (path: string) => page.locator('.code-inspector .code-insp-row', { hasText: path });
  await expect(row('util.rs')).toContainText('Calls now_ms, clamp, clean_path and 1 more');
  await expect(row('util.rs')).not.toContainText('Matched by name');
  await expect(row('Overview.tsx')).toContainText('Calls load, stats, open and 1 more');
  await expect(row('Overview.tsx')).toContainText('Matched by name, no import found');
});

test('an open folder lists its links, and they can be followed by keyboard', async ({ page }) => {
  await openCode(page, 'en');
  await expect(page.locator('.folder-links')).toHaveCount(0);
  await folder(page, 'crates/core/src').click();
  const links = page.locator('.folder-links');
  await links.getByText('Links of crates/core/src').click();
  await expect(links).toContainText('Used by');
  await expect(links).not.toContainText('Uses');
  const row = links.getByRole('button', { name: /apps\/desktop/ });
  await expect(row).toContainText('9 calls');
  await expect(row).toContainText('Mostly load, stats, open');
  await row.focus();
  await page.keyboard.press('Enter');
  const other = page.locator('.folder-links');
  await expect(other).toContainText('Uses');
  await expect(other.locator('summary')).toBeFocused();
  await expect(other.getByRole('button', { name: /crates\/core\/src/ })).toBeVisible();
});

test('the links are explained in Turkish too', async ({ page }) => {
  await openCode(page, 'tr');
  await folder(page, 'crates/core/src').click();
  await page.getByText('crates/core/src bağları').click();
  await expect(page.locator('.folder-links')).toContainText('En çok: load, stats, open');
  await page.locator('.code-file-row').filter({ hasText: 'store.rs' }).click();
  await expect(page.locator('.code-inspector')).toContainText('Çağrılan: now_ms, clamp, clean_path ve 1 tane daha');
});

test('a folder link names functions of its strongest file links, each once', () => {
  const edge = (source: string, names: string[]) => ({
    source, target: 'c', calls: 2, imports: 0, weight: 1, names, nameCount: names.length,
  });
  const folders = new Map([['a', 'x'], ['b', 'x'], ['c', 'y']]);
  const [link] = moduleLinks([edge('a', ['one', 'two']), edge('b', ['two', 'three', 'four'])], folders);
  expect(link).toMatchObject({ source: 'x', target: 'y', calls: 4, names: ['one', 'two', 'three'] });
});
