<script>
  // Chat platforms of the gateway: status, settings, tokens and pairing.
  import { onMount } from 'svelte';
  import { call } from '../backend.js';
  import { t } from '../i18n.js';

  const EMAIL_FIELDS = ['address', 'username', 'imap_host', 'imap_port', 'smtp_host', 'smtp_port', 'smtp_security', 'imap_security', 'poll_seconds', 'authserv_id'];
  const NUMBERS = new Set(['imap_port', 'smtp_port', 'poll_seconds']);

  let data = null;
  let error = '';
  let notice = '';
  let open = null;
  let draft = {};
  let secrets = {};
  let pairing = null;
  let busy = false;

  async function load() {
    try { data = await call('channels'); error = ''; } catch (failure) { error = String(failure); }
  }

  function edit(platform) {
    open = platform.name;
    pairing = null;
    const settings = platform.settings ?? {};
    draft = { enabled: settings.enabled ?? true, allowed_users: (settings.allowed_users ?? []).join(', '), api_base: settings.api_base ?? '' };
    if (platform.name === 'email') {
      for (const field of EMAIL_FIELDS) draft[field] = settings[field] ?? '';
      draft.require_authenticated = settings.require_authenticated ?? true;
    }
    secrets = {};
  }

  function settingsOf(platform) {
    const users = draft.allowed_users.split(',').map(user => user.trim()).filter(Boolean);
    const settings = { enabled: Boolean(draft.enabled), allowed_users: users };
    if (platform.name === 'email') {
      for (const field of EMAIL_FIELDS) {
        const value = String(draft[field] ?? '').trim();
        if (value !== '') settings[field] = NUMBERS.has(field) ? Number(value) : value;
      }
      settings.require_authenticated = Boolean(draft.require_authenticated);
    } else if (draft.api_base.trim()) {
      settings.api_base = draft.api_base.trim();
    }
    return settings;
  }

  async function save(platform) {
    busy = true;
    try {
      await call('channel_save', { platform: platform.name, settings: settingsOf(platform), secrets });
      notice = $t('{platform} is saved. Restart `starlings gateway` to apply it.', { platform: platform.name });
      open = null;
      await load();
    } catch (failure) { error = String(failure); } finally { busy = false; }
  }

  async function remove(platform) {
    try {
      await call('channel_save', { platform: platform.name, settings: null });
      notice = $t('{platform} is removed.', { platform: platform.name });
      open = null;
      await load();
    } catch (failure) { error = String(failure); }
  }

  async function pair(platform) {
    try { pairing = await call('channel_pair', { platform: platform.name }); await load(); } catch (failure) { error = String(failure); }
  }

  async function unpair(platform) {
    try { await call('channel_unpair', { platform: platform.name }); await load(); } catch (failure) { error = String(failure); }
  }

  function summary(platform) {
    if (!platform.configured) return $t('not set up');
    if (!platform.enabled) return $t('off');
    if (platform.secrets.some(secret => !secret.stored)) return $t('on, but a token is missing');
    return $t('on · owner {owner} · {chats} chats', { owner: platform.owner ?? $t('not paired'), chats: platform.chats });
  }

  onMount(load);
</script>

<section class="pg" aria-labelledby="channels-heading">
  <header class="pg-head">
    <h1 id="channels-heading">{$t('Channels')}</h1>
    {#if data}<span class="pg-tag" class:on={data.running} role="status">{data.running ? $t('Gateway running') : $t('Gateway not running')}</span>{/if}
  </header>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  {#if notice}<p class="pg-notice" role="status">{notice}</p>{/if}
  {#if !data}
    {#if !error}<p>{$t('Loading…')}</p>{/if}
  {:else}
    <p class="pg-muted">{data.path} · {$t(data.note)}</p>
    <ul class="pg-list">
      {#each data.platforms as platform (platform.name)}
        <li>
          <div><strong class="name">{platform.name}</strong><span class="pg-muted">{summary(platform)}</span></div>
          <div class="pg-toolbar">
            <button class="pg-btn" on:click={() => (open === platform.name ? (open = null) : edit(platform))} aria-expanded={open === platform.name} aria-label={$t('Set up {platform}', { platform: platform.name })}>{$t('Set up')}</button>
            {#if platform.configured}
              <button class="pg-btn" on:click={() => pair(platform)} aria-label={$t('Pair an owner on {platform}', { platform: platform.name })}>{$t('Pair')}</button>
              {#if platform.owner}<button class="pg-btn" on:click={() => unpair(platform)} aria-label={$t('Unpair the owner of {platform}', { platform: platform.name })}>{$t('Unpair')}</button>{/if}
            {/if}
          </div>
          {#if pairing?.platform === platform.name}
            <p class="pairing" role="status">{$t('Send this to the bot on {platform} within an hour, from the account that will own it:', { platform: platform.name })} <code>/pair {pairing.code}</code></p>
          {/if}
          {#if open === platform.name}
            <form class="pg-form" on:submit|preventDefault={() => save(platform)} aria-label={$t('Settings of {platform}', { platform: platform.name })}>
              <label class="pg-check"><input type="checkbox" bind:checked={draft.enabled} /> {$t('Enabled')}</label>
              <label for="channel-users">{$t('Other allowed users (comma separated)')}</label>
              <input id="channel-users" class="pg-input" bind:value={draft.allowed_users} />
              {#if platform.name === 'email'}
                {#each EMAIL_FIELDS as field}
                  <label for={`channel-${field}`}><code>{field}</code></label>
                  <input id={`channel-${field}`} class="pg-input" bind:value={draft[field]} />
                {/each}
                <label class="pg-check"><input type="checkbox" bind:checked={draft.require_authenticated} /> {$t('Accept only authenticated mail')}</label>
              {:else}
                <label for="channel-api">{$t('API address (optional)')}</label>
                <input id="channel-api" class="pg-input" bind:value={draft.api_base} />
              {/if}
              {#each platform.secrets as secret}
                <label for={`secret-${secret.name}`}><code>{secret.name}</code> ({secret.stored ? $t('stored; type to replace') : $t('not stored')})</label>
                <input id={`secret-${secret.name}`} class="pg-input" type="password" autocomplete="off" bind:value={secrets[secret.name]} />
              {/each}
              <div class="pg-toolbar">
                <button class="pg-btn primary" disabled={busy}>{$t('Save')}</button>
                {#if platform.configured}<button type="button" class="pg-btn danger" on:click={() => remove(platform)}>{$t('Remove platform')}</button>{/if}
              </div>
            </form>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
</section>

<style>
  .name { text-transform: capitalize; }
  .pairing { flex-basis: 100%; margin: 0; }
  .pairing code { font-size: 1.1rem; padding: 0.15rem 0.4rem; background: var(--surface); border-radius: 4px; }
</style>
