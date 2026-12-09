<script>
  // Tokens and cost across conversations, by model and by conversation.
  import { onMount } from 'svelte';
  import { call } from './backend.js';
  import { dollars } from './chatLogic.js';
  import { t } from './i18n.js';

  let usage = null;
  let error = '';

  onMount(async () => {
    try { usage = await call('usage'); } catch (failure) { error = String(failure); }
  });
</script>

<section class="page" aria-labelledby="usage-heading">
  <h1 id="usage-heading">{$t('Usage and cost')}</h1>
  {#if error}
    <p role="alert">{error}</p>
  {:else if !usage}
    <p>{$t('Loading…')}</p>
  {:else}
    <p class="total">{$t('{count} tokens', { count: usage.tokens })}{usage.cost_usd != null ? ` · ${dollars(usage.cost_usd, usage.cost_estimated)}` : ''}</p>
    {#if usage.cost_estimated}<p class="muted">{$t('≈ is an estimate from list prices; configure')} <code>[budgets]</code> {$t('pricing for exact charges.')}</p>{/if}
    <h2>{$t('By model')}</h2>
    {#if usage.models.length}
      <div class="scroll">
        <table>
          <thead><tr><th scope="col">{$t('Model')}</th><th scope="col">{$t('Turns')}</th><th scope="col">{$t('Input')}</th><th scope="col">{$t('Cached')}</th><th scope="col">{$t('Output')}</th><th scope="col">{$t('Cost')}</th></tr></thead>
          <tbody>
            {#each usage.models as row}
              <tr><td>{row.model || row.provider}</td><td>{row.turns}</td><td>{row.input_tokens}</td><td>{row.cached_tokens}</td><td>{row.output_tokens}</td><td>{dollars(row.cost_usd, row.cost_estimated) || '—'}</td></tr>
            {/each}
          </tbody>
        </table>
      </div>
    {:else}
      <p class="muted">{$t('No usage yet.')}</p>
    {/if}
    <h2>{$t('By conversation')}</h2>
    <ul>
      {#each usage.conversations as row (row.thread)}
        <li><span>{row.title}</span><span class="muted">{row.when} · {$t('{count} tokens', { count: row.tokens })}{row.cost_usd != null ? ` · ${dollars(row.cost_usd, row.cost_estimated)}` : ''}</span></li>
      {:else}
        <li class="muted">{$t('No conversation has used a model yet.')}</li>
      {/each}
    </ul>
  {/if}
</section>

<style>
  .page { padding: 1.5rem; overflow-y: auto; }
  h1 { margin: 0 0 0.5rem; font-size: 1.2rem; }
  h2 { font-size: 0.8rem; text-transform: uppercase; letter-spacing: 0.06em; color: #a7a7b8; margin: 1.25rem 0 0.5rem; }
  .total { font-size: 1.1rem; margin: 0; }
  .muted { color: #a7a7b8; }
  .scroll { overflow-x: auto; }
  table { border-collapse: collapse; width: 100%; font-size: 0.82rem; }
  th, td { text-align: left; padding: 0.35rem 0.6rem; border-bottom: 1px solid #262640; }
  ul { list-style: none; padding: 0; margin: 0; display: flex; flex-direction: column; gap: 0.35rem; }
  li { display: flex; justify-content: space-between; gap: 1rem; flex-wrap: wrap; font-size: 0.85rem; }
</style>
