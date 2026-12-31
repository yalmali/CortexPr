import { expect, test, type Page } from '@playwright/test';

async function openMap(page: Page, layer: number) {
  await page.addInitScript(() => localStorage.setItem('cortex.lang', 'tr'));
  await page.goto('/');
  await page.getByRole('button', { name: 'Beyin Haritası', exact: true }).click();
  await page.locator('.legend-layer-btn').nth(layer).click();
  await expect(page.locator('.legend-code-foot')).toBeAttached();
}

/** Rows of the panel that begin before the row above them ends. */
const overlaps = (page: Page) =>
  page.locator('.brain-legend').evaluate((panel) => {
    const rows = [...panel.children]
      .flatMap((row) => (row.matches('.code-nav') ? [...row.children] : [row]))
      .map((row) => ({ name: row.className, box: row.getBoundingClientRect() }));
    return rows
      .slice(1)
      .filter((row, i) => row.box.top < rows[i].box.bottom - 0.5)
      .map((row) => row.name);
  });

for (const layer of [1, 2]) {
  for (const height of [700, 915]) {
    test(`panel rows never cover each other (layer ${layer}, height ${height})`, async ({ page }) => {
      await page.setViewportSize({ width: 1433, height });
      await openMap(page, layer);
      expect(await overlaps(page)).toEqual([]);
      // A project with more languages has more lines of them.
      await page.locator('.code-lang-chips').evaluate((chips) => {
        for (let i = 0; i < 12; i++) chips.append(chips.firstElementChild!.cloneNode(true));
      });
      expect(await overlaps(page)).toEqual([]);
      const list = await page.locator('.code-modules').boundingBox();
      expect(list!.height).toBeGreaterThanOrEqual(84);
    });
  }
}

for (const connected of [false, true]) {
  test(`an empty project offers OpenCode only when it is missing (connected: ${connected})`, async ({ page }) => {
    await page.route('**/src/mock.ts*', async (route) => {
      const response = await route.fetch();
      const body = await response.text();
      const start = /opencode: \{\s*configured: false/;
      expect(body).toMatch(start);
      await route.fulfill({
        response,
        body: body.replace(start, `opencode: { configured: ${connected}`),
      });
    });
    await page.addInitScript(() => localStorage.setItem('cortex.lang', 'tr'));
    await page.goto('/');
    const offer = page.locator('.quick-list').getByRole('button', { name: "OpenCode'a bağlan" });
    await expect(page.locator('.quick-list')).toBeVisible();
    await expect(offer).toHaveCount(connected ? 0 : 1);
  });
}
