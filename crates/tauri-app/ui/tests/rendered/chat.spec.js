// The chat window's components in a real browser against a scripted chat
// backend: the `app_call` command of the desktop, with turn items sent on
// its channel as the backend sends them.

import AxeBuilder from '@axe-core/playwright';
import { expect, test } from '@playwright/test';

const PNG = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==',
  'base64',
);

async function installBackend(page, { setupComplete = true } = {}) {
  await page.addInitScript(({ complete }) => {
    window.__CALLS__ = [];
    const callbacks = new Map();
    let nextCallback = 1;
    let running = null;
    let jobList = [{ id: 'j1', name: 'Summarize the open issues', prompt: 'Summarize the open issues', schedule: 'every 2h', next_run: '2030-01-01T09:00:00Z', paused: false, last_run: null, last_status: null, deliver: null, run_count: 0 }];
    const T1 = '11111111-1111-4111-8111-111111111111';
    const T2 = '22222222-2222-4222-8222-222222222222';
    let header = { thread: T1, provider: 'anthropic', model: 'claude-haiku-5-5', tokens: 0, cost_usd: null, cost_estimated: false, prompt_tokens: 0, context_window: 200000, dry_run: false };
    let memory = [
      { id: 'aaaaaaaa-0000-4000-8000-000000000001', short_id: 'aaaaaaaa', section: 'profile', pinned: false, category: 'preference', content: 'Prefers short answers.', updated_at: '2026-12-08T10:00:00Z' },
      { id: 'bbbbbbbb-0000-4000-8000-000000000002', short_id: 'bbbbbbbb', section: 'project', pinned: true, category: 'fact', content: 'Tests run with make check.', updated_at: '2026-12-08T10:00:00Z' },
    ];
    let skills = [
      { name: 'release-notes', version: '1.0.0', description: 'Write release notes', scope: 'user', enabled: true, visible: true, trust: 'trusted', source: 'bundled', signer: 's', digest: 'd' },
      { name: 'triage', version: '0.2.0', description: 'Triage issues', scope: 'project', enabled: false, visible: true, trust: 'untrusted', source: 'agent_authored', signer: 's', digest: 'd' },
    ];
    let servers = [{ name: 'files', running: true, on_demand: false, restarts: 0, tools: ['read', 'list'], skipped: [], last_error: null }];
    const emit = items => {
      for (const message of items) callbacks.get(running.channel)({ index: running.index++, message });
    };
    const finish = (content, tokens) => {
      header = { ...header, tokens: header.tokens + tokens, cost_usd: 0.0123, cost_estimated: true, prompt_tokens: 24000 };
      running.resolve({ stop_reason: 'completed', content, usage: { tool_calls: 1, total_tokens: tokens }, receipt_id: 'receipt-9', header });
      running = null;
    };
    const approval = (id, rule) => ({
      request_id: id, thread_id: T1, turn_id: 'turn-x', created_at: '2026-12-08T10:00:00Z', timeout_ms: 600000, on_timeout: 'deny',
      body: { kind: 'tool_approval', call_id: 'call-1', tool: 'run_command', arguments_summary: 'cargo test', origin: null, session_rule: rule },
    });
    const backend = {
      bootstrap: () => ({
        surface: 'desktop', version: 'fixture', setup_complete: complete, provider: 'anthropic', model: 'claude-haiku-5-5',
        commands: [
          { usage: '/help', description: 'commands and keys' },
          { usage: '/model [PROVIDER:]MODEL [--save]', description: 'show the models, or switch this conversation (--save keeps it)' },
          { usage: '/cost', description: 'tokens and cost of this conversation (also /usage)' },
          { usage: '/clear', description: 'start a new conversation (also /new)' },
        ],
        image_types: ['image/png', 'image/jpeg'], max_images: 4, max_image_bytes: 5242880,
      }),
      sessions: () => [
        { thread: T1, title: 'fix the build', updated: '2026-12-08T10:00:00Z', when: 'today 10:00', current: false },
        { thread: T2, title: 'write release notes', updated: '2026-12-07T10:00:00Z', when: 'yesterday 10:00', current: false },
      ],
      open_session: args => ({
        thread: args.thread,
        history: args.thread === T2
          ? [{ role: 'user', content: 'write release notes' }, { role: 'assistant', content: 'Here are the notes.' }]
          : [{ role: 'user', content: 'fix the build' }, { role: 'assistant', content: 'The build is fixed.' }],
      }),
      header: () => header,
      new_session: () => ({ thread: '33333333-3333-4333-8333-333333333333', history: [] }),
      command: args => {
        if (args.line.startsWith('/model ')) {
          header = { ...header, model: args.line.split(' ')[1] };
          return { thread: args.thread, lines: [`Now using Anthropic (Claude) with ${args.line.split(' ')[1]} for this conversation.`], effect: null };
        }
        if (args.line === '/clear') return { thread: '44444444-4444-4444-8444-444444444444', lines: ['New conversation 4444.'], effect: { kind: 'switched', new: true, history: [] } };
        return { thread: args.thread, lines: ['  /help  commands and keys'], effect: null };
      },
      memory: () => memory,
      memory_pin: args => { memory = memory.map(entry => (entry.id === args.id ? { ...entry, pinned: true } : entry)); return 'Pinned: Prefers short answers.'; },
      memory_forget: args => { memory = memory.filter(entry => entry.id !== args.id); return 'Forgotten: Prefers short answers.'; },
      skills: () => skills,
      skill_set: args => { skills = skills.map(skill => (skill.name === args.name ? { ...skill, enabled: args.enabled } : skill)); return skills.find(skill => skill.name === args.name); },
      mcp: () => servers,
      mcp_add: args => { servers = [...servers, { name: args.name, running: false, on_demand: false, restarts: 0, tools: [], skipped: [], last_error: null }]; return { added: args.name, config_path: '/tmp/config.toml', status: null }; },
      steer: () => true,
      interrupt: () => {
        setTimeout(() => {
          emit([{ item: 'turn_completed', stop_reason: 'interrupted', content: '', usage: null, receipt_id: null }]);
          running.resolve({ stop_reason: 'interrupted', content: '', usage: null, receipt_id: null, header });
          running = null;
        }, 0);
        return true;
      },
      answer: args => {
        const decision = args.answer.decision;
        setTimeout(() => {
          emit([
            { item: 'server_request_resolved', request_id: args.request_id, resolution: decision === 'deny' ? 'denied' : 'approved' },
            { item: 'tool_call_completed', call_id: 'call-1', name: 'run_command', decision: decision === 'deny' ? 'denied_by_user' : 'allowed', duration_ms: 12, result_preview: 'test result: ok', arguments_digest: 'a', result_digest: 'r' },
            { item: 'agent_message', content: decision === 'deny' ? 'Skipped the tests.' : 'All tests pass.' },
          ]);
          finish(decision === 'deny' ? 'Skipped the tests.' : 'All tests pass.', 420);
        }, 0);
        return decision === 'deny' ? 'denied' : 'approved';
      },
      setup_catalog: () => ({
        provider: '', model: '', setup_complete: false, config_path: '/tmp/config.toml',
        providers: [
          { id: 'anthropic', name: 'Anthropic (Claude)', needs_key: true, takes_key: true, key_optional: false, local_url: null, default_model: 'claude-haiku-5-5', has_key: false },
          { id: 'local', name: 'Ollama', needs_key: false, takes_key: false, key_optional: true, local_url: 'http://localhost:11434', default_model: '', has_key: false },
        ],
      }),
      setup_save: args => ({ provider: args.provider, model: args.model ?? 'claude-haiku-5-5', tested_ms: 800, key_stored: 'the macOS Keychain', transcript: '' }),
      usage: () => ({ models: [{ provider: 'anthropic', model: 'claude-haiku-5-5', turns: 3, tokens: 1200, input_tokens: 1000, cached_tokens: 0, output_tokens: 200, cost_usd: 0.002, cost_estimated: true }], conversations: [], tokens: 1200, cost_usd: 0.002, cost_estimated: true }),
      jobs: () => ({ available: true, jobs: jobList, note: 'Jobs run while `starlings gateway` is running.' }),
      job_pause: args => { jobList = jobList.map(job => job.id === args.id ? { ...job, paused: true } : job); return 'Paused.'; },
      job_resume: args => { jobList = jobList.map(job => job.id === args.id ? { ...job, paused: false } : job); return 'Resumed.'; },
      job_remove: args => { jobList = jobList.filter(job => job.id !== args.id); return 'Removed.'; },
    };
    const turn = (args, channel) => new Promise(resolve => {
      running = { channel, index: 0, resolve };
      const rule = args.input.includes('session')
        ? { kind: 'command_prefix', suggested: 'cargo test' }
        : null;
      setTimeout(() => {
        if (args.input.startsWith('hold')) {
          emit([{ item: 'turn_started', mode: 'direct' }, { item: 'agent_message_delta', delta: 'Thinking about it' }]);
        } else if (args.input.startsWith('long')) {
          // One delta per macrotask, as a network stream delivers them.
          emit([{ item: 'turn_started', mode: 'direct' }]);
          const port = new MessageChannel();
          let index = 0;
          port.port1.onmessage = () => {
            if (index < 2000) {
              emit([{ item: 'agent_message_delta', delta: `token${index} ` }]);
              index += 1;
              port.port2.postMessage(0);
            } else {
              finish('long', 2000);
            }
          };
          port.port2.postMessage(0);
        } else if (args.input.startsWith('describe')) {
          emit([{ item: 'turn_started', mode: 'direct' }, { item: 'agent_message', content: 'A single pixel.' }]);
          finish('A single pixel.', 50);
        } else {
          emit([
            { item: 'turn_started', mode: 'direct' },
            { item: 'agent_message_delta', delta: 'Running the tests.' },
            { item: 'tool_call_started', call_id: 'call-1', name: 'run_command', arguments: '{"command":"cargo test"}', read_only: false },
            { item: 'server_request', request: approval('req-1', rule) },
          ]);
        }
      }, 0);
    });
    window.__TAURI_INTERNALS__ = {
      transformCallback(callback) { const id = nextCallback++; callbacks.set(id, callback); return id; },
      unregisterCallback(id) { callbacks.delete(id); },
      invoke(command, args = {}) {
        if (command !== 'app_call') return Promise.reject(new Error(`unexpected ${command}`));
        window.__CALLS__.push({ command: args.command, args: args.args });
        if (args.command === 'start_turn') return turn(args.args, args.onEvent.id);
        const handler = backend[args.command];
        if (!handler) return Promise.reject(new Error(`unexpected backend command ${args.command}`));
        return Promise.resolve(handler(args.args));
      },
    };
  }, { complete: setupComplete });
}

