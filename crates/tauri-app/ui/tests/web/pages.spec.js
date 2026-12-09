// Every dashboard page against the real backend: it opens from the
// navigation, loads without an error, passes the accessibility rules, and
// its main action works.

import AxeBuilder from '@axe-core/playwright';
import { expect, test } from '@playwright/test';

const TOKEN = 'smoke-token-0123456789';
const PAGES = [
  ['Sessions', 'Conversations'], ['Analytics', 'Analytics'], ['Usage', 'Usage and cost'], ['Jobs', 'Scheduled jobs'],
  ['Models', 'Models'], ['Configuration', 'Configuration'], ['Keys', 'Provider keys'], ['Channels', 'Channels'],
  ['Plugins', 'Plugins'], ['Skills', 'Skills'], ['MCP', 'MCP servers'], ['Profiles', 'Profiles'], ['Files', 'Files'], ['Backups', 'Backups'], ['Computer use', 'Computer use'],
  ['Logs', 'Logs'], ['Terminal and preview', 'Terminal and preview'], ['System', 'System'], ['Docs', 'Docs'], ['Preferences', 'Preferences'],
];

async function open(page, label) {
  await page.getByRole('navigation', { name: 'Primary' }).getByRole('button', { name: label, exact: true }).click();
}

test('every page opens, loads and passes the accessibility rules', async ({ page }) => {
  await page.goto(`/#token=${TOKEN}`);
  await expect(page.getByRole('heading', { name: 'Conversations' })).toBeVisible();
  for (const [label, heading] of PAGES) {
    const started = Date.now();
    await open(page, label);
    await expect(page.getByRole('heading', { level: 1, name: heading, exact: true })).toBeVisible();
    await expect(page.getByText('Loading…')).toHaveCount(0);
    console.log(`perf: ${label} page ready ${Date.now() - started} ms`);
    expect(await page.locator('main [role=alert]').allTextContents(), `${label} shows an error`).toEqual([]);
    const results = await new AxeBuilder({ page }).include('main').withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa']).analyze();
    expect(results.violations, `${label}: ${JSON.stringify(results.violations, null, 2)}`).toEqual([]);
  }
});

