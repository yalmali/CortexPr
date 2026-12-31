import { readFileSync } from 'node:fs';
import { expect, test, type Page } from '@playwright/test';

async function seedCapture(page: Page, title: string) {
  await page.evaluate(async (name) => {
    const load = new Function('return import("/src/mock.ts")') as () => Promise<{
      mockInvoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    }>;
    const mock = await load();
    await mock.mockInvoke('remember', {
      project: 'p_c0de0000demo0001',
      input: {
        kind: 'fact', status: 'unverified', title: name, content: `${name} body`,
        tags: [], evidenceIds: [], contradictsIds: [], capture: true,
      },
    });
  }, title);
}

const WORDS = {
  en: {
    truth: /^Truth Ledger/, undo: 'Undo', later: 'Later', back: 'Show them now',
    title: '(2) Truth Ledger · Cortex', waiting: 'Truth Ledger, 2 waiting for a decision',
    keys: 'Keyboard shortcuts', activity: 'What happened', failed: 'Check failed', checks: 'Checks',
    map: 'Brain Map', left: 'Turn left', zoomIn: 'Zoom in',
  },
  tr: {
    truth: /^Doğruluk Defteri/, undo: 'Geri al', later: 'Sonra', back: 'Şimdi göster',
    title: '(2) Doğruluk Defteri · Cortex', waiting: 'Doğruluk Defteri, 2 bilgi karar bekliyor',
    keys: 'Klavye kısayolları', activity: 'Neler oldu', failed: 'Kontrol başarısız', checks: 'Kontroller',
    map: 'Beyin Haritası', left: 'Sola döndür', zoomIn: 'Yakınlaştır',
  },
};

for (const lang of ['en', 'tr'] as const) {
  const w = WORDS[lang];
  test.describe(lang, () => {
    test.beforeEach(async ({ page }) => {
      await page.addInitScript((l) => localStorage.setItem('cortex.lang', l), lang);
      await page.goto('/');
      // Keys work once the page has loaded its project.
      await expect(page.getByRole('button', { name: w.truth })).toBeVisible();
    });

    test('a decision can be undone and a capture put aside; the title counts what waits', async ({ page }) => {
      await seedCapture(page, 'First capture');
      await seedCapture(page, 'Second capture');
      await page.getByRole('button', { name: w.truth }).click();
      await expect(page).toHaveTitle(w.title);
      await expect(page.getByRole('button', { name: w.waiting, exact: true })).toBeVisible();
      const panel = page.locator('.truth-review');
      const items = panel.locator('.truth-review-item');

      await items.nth(0).click();
      await panel.locator('input').first().fill('wrong button');
      await items.nth(0).focus();
      await page.keyboard.press('r');
      await expect(items).toHaveCount(1);
      await expect(page).toHaveTitle(w.title.replace('(2)', '(1)'));
      await page.locator('.toast').getByRole('button', { name: w.undo, exact: true }).click();
      await expect(items).toHaveCount(2);
      await expect(page).toHaveTitle(w.title);

      await items.nth(0).click();
      await panel.getByRole('button', { name: w.later, exact: true }).click();
      await expect(items).toHaveCount(1);
      await expect(page).toHaveTitle(w.title.replace('(2)', '(1)'));
      await panel.getByRole('button', { name: w.back, exact: true }).click();
      await expect(items).toHaveCount(2);
      await expect(page).toHaveTitle(w.title);
    });

    test('the question mark lists the keys, but not while typing', async ({ page }) => {
      const dialog = page.getByRole('dialog', { name: w.keys });
      await page.keyboard.press('?');
      await expect(dialog).toBeVisible();
      await page.keyboard.press('Escape');
      await expect(dialog).toHaveCount(0);
      await page.getByRole('button', { name: w.truth }).click();
      await page.locator('.view-truth input').first().focus();
      await page.keyboard.press('?');
      await expect(dialog).toHaveCount(0);
      await page.getByRole('button', { name: w.keys, exact: true }).click();
      await expect(dialog).toBeVisible();
    });

    test('what happened is listed newest first and can be filtered', async ({ page }) => {
      const list = page.getByRole('region', { name: w.activity });
      await expect(list.getByText(w.failed).first()).toBeVisible();
      const all = await list.locator('li').count();
      await list.getByRole('button', { name: w.checks, exact: true }).click();
      const rows = list.locator('li');
      expect(await rows.count()).toBeLessThan(all);
      await expect(rows.first()).toBeVisible();
    });

    test('the map turns and zooms with buttons and keys, without dragging', async ({ page }) => {
      await page.getByRole('button', { name: w.map, exact: true }).click();
      const camera = () =>
        page.evaluate(() => {
          const dbg = (window as unknown as {
            __brainDebug?: { getCamera: () => { position: number[]; target: number[] } };
          }).__brainDebug;
          if (!dbg) return null;
          const { position: p, target: t } = dbg.getCamera();
          const d = [p[0] - t[0], p[1] - t[1], p[2] - t[2]];
          return { distance: Math.hypot(...d), angle: Math.atan2(d[0], d[2]) };
        });
      await expect.poll(camera, { timeout: 20_000 }).not.toBeNull();
      // The opening movement ends first.
      await page.waitForTimeout(3_500);
      const start = (await camera())!;
      await page.getByRole('button', { name: w.zoomIn, exact: true }).click();
      await expect.poll(async () => (await camera())!.distance, { timeout: 10_000 }).toBeLessThan(start.distance * 0.85);
      const near = (await camera())!;
      await page.getByRole('button', { name: w.left, exact: true }).click();
      await expect
        .poll(async () => Math.abs((await camera())!.angle - near.angle), { timeout: 10_000 })
        .toBeGreaterThan(0.3);
      await page.keyboard.press('-');
      await expect
        .poll(async () => (await camera())!.distance, { timeout: 10_000 })
        .toBeGreaterThan(near.distance * 1.15);
    });
  });
}

