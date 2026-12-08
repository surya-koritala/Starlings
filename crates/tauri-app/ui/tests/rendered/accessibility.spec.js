import AxeBuilder from '@axe-core/playwright';
import { expect, test } from '@playwright/test';

const operatorView = {
  scope: 'system',
  consistency: 'atomic',
  kernel_version: 'agent-kernel/1.0.0',
  protocol_version: 1,
  captured_at: '2026-07-28T20:00:00Z',
  reconnect_generation: 0,
  total_visible_agents: 1,
  agents_truncated: false,
  warnings: [],
  agents: [
    {
      id: 'agent-1',
      name: 'Research agent',
      state: 'Running',
      scheduler_state: 'Ready',
      sandbox_active: true,
      priority: 5,
      checkpoint_count: 2,
      context_active_tokens: 128,
      context_budget_tokens: 4096,
      stored_spill_bytes: 0,
      namespace_count: 1,
      capabilities: ['web.read'],
      gate: { allowed: 4, denied: 1, audited: 5 },
      cgroup: null,
    },
  ],
  providers: [
    {
      id: 'provider-1',
      name: 'Local fixture',
      provider_type: 'local',
      api_family: 'openai-compatible',
      available: true,
      circuit_open: false,
      probe_timed_out: false,
      probe_duration_ms: 12,
      consecutive_failures: 0,
    },
  ],
  packages: [],
  installed_packages: [
    {
      name: 'reviewer',
      version: '2.0.0',
      digest: 'a'.repeat(64),
      publisher: 'fixture-publisher',
      description: 'Signed review agent',
      installed_at: '2026-07-28T19:45:00Z',
      lock_package_count: 1,
    },
  ],
  services: [
    {
      name: 'research-worker',
      state: 'Running',
      agent_id: 'agent-1',
      restart_count: 1,
      desired_running: true,
      ready: true,
      healthy: true,
      restart_exhausted: false,
      last_failure: null,
      next_restart_at: null,
      last_transition_at: '2026-07-28T19:55:00Z',
    },
  ],
  tunables: [
    {
      name: 'kernel.max_agents',
      value: 10,
      revision: 3,
      minimum: 0,
      maximum: 1000000,
      persisted: true,
      updated_at: '2026-07-28T19:50:00Z',
      updated_by: 'fixture-operator',
      description: 'Maximum durable agent identities admitted by this node.',
    },
  ],
  scoped_gate: { allowed: 4, denied: 1, audited: 5 },
  metrics: { tokens_consumed: 128, api_calls_made: 3 },
};

const checkpoints = [
  {
    id: '11111111-2222-4333-8444-555555555555',
    agent_id: 'agent-1',
    version: 1,
    provider_id: 'provider-1',
    model_id: 'fixture-model',
    created_at: '2026-07-28T19:00:00Z',
    expires_at: '2026-07-29T19:00:00Z',
  },
];

const serviceHistory = [
  {
    id: 1,
    name: 'research-worker',
    event: 'started',
    state: 'Running',
    agent_id: 'agent-1',
    reason: null,
    created_at: '2026-07-28T19:55:00Z',
  },
];

const tunableAudit = [
  {
    id: 2,
    name: 'kernel.max_agents',
    revision: 3,
    previous_value: 5,
    requested_value: 10,
    effective_value: 10,
    action: 'set',
    outcome: 'applied',
    actor: 'fixture-operator',
    reason: null,
    created_at: '2026-07-28T19:50:00Z',
  },
];

const systemAudit = {
  node_control: [
    {
      generation: 2,
      previous: 'active',
      current: 'draining',
      actor: 'fixture-system-operator',
      reason: 'drain for maintenance',
      changed_at: '2026-07-28T19:40:00Z',
    },
  ],
  cluster_membership: [],
  cluster_certificate_rollout: null,
  warnings: [
    'Certificate-rollout audit is unavailable: requires the replicated cluster_raft authority',
  ],
};

