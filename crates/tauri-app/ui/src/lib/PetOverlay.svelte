<script>
  // The pet of `chat.pet` in a corner of the window: resting, or busy while
  // a turn runs, as in the terminal chat. A click hides it until the next
  // start.
  import { onMount } from 'svelte';
  import { call } from './backend.js';
  import { t } from './i18n.js';
  import { pet, turnRunning } from './shared.js';

  let hidden = false;

  onMount(async () => {
    try {
      const { pets, current } = await call('pets');
      pet.set(pets.find(item => item.name === current) ?? null);
    } catch {}
  });
</script>

{#if $pet && !hidden}
  <button class="pet" class:busy={$turnRunning} on:click={() => (hidden = true)} title={$t('Hide the pet')} aria-label={$t('{name}, hide the pet', { name: $pet.name })}>
    <span aria-hidden="true">{$turnRunning ? $pet.working : $pet.resting}</span>
  </button>
{/if}

<style>
  .pet { position: fixed; right: 1rem; bottom: 5.5rem; z-index: 50; background: var(--surface-2); color: var(--text); border: 1px solid var(--border-2); border-radius: 999px; padding: 0.35rem 0.8rem; font-family: ui-monospace, 'SF Mono', Menlo, Consolas, monospace; cursor: pointer; opacity: 0.9; }
  .pet.busy span { display: inline-block; animation: bob 0.8s ease-in-out infinite; }
  @keyframes bob { 50% { transform: translateY(-3px); } }
  @media (prefers-reduced-motion: reduce) { .pet.busy span { animation: none; } }
</style>
