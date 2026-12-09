import { defineConfig, devices } from '@playwright/test';

// A live run against a running `starlings-server` with STARLINGS_SERVER_WEB:
// STARLINGS_LIVE_URL=<the printed token URL> STARLINGS_LIVE_KEY_FILE=<key file>
// npx playwright test -c playwright.live.config.js
export default defineConfig({
  testDir: './tests/web',
  testMatch: 'live.spec.js',
  workers: 1,
  reporter: 'line',
  use: { trace: 'retain-on-failure' },
  projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'] } }],
});