async function installTauriFixture(page, { setupComplete = true } = {}) {
  await page.addInitScript(
    ({
      complete,
      snapshot,
      checkpointFixtures,
      serviceHistoryFixtures,
      tunableAuditFixtures,
      systemAuditFixture,
    }) => {
      const config = {
        setup_complete: complete,
        llm_provider: 'azure-openai',
        configured_providers: ['azure-openai'],
        credential_store_available: true,
        azure_endpoint: 'https://fixture.invalid',
        azure_deployment: 'fixture-model',
        local_endpoint: 'http://127.0.0.1:11434',
        data_dir: '/tmp/fixture',
      };

      window.__TAURI_CALLS__ = [];
      // A scripted conversation: `start_turn` sends the first stage of items
      // on its channel; each answer sends the next; the last answer ends the
      // turn with `outcome`.
      const callbacks = new Map();
      let nextCallback = 1;
      const tool = (id, tool, args) => ({
        request_id: id, thread_id: 'agent-1', turn_id: 'turn', created_at: '2026-07-28T20:00:00Z',
        timeout_ms: 600000, on_timeout: 'deny',
        body: {
          kind: 'tool_approval', call_id: 'call-1', tool, arguments_summary: args,
          arguments_digest: 'd', policy: 'user',
          session_rule: { kind: 'exact_arguments', suggested: [] },
        },
      });
      const plan = (id, version) => ({
        request_id: id, thread_id: 'agent-1', turn_id: 'turn', created_at: '2026-07-28T20:00:00Z',
        timeout_ms: 600000, on_timeout: 'leave_pending',
        body: {
          kind: 'plan_approval', plan_version: version, digest: `digest-${version}`,
          prompt: `Approve plan version ${version}?`,
          report: {
            plan_version: version, found: 'the workspace has no notes', proposal: 'write notes.txt',
            findings: [{ summary: 'notes.txt is missing' }],
            steps: [{ id: 's1', title: 'write the note', kind: 'changing' }],
            will_change: ['notes.txt'], will_not_do: [], open_risks: [], problems: [],
          },
        },
      });
      const scripts = {
        direct: {
          stages: [
            [
              { item: 'turn_started', mode: 'direct' },
              { item: 'tool_call_started', call_id: 'call-1', name: 'delete_file', arguments: '{"path":"victim.txt"}', read_only: false },
              { item: 'server_request', request: tool('req-1', 'delete_file', '{"path":"victim.txt"}') },
            ],
            [
              { item: 'server_request_resolved', request_id: 'req-1', resolution: 'approved' },
              { item: 'tool_call_completed', call_id: 'call-1', name: 'delete_file', decision: 'allowed', duration_ms: 4, result_preview: '{"deleted":true}', arguments_digest: 'a', result_digest: 'r' },
              { item: 'agent_message', content: 'Deleted victim.txt.' },
            ],
          ],
          outcome: { stop_reason: 'completed', content: 'Deleted victim.txt.', usage: { tool_calls: 1, total_tokens: 42 }, receipt_id: 'receipt-1' },
        },
        orchestrate: {
          stages: [
            [
              { item: 'turn_started', mode: 'orchestrate' },
              { item: 'subagent_started', step_id: 'r1', role: 'explorer', agent_id: 'agent-2', read_only: true },
              { item: 'subagent_finished', step_id: 'r1', role: 'explorer', status: 'done', summary: 'no notes yet', tool_calls: 1, tokens: 10 },
              { item: 'server_request', request: plan('req-2', 1) },
            ],
            [
              { item: 'server_request_resolved', request_id: 'req-2', resolution: 'changes_requested' },
              { item: 'server_request', request: plan('req-3', 2) },
            ],
            [
              { item: 'server_request_resolved', request_id: 'req-3', resolution: 'approved' },
              { item: 'plan_approved', plan_version: 2, automatic: false },
              { item: 'agent_message', content: '== Final report ==' },
            ],
          ],
          outcome: { stop_reason: 'completed', content: '== Final report ==', usage: { tool_calls: 2, total_tokens: 90 }, receipt_id: null },
        },
        auto: {
          stages: [
            [
              { item: 'turn_started', mode: 'auto' },
              {
                item: 'server_request',
                request: {
                  request_id: 'req-4', thread_id: 'agent-1', turn_id: 'turn', created_at: '2026-07-28T20:00:00Z',
                  timeout_ms: 600000, on_timeout: 'proceed_unanswered',
                  body: { kind: 'user_question', question: 'Which file should hold the note?', choices: ['notes.txt', 'NOTES.md'] },
                },
              },
            ],
            [
              { item: 'server_request_resolved', request_id: 'req-4', resolution: 'answered' },
              { item: 'agent_message', content: 'Using NOTES.md.' },
            ],
          ],
          outcome: { stop_reason: 'completed', content: 'Using NOTES.md.', usage: { tool_calls: 0, total_tokens: 12 }, receipt_id: null },
        },
      };
      let running = null;
      const send = items => {
        for (const message of items) {
          callbacks.get(running.channel)({ index: running.index++, message });
        }
      };
      window.__TAURI_INTERNALS__ = {
        transformCallback(callback) {
          const id = nextCallback++;
          callbacks.set(id, callback);
          return id;
        },
        unregisterCallback(id) {
          callbacks.delete(id);
        },
        invoke(command, args = {}) {
          window.__TAURI_CALLS__.push({ command, args });
          if (command === 'start_turn') {
            const script = scripts[args.mode];
            return new Promise(resolve => {
              running = { script, stage: 0, index: 0, channel: args.onItem.id, resolve };
              setTimeout(() => send(script.stages[0]), 0);
            });
          }
          if (command === 'answer_server_request') {
            const turn = running;
            turn.stage += 1;
            setTimeout(() => {
              send(turn.script.stages[turn.stage]);
              if (turn.stage === turn.script.stages.length - 1) turn.resolve(turn.script.outcome);
            }, 0);
            return Promise.resolve(args.answer.decision === 'approve' ? 'approved' : 'changes_requested');
          }
          if (command === 'list_thread_files') {
            return Promise.resolve([{ name: 'plan.md', version: 2, digest: 'p', updated_at: '2026-07-28T20:00:00Z' }]);
          }
          if (command === 'read_thread_file') {
            return Promise.resolve({
              file: { name: 'plan.md', version: 2, digest: 'p', updated_at: '2026-07-28T20:00:00Z' },
              content: '# Plan\n\n- s1 write the note',
            });
          }
          if (command === 'app_call') {
            const answers = {
              bootstrap: {
                surface: 'desktop', version: 'fixture', setup_complete: complete, provider: 'anthropic', model: 'claude-haiku-5-5',
                commands: [{ usage: '/help', description: 'commands and keys' }, { usage: '/model [PROVIDER:]MODEL [--save]', description: 'show the models, or switch' }],
                image_types: ['image/png'], max_images: 4, max_image_bytes: 5242880,
              },
              sessions: [],
              usage: { models: [], conversations: [], tokens: 0, cost_usd: null, cost_estimated: false },
              jobs: { available: false, jobs: [], note: 'Scheduled jobs are not part of this build yet.' },
              mcp: [],
              setup_catalog: {
                provider: 'anthropic', model: '', setup_complete: complete, config_path: '/tmp/fixture/config.toml',
                providers: [
                  { id: 'anthropic', name: 'Anthropic (Claude)', needs_key: true, takes_key: true, key_optional: false, local_url: null, default_model: 'claude-haiku-5-5', has_key: true },
                  { id: 'local', name: 'Ollama', needs_key: false, takes_key: false, key_optional: true, local_url: 'http://localhost:11434', default_model: '', has_key: false },
                ],
              },
            };
            if (args.command in answers) return Promise.resolve(answers[args.command]);
            return Promise.reject(new Error(`Unexpected rendered-test backend command: ${args.command}`));
          }
          if (command === 'load_config') return Promise.resolve(config);
          if (command === 'get_operator_view') return Promise.resolve(snapshot);
          if (command === 'list_checkpoints') return Promise.resolve(checkpointFixtures);
          if (command === 'resume_checkpoint') {
            return Promise.resolve({ state: 'Running', output: null });
          }
          if (command === 'delete_checkpoint') return Promise.resolve(true);
          if (command === 'service_history') {
            return Promise.resolve(serviceHistoryFixtures);
          }
          if (command === 'operator_tunable_audit') {
            return Promise.resolve(tunableAuditFixtures);
          }
          if (command === 'get_system_audit') {
            return Promise.resolve(systemAuditFixture);
          }
          if (command === 'set_operator_tunable') {
            return Promise.resolve({
              ...snapshot.tunables[0],
              value: 11,
              revision: 4,
            });
          }
          if (command === 'rollback_operator_tunable') {
            return Promise.resolve({
              ...snapshot.tunables[0],
              value: 5,
              revision: 4,
            });
          }
          if (command === 'install_package') {
            return Promise.resolve(snapshot.installed_packages[0]);
          }
          if (command === 'run_installed_package') {
            return Promise.resolve('fixture-package-agent');
          }
          if (command === 'rollback_installed_package') {
            return Promise.resolve({
              ...snapshot.installed_packages[0],
              version: '1.0.0',
              digest: 'b'.repeat(64),
            });
          }
          if (command === 'remove_installed_package') return Promise.resolve();
          if (command === 'start_service' || command === 'stop_service' || command === 'restart_service') {
            return Promise.resolve({
              ...snapshot.services[0],
              state: command === 'stop_service' ? 'Inactive' : 'Running',
            });
          }
          if (command === 'check_for_update') {
            return Promise.resolve({
              current_version: '0.3.0',
              version: '0.4.0',
              target: 'darwin-x86_64-app',
              published_at: '2026-07-28T20:00:00Z',
              notes: 'Signed updater fixture',
            });
          }
          if (command === 'install_update') {
            window.__StarlingsRenderedTestCalls ??= [];
            window.__StarlingsRenderedTestCalls.push({ command, args });
            return Promise.resolve();
          }
          return Promise.reject(new Error(`Unexpected rendered-test command: ${command}`));
        },
      };
    },
    {
      complete: setupComplete,
      snapshot: operatorView,
      checkpointFixtures: checkpoints,
      serviceHistoryFixtures: serviceHistory,
      tunableAuditFixtures: tunableAudit,
      systemAuditFixture: systemAudit,
    },
  );
}

