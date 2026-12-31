import { readFileSync } from 'node:fs';
import { expect, test } from '@playwright/test';
import { SETTING_TR } from '../src/settingText';

// Things a person must be able to see or reach; each one was missing before.

const core = (file: string) => readFileSync(new URL(`../../../crates/core/src/${file}`, import.meta.url), 'utf8');

test('every setting has a Turkish text', () => {
  const keys = [...core('settings.rs').matchAll(/(?:bool|int|string)_setting!\(\s*"([^"]+)"/g)].map((m) => m[1]);
  expect(keys.length).toBeGreaterThan(20);
  const dictionary = readFileSync(new URL('../src/i18n.tsx', import.meta.url), 'utf8');
  const missing = keys.filter((k) => !SETTING_TR[k] && dictionary.split(`'p3.setting.${k}.label'`).length < 3);
  expect(missing).toEqual([]);
});

test('memories can be opened from a list, without the canvas', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: /brain map/i }).first().click();
  const list = page.locator('.memory-list');
  await list.locator('summary').click();
  const first = list.locator('button').first();
  const title = await first.getAttribute('title');
  await first.focus();
  await page.keyboard.press('Enter');
  await expect(page.locator('.detail-panel .detail-title')).toHaveText(title!);
  await page.keyboard.press('Escape');
  await expect(page.locator('.detail-panel')).toHaveCount(0);
});

test('the command palette does not open over a dialog', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: /add memory/i }).first().click();
  await expect(page.getByRole('dialog')).toHaveCount(1);
  await page.keyboard.press('Control+k');
  await expect(page.locator('.palette-card')).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await page.keyboard.press('Control+k');
  await expect(page.locator('.palette-card')).toHaveCount(1);
});

test('the connect page lists every tool the agent gets', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: /connect/i }).first().click();
  await expect(page.locator('.tool-list .tool-row')).toHaveCount(14);
});

test('a memory can be saved without changing the preset status', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: /add memory/i }).first().click();
  await expect(page.locator('#add-status')).toHaveValue('unverified');
});

test('arrow keys move through the truth tabs', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: /truth ledger/i }).first().click();
  const tabs = page.getByRole('tab');
  await tabs.first().focus();
  await page.keyboard.press('ArrowRight');
  await expect(tabs.nth(1)).toBeFocused();
  await expect(tabs.nth(1)).toHaveAttribute('aria-selected', 'true');
});

test('the project name leaves the narrow sidebar', async ({ page }) => {
  await page.setViewportSize({ width: 800, height: 700 });
  await page.goto('/');
  await expect(page.locator('.project-avatar').first()).toBeVisible();
  await expect(page.locator('.project-trigger-text').first()).toBeHidden();
});

test('the window title names the open view', async ({ page }) => {
  await page.goto('/');
  await expect(page).toHaveTitle('Overview · Cortex');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await expect(page).toHaveTitle('Settings · Cortex');
});

test('the overview names what waits for the user and opens it', async ({ page }) => {
  await page.goto('/');
  const waiting = page.getByRole('region', { name: 'Waiting for you' });
  await waiting.getByRole('button', { name: /^The last check failed:/ }).click();
  await expect(page).toHaveTitle('Checkpoints · Cortex');
});

test('the page behind a dialog is out of reach until it closes', async ({ page }) => {
  await page.goto('/');
  const shell = page.locator('.app-shell');
  await page.getByRole('button', { name: 'Overview', exact: true }).focus();
  await page.keyboard.press('Control+k');
  await expect(page.getByRole('dialog')).toBeVisible();
  await expect(shell).toHaveAttribute('inert', '');
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(shell).not.toHaveAttribute('inert', '');
  await expect(page.getByRole('button', { name: 'Overview', exact: true })).toBeFocused();
});

test('settings can be searched by their words', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Features' }).click();
  const rows = page.locator('.p3-setting-row');
  await expect(rows.nth(3)).toBeVisible();
  await page.getByRole('searchbox', { name: 'Search settings' }).fill('max_file_kb');
  await expect(rows).toHaveCount(1);
  await page.getByRole('searchbox', { name: 'Search settings' }).fill('no such words');
  await expect(page.getByText('No setting contains these words.')).toBeVisible();
});

