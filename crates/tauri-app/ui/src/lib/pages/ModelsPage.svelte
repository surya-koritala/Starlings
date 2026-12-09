<script>
  // The configured provider and model, the models the provider reports,
  // the fallback chain and the per-task models; a model is made the
  // default for new conversations in one click.
  import { onMount } from 'svelte';
  import { call } from '../backend.js';
  import { t } from '../i18n.js';
  import { tokens } from './util.js';

  let data = null;
  let error = '';
  let notice = '';
  let query = '';
  let custom = '';
  let busy = false;

  $: models = (data?.listing?.models ?? []).filter(model => !query.trim() || model.id.toLowerCase().includes(query.trim().toLowerCase()));

  async function load() {
    try { data = await call('models'); error = ''; } catch (failure) { error = String(failure); }
  }

  async function choose(model) {
    busy = true;
    try {
      const result = await call('model_set', { model });
      notice = $t('New conversations use {model}.', { model: result.model });
      await load();
    } catch (failure) { error = String(failure); } finally { busy = false; }
  }

  onMount(load);
</script>

<section class="pg" aria-labelledby="models-heading">
  <header class="pg-head"><h1 id="models-heading">{$t('Models')}</h1></header>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  {#if notice}<p class="pg-notice" role="status">{notice}</p>{/if}
  {#if !data}
    {#if !error}<p>{$t('Loading…')}</p>{/if}
  {:else}
    <p>{$t('Provider {provider}, model {model}.', { provider: data.provider, model: data.model || $t('the provider default') })}</p>
    {#if data.error || data.listing?.discovery_error}<p class="pg-muted">{$t('The provider did not list its models: {error}', { error: data.error ?? data.listing.discovery_error })}</p>{/if}
    <div class="pg-toolbar">
      <label class="visually-hidden" for="model-custom">{$t('Model name')}</label>
      <input id="model-custom" class="pg-input" placeholder={$t('Any model name')} bind:value={custom} on:keydown={event => event.key === 'Enter' && custom.trim() && choose(custom.trim())} />
      <button class="pg-btn" disabled={busy || !custom.trim()} on:click={() => choose(custom.trim())}>{$t('Use this model')}</button>
    </div>
    {#if data.listing?.models?.length}
      <label class="visually-hidden" for="model-search">{$t('Search models')}</label>
      <input id="model-search" class="pg-input" type="search" placeholder={$t('Search models')} bind:value={query} />
      <table class="pg-table">
        <thead><tr><th scope="col">{$t('Model')}</th><th scope="col">{$t('Context')}</th><th scope="col">{$t('Source')}</th><th scope="col"><span class="visually-hidden">{$t('Actions')}</span></th></tr></thead>
        <tbody>
          {#each models as model (model.id)}
            <tr>
              <th scope="row">{model.id}{#if model.id === data.model} <span class="pg-tag on">{$t('in use')}</span>{/if}</th>
              <td>{model.context_window ? tokens(model.context_window) : ''}</td>
              <td class="pg-muted">{model.source ?? ''}</td>
              <td>{#if model.id !== data.model}<button class="pg-btn" disabled={busy} on:click={() => choose(model.id)} aria-label={$t('Use {model}', { model: model.id })}>{$t('Use')}</button>{/if}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}
    <h2>{$t('Fallback chain')}</h2>
    {#if data.fallback?.length}
      <ol>{#each data.fallback as entry}<li>{entry.provider}{entry.model ? ` · ${entry.model}` : ''}</li>{/each}</ol>
    {:else}
      <p class="pg-muted">{$t('No fallback providers. Add [[fallback]] entries on the Settings page.')}</p>
    {/if}
    <h2>{$t('Models per task')}</h2>
    <pre class="pg-pre">{JSON.stringify(data.task_models ?? {}, null, 2)}</pre>
  {/if}
</section>
