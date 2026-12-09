<script>
  // Every key of the configuration file, from the configuration's own
  // schema: searched, edited by kind, reset to its default, or edited as a
  // whole file. A change is kept only when the file still loads.
  import { onMount } from 'svelte';
  import { call } from '../backend.js';
  import { t } from '../i18n.js';
  import { parseSetting, settingText } from './util.js';

  let schema = null;
  let error = '';
  let notice = '';
  let query = '';
  // A settings page of its own shows only these sections, without the
  // file view and the approvals control.
  export let only = null;
  export let title = null;
  let section = '';
  let changedOnly = false;
  let tab = 'keys';
  let drafts = {};
  let raw = '';
  let busy = false;
  let effectiveApprovals = 'manual';

  $: sections = schema ? [...new Set(schema.keys.map(key => key.section))].filter(name => !only || only.includes(name)) : [];
  $: shown = schema
    ? schema.keys.filter(key =>
        (!section || key.section === section)
        && (!only || only.includes(key.section))
        && (!changedOnly || key.set)
        && (!query.trim() || key.key.toLowerCase().includes(query.trim().toLowerCase())))
    : [];

  async function load() {
    try {
      schema = await call('config_schema');
      effectiveApprovals = (await call('system')).approvals_mode ?? 'manual';
      drafts = {};
      error = '';
    } catch (failure) { error = String(failure); }
  }

  async function loadRaw() {
    try { raw = (await call('config_raw')).text; error = ''; } catch (failure) { error = String(failure); }
  }

  function draft(key) {
    return key.key in drafts ? drafts[key.key] : settingText(key.kind, key.secret ? '' : key.value);
  }

  async function save(key, text) {
    busy = true;
    notice = '';
    try {
      const parsed = parseSetting(key.kind, text);
      await call('config_set', { key: key.key, ...parsed });
      notice = $t('Saved {key}.', { key: key.key });
      await load();
    } catch (failure) {
      error = `${key.key}: ${failure.message ?? failure}`;
    } finally { busy = false; }
  }

  async function reset(key) {
    busy = true;
    try {
      await call('config_unset', { key: key.key });
      notice = $t('{key} is back to its default.', { key: key.key });
      await load();
    } catch (failure) { error = String(failure); } finally { busy = false; }
  }

  async function saveRaw() {
    busy = true;
    try {
      await call('config_save_raw', { text: raw });
      notice = $t('The file is saved.');
      error = '';
      await load();
    } catch (failure) { error = String(failure); } finally { busy = false; }
  }

  function show(next) {
    tab = next;
    if (next === 'file') loadRaw();
  }

  onMount(load);
</script>

