<script>
  // Memory, skills and MCP servers of the open conversation.
  import { call } from './backend.js';
  import Workbench from './Workbench.svelte';
  import { t } from './i18n.js';

  export let thread = null;
  export let tab = 'memory';

  let memory = [];
  let skills = [];
  let servers = [];
  let status = '';
  let loading = false;
  let confirmForget = null;
  let mcpName = '';
  let mcpTarget = '';
  let loadedFor = '';

  $: sections = [
    ['profile', $t('About you')],
    ['project', $t('This project')],
    ['agent', $t('This conversation')],
  ];
  $: origins = { installed: $t('installed'), agent_authored: $t('agent-written'), bundled: $t('starter'), imported: $t('imported') };

  $: key = `${tab}:${thread}`;
  $: if (key !== loadedFor) { loadedFor = key; load(); }

  async function load() {
    loading = true;
    status = '';
    try {
      if (tab === 'memory' && thread) memory = await call('memory', { thread });
      else if (tab === 'skills' && thread) skills = await call('skills', { thread });
      else if (tab === 'mcp') servers = await call('mcp');
    } catch (error) {
      status = String(error);
    } finally {
      loading = false;
    }
  }

  async function memoryAction(command, entry) {
    try {
      status = await call(command, { thread, id: entry.id });
      confirmForget = null;
      memory = await call('memory', { thread });
    } catch (error) {
      status = String(error);
    }
  }

  async function toggleSkill(skill) {
    try {
      const changed = await call('skill_set', { thread, name: skill.name, scope: skill.scope, enabled: !skill.enabled });
      skills = skills.map(item => (item.name === changed.name && item.scope === changed.scope ? changed : item));
      status = changed.enabled ? $t('{name} enabled', { name: changed.name }) : $t('{name} disabled', { name: changed.name });
    } catch (error) {
      status = String(error);
    }
  }

  async function addServer() {
    const target = mcpTarget.trim();
    const remote = /^https?:\/\//.test(target);
    try {
      const added = await call('mcp_add', { name: mcpName.trim(), url: remote ? target : null, command: remote ? null : target });
      status = added.status?.last_error
        ? $t('Added {name} to {path}; it did not start: {error}', { name: added.added, path: added.config_path, error: added.status.last_error })
        : $t('Added {name} to {path}', { name: added.added, path: added.config_path });
      mcpName = '';
      mcpTarget = '';
      servers = await call('mcp');
    } catch (error) {
      status = String(error);
    }
  }
</script>