const calls = (page, command) =>
  page.evaluate(name => window.__CALLS__.filter(call => call.command === name).map(call => call.args), command);

async function axeClean(page) {
  const results = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze();
  expect(results.violations, JSON.stringify(results.violations, null, 2)).toEqual([]);
}

async function openChat(page) {
  await installBackend(page);
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Conversations' })).toBeVisible();
  // The newest conversation opens with its history.
  await expect(page.getByText('The build is fixed.')).toBeVisible();
  return page.getByRole('textbox', { name: 'Message' });
}

test('a turn streams, shows a live tool card and takes a one-click approval', async ({ page }) => {
  const message = await openChat(page);
  await message.fill('run the tests');
  await message.press('Enter');
  const approval = page.getByRole('group', { name: 'Approve run_command?' });
  await expect(approval).toContainText('cargo test');
  await expect(page.locator('.tool.running')).toContainText('run_command');
  await expect(page.getByRole('button', { name: 'Allow for this session' })).toHaveCount(0);
  await axeClean(page);
  await approval.getByRole('button', { name: 'Allow once' }).click();
  await expect(page.getByText('All tests pass.', { exact: true })).toBeVisible();
  await expect(page.locator('.tool.done')).toContainText('test result: ok');
  await expect(page.getByLabel('Model, context and cost')).toContainText('420 tokens · ≈$0.012');
  await expect(page.getByLabel('Model, context and cost')).toContainText('12% of 200k');
  const [answer] = await calls(page, 'answer');
  expect(answer).toEqual({ thread: '11111111-1111-4111-8111-111111111111', request_id: 'req-1', answer: { decision: 'approve' } });
});