<section class="pg" aria-labelledby="settings-heading">
  <header class="pg-head">
    <h1 id="settings-heading">{title ?? $t('Configuration')}</h1>
    {#if !only}<div class="pg-tabs" role="tablist" aria-label={$t('Configuration views')}>
      <button role="tab" aria-selected={tab === 'keys'} class:active={tab === 'keys'} on:click={() => show('keys')}>{$t('Settings')}</button>
      <button role="tab" aria-selected={tab === 'file'} class:active={tab === 'file'} on:click={() => show('file')}>{$t('File')}</button>
    </div>{/if}
    <slot name="actions" />
  </header>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  {#if notice}<p class="pg-notice" role="status">{notice}</p>{/if}
  {#if !schema}
    {#if !error}<p>{$t('Loading…')}</p>{/if}
  {:else if tab === 'keys'}
    <p class="pg-muted">{schema.path} · {$t(schema.note)}</p>
    {#if !only}<div class="pg-toolbar approvals">
      <label for="approvals-mode"><strong>{$t('Approvals')}</strong></label>
      <select id="approvals-mode" class="pg-input" value={schema.keys.find(key => key.key === 'approvals.mode')?.value ?? effectiveApprovals} disabled={busy} on:change={event => save({ key: 'approvals.mode', kind: 'string' }, event.currentTarget.value)}>
        <option value="manual">{$t('Ask me (manual)')}</option>
        <option value="smart">{$t('A second model screens each call (smart)')}</option>
        <option value="off">{$t('Approve every call I may approve (off)')}</option>
      </select>
      <span class="pg-muted">{$t('The gate still decides every call; this only changes who answers approval requests.')}</span>
    </div>{/if}
    <div class="pg-toolbar">
      <label class="visually-hidden" for="settings-search">{$t('Search settings')}</label>
      <input id="settings-search" class="pg-input" type="search" placeholder={$t('Search settings')} bind:value={query} />
      <label class="visually-hidden" for="settings-section">{$t('Section')}</label>
      <select id="settings-section" class="pg-input" bind:value={section}>
        <option value="">{$t('All sections')}</option>
        {#each sections as name}<option value={name}>{name}</option>{/each}
      </select>
      <label class="pg-check"><input type="checkbox" bind:checked={changedOnly} /> {$t('Only changed')}</label>
      <span class="pg-muted" aria-live="polite">{$t('{count} settings', { count: shown.length })}</span>
    </div>
    <ul class="keys">
      {#each shown as key (key.key)}
        <li class:set={key.set}>
          <label for={`setting-${key.key}`}><code>{key.key}</code> <span class="pg-tag">{$t(key.kind)}</span>{#if key.set}<span class="pg-tag on">{$t('changed')}</span>{/if}</label>
          <div class="editor">
            {#if key.kind === 'boolean'}
              <select id={`setting-${key.key}`} class="pg-input" value={String(key.value)} disabled={busy} on:change={event => save(key, event.currentTarget.value)}>
                <option value="true">{$t('on')}</option>
                <option value="false">{$t('off')}</option>
              </select>
            {:else}
              <input
                id={`setting-${key.key}`}
                class="pg-input wide"
                type={key.secret ? 'password' : 'text'}
                autocomplete="off"
                spellcheck="false"
                placeholder={key.secret ? (key.set ? $t('set; type to replace') : $t('not set')) : (key.kind === 'unset' ? $t('not set; a TOML value') : '')}
                value={draft(key)}
                on:input={event => { drafts = { ...drafts, [key.key]: event.currentTarget.value }; }}
                on:keydown={event => event.key === 'Enter' && save(key, event.currentTarget.value)}
              />
              <button class="pg-btn" disabled={busy || !(key.key in drafts)} on:click={() => save(key, drafts[key.key])} aria-label={$t('Save {key}', { key: key.key })}>{$t('Save')}</button>
            {/if}
            {#if key.set}<button class="pg-btn" disabled={busy} on:click={() => reset(key)} aria-label={$t('Reset {key}', { key: key.key })}>{$t('Reset')}</button>{/if}
          </div>
        </li>
      {:else}
        <li class="pg-muted">{$t('No setting matches.')}</li>
      {/each}
    </ul>
  {:else}
    <p class="pg-muted">{schema.path}</p>
    <label class="visually-hidden" for="settings-raw">{$t('Configuration file')}</label>
    <textarea id="settings-raw" class="pg-input raw" spellcheck="false" bind:value={raw}></textarea>
    <div class="pg-toolbar">
      <button class="pg-btn primary" disabled={busy} on:click={saveRaw}>{$t('Save file')}</button>
      <button class="pg-btn" disabled={busy} on:click={loadRaw}>{$t('Discard changes')}</button>
    </div>
  {/if}
</section>

<style>
  .keys { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; }
  .keys li { display: grid; grid-template-columns: minmax(14rem, 2fr) 3fr; gap: 0.75rem; align-items: center; padding: 0.45rem 0.25rem; border-bottom: 1px solid var(--border-soft); }
  .keys li.set { background: var(--accent-bg); }
  .editor { display: flex; gap: 0.4rem; align-items: center; flex-wrap: wrap; }
  .wide { flex: 1; min-width: 10rem; }
  code { overflow-wrap: anywhere; }
  .raw { width: 100%; min-height: 55vh; font-family: ui-monospace, Menlo, Consolas, monospace; font-size: 0.85rem; }
  @media (max-width: 700px) { .keys li { grid-template-columns: 1fr; } }
</style>
