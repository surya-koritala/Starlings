// A live run of the web dashboard on a real model: first-run setup with a
// real key, a streamed answer, a tool call, a slash command and the panels.
// Skipped unless STARLINGS_LIVE_URL (the dashboard's token URL) and
// STARLINGS_LIVE_KEY_FILE (an owner-only file holding the key) are set.

import { readFileSync } from 'node:fs';
import { expect, test } from '@playwright/test';

const url = process.env.STARLINGS_LIVE_URL;
const keyFile = process.env.STARLINGS_LIVE_KEY_FILE;
const model = process.env.STARLINGS_LIVE_MODEL ?? 'claude-haiku-5-5';

test.skip(!url || !keyFile, 'live run: set STARLINGS_LIVE_URL and STARLINGS_LIVE_KEY_FILE');
test.setTimeout(240_000);

test('first run, a streamed answer, a tool call and the panels on a live model', async ({ page }) => {
  await page.goto(url);
  const dialog = page.getByRole('dialog', { name: 'Welcome to Starlings' });
  await expect(dialog).toBeVisible();
  await page.getByRole('combobox', { name: 'Provider' }).selectOption('anthropic');
  await page.getByLabel('API key').fill(readFileSync(keyFile, 'utf8').trim());
  await page.getByLabel('Model').fill(model);
  await page.getByRole('button', { name: /Save & Continue/ }).click();
  await expect(page.getByRole('heading', { name: "You're all set!" })).toBeVisible({ timeout: 90_000 });
  console.log(`live: setup ${await page.locator('#setup-description').textContent()}`);
  await page.getByRole('button', { name: 'Start chatting' }).click();

  const message = page.getByRole('textbox', { name: 'Message' });
  const turns = [];
  for (const prompt of ['Reply with exactly one word: ready', 'Reply with exactly one word: again', 'Reply with exactly one word: third']) {
    await message.fill(prompt);
    const sent = Date.now();
    await message.press('Enter');
    // The first agent text in the newest turn.
    const bubble = page.locator('.message.assistant').last();
    await expect(bubble.locator('.content').first()).toBeVisible({ timeout: 90_000 });
    const first = Date.now() - sent;
    await expect(page.getByRole('button', { name: 'Send message' })).toBeVisible({ timeout: 90_000 });
    turns.push({ first, done: Date.now() - sent, text: (await bubble.locator('.content').last().textContent()).trim() });
  }
  console.log(`live: turns ${JSON.stringify(turns)}`);
  expect(turns[0].text.toLowerCase()).toContain('ready');

  await message.fill('Use the list_directory tool on "." and tell me how many entries it shows. Be brief.');
  await message.press('Enter');
  await expect(page.locator('.tool').first()).toBeVisible({ timeout: 90_000 });
  const approval = page.getByRole('group', { name: /^Approve / });
  if (await approval.isVisible().catch(() => false)) await approval.getByRole('button', { name: 'Allow once' }).click();
  await expect(page.getByRole('button', { name: 'Send message' })).toBeVisible({ timeout: 120_000 });
  console.log(`live: tool card ${(await page.locator('.tool').first().textContent()).replace(/\s+/g, ' ').slice(0, 160)}`);

  await message.fill('/cost');
  await message.press('Enter');
  const cost = page.locator('pre.command-output').last();
  await expect(cost).toContainText('total');
  console.log(`live: /cost ${(await cost.textContent()).replace(/\s+/g, ' ')}`);
  console.log(`live: header ${(await page.getByLabel('Model, context and cost').textContent()).replace(/\s+/g, ' ')}`);

  const panels = page.getByRole('complementary', { name: 'Memory, skills and MCP' });
  await panels.getByRole('tab', { name: 'Skills' }).click();
  await expect(panels.locator('.entry').first()).toBeVisible();
  console.log(`live: skills listed ${await panels.locator('.entry').count()}`);
});
