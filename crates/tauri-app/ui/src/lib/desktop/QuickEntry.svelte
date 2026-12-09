<script>
  // The quick-entry window: one message starts a turn in a new conversation
  // and its answer streams here; the conversation opens in the main window
  // on request, or when the turn needs an answer.
  import { onMount, tick } from 'svelte';
  import { call } from '../backend.js';
  import { t } from '../i18n.js';
  import { applyItem, createTurn } from '../turnState.js';
  import { hideWindow, onShellEvent, setTurnStatus, showMain } from './shell.js';

  let input = '';
  let field;
  let thread = null;
  let turn = null;
  let failure = '';

  $: answer = turn ? [...turn.entries.filter(entry => entry.kind === 'agent').map(entry => entry.text), turn.streaming].filter(Boolean).join('\n\n') : '';
  $: tool = turn?.running ? turn.entries.filter(entry => entry.kind === 'tool' && entry.status === 'running').at(-1) : null;
  $: errors = turn ? turn.entries.filter(entry => entry.kind === 'error').map(entry => entry.text) : [];

  async function send() {
    const text = input.trim();
    if (!text || turn?.running) return;
    failure = '';
    input = '';
    try {
      thread = (await call('new_session')).thread;
      turn = createTurn(crypto.randomUUID(), 'direct', text);
      setTurnStatus({ running: true, label: text.slice(0, 80), thread });
      await call('start_turn', { thread, input: text, mode: 'direct', turn_id: turn.turnId }, item => { turn = applyItem(turn, item); });
      turn = { ...turn, running: false };
    } catch (error) {
      failure = $t('desktop.quick.failed', { error });
      if (turn) turn = { ...turn, running: false };
    }
    setTurnStatus({ running: false, thread });
  }

  function onKey(event) {
    if (event.key === 'Escape') { event.preventDefault(); hideWindow(); }
    else if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) { event.preventDefault(); send(); }
  }

  async function openMain() {
    await showMain(thread);
    hideWindow();
  }

  onMount(() => {
    field?.focus();
    onShellEvent(async event => { if (event.kind === 'focus') { await tick(); field?.focus(); } }).catch(() => {});
  });
</script>

<svelte:window on:keydown={event => { if (event.key === 'Escape') hideWindow(); }} />

<main class="quick" aria-labelledby="quick-heading">
  <h1 id="quick-heading" class="visually-hidden">{$t('desktop.quick.title')}</h1>
  <div class="entry">
    <label class="visually-hidden" for="quick-input">{$t('desktop.quick.message')}</label>
    <textarea id="quick-input" rows="2" bind:this={field} bind:value={input} on:keydown={onKey} placeholder={$t('desktop.quick.placeholder')}></textarea>
    <button on:click={send} disabled={!input.trim() || turn?.running}>{$t('desktop.quick.send')}</button>
  </div>
  {#if failure}<p role="alert" class="error">{failure}</p>{/if}
  {#if turn}
    <div class="answer" role="log" aria-live="polite">
      <p class="asked">{turn.input}</p>
      {#if answer}<p class="text">{answer}</p>{/if}
      {#each errors as error}<p class="error">{error}</p>{/each}
      {#if turn.pending}
        <p role="alert">{$t('desktop.quick.needs_answer')}</p>
      {:else if tool}
        <p class="muted">{$t('desktop.quick.tool', { name: tool.name })}</p>
      {:else if turn.running && !answer}
        <p class="muted">{$t('desktop.quick.working')}</p>
      {/if}
    </div>
  {/if}
  <div class="actions">
    {#if thread}<button on:click={openMain}>{$t('desktop.quick.open_main')}</button>{/if}
    <button on:click={hideWindow}>{$t('desktop.quick.close')}</button>
  </div>
</main>

<style>
  .quick { height: 100vh; display: flex; flex-direction: column; gap: 0.6rem; padding: 0.8rem; background: var(--surface, #12121f); color: var(--text, #e8e8f0); border: 1px solid var(--border, #3a3a5c); }
  .entry { display: flex; gap: 0.5rem; }
  textarea { flex: 1; min-width: 0; resize: none; padding: 0.6rem; border-radius: 8px; border: 1px solid var(--border-strong, #66667a); background: var(--surface-2, #1a1a2e); color: inherit; }
  button { min-height: 44px; min-width: 44px; padding: 0.4rem 0.9rem; border-radius: 6px; border: 1px solid var(--border, #3a3a5c); background: var(--surface-2, #262640); color: inherit; cursor: pointer; }
  button:disabled { opacity: 0.55; cursor: not-allowed; }
  .answer { flex: 1; overflow-y: auto; min-height: 0; }
  .answer p { margin: 0 0 0.4rem; white-space: pre-wrap; overflow-wrap: anywhere; }
  .asked, .muted { color: var(--muted, #a7a7b8); }
  .error { color: var(--danger, #fca5a5); }
  .actions { display: flex; gap: 0.5rem; justify-content: flex-end; }
</style>
