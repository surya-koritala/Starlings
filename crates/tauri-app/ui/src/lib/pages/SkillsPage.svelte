<script>
  // Skills that apply to the open conversation: search, read what each
  // does, turn one on or off.
  import { onMount } from 'svelte';
  import { call } from '../backend.js';
  import { t } from '../i18n.js';
  import { currentThread } from '../shared.js';

  let skills = null;
  let error = '';
  let query = '';
  let thread = null;

  $: shown = (skills ?? []).filter(skill => !query.trim() || `${skill.name} ${skill.description}`.toLowerCase().includes(query.trim().toLowerCase()));

  async function load() {
    try {
      thread = $currentThread ?? await call('default_thread');
      skills = await call('skills', { thread });
      error = '';
    } catch (failure) { error = String(failure); }
  }

  async function toggle(skill) {
    try {
      await call('skill_set', { thread, name: skill.name, scope: skill.scope, enabled: !skill.enabled });
      await load();
    } catch (failure) { error = String(failure); }
  }

  let hubLine = 'browse';
  let hubOutput = '';
  let hubBusy = false;

  async function hub(line = hubLine) {
    hubBusy = true;
    try { hubOutput = await call('skill_hub', { line }); error = ''; await load(); } catch (failure) { hubOutput = String(failure.message ?? failure); } finally { hubBusy = false; }
  }

  onMount(load);
</script>

<section class="pg" aria-labelledby="skills-heading">
  <header class="pg-head"><h1 id="skills-heading">{$t('Skills')}</h1></header>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  {#if !skills}
    {#if !error}<p>{$t('Loading…')}</p>{/if}
  {:else}
    <div class="pg-toolbar">
      <label class="visually-hidden" for="skills-search">{$t('Search skills')}</label>
      <input id="skills-search" class="pg-input" type="search" placeholder={$t('Search skills')} bind:value={query} />
      <span class="pg-muted" aria-live="polite">{$t('{count} skills', { count: shown.length })}</span>
    </div>
    <ul class="pg-list">
      {#each shown as skill (`${skill.scope}/${skill.name}`)}
        <li>
          <div>
            <strong>{skill.name} <span class="pg-muted">{skill.version}</span></strong>
            <span class="pg-muted">{skill.description}</span>
            <span><span class="pg-tag">{skill.scope}</span><span class="pg-tag" class:on={skill.trust === 'trusted'}>{$t(skill.trust)}</span><span class="pg-tag">{$t(skill.source)}</span>{#if skill.enabled && !skill.visible}<span class="pg-tag">{$t('shadowed')}</span>{/if}</span>
          </div>
          <button class="pg-btn" on:click={() => toggle(skill)} aria-pressed={skill.enabled} aria-label={skill.enabled ? $t('Turn off {name}', { name: skill.name }) : $t('Turn on {name}', { name: skill.name })}>{skill.enabled ? $t('On') : $t('Off')}</button>
        </li>
      {:else}
        <li class="pg-muted">{$t('No skill matches.')}</li>
      {/each}
    </ul>
  {/if}
  <h2 id="hub-heading">{$t('Skills hub')}</h2>
  <p class="pg-muted">{$t('Search, browse, install, audit, update and compare skills from the built-in catalog and the configured sources.')}</p>
  <form class="pg-toolbar" aria-labelledby="hub-heading" on:submit|preventDefault={() => hub()}>
    <label class="visually-hidden" for="hub-line">{$t('Hub command')}</label>
    <input id="hub-line" class="pg-input wide" placeholder="search release notes | browse | install NAME | audit --all | update --check" bind:value={hubLine} />
    <button class="pg-btn primary" disabled={hubBusy}>{$t('Run')}</button>
    <button type="button" class="pg-btn" disabled={hubBusy} on:click={() => hub('update --check')}>{$t('Check for updates')}</button>
  </form>
  {#if hubOutput}<pre class="pg-pre" aria-live="polite">{hubOutput}</pre>{/if}
</section>

<style>
  .wide { flex: 1; min-width: 16rem; }
</style>
