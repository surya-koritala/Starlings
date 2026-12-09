<script>
  // Profiles: separate configuration, data and keys. List, build a new one,
  // choose the one used at the next start, delete.
  import { onMount } from 'svelte';
  import { call } from '../backend.js';
  import { t } from '../i18n.js';

  let data = null;
  let catalog = [];
  let error = '';
  let notice = '';
  let form = { name: '', clone: false, llm_provider: '', default_model: '', permission_profile: '', system_prompt: '' };
  let deleting = null;
  let confirm = '';
  let busy = false;

  async function load() {
    try {
      data = await call('profiles');
      catalog = (await call('setup_catalog')).providers;
      error = '';
    } catch (failure) { error = String(failure); }
  }

  async function run(command, args, done) {
    busy = true;
    try { await call(command, args); notice = done; error = ''; await load(); return true; } catch (failure) { error = String(failure); return false; } finally { busy = false; }
  }

  async function create() {
    if (await run('profile_create', form, $t('Created {name}. Start it with `starlings --profile {name}`.', { name: form.name }))) {
      form = { name: '', clone: false, llm_provider: '', default_model: '', permission_profile: '', system_prompt: '' };
    }
  }

  async function remove(profile) {
    if (await run('profile_delete', { name: profile.name, confirm }, $t('Deleted {name}.', { name: profile.name }))) {
      deleting = null;
      confirm = '';
    }
  }

  onMount(load);
</script>

<section class="pg" aria-labelledby="profiles-heading">
  <header class="pg-head"><h1 id="profiles-heading">{$t('Profiles')}</h1></header>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  {#if notice}<p class="pg-notice" role="status">{notice}</p>{/if}
  {#if !data}
    {#if !error}<p>{$t('Loading…')}</p>{/if}
  {:else}
    <p class="pg-muted">{$t(data.note)}</p>
    <ul class="pg-list">
      {#each data.profiles as profile (profile.name)}
        <li>
          <div>
            <strong>{profile.name}{#if profile.active} <span class="pg-tag on">{$t('in use')}</span>{/if}</strong>
            <span class="pg-muted">{profile.configured ? `${profile.provider} · ${profile.model}` : $t('not set up yet')} · {profile.config_dir}</span>
          </div>
          <div class="pg-toolbar">
            {#if !profile.active}
              <button class="pg-btn" disabled={busy} on:click={() => run('profile_use', { name: profile.name }, $t('{name} is used from the next start.', { name: profile.name }))} aria-label={$t('Use {name}', { name: profile.name })}>{$t('Use')}</button>
              {#if profile.name !== 'default'}
                <button class="pg-btn danger" on:click={() => { deleting = profile.name; confirm = ''; }} aria-label={$t('Delete {name}', { name: profile.name })}>{$t('Delete')}</button>
              {/if}
            {/if}
          </div>
          {#if deleting === profile.name}
            <form class="pg-toolbar confirm" on:submit|preventDefault={() => remove(profile)}>
              <label for="profile-confirm">{$t('This removes its configuration and data. Type {name} to confirm:', { name: profile.name })}</label>
              <input id="profile-confirm" class="pg-input" bind:value={confirm} autocomplete="off" />
              <button class="pg-btn danger" disabled={busy || confirm !== profile.name}>{$t('Delete profile')}</button>
              <button type="button" class="pg-btn" on:click={() => { deleting = null; }}>{$t('Cancel')}</button>
            </form>
          {/if}
        </li>
      {/each}
    </ul>

    <h2>{$t('New profile')}</h2>
    <form class="pg-form" on:submit|preventDefault={create}>
      <label for="profile-name">{$t('Name')}</label>
      <input id="profile-name" class="pg-input" required pattern="[a-z0-9][a-z0-9_-]*" maxlength="64" placeholder="work" bind:value={form.name} />
      <label class="pg-check"><input type="checkbox" bind:checked={form.clone} /> {$t("Start from this profile's configuration (not its keys or data)")}</label>
      <label for="profile-provider">{$t('Provider')}</label>
      <select id="profile-provider" class="pg-input" bind:value={form.llm_provider}>
        <option value="">{form.clone ? $t('Same as this profile') : $t('Choose later')}</option>
        {#each catalog as provider}<option value={provider.id}>{provider.name}</option>{/each}
      </select>
      <label for="profile-model">{$t('Model')}</label>
      <input id="profile-model" class="pg-input" placeholder={catalog.find(provider => provider.id === form.llm_provider)?.default_model ?? ''} bind:value={form.default_model} />
      <label for="profile-permission">{$t('Permission profile')}</label>
      <select id="profile-permission" class="pg-input" bind:value={form.permission_profile}>
        <option value="">{$t('Default')}</option>
        {#each ['read-only', 'standard', 'elevated', 'full-access'] as level}<option value={level}>{level}</option>{/each}
      </select>
      <label for="profile-prompt">{$t('System prompt (optional)')}</label>
      <textarea id="profile-prompt" class="pg-input" rows="3" bind:value={form.system_prompt}></textarea>
      <div class="pg-toolbar"><button class="pg-btn primary" disabled={busy}>{$t('Create profile')}</button></div>
    </form>
  {/if}
</section>

<style>
  .confirm { flex-basis: 100%; }
</style>
