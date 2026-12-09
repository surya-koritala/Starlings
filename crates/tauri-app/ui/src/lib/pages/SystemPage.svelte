<script>
  // Version, platform, paths, the active profile and provider, the health
  // checks of `starlings doctor`, updates, and the documentation.
  import { onMount } from 'svelte';
  import { call, isDesktop } from '../backend.js';
  import { t } from '../i18n.js';
  import { checkUpdateNow } from '../desktop/shell.js';

  const DOCS = 'https://github.com/surya-koritala/Starlings/blob/main/docs/';
  const GUIDES = [
    ['QUICKSTART.md', 'Quick start'], ['PROVIDERS.md', 'Providers and models'], ['TOOLS.md', 'Tools'],
    ['SKILLS.md', 'Skills'], ['MEMORY.md', 'Memory'], ['MCP.md', 'MCP servers'], ['GATEWAY.md', 'Messaging gateway and jobs'],
    ['HOOKS.md', 'Hooks'], ['SANDBOX.md', 'Sandbox'], ['DESKTOP_APP.md', 'Desktop app'], ['SERVER_QUICKSTART.md', 'Server and web dashboard'],
    ['THREAT_MODEL.md', 'Security model'],
  ];

  let system = null;
  let checks = null;
  let error = '';
  let notice = '';
  let running = false;
  let live = false;
  let api = null;
  let hooks = null;

  async function doctor() {
    running = true;
    try { checks = await call('doctor', { call: live }); error = ''; } catch (failure) { error = String(failure); } finally { running = false; }
  }

  async function update() {
    try { await checkUpdateNow(); notice = $t('Checking for updates…'); } catch (failure) { error = String(failure); }
  }

  onMount(async () => {
    try { system = await call('system'); } catch (failure) { error = String(failure); }
    try { [api, hooks] = await Promise.all([call('api_server'), call('hooks')]); } catch (failure) { error = String(failure); }
  });
</script>

<section class="pg" aria-labelledby="system-heading">
  <header class="pg-head"><h1 id="system-heading">{$t('System')}</h1></header>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  {#if notice}<p class="pg-notice" role="status">{notice}</p>{/if}
  {#if system}
    <table class="pg-table">
      <tbody>
        <tr><th scope="row">{$t('Version')}</th><td>{system.version} ({system.os} {system.arch})</td></tr>
        <tr><th scope="row">{$t('Surface')}</th><td>{system.surface}</td></tr>
        <tr><th scope="row">{$t('Profile')}</th><td>{system.profile ?? $t('default')}</td></tr>
        <tr><th scope="row">{$t('Provider and model')}</th><td>{system.provider} · {system.model}</td></tr>
        <tr><th scope="row">{$t('Permission profile')}</th><td>{system.permission_profile}</td></tr>
        <tr><th scope="row">{$t('Security mode')}</th><td>{system.security_mode} <span class="pg-muted">({$t('from {source}', { source: system.security_mode_source })})</span></td></tr>
        <tr><th scope="row">{$t('Approvals')}</th><td>{system.approvals_mode}</td></tr>
        <tr><th scope="row">{$t('Configuration file')}</th><td><code>{system.config_path}</code></td></tr>
        <tr><th scope="row">{$t('Data directory')}</th><td><code>{system.data_dir}</code></td></tr>
        {#if system.executable}<tr><th scope="row">{$t('Program')}</th><td><code>{system.executable}</code></td></tr>{/if}
        <tr><th scope="row">{$t('Web interface')}</th><td>{system.ui_embedded ? $t('built in') : $t('served from a directory')}</td></tr>
      </tbody>
    </table>
    <h2>{$t('Updates')}</h2>
    {#if isDesktop()}
      <button class="pg-btn" on:click={update}>{$t('Check for updates')}</button>
    {:else}
      <p>{$t('Run {command} on the machine that serves this page.', { command: system.update_command })}</p>
    {/if}
  {:else if !error}
    <p>{$t('Loading…')}</p>
  {/if}
  {#if api}
    <h2>{$t('HTTP API')}</h2>
    <p>{api.enabled ? $t('On at {bind}; also served by starlings gateway and starlings-server.', { bind: api.bind }) : $t('Off. Run {command}, or set [api_server] enabled = true on the Configuration page.', { command: api.command })}</p>
    <p class="pg-muted">{api.key_set ? $t('A key is set ({variable}).', { variable: api.key_env }) : $t('No key is set: set {variable} before exposing it.', { variable: api.key_env })} {api.allow_remote ? $t('Remote clients are allowed.') : $t('Loopback only.')}</p>
  {/if}
  {#if hooks}
    <h2>{$t('Hooks')}</h2>
    {#each hooks.lines as line}<p class="hook-line">{line}</p>{/each}
    {#each hooks.problems as problem}<p class="pg-error">{problem}</p>{/each}
  {/if}
  <h2>{$t('Health checks')}</h2>
  <div class="pg-toolbar">
    <label class="pg-check"><input type="checkbox" bind:checked={live} /> {$t('Also make one call to the model')}</label>
    <button class="pg-btn primary" disabled={running} on:click={doctor}>{running ? $t('Checking…') : $t('Run the checks')}</button>
  </div>
  {#if checks}
    <ul class="pg-list" aria-label={$t('Health checks')}>
      {#each checks as check}
        <li>
          <span class="pg-tag" class:on={check.status === 'ok'} class:off={check.status === 'fail'}>{$t(check.status)}</span>
          <b>{check.name}</b> {check.detail}
          {#if check.fix}<div class="pg-muted">{$t('Fix: {fix}', { fix: check.fix })}</div>{/if}
        </li>
      {/each}
    </ul>
  {/if}
  <h2>{$t('Documentation')}</h2>
  <ul class="docs">
    {#each GUIDES as [file, title]}<li><a href={DOCS + file} target="_blank" rel="noreferrer noopener">{$t(title)}</a></li>{/each}
  </ul>
</section>

<style>
  .docs { columns: 2 14rem; padding-left: 1.2rem; margin: 0; }
  .docs a { color: var(--accent); }
  .hook-line { margin: 0; font-family: ui-monospace, 'SF Mono', Menlo, Consolas, monospace; white-space: pre-wrap; overflow-wrap: anywhere; }
</style>