test('a key for a provider can be entered and is never shown', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Features' }).click();
  await page.getByRole('searchbox', { name: 'Search settings' }).fill('model.');
  const row = (key: string) => page.locator('.p3-setting-row').filter({ hasText: key });
  await expect(row('model.address')).toBeVisible();
  await expect(row('model.key')).toHaveCount(0);
  await row('model.address').getByRole('textbox').fill('https://provider.example/v1');
  await row('model.address').getByRole('button', { name: 'Apply' }).click();
  const field = row('model.key').locator('input');
  await expect(field).toHaveAttribute('type', 'password');
  await expect(field).toHaveAttribute('placeholder', 'No key yet');
  await field.fill('not-a-real-key');
  await row('model.key').getByRole('button', { name: 'Apply' }).click();
  await expect(field).toHaveAttribute('placeholder', 'A key is kept');
  await expect(field).toHaveValue('');
});

test.describe('on a Turkish computer', () => {
  test.use({ locale: 'tr-TR' });

  test('the first start is in Turkish', async ({ page }) => {
    await page.goto('/');
    await expect(page.locator('html')).toHaveAttribute('lang', 'tr');
    await expect(page.locator('.stat-value', { hasText: /^%\d+$/ })).toHaveCount(1);
    // The choice of the person wins from then on.
    await page.evaluate(() => localStorage.setItem('cortex.lang', 'en'));
    await page.reload();
    await expect(page.locator('html')).toHaveAttribute('lang', 'en');
    await expect(page.locator('.stat-value', { hasText: /^\d+%$/ })).toHaveCount(1);
  });

  test('the palette finds Turkish words in any case', async ({ page }) => {
    await page.goto('/');
    await page.locator('.view.view-overview').waitFor();
    await page.keyboard.press('Control+k');
    await page.locator('.palette-input').fill('HİJYEN');
    await expect(page.locator('.palette-item-label', { hasText: /hijyen/i }).first()).toBeVisible();
  });
});

test('counts use the right word instead of "(s)"', async () => {
  const dictionary = readFileSync(new URL('../src/i18n.tsx', import.meta.url), 'utf8');
  expect(dictionary.match(/\w\((s|es|ies|lar|ler)\)/g)).toBeNull();
});

test('a message stays while the pointer rests on it', async ({ page }) => {
  await page.clock.install();
  await page.goto('/');
  await page.locator('.savings-card, .view-overview').first().waitFor();
  await page.getByRole('button', { name: /cortex usage/i }).first().click();
  const message = page.locator('.toast').first();
  await expect(message).toBeVisible();
  await message.hover();
  await page.clock.runFor(20_000);
  await expect(message).toBeVisible();
  await page.mouse.move(5, 5);
  await page.clock.runFor(20_000);
  await expect(page.locator('.toast')).toHaveCount(0);
});

test('a focused text field shows a ring', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: /context lab/i }).first().click();
  const field = page.locator('textarea.input').first();
  await field.focus();
  expect(await field.evaluate((el) => getComputedStyle(el).outlineStyle)).toBe('solid');
});

test('no text is smaller than 11 pixels', async ({ page }) => {
  await page.goto('/');
  for (const name of [/overview/i, /brain map/i, /context lab/i, /truth ledger/i, /checkpoints/i, /workspace/i, /connect/i, /settings/i]) {
    await page.locator('.app-shell').getByRole('button', { name }).first().click();
    await page.waitForTimeout(150);
    const small = await page.evaluate(() =>
      [...document.querySelectorAll<HTMLElement>('#root *')]
        .filter((el) => [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent?.trim()))
        .filter((el) => el.offsetParent && parseFloat(getComputedStyle(el).fontSize) < 11)
        .map((el) => `${el.className}: ${el.textContent?.slice(0, 30)}`),
    );
    expect(small, String(name)).toEqual([]);
  }
});
