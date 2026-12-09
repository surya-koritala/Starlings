<script>
  // Scheduled jobs of this profile: add, edit, pause, resume, run now and
  // remove, with the last run's result.
  import { onMount } from 'svelte';
  import { call } from './backend.js';
  import { t } from './i18n.js';
  import { openInChat } from './shared.js';

  let jobs = null;
  let error = '';
  let notice = '';
  let form = { schedule: '', prompt: '', deliver: '' };
  let editing = null;
  let shown = null;
  let busy = false;
  let stop = null;
  let reason = '';

  async function load() {
    try { jobs = await call('jobs'); stop = await call('estop'); error = ''; } catch (failure) { error = String(failure); }
  }

  async function emergency(command) {
    try { stop = await call(command, command === 'estop_engage' ? { reason } : {}); reason = ''; } catch (failure) { error = String(failure); }
  }

  async function act(command, id) {
    try {
      const result = await call(command, { id });
      notice = typeof result === 'string' ? result : (result?.text ?? '');
    } catch (failure) { error = String(failure); return; }
    await load();
  }

  async function submit() {
    busy = true;
    try {
      if (editing) {
        await call('job_edit', { id: editing, ...form });
        notice = $t('Job {id} changed.', { id: editing });
      } else {
        notice = await call('job_add', { ...form, deliver: form.deliver || null });
      }
      form = { schedule: '', prompt: '', deliver: '' };
      editing = null;
      error = '';
      await load();
    } catch (failure) { error = String(failure); } finally { busy = false; }
  }

  function edit(job) {
    editing = job.id;
    form = { schedule: job.schedule_text ?? job.schedule, prompt: job.prompt, deliver: job.deliver ?? '' };
  }

  async function details(job) {
    if (shown?.id === job.id) { shown = null; return; }
    try { shown = await call('job_show', { id: job.id }); } catch (failure) { error = String(failure); }
  }

  function state(job) {
    if (job.paused) return $t('paused');
    return job.next_run ? $t('next {time}', { time: job.next_run }) : $t('done');
  }

  onMount(load);
</script>

