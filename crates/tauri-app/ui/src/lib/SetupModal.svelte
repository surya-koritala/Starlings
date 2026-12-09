<script>
  // First run: the steps of `starlings setup` (provider, key, model, one
  // test call, then the configuration file), run by the backend.
  import { createEventDispatcher, onMount, tick } from 'svelte';
  import { call, isDesktop } from './backend.js';
  import { t } from './i18n.js';

  const dispatch = createEventDispatcher();

  let step = 1;
  let providers = [];
  let provider = 'anthropic';
  let model = '';
  let baseUrl = '';
  let apiKey = '';
  let test = true;
  let saving = false;
  let failure = '';
  let saved = null;
  let modal;
  let firstControl;
  let signIns = [];
  let signingIn = null;
  let signInStep = null;
  let signedIn = '';

  async function loadSignIns() {
    try { signIns = (await call('sign_ins', { provider })).filter(entry => !entry.refused); } catch { signIns = []; }
  }

  // Sign in with the provider's own page (or a code on another device);
  // the backend keeps the credential, as `starlings login` does.
  async function signIn(entry, device = false) {
    signingIn = entry.name;
    signInStep = null;
    failure = '';
    try {
      const result = await call('sign_in', { name: entry.name, device }, event => {
        if (!event?.sign_in) return;
        signInStep = event;
        if (!event.opened && !isDesktop() && event.sign_in === 'open') window.open(event.url, '_blank', 'noopener');
      });
      signedIn = result.message;
      await loadCatalog(false);
    } catch (error) {
      failure = String(error);
    } finally {
      signingIn = null;
      signInStep = null;
    }
  }

  $: chosen = providers.find(item => item.id === provider);

  function focusableControls() {
    if (!modal) return [];
    return Array.from(modal.querySelectorAll(
      'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'
    ));
  }

  function trapFocus(event) {
    if (event.key !== 'Tab') return;
    const controls = focusableControls();
    if (controls.length === 0) return;
    const first = controls[0];
    const last = controls[controls.length - 1];
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  }

  async function loadCatalog(choose = true) {
    try {
      const catalog = await call('setup_catalog');
      providers = catalog.providers;
      if (choose) {
        provider = providers.some(item => item.id === catalog.provider) ? catalog.provider : providers[0]?.id ?? provider;
        model = catalog.model || '';
      }
      await loadSignIns();
    } catch (error) {
      failure = $t('Setup is unavailable: {error}', { error });
    }
  }

  function changedProvider() {
    model = '';
    baseUrl = chosen?.local_url ?? '';
    signedIn = '';
    loadSignIns();
  }

  async function save() {
    saving = true;
    failure = '';
    const key = apiKey;
    apiKey = '';
    try {
      saved = await call('setup_save', {
        provider,
        model: model.trim() || null,
        base_url: baseUrl.trim() || null,
        api_key: key.trim() || null,
        test,
      });
      step = 2;
      await tick();
      firstControl?.focus();
    } catch (error) {
      failure = String(error);
    } finally {
      saving = false;
    }
  }

  function complete() {
    dispatch('complete');
  }

  loadCatalog();

  onMount(async () => {
    await tick();
    firstControl?.focus();
  });
</script>

