<script>
  // MCP servers: state, tools, add, remove and reconnect.
  import { onMount } from 'svelte';
  import { call } from '../backend.js';
  import { t } from '../i18n.js';

  let servers = null;
  let error = '';
  let notice = '';
  let form = { name: '', target: '' };
  let busy = false;

  async function load() {
    try { servers = await call('mcp'); error = ''; } catch (failure) { error = String(failure); }
  }

  async function add() {
    busy = true;
    try {
      const target = form.target.trim();
      const remote = /^https?:\/\//.test(target);
      await call('mcp_add', { name: form.name.trim(), url: remote ? target : null, command: remote ? null : target });
      notice = $t('Added {name}.', { name: form.name });
      form = { name: '', target: '' };
      error = '';
      await load();
    } catch (failure) { error = String(failure); } finally { busy = false; }
  }

  async function run(command, args, done) {
    busy = true;
    try { await call(command, args); notice = done; error = ''; await load(); } catch (failure) { error = String(failure); } finally { busy = false; }
  }

  onMount(load);
</script>

<section class="pg" aria-labelledby="mcp-heading">
  <header class="pg-head">
    <h1 id="mcp-heading">{$t('MCP servers')}</h1>
    <button class="pg-btn" disabled={busy} on:click={() => run('mcp_reconnect', {}, $t('Reconnected.'))}>{$t('Reconnect all')}</button>
  </header>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  {#if notice}<p class="pg-notice" role="status">{notice}</p>{/if}
  <form class="pg-toolbar" on:submit|preventDefault={add} aria-label={$t('Add an MCP server')}>
    <label class="visually-hidden" for="mcp-page-name">{$t('Server name')}</label>
    <input id="mcp-page-name" class="pg-input" required placeholder={$t('Name')} bind:value={form.name} />
    <label class="visually-hidden" for="mcp-page-target">{$t('URL or command')}</label>
    <input id="mcp-page-target" class="pg-input grow" required placeholder={$t('https://… or a command')} bind:value={form.target} />
    <button class="pg-btn primary" disabled={busy}>{$t('Add')}</button>
  </form>
  {#if !servers}
    {#if !error}<p>{$t('Loading…')}</p>{/if}
  {:else}
    <ul class="pg-list">
      {#each servers as server (server.name)}
        <li>
          <div>
            <strong>{server.name} <span class="pg-tag" class:on={server.running}>{server.running ? $t('running') : (server.on_demand ? $t('starts on demand') : $t('stopped'))}</span></strong>
            <span class="pg-muted">{$t('{count} tools', { count: server.tools.length })}{server.tools.length ? `: ${server.tools.join(', ')}` : ''}</span>
            {#if server.last_error}<span class="pg-error">{server.last_error}</span>{/if}
          </div>
          <button class="pg-btn danger" disabled={busy} on:click={() => run('mcp_remove', { name: server.name }, $t('Removed {name}.', { name: server.name }))} aria-label={$t('Remove {name}', { name: server.name })}>{$t('Remove')}</button>
        </li>
      {:else}
        <li class="pg-muted">{$t('No MCP servers.')}</li>
      {/each}
    </ul>
  {/if}
</section>

<style>
  .grow { flex: 1; min-width: 12rem; }
</style>