<section class="page pg" aria-labelledby="jobs-heading">
  <h1 id="jobs-heading">{$t('Scheduled jobs')}</h1>
  {#if error}<p role="alert" class="pg-error">{error}</p>{/if}
  {#if notice}<p role="status" class="pg-notice">{notice}</p>{/if}
  {#if stop}
    <div class="estop" class:engaged={stop.engaged}>
      <span>{stop.message}</span>
      {#if stop.engaged}
        <button class="pg-btn" on:click={() => emergency('estop_release')}>{$t('Release the emergency stop')}</button>
      {:else}
        <input bind:value={reason} placeholder={$t('Reason (optional)')} aria-label={$t('Emergency stop reason')} />
        <button class="pg-btn" on:click={() => emergency('estop_engage')}>{$t('Emergency stop: every agent')}</button>
      {/if}
    </div>
  {/if}
  {#if !jobs}
    {#if !error}<p>{$t('Loading…')}</p>{/if}
  {:else}
    <p class="muted">{$t('Jobs run on schedule while `starlings gateway` is running; Run now works here too.')}</p>
    <form class="job-form" on:submit|preventDefault={submit} aria-label={editing ? $t('Change job {id}', { id: editing }) : $t('Add a job')}>
      <label for="job-schedule">{$t('Schedule')}</label>
      <input id="job-schedule" class="pg-input" required placeholder={$t('every day at 9am')} bind:value={form.schedule} />
      <label for="job-prompt">{$t('Prompt')}</label>
      <textarea id="job-prompt" class="pg-input" required rows="2" placeholder={$t('What each run asks')} bind:value={form.prompt}></textarea>
      <label for="job-deliver">{$t('Deliver to (optional)')}</label>
      <input id="job-deliver" class="pg-input" placeholder="telegram:123456" bind:value={form.deliver} />
      <div class="actions">
        <button class="pg-btn primary" disabled={busy}>{editing ? $t('Save changes') : $t('Add job')}</button>
        {#if editing}<button type="button" class="pg-btn" on:click={() => { editing = null; form = { schedule: '', prompt: '', deliver: '' }; }}>{$t('Cancel')}</button>{/if}
      </div>
    </form>
    <ul>
      {#each jobs.jobs as job (job.id)}
        <li>
          <div>
            <strong>{job.name}</strong>
            <span class="muted">{job.schedule} · {state(job)}{job.last_status ? ` · ${$t('last {status}', { status: job.last_status })}` : ''}{job.deliver ? ` · ${$t('to {target}', { target: job.deliver })}` : ''}{job.run_count ? ` · ${$t('{count} runs', { count: job.run_count })}` : ''}</span>
          </div>
          <div class="actions">
            <button on:click={() => act('job_run', job.id)} aria-label={$t('Run now job {id}', { id: job.id })}>{$t('Run now')}</button>
            {#if job.paused}
              <button on:click={() => act('job_resume', job.id)} aria-label={$t('Resume job {id}', { id: job.id })}>{$t('Resume')}</button>
            {:else}
              <button on:click={() => act('job_pause', job.id)} aria-label={$t('Pause job {id}', { id: job.id })}>{$t('Pause')}</button>
            {/if}
            <button on:click={() => edit(job)} aria-label={$t('Edit job {id}', { id: job.id })}>{$t('Edit')}</button>
            <button on:click={() => details(job)} aria-expanded={shown?.id === job.id} aria-label={$t('Result of job {id}', { id: job.id })}>{$t('Result')}</button>
            <button on:click={() => act('job_remove', job.id)} aria-label={$t('Remove job {id}', { id: job.id })}>{$t('Remove')}</button>
          </div>
          {#if shown?.id === job.id}
            <div class="result">
              <p class="muted">{shown.last_run_at ? $t('Last run {time}: {status}', { time: shown.last_run_at, status: shown.last_status ?? '' }) : $t('This job has not run yet.')}</p>
              {#if shown.last_output}<pre>{shown.last_output}</pre>{/if}
              {#if shown.agent_id}<button class="pg-btn" on:click={() => openInChat(shown.agent_id)}>{$t("Open the job's conversation")}</button>{/if}
            </div>
          {/if}
        </li>
      {:else}
        <li class="muted">{$t('No scheduled jobs.')}</li>
      {/each}
    </ul>
  {/if}
</section>

<style>
  .page { padding: 1.5rem; overflow-y: auto; }
  h1 { margin: 0 0 0.75rem; font-size: 1.2rem; }
  .muted { color: var(--muted); }
  ul { list-style: none; padding: 0; display: flex; flex-direction: column; gap: 0.5rem; }
  li { display: flex; justify-content: space-between; gap: 1rem; flex-wrap: wrap; font-size: 0.85rem; }
  li > div:first-child { display: flex; flex-direction: column; gap: 0.15rem; }
  .actions { display: flex; gap: 0.4rem; align-items: center; flex-wrap: wrap; }
  .actions button:not(.pg-btn) { background: var(--control); color: inherit; border: 1px solid var(--border-2); border-radius: 4px; padding: 0.2rem 0.6rem; cursor: pointer; min-height: 32px; }
  .job-form { display: grid; grid-template-columns: max-content 1fr; gap: 0.4rem 0.75rem; align-items: center; max-width: 44rem; margin: 0.75rem 0 1rem; }
  .job-form .actions { grid-column: 2; }
  .result { flex-basis: 100%; }
  pre { white-space: pre-wrap; overflow-wrap: anywhere; background: var(--surface); border: 1px solid var(--border-soft); border-radius: 6px; padding: 0.5rem; max-height: 16rem; overflow: auto; }
  @media (max-width: 700px) { .job-form { grid-template-columns: 1fr; } .job-form .actions { grid-column: 1; } }
  .estop { display: flex; gap: 0.5rem; align-items: center; flex-wrap: wrap; margin-bottom: 1rem; font-size: 0.85rem; }
  .estop.engaged { color: var(--danger, #c0392b); }
</style>
