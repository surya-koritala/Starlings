import { defineConfig, devices } from '@playwright/test';

// The web dashboard against a real backend on a scripted model:
// `cargo build -p starlings-cli --example web_scripted` first, then
// `npm run build && npx playwright test -c playwright.web.config.js`.
const port = 4180;
const token = 'smoke-token-0123456789';
const binary = process.env.STARLINGS_WEB_SCRIPTED
  ?? `${process.env.CARGO_TARGET_DIR ?? '../../../target'}/debug/examples/web_scripted`;

export default defineConfig({
  testDir: './tests/web',
  testMatch: ['smoke.spec.js', 'pages.spec.js'],
  workers: 1,
  reporter: 'line',
  use: { baseURL: `http://127.0.0.1:${port}`, trace: 'retain-on-failure' },
  projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'] } }],
  webServer: {
    command: `STARLINGS_WEB_UI_DIR=dist ${binary} ${port} ${token}`,
    url: `http://127.0.0.1:${port}/api/health`,
    reuseExistingServer: false,
    timeout: 60_000,
  },
  metadata: { token },
});
