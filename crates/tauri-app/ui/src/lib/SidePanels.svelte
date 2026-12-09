<script>
  // Memory, skills and MCP servers of the open conversation.
  import { call } from './backend.js';
  import Workbench from './Workbench.svelte';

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

  const sections = [
    ['profile', 'About you'],
    ['project', 'This project'],
    ['agent', 'This conversation'],
  ];
  const origins = { installed: 'installed', agent_authored: 'agent-written', bundled: 'starter', imported: 'imported' };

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
      status = `${changed.name} ${changed.enabled ? 'enabled' : 'disabled'}`;
    } catch (error) {
      status = String(error);
    }
  }

  async function addServer() {
    const target = mcpTarget.trim();
    const remote = /^https?:\/\//.test(target);
    try {
      const added = await call('mcp_add', { name: mcpName.trim(), url: remote ? target : null, command: remote ? null : target });
      status = `Added ${added.added} to ${added.config_path}${added.status?.last_error ? `; it did not start: ${added.status.last_error}` : ''}`;
      mcpName = '';
      mcpTarget = '';
      servers = await call('mcp');
    } catch (error) {
      status = String(error);
    }
  }
</script>

<section class="panels" aria-label="Conversation panels">
  <div class="tabs" role="tablist" aria-label="Panels">
    {#each [['memory', 'Memory'], ['skills', 'Skills'], ['mcp', 'MCP'], ['terminal', 'Terminal'], ['preview', 'Preview']] as [id, label]}
      <button role="tab" id={`tab-${id}`} aria-selected={tab === id} aria-controls={`panel-${id}`} class:active={tab === id} on:click={() => (tab = id)}>{label}</button>
    {/each}
  </div>
  <div class="body" role="tabpanel" id={`panel-${tab}`} aria-labelledby={`tab-${tab}`}>
    {#if status}<p class="status" role="status">{status}</p>{/if}
    {#if loading}<p class="muted">Loading…</p>{/if}
    {#if tab === 'memory'}
      {#if !thread}
        <p class="muted">Open a conversation to see what Starlings remembers.</p>
      {:else if memory.length === 0 && !loading}
        <p class="muted">Nothing remembered yet. Memory is written by the background review, the model's memory tool and imports.</p>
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
                  <span class="badge" class:pinned={entry.pinned}>{entry.pinned ? 'pinned' : 'unverified'}</span>
                  <span class="muted">{entry.category} · {entry.short_id}</span>
                </div>
                <div class="row">
                  {#if !entry.pinned}
                    <button on:click={() => memoryAction('memory_pin', entry)} aria-label={`Pin memory ${entry.short_id}`}>Pin</button>
                  {/if}
                  {#if confirmForget === entry.id}
                    <button class="danger" on:click={() => memoryAction('memory_forget', entry)} aria-label={`Confirm forget memory ${entry.short_id}`}>Confirm forget</button>
                    <button on:click={() => (confirmForget = null)}>Keep</button>
                  {:else}
                    <button on:click={() => (confirmForget = entry.id)} aria-label={`Forget memory ${entry.short_id}`}>Forget</button>
                  {/if}
                </div>
              </li>
            {/each}
          </ul>
        {/if}
      {/each}
    {:else if tab === 'skills'}
      {#if !thread}
        <p class="muted">Open a conversation to see its skills.</p>
      {:else if skills.length === 0 && !loading}
        <p class="muted">No skills apply to this conversation. Install them with <code>starlingsctl skill</code>.</p>
      {/if}
      <ul>
        {#each skills as skill (`${skill.scope}:${skill.name}`)}
          <li class="entry">
            <div class="row spread">
              <strong>{skill.name}</strong>
              <label class="switch">
                <input type="checkbox" checked={skill.enabled} on:change={() => toggleSkill(skill)} aria-label={`Enable skill ${skill.name}`} />
                {skill.enabled ? 'enabled' : 'disabled'}
              </label>
            </div>
            <p>{skill.description}</p>
            <div class="row muted">
              <span>{skill.version} · {skill.scope}</span>
              <span class="badge">{origins[skill.source] ?? skill.source}</span>
              {#if skill.enabled && !skill.visible}<span>shadowed</span>{/if}
            </div>
          </li>
        {/each}
      </ul>
    {:else if tab === 'terminal' || tab === 'preview'}
      <Workbench {tab} />
    {:else}
      {#if servers.length === 0 && !loading}<p class="muted">No MCP servers yet.</p>{/if}
      <ul>
        {#each servers as server (server.name)}
          <li class="entry">
            <div class="row spread">
              <strong>{server.name}</strong>
              <span class="badge" class:pinned={server.running}>{server.running ? 'running' : server.on_demand ? 'starts on first call' : 'stopped'}</span>
            </div>
            <span class="muted">{server.tools.length} tool{server.tools.length === 1 ? '' : 's'}</span>
            {#if server.last_error}<p class="error">{server.last_error}</p>{/if}
          </li>
        {/each}
      </ul>
      <form class="add" on:submit|preventDefault={addServer}>
        <h3>Add a server</h3>
        <label for="mcp-name">Name</label>
        <input id="mcp-name" bind:value={mcpName} placeholder="docs" autocomplete="off" />
        <label for="mcp-target">URL, or the command that starts it</label>
        <input id="mcp-target" bind:value={mcpTarget} placeholder="https://… or npx -y server" autocomplete="off" />
        <p class="muted">A local server runs in the process sandbox with no network. Credentials, OAuth and allowed hosts are set with <code>starlings mcp add</code>.</p>
        <button type="submit" disabled={!mcpName.trim() || !mcpTarget.trim()}>Add server</button>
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
