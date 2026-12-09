<script>
  // A terminal pane on the desktop: each line runs in the person's own
  // shell (not through an agent) and its output streams here. The working
  // directory follows `cd`.
  import { Channel, invoke } from '@tauri-apps/api/core';
  import { tick } from 'svelte';
  import { isDesktop } from '../backend.js';
  import { t } from '../i18n.js';

  export let cwd = '';

  const MAX_LINES = 5000;
  const desktop = isDesktop();
  let lines = [];
  let command = '';
  let running = null;
  let history = [];
  let cursor = 0;
  let log;
  let serial = 0;

  async function append(entries) {
    lines = [...lines, ...entries].slice(-MAX_LINES);
    await tick();
    if (log) log.scrollTop = log.scrollHeight;
  }

  async function run() {
    const line = command.trim();
    if (!line || running) return;
    command = '';
    history = [...history.filter(entry => entry !== line), line].slice(-200);
    cursor = history.length;
    const id = `terminal-${Date.now()}-${serial += 1}`;
    running = id;
    await append([{ stream: 'command', line: `${cwd || '~'} $ ${line}` }]);
    const output = new Channel();
    output.onmessage = message => append([message]);
    try {
      const result = await invoke('terminal_run', { id, command: line, cwd: cwd || null, onOutput: output });
      if (result.cwd) cwd = result.cwd;
      if (result.code !== 0) {
        await append([{ stream: 'status', line: result.code == null ? $t('desktop.terminal.stopped') : $t('desktop.terminal.exit', { code: result.code }) }]);
      }
    } catch (error) {
      await append([{ stream: 'stderr', line: String(error) }]);
    }
    running = null;
  }

  function stop() {
    if (running) invoke('terminal_kill', { id: running }).catch(() => {});
  }

  function onKey(event) {
    if (event.key === 'Enter' && !event.isComposing) { event.preventDefault(); run(); }
    else if (event.key === 'ArrowUp' && cursor > 0) { event.preventDefault(); cursor -= 1; command = history[cursor]; }
    else if (event.key === 'ArrowDown' && cursor < history.length) { event.preventDefault(); cursor += 1; command = history[cursor] ?? ''; }
    else if (event.key === 'c' && event.ctrlKey && running) { event.preventDefault(); stop(); }
  }
</script>

<section class="terminal" aria-labelledby="terminal-heading">
  <header>
    <h2 id="terminal-heading">{$t('desktop.terminal.title')}</h2>
    <button on:click={() => { lines = []; }}>{$t('desktop.terminal.clear')}</button>
  </header>
  {#if !desktop}
    <p>{$t('desktop.terminal.web')}</p>
  {:else}
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="log" bind:this={log} role="log" aria-label={$t('desktop.terminal.output')} tabindex="0">
      {#each lines as entry}<div class={entry.stream}>{entry.line}</div>{/each}
    </div>
    <div class="entry">
      <label for="terminal-command" class="cwd">{cwd || '~'} $<span class="visually-hidden"> {$t('desktop.terminal.command')}</span></label>
      <input id="terminal-command" bind:value={command} on:keydown={onKey} placeholder={$t('desktop.terminal.placeholder')} spellcheck="false" autocomplete="off" autocapitalize="off" />
      {#if running}
        <button on:click={stop}>{$t('desktop.terminal.stop')}</button>
      {:else}
        <button on:click={run} disabled={!command.trim()}>{$t('desktop.terminal.run')}</button>
      {/if}
    </div>
  {/if}
</section>

<style>
  .terminal { display: flex; flex-direction: column; gap: 0.5rem; height: 100%; min-height: 0; padding: 0.75rem; }
  header { display: flex; justify-content: space-between; align-items: center; }
  h2 { margin: 0; font-size: 1rem; }
  .log { flex: 1; min-height: 8rem; overflow: auto; padding: 0.6rem; border-radius: 6px; border: 1px solid var(--border, #3a3a5c); background: #0b0b14; color: #e8e8f0; font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 0.82rem; white-space: pre-wrap; overflow-wrap: anywhere; }
  .command { color: #9dccff; }
  .stderr { color: #fca5a5; }
  .status { color: #fde68a; }
  .entry { display: flex; gap: 0.5rem; align-items: center; }
  .cwd { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 0.8rem; color: var(--muted, #a7a7b8); max-width: 40%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  input { flex: 1; min-width: 0; min-height: 44px; padding: 0.4rem 0.6rem; border-radius: 6px; border: 1px solid var(--border-strong, #66667a); background: var(--surface, #1a1a2e); color: inherit; font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }
  button { min-height: 44px; min-width: 44px; padding: 0.4rem 0.9rem; border-radius: 6px; border: 1px solid var(--border, #3a3a5c); background: var(--surface-2, #262640); color: inherit; cursor: pointer; }
  button:disabled { opacity: 0.55; cursor: not-allowed; }
</style>
