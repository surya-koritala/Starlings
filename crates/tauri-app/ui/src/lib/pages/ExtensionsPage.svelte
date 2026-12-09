<script>
  // What extends this installation: signed packages, command tools from
  // tools.toml and operator hooks.
  import { onMount } from 'svelte';
  import { call } from '../backend.js';
  import { t } from '../i18n.js';
  import PluginsPanel from './PluginsPanel.svelte';

  let data = null;
  let error = '';
  let notice = '';
  let name = '';
  let requirement = '';
  let busy = false;

  async function load() {
    try { data = await call('extensions'); error = ''; } catch (failure) { error = String(failure); }
  }

  async function run(command, args, done) {
    busy = true;
    try { await call(command, args); notice = done; error = ''; await load(); } catch (failure) { error = String(failure); } finally { busy = false; }
  }

  onMount(load);
</script>

<section class="pg" aria-labelledby="extensions-heading">
  <header class="pg-head"><h1 id="extensions-heading">{$t('Plugins')}</h1></header>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  {#if notice}<p class="pg-notice" role="status">{notice}</p>{/if}
  <PluginsPanel />
  <h2>{$t('Signed packages, command tools and hooks')}</h2>
  {#if !data}
    {#if !error}<p>{$t('Loading…')}</p>{/if}
  {:else}
    <h2>{$t('Packages')}</h2>
    <p class="pg-muted">{$t('Signed packages from the registry. They carry declarations, not code; their tools pass the same checks as every tool.')}</p>
    {#if data.packages_error}<p class="pg-muted">{data.packages_error}</p>{/if}
    <form class="pg-toolbar" on:submit|preventDefault={() => run('package_install', { name, requirement: requirement || null }, $t('Installed {name}.', { name }))}>
      <label class="visually-hidden" for="package-name">{$t('Package name')}</label>
      <input id="package-name" class="pg-input" required placeholder={$t('Package name')} bind:value={name} />
      <label class="visually-hidden" for="package-version">{$t('Version requirement')}</label>
      <input id="package-version" class="pg-input" placeholder={$t('Version (any)')} bind:value={requirement} />
      <button class="pg-btn primary" disabled={busy}>{$t('Install')}</button>
    </form>
    <ul class="pg-list">
      {#each data.packages as item (item.name)}
        <li>
          <div><strong>{item.name}</strong><span class="pg-muted">{item.version}{item.publisher ? ` · ${item.publisher}` : ''}</span></div>
          <div class="pg-toolbar">
            <button class="pg-btn" disabled={busy} on:click={() => run('package_rollback', { name: item.name }, $t('Rolled back {name}.', { name: item.name }))} aria-label={$t('Roll back {name}', { name: item.name })}>{$t('Roll back')}</button>
            <button class="pg-btn danger" disabled={busy} on:click={() => run('package_remove', { name: item.name }, $t('Removed {name}.', { name: item.name }))} aria-label={$t('Remove {name}', { name: item.name })}>{$t('Remove')}</button>
          </div>
        </li>
      {:else}
        <li class="pg-muted">{$t('No packages installed.')}</li>
      {/each}
    </ul>

    <h2>{$t('Command tools')}</h2>
    <p class="pg-muted">{data.custom_tools_path}</p>
    <ul class="pg-list">
      {#each data.custom_tools as tool (tool.name)}
        <li><div><strong>{tool.name}</strong><span class="pg-muted">{tool.description ?? ''}</span></div><code>{tool.command ?? ''}</code></li>
      {:else}
        <li class="pg-muted">{$t('No command tools.')}</li>
      {/each}
    </ul>

    <h2>{$t('Hooks')}</h2>
    <p class="pg-muted">{$t('Programs run before and after tool calls. Edit them under `hooks` in Configuration.')}{data.allow_workspace_hooks ? ` ${$t('Workspace hooks are allowed.')}` : ''}</p>
    <ul class="pg-list">
      {#each data.hooks as hook, index (index)}
        <li><div><strong>{hook.event ?? hook.on ?? $t('hook')}</strong><span class="pg-muted">{hook.matcher ?? hook.tool ?? ''}</span></div><code>{Array.isArray(hook.command) ? hook.command.join(' ') : (hook.command ?? '')}</code></li>
      {:else}
        <li class="pg-muted">{$t('No hooks.')}</li>
      {/each}
    </ul>
  {/if}
</section>