test('allow for the session sends the suggested rule; deny sends a denial', async ({ page }) => {
  const message = await openChat(page);
  await message.fill('run the tests for the session');
  await message.press('Enter');
  await page.getByRole('button', { name: 'Allow for this session' }).click();
  await expect(page.getByText('All tests pass.', { exact: true })).toBeVisible();
  await message.fill('run the tests again');
  await message.press('Enter');
  await page.getByRole('button', { name: 'Deny' }).click();
  await expect(page.getByText('Skipped the tests.', { exact: true })).toBeVisible();
  const answers = await calls(page, 'answer');
  expect(answers.map(answer => answer.answer)).toEqual([
    { decision: 'approve_session', rule: { command_prefix: 'cargo test' } },
    { decision: 'deny', reason: null },
  ]);
});

test('a message sent while the turn runs steers it, and Stop ends it', async ({ page }) => {
  const message = await openChat(page);
  await message.fill('hold on');
  await message.press('Enter');
  await expect(page.getByText('Thinking about it')).toBeVisible();
  await message.fill('look at the tests instead');
  await message.press('Enter');
  await expect(page.getByText('Message queued for the running turn')).toBeVisible();
  await page.getByRole('button', { name: 'Stop' }).click();
  await expect(page.getByText('turn interrupted')).toBeVisible();
  expect((await calls(page, 'steer'))[0].text).toBe('look at the tests instead');
  expect(await calls(page, 'interrupt')).toHaveLength(1);
});