// The window opens on the chat; the operator views are one click away.
async function openDashboard(page) {
  await page.goto('/');
  await page.getByRole('button', { name: 'Dashboard' }).click();
}

async function expectWcagAxeClean(page) {
  const results = await new AxeBuilder({ page })
    .withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'])
    .analyze();

  expect(results.violations, JSON.stringify(results.violations, null, 2)).toEqual([]);
}

test('production dashboard, status, and settings views pass rendered WCAG checks', async ({ page }) => {
  await installTauriFixture(page);
  await openDashboard(page);

  await expect(page.getByRole('heading', { name: 'Starlings' })).toBeVisible();
  await expectWcagAxeClean(page);

  await page.getByRole('button', { name: 'Agent status' }).click();
  await expect(page.getByRole('heading', { name: 'Operations' })).toBeVisible();
  await expectWcagAxeClean(page);

  await page.getByRole('button', { name: 'Settings' }).click();
  await expect(page.getByRole('heading', { name: 'Settings' })).toBeVisible();
  await expectWcagAxeClean(page);

  await page.getByRole('button', { name: 'Check for updates' }).click();
  await expect(page.getByText('Signed update 0.4.0 is available')).toBeVisible();
  await page.getByRole('button', { name: 'Review install 0.4.0' }).click();
  await expect(page.getByRole('heading', { name: 'Confirm update 0.4.0' })).toBeVisible();
  await expectWcagAxeClean(page);
  await page.getByRole('button', { name: 'Confirm install 0.4.0' }).click();
  await expect(page.getByText('Signed update 0.4.0 installed')).toBeVisible();
  expect(
    await page.evaluate(() => window.__StarlingsRenderedTestCalls),
  ).toEqual([{ command: 'install_update', args: { expectedVersion: '0.4.0' } }]);
});