test('live blur stays on the few layers that are open for a moment', async () => {
  const css = readFileSync(new URL('../src/styles.css', import.meta.url), 'utf8');
  expect(css.match(/^\s*backdrop-filter: blur/gm)?.length).toBeLessThanOrEqual(3);
});

for (const [lang, w] of Object.entries({
  en: { settings: 'Settings', tab: 'Code Brain', index: 'Index now', out: '2 files were left out', why: 'is not UTF-8 text' },
  tr: { settings: 'Ayarlar', tab: 'Kod Beyni', index: 'Şimdi indeksle', out: '2 dosya dışarıda kaldı', why: 'UTF-8 metin değil' },
})) {
  test(`${lang}: files that the code index left out are named with the reason`, async ({ page }) => {
    await page.addInitScript((l) => localStorage.setItem('cortex.lang', l), lang);
    await page.goto('/');
    await page.getByRole('button', { name: w.settings, exact: true }).first().click();
    await page.getByRole('tab', { name: w.tab }).click();
    await page.getByRole('button', { name: w.index }).click();
    await page.getByText(w.out).click();
    await expect(page.getByRole('listitem').filter({ hasText: 'src/legacy.py' })).toContainText(w.why);
  });
}

test('a closed message does not start the clock of one that is still pointed at', async ({ page }) => {
  await page.clock.install();
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings', exact: true }).first().click();
  await page.getByRole('tab', { name: 'Code Brain' }).click();
  const toasts = page.locator('.toast');
  for (const n of [1, 2]) {
    await page.getByRole('button', { name: 'Index now' }).click();
    await expect(toasts).toHaveCount(n);
  }
  // The lower one stays in its place when the upper one goes.
  await toasts.last().getByRole('button', { name: 'Dismiss' }).hover();
  await toasts.first().getByRole('button', { name: 'Dismiss' }).dispatchEvent('click');
  await expect(toasts).toHaveCount(1);
  await page.clock.runFor(30_000);
  await expect(toasts).toHaveCount(1);
  await page.mouse.move(5, 5);
  await page.clock.runFor(30_000);
  await expect(toasts).toHaveCount(0);
});