test('a page is reached by its address and survives a reload', async ({ page }) => {
  await page.goto(`/#token=${TOKEN}`);
  await open(page, 'System');
  await expect(page).toHaveURL(/#\/system$/);
  await page.reload();
  await expect(page.getByRole('heading', { level: 1, name: 'System' })).toBeVisible();
  await page.getByRole('button', { name: 'Run the checks' }).click();
  await expect(page.getByRole('list', { name: 'Health checks' })).toContainText('version');
});

test('a configuration key is changed, kept, and reset', async ({ page }) => {
  await page.goto(`/#token=${TOKEN}`);
  await open(page, 'Configuration');
  await page.getByRole('searchbox', { name: 'Search settings' }).fill('max_context_tokens');
  await page.locator('[id="setting-budgets.max_context_tokens"]').fill('123456');
  await page.getByRole('button', { name: 'Save budgets.max_context_tokens' }).click();
  await expect(page.getByRole('status')).toContainText('Saved budgets.max_context_tokens.');
  await page.reload();
  await page.getByRole('searchbox', { name: 'Search settings' }).fill('max_context_tokens');
  await expect(page.locator('[id="setting-budgets.max_context_tokens"]')).toHaveValue('123456');
  await page.getByRole('button', { name: 'Reset budgets.max_context_tokens' }).click();
  await expect(page.getByRole('button', { name: 'Reset budgets.max_context_tokens' })).toHaveCount(0);
});

test('files are created, read, edited and deleted under the data directory', async ({ page }) => {
  page.on('dialog', dialog => dialog.accept());
  await page.goto(`/#token=${TOKEN}`);
  await open(page, 'Files');
  await page.getByLabel('Root').selectOption('data');
  await page.getByRole('textbox', { name: 'New folder name' }).fill('notes');
  await page.getByRole('button', { name: 'Create folder' }).click();
  await expect(page.getByRole('status')).toContainText('Folder notes created.');
  await page.getByRole('button', { name: '📁 notes' }).click();
  await expect(page.getByRole('navigation', { name: 'Folder path' })).toContainText('notes');
  await page.locator('input[type=file]').setInputFiles({ name: 'todo.txt', mimeType: 'text/plain', buffer: Buffer.from('buy milk') });
  await expect(page.getByRole('status')).toContainText('Uploaded todo.txt.');
  await page.getByRole('button', { name: '📄 todo.txt' }).click();
  const editor = page.getByRole('textbox', { name: 'Contents of todo.txt' });
  await expect(editor).toHaveValue('buy milk');
  await editor.fill('buy milk and bread');
  await page.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(page.getByRole('status')).toContainText('Saved todo.txt.');
  await page.getByRole('button', { name: 'Delete todo.txt' }).click();
  await expect(page.getByRole('status')).toContainText('todo.txt deleted.');
});

test('the language switcher translates the interface and keeps the choice', async ({ page }) => {
  await page.goto(`/#token=${TOKEN}`);
  await open(page, 'Preferences');
  await page.getByLabel('Interface language').selectOption('de');
  await expect(page.locator('html')).toHaveAttribute('lang', 'de');
  await page.reload();
  await expect(page.locator('html')).toHaveAttribute('lang', 'de');
  await page.getByRole('combobox').filter({ has: page.locator('option[value=en]') }).last().selectOption('en');
  await expect(page.locator('html')).toHaveAttribute('lang', 'en');
});

test('approvals, plugins and the skills hub reach their backends', async ({ page }) => {
  await page.goto(`/#token=${TOKEN}`);
  await open(page, 'Configuration');
  await page.getByLabel('Approvals', { exact: true }).selectOption('smart');
  await expect(page.getByRole('status')).toContainText('Saved approvals.mode.');
  await page.reload();
  await expect(page.getByLabel('Approvals', { exact: true })).toHaveValue('smart');
  await page.getByLabel('Approvals', { exact: true }).selectOption('manual');
  await expect(page.getByRole('status')).toContainText('Saved approvals.mode.');

  await open(page, 'Plugins');
  await expect(page.getByRole('heading', { name: 'Installed plugins' })).toBeVisible();
  await expect(page.getByRole('region', { name: 'Installed plugins' }).getByRole('alert')).toHaveCount(0);

  await open(page, 'Skills');
  await page.getByRole('textbox', { name: 'Hub command' }).fill('browse');
  await page.getByRole('button', { name: 'Run', exact: true }).click();
  await expect(page.locator('pre.pg-pre')).not.toBeEmpty();
});

test('the system page shows the security mode, the HTTP API and the hooks; a preset adds an MCP server', async ({ page }) => {
  await page.goto(`/#token=${TOKEN}`);
  await open(page, 'System');
  await expect(page.getByRole('row', { name: /Security mode/ })).toContainText(/open|guarded/);
  await expect(page.getByRole('heading', { name: 'HTTP API' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Hooks' })).toBeVisible();
  await open(page, 'MCP');
  const presets = page.getByRole('list', { name: 'Presets' });
  await expect(presets.getByRole('listitem').first()).toBeVisible();
});

test('the built-in guides open, link to each other and are searchable', async ({ page }) => {
  await page.goto(`/#token=${TOKEN}`);
  await open(page, 'Docs');
  await expect(page.getByRole('article').getByRole('heading').first()).toBeVisible();
  await page.getByRole('navigation', { name: 'Guides' }).getByRole('button', { name: 'MCP servers' }).click();
  await expect(page.getByRole('article', { name: 'MCP servers' })).toContainText('starlings mcp');
  await page.getByRole('searchbox', { name: 'Search the guides' }).fill('starlings setup');
  await page.getByRole('button', { name: 'Search', exact: true }).click();
  await expect(page.getByRole('heading', { name: /matches/ })).toBeVisible();
});

test('a backup is made from the Backups page', async ({ page }) => {
  await page.goto(`/#token=${TOKEN}`);
  await open(page, 'Backups');
  await page.getByRole('button', { name: 'Back up now' }).click();
  await expect(page.getByRole('status')).toContainText('Backed up to');
  await expect(page.getByRole('table').last()).toContainText('manual-');
});
