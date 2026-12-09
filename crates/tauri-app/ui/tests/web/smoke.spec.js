// The web dashboard end to end: the built UI served by the web server, the
// chat backend, the conversation hub and a scripted model.

import { expect, test } from '@playwright/test';

const TOKEN = 'smoke-token-0123456789';

test('without its token the dashboard says how to open it and runs nothing', async ({ page, request }) => {
  await page.goto('/');
  await expect(page.getByRole('alert')).toContainText('a valid token is required');
  const response = await request.post('/api/call', { data: { command: 'bootstrap', args: {} } });
  expect(response.status()).toBe(401);
});

test('a conversation streams, asks for approval, and is listed and resumed', async ({ page }) => {
  await page.goto(`/#token=${TOKEN}`);
  // The token leaves the address bar at once.
  await expect(page).toHaveURL(/\/$/);
  await expect(page.getByRole('heading', { name: 'Conversations' })).toBeVisible();
  const message = page.getByRole('textbox', { name: 'Message' });

  const sent = Date.now();
  await message.fill('hello there');
  await message.press('Enter');
  await expect(page.getByText('You said: hello there')).toBeVisible();
  console.log(`perf: web first turn visible ${Date.now() - sent} ms after Enter`);
  await expect(page.getByLabel('Model, context and cost')).toContainText('scripted-model');

  await message.fill('please delete the file');
  await message.press('Enter');
  const approval = page.getByRole('group', { name: 'Approve delete_file?' });
  await expect(approval).toBeVisible();
  await approval.getByRole('button', { name: 'Allow once' }).click();
  await expect(page.getByText('The file is handled.')).toBeVisible();
  await expect(approval).toContainText('Resolved: approved');

  await message.fill('/id');
  await message.press('Enter');
  await expect(page.locator('pre.command-output').last()).toContainText(/[0-9a-f-]{36}/);

  await page.reload();
  await expect(page.getByRole('button', { name: 'Open conversation: hello there' })).toBeVisible();
  await expect(page.getByText('You said: hello there')).toBeVisible();
});