test('skip link and primary navigation are keyboard operable with visible focus', async ({ page }) => {
  await installTauriFixture(page);
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Conversations' })).toBeVisible();

  await page.keyboard.press('Tab');
  const skipLink = page.getByRole('link', { name: 'Skip to main content' });
  await expect(skipLink).toBeFocused();
  await expect(skipLink).toHaveCSS('outline-style', 'solid');

  await page.keyboard.press('Enter');
  await expect(page.locator('#main-content')).toBeFocused();

  await page.reload();
  await expect(page.getByRole('heading', { name: 'Conversations' })).toBeVisible();
  await page.keyboard.press('Tab');
  await expect(skipLink).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(page.getByRole('button', { name: 'Chat', exact: true })).toBeFocused();
});

test('setup dialog is named, axe-clean, and contains keyboard focus', async ({ page }) => {
  await installTauriFixture(page, { setupComplete: false });
  await page.goto('/');

  const dialog = page.getByRole('dialog', { name: 'Welcome to Starlings' });
  await expect(dialog).toBeVisible();
  const provider = page.getByRole('combobox', { name: 'Provider', exact: true });
  const continueButton = page.getByRole('button', { name: /Save & Continue/ });
  await expect(provider).toBeFocused();
  await expectWcagAxeClean(page);

  await page.keyboard.press('Shift+Tab');
  await expect(continueButton).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(provider).toBeFocused();
});

