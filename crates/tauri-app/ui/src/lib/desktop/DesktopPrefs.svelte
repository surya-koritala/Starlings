<script>
  // Every desktop preference (desktop.toml). On the web dashboard only the
  // notification settings exist; they are kept in this browser.
  import { onMount } from 'svelte';
  import { t } from '../i18n.js';
  import { NOTIFICATION_KINDS, acceleratorFromEvent, checkUpdateNow, loadPrefs, notifyEvent, onShellEvent, savePrefs } from './shell.js';

  let view = null;
  let prefs = null;
  let message = '';
  let failure = '';
  let recording = '';
  let checking = false;
  let updateMessage = '';
  $: web = Boolean(view?.web);

  async function load() {
    try {
      view = await loadPrefs();
      prefs = structuredClone(view.prefs);
      if (!view.web && prefs.updates.endpoint == null) prefs.updates.endpoint = '';
      if (!view.web && prefs.terminal.shell == null) prefs.terminal.shell = '';
    } catch (error) {
      failure = String(error);
    }
  }

  async function save() {
    message = '';
    failure = '';
    const next = structuredClone(prefs);
    if (!web) {
      next.updates.endpoint = next.updates.endpoint.trim() || null;
      next.terminal.shell = next.terminal.shell.trim() || null;
      next.updates.interval_hours = Math.max(1, Math.round(Number(next.updates.interval_hours) || 24));
    }
    try {
      view = await savePrefs(next);
      message = $t('desktop.prefs.saved');
    } catch (error) {
      failure = String(error);
    }
  }

  function record(event, name) {
    if (recording !== name) return;
    event.preventDefault();
    if (event.key === 'Escape') { recording = ''; return; }
    const accelerator = acceleratorFromEvent(event);
    if (!accelerator) return;
    prefs.shortcuts[name] = accelerator;
    recording = '';
    save();
  }

  async function testNotification() {
    const shown = await notifyEvent('manual', {
      title: $t('desktop.notifications.test_title'),
      body: $t('desktop.notifications.test_body'),
    });
    message = $t(shown ? 'desktop.notifications.test_shown' : 'desktop.notifications.test_blocked');
  }

  async function checkNow() {
    checking = true;
    updateMessage = '';
    try { await checkUpdateNow(); } catch (error) { updateMessage = $t('desktop.updates.error', { error }); }
    checking = false;
  }

  function onEvent(event) {
    if (event.kind === 'update_available') updateMessage = $t('desktop.updates.available', { version: event.update.version });
    else if (event.kind === 'update_none' && event.manual) updateMessage = $t('desktop.updates.none');
    else if (event.kind === 'update_error' && event.manual) updateMessage = $t('desktop.updates.error', { error: event.error });
  }

  onMount(() => {
    load();
    onShellEvent(onEvent).catch(() => {});
  });

  const SHORTCUTS = ['quick_entry', 'command_palette', 'new_conversation'];
  const TRAY = ['enabled', 'close_to_tray', 'minimize_to_tray', 'start_minimized'];
</script>