<section class="panels" aria-label={$t('Conversation panels')}>
  <div class="tabs" role="tablist" aria-label={$t('Panels')}>
    {#each [['memory', $t('Memory')], ['skills', $t('Skills')], ['mcp', $t('MCP')], ['terminal', $t('Terminal')], ['preview', $t('Preview')]] as [id, label]}
      <button role="tab" id={`tab-${id}`} aria-selected={tab === id} aria-controls={`panel-${id}`} class:active={tab === id} on:click={() => (tab = id)}>{label}</button>
    {/each}
  </div>
  <div class="body" role="tabpanel" id={`panel-${tab}`} aria-labelledby={`tab-${tab}`}>
    {#if status}<p class="status" role="status">{status}</p>{/if}
    {#if loading}<p class="muted">{$t('Loading…')}</p>{/if}
    {#if tab === 'memory'}
      {#if !thread}
        <p class="muted">{$t('Open a conversation to see what Starlings remembers.')}</p>
      {:else if memory.length === 0 && !loading}
        <p class="muted">{$t("Nothing remembered yet. Memory is written by the background review, the model's memory tool and imports.")}</p>
      {/if}
      {#each sections as [section, title]}
        {@const rows = memory.filter(entry => entry.section === section)}
        {#if rows.length}
          <h3>{title}</h3>
          <ul>
            {#each rows as entry (entry.id)}
              <li class="entry">
                <p>{entry.content}</p>
                <div class="row">
                  <span class="badge" class:pinned={entry.pinned}>{entry.pinned ? $t('pinned') : $t('unverified')}</span>
                  <span class="muted">{entry.category} · {entry.short_id}</span>
                </div>
                <div class="row">
                  {#if !entry.pinned}
                    <button on:click={() => memoryAction('memory_pin', entry)} aria-label={$t('Pin memory {id}', { id: entry.short_id })}>{$t('Pin')}</button>
                  {/if}
                  {#if confirmForget === entry.id}
                    <button class="danger" on:click={() => memoryAction('memory_forget', entry)} aria-label={$t('Confirm forget memory {id}', { id: entry.short_id })}>{$t('Confirm forget')}</button>
                    <button on:click={() => (confirmForget = null)}>{$t('Keep')}</button>
                  {:else}
                    <button on:click={() => (confirmForget = entry.id)} aria-label={$t('Forget memory {id}', { id: entry.short_id })}>{$t('Forget')}</button>
                  {/if}
                </div>
              </li>
            {/each}
          </ul>
        {/if}
      {/each}
    {:else if tab === 'skills'}
      {#if !thread}
        <p class="muted">{$t('Open a conversation to see its skills.')}</p>
      {:else if skills.length === 0 && !loading}
        <p class="muted">{$t('No skills apply to this conversation. Install them with')} <code>starlingsctl skill</code>.</p>
      {/if}
      <ul>
        {#each skills as skill (`${skill.scope}:${skill.name}`)}
          <li class="entry">
            <div class="row spread">
              <strong>{skill.name}</strong>
              <label class="switch">
                <input type="checkbox" checked={skill.enabled} on:change={() => toggleSkill(skill)} aria-label={$t('Enable skill {name}', { name: skill.name })} />
                {skill.enabled ? $t('enabled') : $t('disabled')}
              </label>
            </div>
            <p>{skill.description}</p>
            <div class="row muted">
              <span>{skill.version} · {skill.scope}</span>
              <span class="badge">{origins[skill.source] ?? skill.source}</span>
              {#if skill.enabled && !skill.visible}<span>{$t('shadowed')}</span>{/if}
            </div>
          </li>
        {/each}
      </ul>
    {:else if tab === 'terminal' || tab === 'preview'}
      <Workbench {tab} />
    {:else}
      {#if servers.length === 0 && !loading}<p class="muted">{$t('No MCP servers yet.')}</p>{/if}
      <ul>
        {#each servers as server (server.name)}
          <li class="entry">
            <div class="row spread">
              <strong>{server.name}</strong>
              <span class="badge" class:pinned={server.running}>{server.running ? $t('running') : server.on_demand ? $t('starts on first call') : $t('stopped')}</span>
            </div>
            <span class="muted">{server.tools.length === 1 ? $t('{count} tool', { count: 1 }) : $t('{count} tools', { count: server.tools.length })}</span>
            {#if server.last_error}<p class="error">{server.last_error}</p>{/if}
          </li>
        {/each}
      </ul>
      <form class="add" on:submit|preventDefault={addServer}>
        <h3>{$t('Add a server')}</h3>
        <label for="mcp-name">{$t('Name')}</label>
        <input id="mcp-name" bind:value={mcpName} placeholder="docs" autocomplete="off" />
        <label for="mcp-target">{$t('URL, or the command that starts it')}</label>
        <input id="mcp-target" bind:value={mcpTarget} placeholder={$t('https://… or npx -y server')} autocomplete="off" />
        <p class="muted">{$t('A local server runs in the process sandbox with no network. Credentials, OAuth and allowed hosts are set with')} <code>starlings mcp add</code>.</p>
        <button type="submit" disabled={!mcpName.trim() || !mcpTarget.trim()}>{$t('Add server')}</button>
      </form>
    {/if}
  </div>
</section>

<style>
  .panels { display: flex; flex-direction: column; height: 100%; min-height: 0; }
  .tabs { display: flex; gap: 0.25rem; padding: 0.5rem; border-bottom: 1px solid #1e1e33; }
  .tabs button { flex: 1; min-height: 36px; border-radius: 6px; border: 1px solid transparent; background: transparent; color: #b9b9c8; cursor: pointer; }
  .tabs button.active { background: #1e2a44; color: #9dccff; border-color: #2a3a55; }
  .body { padding: 0.75rem; overflow-y: auto; flex: 1; font-size: 0.82rem; }
  h3 { font-size: 0.72rem; text-transform: uppercase; letter-spacing: 0.06em; color: #a7a7b8; margin: 0.75rem 0 0.35rem; }
  ul { list-style: none; padding: 0; margin: 0; display: flex; flex-direction: column; gap: 0.5rem; }
  .entry { background: #15152a; border: 1px solid #262640; border-radius: 8px; padding: 0.5rem 0.6rem; display: flex; flex-direction: column; gap: 0.35rem; }
  .entry p { margin: 0; overflow-wrap: anywhere; }
  .row { display: flex; gap: 0.4rem; align-items: center; flex-wrap: wrap; }
  .spread { justify-content: space-between; }
  .muted { color: #a7a7b8; }
  .badge { font-size: 0.7rem; padding: 0.1rem 0.4rem; border-radius: 999px; background: #262640; color: #c7c7d2; }
  .badge.pinned { background: #173a27; color: #9ce7b7; }
  .status { margin: 0 0 0.5rem; color: #bfdbfe; overflow-wrap: anywhere; }
  .error { color: #fca5a5; }
  button { min-height: 32px; padding: 0.25rem 0.6rem; border-radius: 6px; border: 1px solid #66667a; background: #1e2a44; color: #eee; cursor: pointer; }
  button.danger { background: #7f1d1d; border-color: #dc2626; }
  button:disabled { opacity: 0.4; cursor: not-allowed; }
  .switch { display: flex; gap: 0.3rem; align-items: center; color: #c7c7d2; }
  .add { display: flex; flex-direction: column; gap: 0.3rem; margin-top: 0.75rem; }
  .add input { min-height: 36px; padding: 0.35rem 0.5rem; border-radius: 6px; border: 1px solid #66667a; background: #0f0f1a; color: #eee; }
  .add p { margin: 0; }
</style>
