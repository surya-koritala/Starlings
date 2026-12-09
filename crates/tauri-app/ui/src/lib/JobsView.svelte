<script>
  // Scheduled jobs of this profile: the list `starlings jobs list` shows.
  import { onMount } from 'svelte';
  import { call } from './backend.js';

  let jobs = null;
  let error = '';
  let stop = null;
  let reason = '';

  async function load() {
    try { jobs = await call('jobs'); stop = await call('estop'); error = ''; } catch (failure) { error = String(failure); }
  }

  async function emergency(command) {
    try { stop = await call(command, command === 'estop_engage' ? { reason } : {}); reason = ''; } catch (failure) { error = String(failure); }
  }

  async function act(command, id) {
    try { await call(command, { id }); } catch (failure) { error = String(failure); return; }
    await load();
  }

  function state(job) {
    if (job.paused) return 'paused';
    return job.next_run ? `next ${job.next_run}` : 'done';
  }

  onMount(load);
</script>

<section class="page" aria-labelledby="jobs-heading">
  <h1 id="jobs-heading">Scheduled jobs</h1>
  {#if error}<p role="alert">{error}</p>{/if}
  {#if stop}
    <div class="estop" class:engaged={stop.engaged}>
      <span>{stop.message}</span>
      {#if stop.engaged}
        <button on:click={() => emergency('estop_release')}>Release the emergency stop</button>
      {:else}
        <input bind:value={reason} placeholder="Reason (optional)" aria-label="Emergency stop reason" />
        <button on:click={() => emergency('estop_engage')}>Emergency stop: every agent</button>
      {/if}
    </div>
  {/if}
  {#if !jobs}
    {#if !error}<p>Loading…</p>{/if}
  {:else}
    <p class="muted">{jobs.note}</p>
    <ul>
      {#each jobs.jobs as job (job.id)}
        <li>
          <div>
            <strong>{job.name}</strong>
            <span class="muted">{job.schedule} · {state(job)}{job.last_status ? ` · last ${job.last_status}` : ''}{job.deliver ? ` · to ${job.deliver}` : ''}</span>
          </div>
          <div class="actions">
            {#if job.paused}
              <button on:click={() => act('job_resume', job.id)} aria-label={`Resume job ${job.id}`}>Resume</button>
            {:else}
              <button on:click={() => act('job_pause', job.id)} aria-label={`Pause job ${job.id}`}>Pause</button>
            {/if}
            <button on:click={() => act('job_remove', job.id)} aria-label={`Remove job ${job.id}`}>Remove</button>
          </div>
        </li>
      {:else}
        <li class="muted">No scheduled jobs.</li>
      {/each}
    </ul>
  {/if}
</section>

<style>
  .page { padding: 1.5rem; overflow-y: auto; }
  h1 { margin: 0 0 0.75rem; font-size: 1.2rem; }
  .muted { color: #a7a7b8; }
  ul { list-style: none; padding: 0; display: flex; flex-direction: column; gap: 0.5rem; }
  li { display: flex; justify-content: space-between; gap: 1rem; flex-wrap: wrap; font-size: 0.85rem; }
  li > div:first-child { display: flex; flex-direction: column; gap: 0.15rem; }
  .actions { display: flex; gap: 0.4rem; align-items: center; }
  .estop { display: flex; gap: 0.5rem; align-items: center; flex-wrap: wrap; margin-bottom: 1rem; font-size: 0.85rem; }
  .estop.engaged { color: #ffb4b4; }
  input { background: #1b1b2c; color: inherit; border: 1px solid #3a3a5c; border-radius: 4px; padding: 0.2rem 0.4rem; }
  button { background: #262640; color: inherit; border: 1px solid #3a3a5c; border-radius: 4px; padding: 0.2rem 0.6rem; cursor: pointer; }
</style>
