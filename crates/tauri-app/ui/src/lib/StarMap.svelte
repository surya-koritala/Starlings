<script>
  // What Starlings has learned, as a sky: each skill and memory entry is a
  // star placed by its name; skills the agent wrote itself and pinned
  // memories shine brighter. Nothing is invented: an empty sky means
  // nothing is learned yet.
  import { onMount } from 'svelte';
  import { call } from './backend.js';
  import { t } from './i18n.js';
  import { currentThread } from './shared.js';
  import { starPoint } from './starmap.js';

  let stars = null;
  let error = '';

  onMount(async () => {
    try {
      const thread = $currentThread ?? await call('default_thread');
      const [skills, memory] = await Promise.all([call('skills', { thread }), call('memory', { thread })]);
      stars = [
        ...skills.map(skill => ({ kind: 'skill', label: skill.name, bright: skill.source === 'agent_authored', on: skill.enabled })),
        ...memory.map(entry => ({ kind: 'memory', label: entry.content, bright: entry.pinned, on: true })),
      ].map(star => ({ ...star, ...starPoint(`${star.kind}:${star.label}`) }));
    } catch (failure) { error = String(failure); }
  });
</script>

{#if error}<p class="pg-error" role="alert">{error}</p>{/if}
{#if stars}
  <figure>
    <svg viewBox="0 0 100 50" role="img" aria-label={$t('{skills} skills and {memories} memories', { skills: stars.filter(star => star.kind === 'skill').length, memories: stars.filter(star => star.kind === 'memory').length })}>
      {#each stars as star}
        <circle cx={star.x} cy={star.y} r={star.bright ? 1.1 : 0.6} class={star.kind} class:off={!star.on}><title>{star.label}</title></circle>
      {/each}
    </svg>
    <figcaption class="pg-muted">{stars.length ? $t('Blue stars are skills, gold stars are memories; brighter ones were written by the agent or pinned.') : $t('Nothing learned yet.')}</figcaption>
  </figure>
{/if}

<style>
  figure { margin: 0; }
  svg { width: 100%; max-height: 18rem; background: var(--bg-deep); border-radius: 8px; border: 1px solid var(--border-soft); }
  .skill { fill: #7aa2ff; }
  .memory { fill: #fcd34d; }
  .off { opacity: 0.35; }
</style>