test('dashboard reflows at a 320 CSS-pixel viewport without page-level horizontal scrolling', async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 800 });
  await installTauriFixture(page);
  await openDashboard(page);
  await expect(page.getByRole('heading', { name: 'Starlings' })).toBeVisible();

  const dimensions = await page.evaluate(() => ({
    viewport: window.innerWidth,
    document: document.documentElement.scrollWidth,
  }));
  expect(dimensions.document).toBeLessThanOrEqual(dimensions.viewport);
});

test('reduced-motion preference suppresses nonessential transitions', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await installTauriFixture(page);
  await openDashboard(page);
  const agentCard = page.getByRole('button', { name: /Open Research agent/ });
  await expect(agentCard).toBeVisible();

  const durations = await agentCard.evaluate(element => {
    const style = getComputedStyle(element);
    return {
      animation: style.animationDuration,
      transition: style.transitionDuration,
    };
  });
  const durationSeconds = value => Math.max(...value.split(',').map(Number.parseFloat));
  expect(durationSeconds(durations.animation)).toBeLessThanOrEqual(0.00001);
  expect(durationSeconds(durations.transition)).toBeLessThanOrEqual(0.00001);
});

test('checkpoint controls are axe-clean and require exact-target deletion confirmation', async ({ page }) => {
  await installTauriFixture(page);
  await openDashboard(page);
  await page.getByRole('button', { name: /Open Research agent/ }).click();

  await expect(
    page.getByRole('heading', { name: 'Generation checkpoints' }),
  ).toBeVisible();
  await expect(
    page.getByText('11111111-2222-4333-8444-555555555555', { exact: true }),
  ).toBeVisible();
  await expectWcagAxeClean(page);

  await page.getByRole('button', { name: 'Delete', exact: true }).click();
  const confirmation = page.getByRole('group', {
    name: 'Confirm permanent checkpoint deletion',
  });
  await expect(confirmation).toBeVisible();
  const permanentDelete = page.getByRole('button', {
    name: 'Permanently delete',
  });
  await expect(permanentDelete).toBeDisabled();
  await page
    .getByRole('textbox', { name: 'Exact checkpoint ID' })
    .fill('11111111-2222-4333-8444-555555555555');
  await expect(permanentDelete).toBeEnabled();
  await expectWcagAxeClean(page);
});

test('service controls freeze the target and require exact-name confirmation', async ({ page }) => {
  await installTauriFixture(page);
  await openDashboard(page);
  await page.getByRole('button', { name: 'Agent status' }).click();

  await expect(page.getByRole('heading', { name: 'Services' })).toBeVisible();
  await page.getByRole('button', { name: 'Stop', exact: true }).click();
  const confirmation = page.getByRole('group', {
    name: 'Confirm service stop',
  });
  await expect(confirmation).toContainText('research-worker');
  await expect(confirmation).toContainText('may block dependent services');

  const confirmStop = page.getByRole('button', { name: 'Confirm stop' });
  await expect(confirmStop).toBeDisabled();
  await page
    .getByRole('textbox', { name: 'Exact service name' })
    .fill('research-worker');
  await expect(confirmStop).toBeEnabled();
  await expectWcagAxeClean(page);

  await page.getByRole('button', { name: 'Cancel' }).click();
  await page
    .getByRole('button', { name: 'View history for research-worker' })
    .click();
  await expect(
    page.getByRole('heading', { name: 'Service history: research-worker' }),
  ).toBeVisible();
  await expect(page.getByText('started', { exact: true })).toBeVisible();
  await expectWcagAxeClean(page);
});

