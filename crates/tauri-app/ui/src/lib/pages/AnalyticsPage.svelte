<script>
  // Usage over time: tokens, turns, tool calls and cost per day and per
  // model, with the achievements recorded usage has earned.
  import { onMount } from 'svelte';
  import { call } from '../backend.js';
  import { t } from '../i18n.js';
  import { achievements, cost, tokens } from './util.js';
  import StarMap from '../StarMap.svelte';

  let days = 30;
  let data = null;
  let sessions = 0;
  let error = '';

  $: peak = Math.max(1, ...(data?.by_day ?? []).map(day => day.tokens));
  $: total = (data?.by_day ?? []).reduce((sum, day) => sum + day.cost_usd, 0);
  $: estimated = (data?.by_day ?? []).some(day => day.cost_estimated);
  $: earned = data ? achievements(data, sessions) : [];

  async function load() {
    try {
      data = await call('insights', { days });
      sessions = (await call('sessions', {})).length ?? 0;
      error = '';
    } catch (failure) { error = String(failure); }
  }

  onMount(load);
</script>

<section class="pg" aria-labelledby="analytics-heading">
  <header class="pg-head">
    <h1 id="analytics-heading">{$t('Analytics')}</h1>
    <div class="pg-toolbar">
      <label for="analytics-days">{$t('Period')}</label>
      <select id="analytics-days" class="pg-input" bind:value={days} on:change={load}>
        {#each [7, 30, 90, 365] as count}<option value={count}>{$t('Last {count} days', { count })}</option>{/each}
      </select>
    </div>
  </header>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  {#if data}
    <div class="pg-cards">
      <div class="pg-card"><strong>{tokens(data.tokens)}</strong>{$t('tokens')}</div>
      <div class="pg-card"><strong>{data.turns}</strong>{$t('turns')}</div>
      <div class="pg-card"><strong>{data.tool_calls}</strong>{$t('tool calls')}</div>
      <div class="pg-card"><strong>{cost(total, estimated) || '$0.00'}</strong>{$t('cost')}</div>
      <div class="pg-card"><strong>{data.active_days}</strong>{$t('active days')}</div>
    </div>
    {#if estimated}<p class="pg-muted">{$t('~ marks an estimate from list prices.')}</p>{/if}
    <h2>{$t('Tokens per day')}</h2>
    {#if data.by_day.length}
      <ul class="bars" aria-label={$t('Tokens per day')}>
        {#each data.by_day as day}
          <li title={`${day.day}: ${day.tokens}`}>
            <span class="bar" style={`height: ${Math.max(2, (day.tokens / peak) * 100)}%`}></span>
            <span class="visually-hidden">{$t('{day}: {tokens} tokens, {turns} turns, {cost}', { day: day.day, tokens: day.tokens, turns: day.turns, cost: cost(day.cost_usd, day.cost_estimated) })}</span>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="pg-muted">{$t('No usage in this period.')}</p>
    {/if}
    <h2>{$t('By model')}</h2>
    <table class="pg-table">
      <thead><tr><th scope="col">{$t('Model')}</th><th scope="col">{$t('Turns')}</th><th scope="col">{$t('Tokens')}</th><th scope="col">{$t('Cost')}</th></tr></thead>
      <tbody>
        {#each data.by_model as row}
          <tr><th scope="row">{row.model || row.provider}</th><td>{row.turns}</td><td>{tokens(row.tokens)}</td><td>{cost(row.cost_usd)}</td></tr>
        {:else}
          <tr><td colspan="4" class="pg-muted">{$t('No usage in this period.')}</td></tr>
        {/each}
      </tbody>
    </table>
    <h2>{$t('Achievements')}</h2>
    <ul class="pg-cards achievements">
      {#each earned as goal (goal.id)}
        <li class="pg-card" class:earned={goal.earned}>
          <span aria-hidden="true">{goal.earned ? '★' : '☆'}</span> <b>{$t(goal.title)}</b>
          <span class="pg-muted">{$t(goal.detail)} · {goal.value}/{goal.target}</span>
          <span class="visually-hidden">{goal.earned ? $t('earned') : $t('not earned yet')}</span>
        </li>
      {/each}
    </ul>
    <h2>{$t('What Starlings has learned')}</h2>
    <StarMap />
  {:else if !error}
    <p>{$t('Loading…')}</p>
  {/if}
</section>

<style>
  .bars { list-style: none; margin: 0; padding: 0; display: flex; align-items: flex-end; gap: 2px; height: 9rem; border-bottom: 1px solid var(--border); }
  .bars li { flex: 1; height: 100%; display: flex; align-items: flex-end; }
  .bar { display: block; width: 100%; background: var(--accent); border-radius: 2px 2px 0 0; }
  .achievements { list-style: none; padding: 0; margin: 0; }
  .achievements li { display: flex; flex-direction: column; gap: 0.2rem; border-style: dashed; }
  .achievements li.earned { border-style: solid; border-color: var(--warning); }
</style>