test('the command palette and inline suggestions run the terminal commands', async ({ page }) => {
  const message = await openChat(page);
  await page.keyboard.press('Control+k');
  const palette = page.getByRole('dialog', { name: 'Commands' });
  await expect(palette).toBeVisible();
  await axeClean(page);
  await page.getByRole('combobox', { name: 'Search commands' }).fill('mod');
  await page.keyboard.press('Enter');
  await expect(palette).toHaveCount(0);
  await expect(message).toHaveValue('/model ');
  await message.pressSequentially('claude-sonnet-5');
  await message.press('Enter');
  await expect(page.getByText('Now using Anthropic (Claude) with claude-sonnet-5')).toBeVisible();
  await expect(page.getByLabel('Model, context and cost')).toContainText('claude-sonnet-5');

  await message.fill('/co');
  await expect(page.getByRole('listbox', { name: 'Matching commands' })).toContainText('/cost');
  await message.press('Tab');
  await expect(message).toHaveValue('/cost');
  const commands = await calls(page, 'command');
  expect(commands[0].line).toBe('/model claude-sonnet-5');

  await message.fill('/clear');
  await message.press('Enter');
  await expect(page.getByText('New conversation 4444.')).toBeVisible();
  await expect(page.getByText('The build is fixed.')).toHaveCount(0);
});