<div class="modal-overlay">
  <div
    class="modal"
    bind:this={modal}
    role="dialog"
    tabindex="-1"
    aria-modal="true"
    aria-labelledby="setup-title"
    aria-describedby="setup-description"
    aria-busy={saving}
    on:keydown={trapFocus}
  >
    {#if step === 1}
      <div class="step-indicator">{$t('Step 1 of 2')}</div>
      <h1 id="setup-title">{$t('Welcome to Starlings')}</h1>
      <p id="setup-description">{$t('Choose a model provider. Starlings checks it with one short call before saving, as')} <code>starlings setup</code> {$t('does.')}</p>

      <label>
        {$t('Provider')}
        <select bind:this={firstControl} bind:value={provider} on:change={changedProvider}>
          {#each providers as item (item.id)}
            <option value={item.id}>{item.name}</option>
          {/each}
        </select>
      </label>

      {#if chosen?.key_optional || provider === 'openai-compatible'}
        <label>
          {$t('Server address')}
          <input bind:value={baseUrl} placeholder={chosen?.local_url ?? 'http://127.0.0.1:8000/v1'} />
        </label>
      {/if}

      {#if chosen?.takes_key}
        <label>
          {$t('API key')}
          <input
            type="password"
            bind:value={apiKey}
            autocomplete="new-password"
            placeholder={chosen.has_key ? $t('Leave blank to keep the key already found') : $t('Paste the key')}
          />
        </label>
        <p class="credential-note">{$t("The key goes to the operating system's credential store (or Starlings' owner-only key file), never into the configuration file, and is never shown again.")}</p>
      {/if}

      {#if signIns.length}
        <div class="sign-in" role="group" aria-label={$t('Sign in instead of pasting a key')}>
          {#each signIns as entry (entry.name)}
            <button type="button" class="secondary" disabled={Boolean(signingIn)} on:click={() => signIn(entry)}>{signingIn === entry.name ? $t('Waiting for the sign-in…') : $t('Sign in with {name}', { name: entry.title })}</button>
            {#if entry.device}<button type="button" class="link" disabled={Boolean(signingIn)} on:click={() => signIn(entry, true)}>{$t('Use a code on another device')}</button>{/if}
          {/each}
          {#if signInStep}
            <p role="status">
              {#if signInStep.sign_in === 'device'}{$t('Open {url} and enter the code {code}.', { url: signInStep.url, code: signInStep.code })}{:else}{$t('Finish signing in on the page that opened.')} <a href={signInStep.url} target="_blank" rel="noopener noreferrer">{$t('Open it again')}</a>{/if}
            </p>
          {/if}
          {#if signedIn}<p role="status" class="signed-in">{signedIn}</p>{/if}
        </div>
      {/if}

      <label>
        {$t('Model')}
        <input bind:value={model} placeholder={chosen?.default_model || $t('the first model the server lists')} />
      </label>
      <label class="check">
        <input type="checkbox" bind:checked={test} />
        {$t('Make one test call before saving')}
      </label>

      {#if failure}
        <div class="result error" role="alert"><pre>{failure}</pre></div>
      {/if}

      <button
        class="primary"
        on:click={save}
        disabled={saving || !chosen || (chosen.needs_key && !chosen.has_key && !apiKey.trim())}
      >
        {saving ? $t('Checking…') : $t('Save & Continue →')}
      </button>

    {:else}
      <div class="step-indicator">{$t('Step 2 of 2')}</div>
      <div class="success-icon" aria-hidden="true">✓</div>
      <h1 id="setup-title">{$t("You're all set!")}</h1>
      <p id="setup-description">{saved.tested_ms != null ? $t('{provider} with {model}, answered in {seconds} s.', { provider: chosen?.name ?? saved.provider, model: saved.model, seconds: (saved.tested_ms / 1000).toFixed(1) }) : $t('{provider} with {model}.', { provider: chosen?.name ?? saved.provider, model: saved.model })}{saved.key_stored ? ` ${$t('The key is kept in {store}.', { store: saved.key_stored })}` : ''}</p>
      <button class="primary" bind:this={firstControl} on:click={complete}>{$t('Start chatting →')}</button>
    {/if}
  </div>
</div>

<style>
  .modal-overlay { position: fixed; inset: 0; background: rgba(0,0,0,0.8); display: flex; align-items: center; justify-content: center; backdrop-filter: blur(4px); }
  .modal { background: #16162a; border: 1px solid #4a4a68; border-radius: 20px; padding: 2.5rem; width: 440px; max-width: 90vw; max-height: 90vh; overflow-y: auto; }
  .step-indicator { font-size: 0.75rem; color: #8bc5ff; text-transform: uppercase; letter-spacing: 0.1em; margin-bottom: 1rem; }
  h1 { margin: 0 0 0.5rem; font-size: 1.5rem; }
  p { color: #b9b9c8; margin: 0 0 1.5rem; line-height: 1.5; }
  label { display: block; margin-bottom: 1rem; font-size: 0.8rem; color: #c7c7d2; }
  select, input { display: block; width: 100%; min-height: 44px; margin-top: 0.3rem; padding: 0.6rem 0.75rem; border-radius: 8px; border: 1px solid #66667a; background: #1a1a2e; color: #eee; font-size: 0.9rem; }
  select:focus, input:focus { border-color: #8bc5ff; }
  .primary { width: 100%; min-height: 44px; padding: 0.75rem; border-radius: 10px; border: none; background: linear-gradient(135deg, #3276bd, #4f46c7); color: white; font-weight: 600; font-size: 0.95rem; cursor: pointer; margin-top: 0.5rem; }
  .primary:hover { opacity: 0.9; }
  .primary:disabled { opacity: 0.4; cursor: not-allowed; }
  .result.error { margin-top: 0.5rem; padding: 0.6rem; border-radius: 8px; font-size: 0.8rem; background: #2a1a1a; color: #fca5a5; border: 1px solid #7f1d1d; }
  .check { display: flex; gap: 0.5rem; align-items: center; }
  .check input { width: auto; min-height: 0; margin: 0; }
  .result pre { margin: 0; white-space: pre-wrap; font-family: inherit; }
  .sign-in { display: flex; flex-direction: column; gap: 0.4rem; margin-bottom: 1rem; }
  .sign-in .secondary { min-height: 40px; border-radius: 8px; border: 1px solid #66667a; background: #1a1a2e; color: #eee; cursor: pointer; }
  .sign-in .link { background: none; border: 0; color: #8bc5ff; text-decoration: underline; cursor: pointer; align-self: flex-start; padding: 0.2rem 0; }
  .sign-in p { margin: 0; font-size: 0.85rem; }
  .sign-in a { color: #8bc5ff; }
  .signed-in { color: #86efac !important; }
  .credential-note { font-size: 0.8rem; color: #c7c7d2; margin-bottom: 1rem; }
  .success-icon { font-size: 3rem; color: #4ade80; text-align: center; margin-bottom: 1rem; background: #1a3a2e; width: 80px; height: 80px; border-radius: 50%; display: flex; align-items: center; justify-content: center; margin: 0 auto 1.5rem; }
</style>