test('tunable controls freeze revisions, bound updates, and require exact rollback targets', async ({ page }) => {
  await installTauriFixture(page);
  await openDashboard(page);
  await page.getByRole('button', { name: 'Agent status' }).click();

  await expect(page.getByRole('heading', { name: 'Operator tunables' })).toBeVisible();
  await page.getByRole('button', { name: 'Set value: kernel.max_agents' }).click();
  const setControl = page.getByRole('group', { name: 'Set kernel.max_agents' });
  await expect(setControl).toContainText('revision 3');
  await expect(setControl).toContainText('another operator changes the revision first');
  const confirmSet = page.getByRole('button', { name: 'Confirm set' });
  await page.getByRole('textbox', { name: /New value/ }).fill('1000001');
  await expect(confirmSet).toBeDisabled();
  await page.getByRole('textbox', { name: /New value/ }).fill('11');
  await expect(confirmSet).toBeEnabled();
  await expectWcagAxeClean(page);
  await page.getByRole('button', { name: 'Cancel tunable change' }).click();

  await page.getByRole('button', { name: 'Rollback kernel.max_agents' }).click();
  const rollbackControl = page.getByRole('group', {
    name: 'Rollback kernel.max_agents',
  });
  await expect(rollbackControl).toContainText('revision 3');
  const confirmRollback = page.getByRole('button', { name: 'Confirm rollback' });
  await expect(confirmRollback).toBeDisabled();
  await page
    .getByRole('textbox', { name: 'Target revision|exact tunable name' })
    .fill('1|kernel.max_agents');
  await expect(confirmRollback).toBeEnabled();
  await expectWcagAxeClean(page);
  await page.getByRole('button', { name: 'Cancel tunable change' }).click();

  await page.getByRole('button', { name: 'View audit for kernel.max_agents' }).click();
  await expect(
    page.getByRole('heading', { name: 'Tunable audit: kernel.max_agents' }),
  ).toBeVisible();
  await expect(page.getByText('fixture-operator', { exact: true })).toBeVisible();
  await expectWcagAxeClean(page);
});

test('system audit is axe-clean and exposes standalone partial state without fake emptiness', async ({ page }) => {
  await installTauriFixture(page);
  await openDashboard(page);
  await page.getByRole('button', { name: 'Agent status' }).click();

  await page.getByRole('button', { name: 'Load system audit' }).click();
  await expect(
    page.getByRole('heading', { name: 'Node-control history' }),
  ).toBeVisible();
  await expect(page.getByText('drain for maintenance', { exact: true })).toBeVisible();
  await expect(
    page.getByText('Certificate-rollout history requires replicated cluster authority. No empty history has been assumed.'),
  ).toBeVisible();
  await expect(
    page.getByRole('status').filter({ hasText: 'Certificate-rollout audit is unavailable' }),
  ).toBeVisible();
  await expectWcagAxeClean(page);

  const call = await page.evaluate(() =>
    window.__TAURI_CALLS__.find(entry => entry.command === 'get_system_audit'),
  );
  expect(call.args).toEqual({ limit: 50 });
});

test('signed package controls are axe-clean and submit the frozen version and digest', async ({ page }) => {
  await installTauriFixture(page);
  await openDashboard(page);
  await page.getByRole('button', { name: 'Agent status' }).click();

  await expect(
    page.getByRole('heading', { name: 'Installed signed packages' }),
  ).toBeVisible();
  await expect(page.getByText('fixture-publisher', { exact: true })).toBeVisible();
  await expectWcagAxeClean(page);

  await page.getByRole('button', { name: 'Rollback reviewer 2.0.0' }).click();
  const rollback = page.getByRole('group', {
    name: 'Rollback reviewer 2.0.0',
  });
  await expect(rollback).toContainText('a'.repeat(64));
  await expect(rollback).toContainText('rejects a concurrent change');
  const confirm = page.getByRole('button', { name: 'Confirm rollback' });
  await expect(confirm).toBeDisabled();
  await page
    .getByRole('textbox', { name: 'Version|exact package name' })
    .fill('2.0.0|reviewer');
  await expect(confirm).toBeEnabled();
  await expectWcagAxeClean(page);
  await confirm.click();

  await expect(
    page.getByText('Rolled back reviewer to 1.0.0.', { exact: true }),
  ).toBeVisible();
  const mutation = await page.evaluate(() =>
    window.__TAURI_CALLS__.find(call =>
      call.command === 'rollback_installed_package'
    ),
  );
  expect(mutation.args).toEqual({
    packageName: 'reviewer',
    expectedVersion: '2.0.0',
    expectedDigest: 'a'.repeat(64),
    confirmPackageTarget: '2.0.0|reviewer',
  });
});