test('conversations are listed and resumed', async ({ page }) => {
  await openChat(page);
  await page.getByRole('button', { name: 'Open conversation: write release notes' }).click();
  await expect(page.getByText('Here are the notes.')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Open conversation: write release notes' })).toHaveAttribute('aria-current', 'true');
  await page.getByRole('button', { name: 'New', exact: true }).click();
  await expect(page.getByText('Ask anything.')).toBeVisible();
});

test('memory, skills and MCP panels list, change and add', async ({ page }) => {
  await openChat(page);
  const panels = page.getByRole('complementary', { name: 'Memory, skills and MCP' });
  await expect(panels.getByText('Prefers short answers.')).toBeVisible();
  await panels.getByRole('button', { name: 'Pin memory aaaaaaaa' }).click();
  await expect(panels.getByText('Pinned: Prefers short answers.')).toBeVisible();
  await panels.getByRole('button', { name: 'Forget memory aaaaaaaa' }).click();
  await panels.getByRole('button', { name: 'Confirm forget memory aaaaaaaa' }).click();
  await expect(panels.getByText('Prefers short answers.', { exact: true })).toHaveCount(0);
  await axeClean(page);

  await panels.getByRole('tab', { name: 'Skills' }).click();
  await expect(panels.getByText('release-notes')).toBeVisible();
  await expect(panels.getByText('starter')).toBeVisible();
  await expect(panels.getByText('agent-written')).toBeVisible();
  await panels.getByRole('checkbox', { name: 'Enable skill triage' }).check();
  await expect(panels.getByRole('status').filter({ hasText: 'triage enabled' }).first()).toBeVisible();
  await axeClean(page);

  await panels.getByRole('tab', { name: 'MCP' }).click();
  await expect(panels.getByText('files')).toBeVisible();
  await panels.getByRole('textbox', { name: 'Name' }).fill('docs');
  await panels.getByRole('textbox', { name: /URL, or the command/ }).fill('https://mcp.example.com/mcp');
  await panels.getByRole('button', { name: 'Add server' }).click();
  await expect(panels.getByText('Added docs to /tmp/config.toml')).toBeVisible();
  await axeClean(page);
  expect(await calls(page, 'mcp_add')).toEqual([{ name: 'docs', url: 'https://mcp.example.com/mcp', command: null }]);
  expect((await calls(page, 'skill_set'))[0]).toMatchObject({ name: 'triage', enabled: true });
});

test('an attached image goes with the turn and other files are refused', async ({ page }) => {
  const message = await openChat(page);
  const file = page.locator('input[type=file]');
  await file.setInputFiles([
    { name: 'pixel.png', mimeType: 'image/png', buffer: PNG },
    { name: 'notes.txt', mimeType: 'text/plain', buffer: Buffer.from('x') },
  ]);
  await expect(page.getByRole('img', { name: 'pixel.png' })).toBeVisible();
  await expect(page.getByText('notes.txt: not image/png, image/jpeg')).toBeVisible();
  await message.fill('describe this');
  await message.press('Enter');
  await expect(page.getByText('A single pixel.')).toBeVisible();
  await expect(page.getByRole('img', { name: 'Attached image 1' })).toBeVisible();
  const [turn] = await calls(page, 'start_turn');
  expect(turn.images).toEqual([{ media_type: 'image/png', data: PNG.toString('base64') }]);
});

test('an image dragged onto the conversation is attached', async ({ page }) => {
  await openChat(page);
  const transfer = await page.evaluateHandle(bytes => {
    const data = new DataTransfer();
    data.items.add(new File([new Uint8Array(bytes)], 'dropped.png', { type: 'image/png' }));
    return data;
  }, [...PNG]);
  const conversation = page.getByRole('region', { name: 'Conversation', exact: true });
  await conversation.dispatchEvent('dragover', { dataTransfer: transfer });
  await conversation.dispatchEvent('drop', { dataTransfer: transfer });
  await expect(page.getByRole('img', { name: 'dropped.png' })).toBeVisible();
});

test('first run opens the setup flow and then the chat', async ({ page }) => {
  await installBackend(page, { setupComplete: false });
  await page.goto('/');
  const dialog = page.getByRole('dialog', { name: 'Welcome to Starlings' });
  await expect(dialog).toBeVisible();
  const save = page.getByRole('button', { name: /Save & Continue/ });
  await expect(save).toBeDisabled();
  await page.getByLabel('API key').fill('sk-test');
  await page.getByLabel('Model').fill('claude-haiku-5-5');
  await axeClean(page);
  await save.click();
  await expect(page.getByRole('heading', { name: "You're all set!" })).toBeVisible();
  await expect(page.getByText('The key is kept in the macOS Keychain.')).toBeVisible();
  await page.getByRole('button', { name: 'Start chatting' }).click();
  await expect(page.getByRole('heading', { name: 'Conversations' })).toBeVisible();
  expect(await calls(page, 'setup_save')).toEqual([
    { provider: 'anthropic', model: 'claude-haiku-5-5', base_url: null, api_key: 'sk-test', test: true },
  ]);
  // The key never comes back into the page.
  await expect(page.getByLabel('API key')).toHaveCount(0);
});

test('usage, jobs and a narrow window', async ({ page }) => {
  await openChat(page);
  await axeClean(page);
  await page.getByRole('button', { name: 'Usage', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Usage and cost' })).toBeVisible();
  await expect(page.getByRole('cell', { name: 'claude-haiku-5-5' })).toBeVisible();
  await axeClean(page);
  await page.getByRole('button', { name: 'Jobs', exact: true }).click();
  await expect(page.getByText('Summarize the open issues')).toBeVisible();
  await expect(page.getByText('every 2h · next 2030-01-01T09:00:00Z')).toBeVisible();
  await axeClean(page);
  await page.getByRole('button', { name: 'Pause job j1' }).click();
  await expect(page.getByText('every 2h · paused')).toBeVisible();
  await page.getByRole('button', { name: 'Resume job j1' }).click();
  await page.getByRole('button', { name: 'Remove job j1' }).click();
  await expect(page.getByText('No scheduled jobs.')).toBeVisible();
  await page.getByRole('button', { name: 'Chat', exact: true }).click();
  await page.setViewportSize({ width: 320, height: 800 });
  await expect(page.getByRole('heading', { name: 'Conversations' })).toBeVisible();
  const width = await page.evaluate(() => [window.innerWidth, document.documentElement.scrollWidth]);
  expect(width[1]).toBeLessThanOrEqual(width[0]);
});

// Frame cost on a long answer: 2,000 deltas, one per macrotask. The view
// applies what arrived once per frame. Prints one `perf:` line.
test('a long streamed answer renders in few frames', async ({ page }) => {
  const message = await openChat(page);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Performance.enable');
  const metrics = async () => Object.fromEntries((await cdp.send('Performance.getMetrics')).metrics.map(m => [m.name, m.value]));
  await page.evaluate(() => {
    window.__longTasks = [];
    new PerformanceObserver(list => window.__longTasks.push(...list.getEntries().map(entry => entry.duration)))
      .observe({ type: 'longtask' });
  });
  const before = await metrics();
  const started = Date.now();
  await message.fill('long answer');
  await message.press('Enter');
  await expect(page.getByText(/token1999/)).toBeVisible({ timeout: 60_000 });
  const elapsed = Date.now() - started;
  const after = await metrics();
  const longTasks = await page.evaluate(() => window.__longTasks);
  const worst = longTasks.length ? Math.max(...longTasks) : 0;
  console.log(`perf: chat window, 2000 streamed deltas visible in ${elapsed} ms; layouts ${after.LayoutCount - before.LayoutCount}, style recalcs ${after.RecalcStyleCount - before.RecalcStyleCount}, script ${((after.ScriptDuration - before.ScriptDuration) * 1000).toFixed(0)} ms, task ${((after.TaskDuration - before.TaskDuration) * 1000).toFixed(0)} ms; long tasks ${longTasks.length}, worst ${worst.toFixed(0)} ms`);
  expect(worst).toBeLessThan(100);
});
