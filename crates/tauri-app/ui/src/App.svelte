<script>
  import { invoke } from '@tauri-apps/api/core';
  import { onMount } from 'svelte';
  import { call, isDesktop } from './lib/backend.js';
  import ChatPanel from './lib/ChatPanel.svelte';
  import ChatView from './lib/ChatView.svelte';
  import UsageView from './lib/UsageView.svelte';
  import JobsView from './lib/JobsView.svelte';
  import Sidebar from './lib/Sidebar.svelte';
  import SetupModal from './lib/SetupModal.svelte';
  import Dashboard from './lib/Dashboard.svelte';
  import AgentDetail from './lib/AgentDetail.svelte';
  import Settings from './lib/Settings.svelte';
  import AgentStatus from './lib/AgentStatus.svelte';
  import Starfield from './lib/Starfield.svelte';
  import PetOverlay from './lib/PetOverlay.svelte';
  import AnalyticsPage from './lib/pages/AnalyticsPage.svelte';
  import ChannelsPage from './lib/pages/ChannelsPage.svelte';
  import ExtensionsPage from './lib/pages/ExtensionsPage.svelte';
  import FilesPage from './lib/pages/FilesPage.svelte';
  import KeysPage from './lib/pages/KeysPage.svelte';
  import LogsPage from './lib/pages/LogsPage.svelte';
  import McpPage from './lib/pages/McpPage.svelte';
  import ModelsPage from './lib/pages/ModelsPage.svelte';
  import PreferencesPage from './lib/pages/PreferencesPage.svelte';
  import ProfilesPage from './lib/pages/ProfilesPage.svelte';
  import SessionsPage from './lib/pages/SessionsPage.svelte';
  import SettingsPage from './lib/pages/SettingsPage.svelte';
  import SkillsPage from './lib/pages/SkillsPage.svelte';
  import SystemPage from './lib/pages/SystemPage.svelte';
  import WorkbenchPage from './lib/pages/WorkbenchPage.svelte';
  import DocsPage from './lib/pages/DocsPage.svelte';
  import BackupPage from './lib/pages/BackupPage.svelte';
  import ComputerUsePage from './lib/pages/ComputerUsePage.svelte';
  import { initLocale, t } from './lib/i18n.js';
  import { pageFromHash } from './lib/nav.js';
  import { openRequest } from './lib/shared.js';
  import { appearance } from './lib/theme.js';
  import { remoteBackend, reopenTunnel } from './lib/backend.js';
  import { setTrayLabels } from './lib/desktop/shell.js';
  import {
    applyOperatorView,
    beginOperation,
    beginRefresh,
    createOperatorState,
    failRefresh,
    finishOperation,
    statusMessage,
  } from './lib/operatorState.js';

  const desktop = isDesktop();
  let showSetup = false;
  let boot = null;
  let failure = '';
  let activeAgentId = null;
  // A page of nav.js, or 'agent' (desktop).
  let view = pageFromHash(typeof location === 'undefined' ? '' : location.hash, desktop) ?? 'chat';
  const PAGE_VIEWS = {
    analytics: AnalyticsPage, channels: ChannelsPage, config: SettingsPage, extensions: ExtensionsPage, files: FilesPage,
    keys: KeysPage, logs: LogsPage, mcp: McpPage, models: ModelsPage, preferences: PreferencesPage, profiles: ProfilesPage,
    sessions: SessionsPage, skills: SkillsPage, system: SystemPage, usage: UsageView, jobs: JobsView, workbench: WorkbenchPage, docs: DocsPage, backups: BackupPage, computer_use: ComputerUsePage,
  };
  $: if (typeof history !== 'undefined' && boot && view !== 'agent' && !/token=/.test(location.hash)) {
    history.replaceState(null, '', `${location.pathname}${location.search}${view === 'chat' ? '' : `#/${view}`}`);
  }
  // A page asking for the chat (open or start a conversation) switches to it.
  $: if ($openRequest && view !== 'chat') view = 'chat';
  let operatorState = createOperatorState();
  let agents = [];
  let metrics = null;
  $: agents = operatorState.agents;
  $: metrics = operatorState.metrics;

  async function init() {
    try {
      await reopenTunnel();
      boot = await call('bootstrap');
    } catch (error) {
      failure = String(error);
      return;
    }
    await initLocale(boot.language);
    if (desktop) {
      setTrayLabels(Object.fromEntries(['show', 'new_conversation', 'quick_entry', 'check_for_updates', 'quit']
        .map(key => [`tray.${key}`, $t(`desktop.tray.${key}`)]))).catch(() => {});
    }
    if (!boot.setup_complete) { showSetup = true; return; }
    await refreshOperator();
  }

  async function refreshOperator() {
    if (!desktop || remoteBackend() || showSetup || operatorState.refreshing) return;
    operatorState = beginRefresh(operatorState);
    try {
      const operatorView = await invoke('get_operator_view');
      operatorState = applyOperatorView(operatorState, operatorView);
    } catch (error) {
      operatorState = failRefresh(operatorState, error);
    }
  }

  function onOperation(event) {
    const { label, active } = event.detail;
    operatorState = active
      ? beginOperation(operatorState, label)
      : finishOperation(operatorState, label);
  }

  function onAgentCreated(event) { activeAgentId = event.detail.id; view = 'agent'; refreshOperator(); }
  function onSelectAgent(event) { activeAgentId = event.detail; view = 'agent'; }
  async function onSetupComplete() {
    showSetup = false;
    boot = await call('bootstrap');
    view = 'chat';
    await refreshOperator();
  }

  onMount(() => {
    init();
    const refreshTimer = setInterval(refreshOperator, 10_000);
    return () => clearInterval(refreshTimer);
  });
</script>

{#if $appearance.particles}<Starfield />{/if}
<div class="app-shell">
  {#if failure}
    <main class="content failure" id="main-content">
      <h1>Starlings</h1>
      <p role="alert">{$t('The chat backend is unreachable: {error}', { error: failure })}</p>
      {#if !desktop}<p>{$t('Open the dashboard with the address starlings dashboard or starlings-server printed, including its #token=… part.')} <a href="/login">{$t('Sign in with an account')}</a></p>{/if}
    </main>
  {:else if showSetup}
    <SetupModal on:complete={onSetupComplete} />
  {:else if boot}
    <a class="skip-link" href="#main-content">{$t('Skip to main content')}</a>
    <PetOverlay />
    <div class="app-layout">
      <Sidebar
        {agents} {activeAgentId} {view} {desktop}
        on:view={event => { view = event.detail; activeAgentId = null; if (view === 'status' || view === 'dashboard') refreshOperator(); }}
        on:select={onSelectAgent}
        on:created={onAgentCreated}
        on:operation={onOperation}
        on:dashboard={() => { view = 'dashboard'; activeAgentId = null; }}
        on:settings={() => { view = 'settings'; }}
        on:activity={() => { view = 'status'; }}
      />
      <main class="content" id="main-content" tabindex="-1">
        {#if desktop && view !== 'chat'}
        <div
          class="status-banner"
          class:stale={operatorState.phase === 'stale'}
          class:partial={operatorState.phase === 'partial'}
          class:working={operatorState.refreshing || operatorState.operation}
          class:reconnected={operatorState.reconnected}
          role="status"
          aria-live="polite"
        >
          <span>{statusMessage(operatorState)}</span>
          {#if operatorState.phase === 'stale' || operatorState.phase === 'partial'}
            <button on:click={refreshOperator} disabled={operatorState.refreshing}>{$t('Retry now')}</button>
          {/if}
        </div>
        {/if}
        {#if view === 'chat'}
          <ChatView {boot} />
        {:else if PAGE_VIEWS[view]}
          {#key view}<svelte:component this={PAGE_VIEWS[view]} />{/key}
        {:else if view === 'dashboard'}
          <Dashboard {agents} {metrics} on:select={onSelectAgent} />
        {:else if view === 'agent'}
          <ChatPanel
            agentId={activeAgentId}
            on:messageSent={refreshOperator}
            on:operation={onOperation}
          />
        {:else if view === 'settings'}
          <Settings />
        {:else if view === 'status'}
          <AgentStatus
            state={operatorState}
            on:refresh={refreshOperator}
            on:operation={onOperation}
          />
        {/if}
      </main>
      {#if view === 'agent' && activeAgentId}
        <aside class="detail-sidebar" aria-label={$t('Selected agent details')}>
          <AgentDetail
            agentId={activeAgentId}
            {agents}
            {metrics}
            on:refresh={refreshOperator}
            on:operation={onOperation}
          />
        </aside>
      {/if}
    </div>
  {/if}
</div>

<style>
  :global(*) { box-sizing: border-box; }
  :global(body) { margin: 0; }
  :global(::selection) { background: #4a90d9; color: white; }
  :global(:focus-visible) { outline: 3px solid #facc15 !important; outline-offset: 3px; }
  :global(button), :global(input), :global(select), :global(textarea) { font: inherit; }
  :global(.visually-hidden) { position: absolute !important; width: 1px !important; height: 1px !important; padding: 0 !important; margin: -1px !important; overflow: hidden !important; clip: rect(0, 0, 0, 0) !important; white-space: nowrap !important; border: 0 !important; }
  .app-shell { height: 100vh; display: flex; }
  .failure { padding: 2rem; }
  .skip-link { position: fixed; z-index: 1000; top: 0.5rem; left: 0.5rem; padding: 0.75rem 1rem; border-radius: 8px; background: #facc15; color: #111827; font-weight: 700; transform: translateY(-150%); }
  .skip-link:focus { transform: translateY(0); }
  .app-layout { display: flex; width: 100%; height: 100%; }
  .content { flex: 1; display: flex; flex-direction: column; overflow: hidden; }
  .detail-sidebar { width: 280px; border-left: 1px solid var(--border-soft); overflow-y: auto; }
  .status-banner { min-height: 38px; padding: 0.55rem 1rem; display: flex; align-items: center; justify-content: space-between; gap: 1rem; background: #142b20; border-bottom: 1px solid #245b3d; color: #9ce7b7; }
  .status-banner.stale { background: #341a1a; border-color: #6b2a2a; color: #fca5a5; }
  .status-banner.partial { background: #352a12; border-color: #6b531c; color: #fde68a; }
  .status-banner.working { background: #172b46; border-color: #28568a; color: #bfdbfe; }
  .status-banner.reconnected { background: #172f2b; border-color: #297566; color: #99f6e4; }
  .status-banner button { min-width: 44px; min-height: 36px; border: 1px solid currentColor; border-radius: 6px; background: transparent; color: inherit; padding: 0.3rem 0.65rem; cursor: pointer; }
  .status-banner button:disabled { opacity: 0.5; cursor: wait; }
  @media (prefers-reduced-motion: reduce) {
    :global(*), :global(*::before), :global(*::after) {
      animation-duration: 0.01ms !important;
      animation-iteration-count: 1 !important;
      scroll-behavior: auto !important;
      transition-duration: 0.01ms !important;
    }
  }
  @media (max-width: 700px) {
    .app-shell { height: auto; min-height: 100vh; }
    .app-layout { flex-direction: column; height: auto; min-height: 100vh; }
    .content { overflow: visible; }
    .detail-sidebar { width: 100%; border-left: 0; border-top: 1px solid #1e1e33; }
  }
</style>
