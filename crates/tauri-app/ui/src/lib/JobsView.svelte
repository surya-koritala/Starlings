<script>
  // Scheduled jobs, when the runtime has them.
  import { onMount } from 'svelte';
  import { call } from './backend.js';

  let jobs = null;
  let error = '';

  onMount(async () => {
    try { jobs = await call('jobs'); } catch (failure) { error = String(failure); }
  });
</script>

<section class="page" aria-labelledby="jobs-heading">
  <h1 id="jobs-heading">Scheduled jobs</h1>
  {#if error}
    <p role="alert">{error}</p>
  {:else if !jobs}
    <p>Loading…</p>
  {:else if !jobs.available}
    <p class="muted">{jobs.note}</p>
  {:else}
    <ul>
      {#each jobs.jobs as job}
        <li><strong>{job.name}</strong> <span class="muted">{job.schedule} · next {job.next_run ?? '—'}</span></li>
      {:else}
        <li class="muted">No scheduled jobs.</li>
      {/each}
    </ul>
  {/if}
</section>

<style>
  .page { padding: 1.5rem; }
  h1 { margin: 0 0 0.75rem; font-size: 1.2rem; }
  .muted { color: #a7a7b8; }
  ul { list-style: none; padding: 0; }
</style>