<section class="desktop-prefs" aria-labelledby="desktop-prefs-heading">
  <h2 id="desktop-prefs-heading">{$t('desktop.prefs.title')}</h2>
  {#if failure}<p role="alert" class="error">{failure}</p>{/if}
  <p role="status" aria-live="polite" class="status">{message}</p>
  {#if !prefs}
    {#if !failure}<p>{$t('desktop.prefs.loading')}</p>{/if}
  {:else}
    {#if view.load_error}<p role="alert" class="error">{$t('desktop.prefs.load_error', { error: view.load_error })}</p>{/if}

    {#if !web}
      <fieldset>
        <legend>{$t('desktop.tray.title')}</legend>
        {#each TRAY as key}
          <label class="check">
            <input type="checkbox" bind:checked={prefs.tray[key]} on:change={save} disabled={key !== 'enabled' && !prefs.tray.enabled} />
            <span>{$t(`desktop.tray.${key}`)}</span>
          </label>
        {/each}
      </fieldset>
    {/if}

    <fieldset>
      <legend>{$t('desktop.notifications.title')}</legend>
      {#if web}<p class="muted">{$t('desktop.notifications.web_note')}</p>{/if}
      <label class="check">
        <input type="checkbox" bind:checked={prefs.notifications.enabled} on:change={save} />
        <span>{$t('desktop.notifications.enabled')}</span>
      </label>
      <label class="check">
        <input type="checkbox" bind:checked={prefs.notifications.only_unfocused} on:change={save} disabled={!prefs.notifications.enabled} />
        <span>{$t('desktop.notifications.only_unfocused')}</span>
      </label>
      {#each NOTIFICATION_KINDS.filter(kind => !web || kind !== 'update_available') as kind}
        <label class="check">
          <input type="checkbox" bind:checked={prefs.notifications[kind]} on:change={save} disabled={!prefs.notifications.enabled} />
          <span>{$t(`desktop.notifications.${kind}`)}</span>
        </label>
      {/each}
      <button type="button" on:click={testNotification}>{$t('desktop.notifications.test')}</button>
    </fieldset>

    {#if !web}
      <fieldset>
        <legend>{$t('desktop.shortcuts.title')}</legend>
        {#if view.hotkey_error}<p role="alert" class="error">{$t('desktop.shortcuts.hotkey_error', { error: view.hotkey_error })}</p>{/if}
        <label class="check">
          <input type="checkbox" bind:checked={prefs.shortcuts.quick_entry_enabled} on:change={save} />
          <span>{$t('desktop.shortcuts.quick_entry_enabled')}</span>
        </label>
        {#each SHORTCUTS as name}
          <div class="row">
            <label for={`shortcut-${name}`}>{$t(`desktop.shortcuts.${name}`)}</label>
            <input
              id={`shortcut-${name}`}
              bind:value={prefs.shortcuts[name]}
              on:change={save}
              on:keydown={event => record(event, name)}
              placeholder={recording === name ? $t('desktop.shortcuts.recording') : ''}
              spellcheck="false"
            />
            <button
              type="button"
              aria-pressed={recording === name}
              aria-label={$t('desktop.shortcuts.record_label', { name: $t(`desktop.shortcuts.${name}`) })}
              on:click={() => { recording = recording === name ? '' : name; document.getElementById(`shortcut-${name}`)?.focus(); }}
            >{recording === name ? $t('desktop.shortcuts.recording') : $t('desktop.shortcuts.record')}</button>
          </div>
        {/each}
      </fieldset>

      <fieldset>
        <legend>{$t('desktop.hud.title')}</legend>
        <label class="check">
          <input type="checkbox" bind:checked={prefs.hud.enabled} on:change={save} />
          <span>{$t('desktop.hud.enabled')}</span>
        </label>
      </fieldset>

      <fieldset>
        <legend>{$t('desktop.updates.title')}</legend>
        <div class="row">
          <label for="update-channel">{$t('desktop.updates.channel')}</label>
          <select id="update-channel" bind:value={prefs.updates.channel} on:change={save}>
            <option value="stable">{$t('desktop.updates.channel_stable')}</option>
            <option value="preview">{$t('desktop.updates.channel_preview')}</option>
          </select>
        </div>
        <label class="check">
          <input type="checkbox" bind:checked={prefs.updates.auto_check} on:change={save} />
          <span>{$t('desktop.updates.auto_check')}</span>
        </label>
        <div class="row">
          <label for="update-interval">{$t('desktop.updates.interval_hours')}</label>
          <input id="update-interval" type="number" min="1" max="720" bind:value={prefs.updates.interval_hours} on:change={save} disabled={!prefs.updates.auto_check} />
        </div>
        <div class="row">
          <label for="update-endpoint">{$t('desktop.updates.endpoint')}</label>
          <input id="update-endpoint" type="url" bind:value={prefs.updates.endpoint} on:change={save} placeholder="https://" spellcheck="false" />
        </div>
        <p class="muted">{$t('desktop.updates.note')}</p>
        <button type="button" on:click={checkNow} disabled={checking}>{checking ? $t('desktop.updates.checking') : $t('desktop.updates.check_now')}</button>
        <p role="status" aria-live="polite" class="status">{updateMessage}</p>
      </fieldset>

      <fieldset>
        <legend>{$t('desktop.terminal.title')}</legend>
        <label class="check">
          <input type="checkbox" bind:checked={prefs.terminal.enabled} on:change={save} />
          <span>{$t('desktop.terminal.enabled')}</span>
        </label>
        <div class="row">
          <label for="terminal-shell">{$t('desktop.terminal.shell')}</label>
          <input id="terminal-shell" bind:value={prefs.terminal.shell} on:change={save} spellcheck="false" />
        </div>
        <p class="muted">{$t('desktop.terminal.note')}</p>
      </fieldset>

      <fieldset>
        <legend>{$t('desktop.preview.title')}</legend>
        <label class="check">
          <input type="checkbox" bind:checked={prefs.preview.enabled} on:change={save} />
          <span>{$t('desktop.preview.enabled')}</span>
        </label>
      </fieldset>

      <p class="muted">{$t('desktop.prefs.file', { path: view.path })}</p>
    {/if}
  {/if}
</section>

<style>
  .desktop-prefs { display: flex; flex-direction: column; gap: 0.75rem; max-width: 46rem; }
  h2 { margin: 0; font-size: 1.1rem; }
  fieldset { border: 1px solid var(--border, #3a3a5c); border-radius: 8px; padding: 0.75rem 1rem; display: flex; flex-direction: column; gap: 0.4rem; min-width: 0; }
  legend { padding: 0 0.4rem; font-weight: 600; }
  .check { display: flex; align-items: center; gap: 0.6rem; min-height: 44px; cursor: pointer; }
  .check input { width: 1.2rem; height: 1.2rem; flex-shrink: 0; }
  .row { display: flex; align-items: center; gap: 0.6rem; flex-wrap: wrap; min-height: 44px; }
  .row label { flex: 1 1 14rem; }
  .row input, .row select { flex: 1 1 12rem; min-width: 0; min-height: 44px; padding: 0.4rem 0.6rem; border-radius: 6px; border: 1px solid var(--border-strong, #66667a); background: var(--surface, #1a1a2e); color: inherit; }
  button { align-self: flex-start; min-height: 44px; min-width: 44px; padding: 0.4rem 0.9rem; border-radius: 6px; border: 1px solid var(--border, #3a3a5c); background: var(--surface-2, #262640); color: inherit; cursor: pointer; }
  button:disabled, input:disabled { opacity: 0.55; cursor: not-allowed; }
  .muted { color: var(--muted, #a7a7b8); margin: 0; }
  .error { color: var(--danger, #fca5a5); margin: 0; }
  .status { margin: 0; min-height: 1.2em; color: var(--success, #9ce7b7); }
</style>