test('a turn asks for tool approval, plan approval and a question in the chat view and sends exact answers', async ({ page }) => {
  await installTauriFixture(page);
  await openDashboard(page);
  await page.getByRole('button', { name: /Open Research agent/ }).click();
  const message = page.getByRole('textbox', { name: 'Message to the selected agent' });
  const answers = () => page.evaluate(() =>
    window.__TAURI_CALLS__
      .filter(call => call.command === 'answer_server_request')
      .map(call => call.args),
  );

  await message.fill('clean up');
  await message.press('Enter');
  const approval = page.getByRole('group', { name: 'Approve delete_file?' });
  await expect(approval).toContainText('{"path":"victim.txt"}');
  await expect(page.getByRole('button', { name: 'Interrupt turn' })).toBeEnabled();
  await expectWcagAxeClean(page);
  await approval.getByRole('button', { name: 'Allow once' }).click();
  await expect(page.getByText('Deleted victim.txt.', { exact: true })).toBeVisible();
  await expect(approval).toContainText('Resolved: approved');
  await expect(page.getByText('receipt-1')).toBeVisible();
  expect(await answers()).toEqual([
    { threadId: 'agent-1', requestId: 'req-1', answer: { decision: 'approve' } },
  ]);
  const start = await page.evaluate(() => {
    const call = window.__TAURI_CALLS__.find(entry => entry.command === 'start_turn');
    return { agentId: call.args.agentId, input: call.args.input, mode: call.args.mode };
  });
  expect(start).toEqual({ agentId: 'agent-1', input: 'clean up', mode: 'direct' });

  await page.getByRole('combobox', { name: 'Turn mode' }).selectOption('orchestrate');
  await message.fill('add a note');
  await message.press('Enter');
  await expect(page.getByText(/Sub-agent explorer on step r1 \(read-only\):\s+done · no notes yet/)).toBeVisible();
  const first = page.getByRole('group', { name: 'Plan version 1 needs a decision' });
  await expect(first).toContainText('s1 write the note (changes state)');
  const requestChanges = first.getByRole('button', { name: 'Request changes' });
  await expect(requestChanges).toBeDisabled();
  await first.getByRole('textbox', { name: /What to change/ }).fill('name it NOTES.txt');
  await expectWcagAxeClean(page);
  await requestChanges.click();
  const second = page.getByRole('group', { name: 'Plan version 2 needs a decision' });
  await second.getByRole('button', { name: 'Approve plan' }).click();
  await expect(page.getByText('== Final report ==', { exact: true })).toBeVisible();
  expect((await answers()).slice(1)).toEqual([
    { threadId: 'agent-1', requestId: 'req-2', answer: { decision: 'request_changes', feedback: 'name it NOTES.txt' } },
    { threadId: 'agent-1', requestId: 'req-3', answer: { decision: 'approve' } },
  ]);

  await page.getByRole('combobox', { name: 'Turn mode' }).selectOption('auto');
  await message.fill('where should the note go?');
  await message.press('Enter');
  const question = page.getByRole('group', { name: 'The agent asks' });
  await expect(question).toContainText('Which file should hold the note?');
  await expectWcagAxeClean(page);
  await question.getByRole('button', { name: 'NOTES.md' }).click();
  await expect(page.getByText('Using NOTES.md.', { exact: true })).toBeVisible();
  expect((await answers()).at(-1)).toEqual(
    { threadId: 'agent-1', requestId: 'req-4', answer: { decision: 'answer', text: 'NOTES.md' } },
  );

  await page.getByRole('button', { name: 'Session files' }).click();
  await page.getByRole('button', { name: 'plan.md' }).click();
  await expect(page.getByText('- s1 write the note')).toBeVisible();
  await expectWcagAxeClean(page);
});
