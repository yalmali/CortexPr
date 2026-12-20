import { defineConfig } from '@playwright/test';

// PLAYWRIGHT-1: local per-test Chromium only. No daemon, no cloud, no
// tokens; mock bridge (vite DEV) serves fixture data — never a live DB.
// Browser install is a separate step: `npx playwright install --only-shell chromium`.
export default defineConfig({
  testDir: './tests',
  timeout: 30_000,
  workers: 1,
  reporter: 'line',
  use: {
    baseURL: 'http://127.0.0.1:1420',
    permissions: ['clipboard-read', 'clipboard-write'],
  },
  webServer: {
    command: 'npx vite --port 1420 --strictPort --host 127.0.0.1',
    url: 'http://127.0.0.1:1420',
    reuseExistingServer: false,
    timeout: 60_000,
  },
  projects: [{ name: 'chromium' }],
});
