<script>
  import { Channel, invoke } from '@tauri-apps/api/core';
  import { createEventDispatcher, tick } from 'svelte';
  import TurnView from './TurnView.svelte';
  import { TURN_MODES, answerFor, applyItem, createTurn } from './turnState.js';
  import { applyBatch, frameBatcher } from './chatLogic.js';
  import { t } from './i18n.js';

  export let agentId = null;

  const dispatch = createEventDispatcher();
  const operation = 'waiting for agent turn';
  let turns = [];
  let shownAgent = agentId;
  let input = '';
  let mode = 'direct';
  let active = null;
  let interruptPending = false;
  let answering = false;
  let status = '';
  let files = null;
  let openFile = null;
  let messagesEl;

  $: if (agentId !== shownAgent) {
    shownAgent = agentId;
    turns = [];
    files = null;
    openFile = null;
  }
  $: current = active ? turns.find(turn => turn.turnId === active.turnId) : null;
  $: steering = Boolean(current && current.mode === 'direct' && !current.pending);

  async function scrollDown() {
    await tick();
    if (messagesEl) messagesEl.scrollTop = messagesEl.scrollHeight;
  }

  const batcher = frameBatcher(batch => {
    turns = applyBatch(turns, batch, applyItem);
    scrollDown();
  });

  function updateTurn(turnId, change) {
    turns = turns.map(turn => (turn.turnId === turnId ? change(turn) : turn));
    scrollDown();
  }

  async function send() {
    const text = input.trim();
    if (!text || !agentId) return;
    if (active) {
      if (steering) await steer(text);
      return;
    }
    const turnId = crypto.randomUUID();
    const threadId = agentId;
    input = '';
    status = '';
    turns = [...turns, createTurn(turnId, mode, text)];
    active = { turnId, threadId };
    dispatch('operation', { label: operation, active: true });
    const onItem = new Channel();
    onItem.onmessage = item => batcher.push([turnId, item]);
    try {
      const outcome = await invoke('start_turn', { agentId: threadId, turnId, input: text, mode, onItem });
      batcher.flush();
      updateTurn(turnId, turn => (turn.running ? applyItem(turn, { item: 'turn_completed', ...outcome }) : turn));
      dispatch('messageSent');
    } catch (error) {
      batcher.flush();
      updateTurn(turnId, turn => ({
        ...turn,
        running: false,
        pending: null,
        entries: [...turn.entries, { kind: 'error', text: String(error) }],
      }));
    } finally {
      active = null;
      interruptPending = false;
      answering = false;
      dispatch('operation', { label: operation, active: false });
    }
  }

  async function steer(text) {
    const target = active;
    input = '';
    try {
      const queued = await invoke('steer_turn', { threadId: target.threadId, turnId: target.turnId, text });
      status = queued ? $t('Message queued for the running turn') : $t('The turn no longer takes messages');
    } catch (error) {
      status = $t('Steering failed: {error}', { error: String(error) });
    }
  }

  async function interrupt() {
    if (!active || interruptPending) return;
    const target = active;
    interruptPending = true;
    status = $t('Requesting interruption…');
    try {
      const accepted = await invoke('interrupt_turn', { threadId: target.threadId, turnId: target.turnId });
      status = accepted
        ? $t('Interruption accepted; waiting for the turn to end…')
        : $t('The turn already ended.');
    } catch (error) {
      status = $t('Interruption failed: {error}', { error: String(error) });
      interruptPending = false;
    }
  }

  async function answer(request, choice, text = '') {
    if (answering) return;
    answering = true;
    try {
      const resolution = await invoke('answer_server_request', {
        threadId: request.thread_id,
        requestId: request.request_id,
        answer: answerFor(request, choice, text),
      });
      status = $t('Request {resolution}', { resolution });
    } catch (error) {
      status = $t('Answer failed: {error}', { error: String(error) });
    } finally {
      answering = false;
    }
  }

  async function showFiles() {
    try {
      files = await invoke('list_thread_files', { threadId: agentId });
      openFile = null;
    } catch (error) {
      status = $t('Session files unavailable: {error}', { error: String(error) });
    }
  }

  async function readFile(name) {
    try {
      openFile = await invoke('read_thread_file', { threadId: agentId, name });
    } catch (error) {
      status = $t('Could not read {name}: {error}', { name, error: String(error) });
    }
  }

  function handleKeydown(e) {
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      send();
    }
  }
</script>

<div class="chat-panel">
  {#if !agentId}
    <div class="empty">
      <div class="empty-icon" aria-hidden="true">💬</div>
      <p>{$t('Select an agent to start chatting')}</p>
    </div>
  {:else}
    <div class="chat-header">
      <h3>{$t('Chat')}</h3>
      <button class="secondary" on:click={showFiles}>{$t('Session files')}</button>
    </div>
    {#if files}
      <section class="files" aria-labelledby="session-files-heading">
        <h4 id="session-files-heading">{$t('Session files')}</h4>
        {#if files.length === 0}
          <p>{$t('No session files yet. An orchestrated turn writes them.')}</p>
        {:else}
          <ul>
            {#each files as file (file.name)}
              <li><button class="link" on:click={() => readFile(file.name)}>{file.name}</button> {$t('version {version}', { version: file.version })}</li>
            {/each}
          </ul>
        {/if}
        {#if openFile}
          <h5>{$t('{name}, version {version}', { name: openFile.file.name, version: openFile.file.version })}</h5>
          <pre>{openFile.content}</pre>
        {/if}
        <button class="secondary" on:click={() => { files = null; openFile = null; }}>{$t('Close session files')}</button>
      </section>
    {/if}
    <!-- A scrollable log must be reachable from the keyboard. -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="messages" bind:this={messagesEl} tabindex="0" aria-label={$t('Messages')} role="log" aria-live="polite" aria-relevant="additions text">
      {#each turns as turn (turn.turnId)}
        <TurnView {turn} {answering} on:answer={event => answer(event.detail.request, event.detail.choice, event.detail.text)} />
      {/each}
      {#if current && !current.pending}
        <div class="message assistant" role="status">
          <div class="avatar" aria-hidden="true">🤖</div>
          <div class="bubble">
            <div class="thinking">
              <span class="dot-pulse" aria-hidden="true"></span> {status || $t('Agent is working…')}
            </div>
          </div>
        </div>
      {:else if status}
        <p class="status-line" role="status">{status}</p>
      {/if}
    </div>
    <div class="input-area">
      <label class="visually-hidden" for="turn-mode">{$t('Turn mode')}</label>
      <select id="turn-mode" bind:value={mode} disabled={Boolean(active)}>
        {#each TURN_MODES as option}
          <option value={option.value}>{option.label}</option>
        {/each}
      </select>
      <label class="visually-hidden" for="chat-message">{$t('Message to the selected agent')}</label>
      <textarea
        id="chat-message"
        bind:value={input}
        on:keydown={handleKeydown}
        placeholder={active ? $t('Steer the running turn… (Enter to send)') : $t('Ask anything… (Enter to send)')}
        rows="1"
        disabled={Boolean(active) && !steering}
      ></textarea>
      {#if active}
        {#if steering}
          <button class="send-button" aria-label={$t('Steer the running turn')} on:click={send} disabled={!input.trim()}>
            <span aria-hidden="true">↪</span>
          </button>
        {/if}
        <button class="cancel-button" on:click={interrupt} disabled={interruptPending}>
          {interruptPending ? $t('Interrupting…') : $t('Interrupt turn')}
        </button>
      {:else}
        <button class="send-button" aria-label={$t('Send message')} on:click={send} disabled={!input.trim()}>
          <span aria-hidden="true">↑</span>
        </button>
      {/if}
    </div>
  {/if}
</div>

<style>
  .chat-panel { flex: 1; display: flex; flex-direction: column; height: 100%; background: #0f0f1a; }
  .empty { display: flex; flex-direction: column; align-items: center; justify-content: center; height: 100%; color: #b9b9c8; }
  .empty-icon { font-size: 3rem; margin-bottom: 0.5rem; }
  .chat-header { padding: 1rem 1.5rem; border-bottom: 1px solid #1e1e33; display: flex; align-items: center; justify-content: space-between; }
  .chat-header h3 { margin: 0; font-size: 0.9rem; color: #b9b9c8; }
  .files { padding: 0.75rem 1.5rem; border-bottom: 1px solid #1e1e33; background: #12121f; }
  .files h4, .files h5 { margin: 0 0 0.5rem; font-size: 0.85rem; }
  .files ul { margin: 0 0 0.5rem; padding-left: 1.2rem; }
  .messages { flex: 1; overflow-y: auto; padding: 1.5rem; display: flex; flex-direction: column; gap: 1rem; }
  .message { display: flex; gap: 0.75rem; align-items: flex-start; }
  .avatar { width: 32px; height: 32px; border-radius: 8px; background: #1a1a2e; display: flex; align-items: center; justify-content: center; font-size: 0.9rem; flex-shrink: 0; }
  .bubble { max-width: 75%; padding: 0.75rem 1rem; border-radius: 12px; background: #1a1a2e; border: 1px solid #2a2a44; }
  .secondary { min-height: 36px; padding: 0.35rem 0.75rem; border-radius: 8px; border: 1px solid #66667a; background: #1e2a44; color: #eee; cursor: pointer; }
  pre { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; font-size: 0.75rem; background: #0f0f1a; padding: 0.5rem; border-radius: 6px; }
  .link { background: none; border: none; color: #8bc5ff; text-decoration: underline; cursor: pointer; padding: 0; min-height: 24px; }
  .thinking { color: #b9b9c8; font-style: italic; display: flex; align-items: center; gap: 0.5rem; }
  .status-line { margin: 0; color: #b9b9c8; font-size: 0.8rem; }
  .dot-pulse { display: inline-block; width: 6px; height: 6px; border-radius: 50%; background: #4a90d9; animation: pulse 1s infinite; }
  @keyframes pulse { 0%, 100% { opacity: 0.3; } 50% { opacity: 1; } }
  .input-area { display: flex; gap: 0.5rem; padding: 1rem 1.5rem; border-top: 1px solid #1e1e33; background: #12121f; }
  .input-area select { min-height: 44px; border-radius: 10px; border: 1px solid #66667a; background: #1a1a2e; color: #eee; padding: 0 0.5rem; }
  textarea { flex: 1; min-height: 44px; resize: none; padding: 0.65rem 1rem; border-radius: 10px; border: 1px solid #66667a; background: #1a1a2e; color: #eee; font-size: 0.9rem; font-family: inherit; line-height: 1.4; }
  textarea:focus { border-color: #8bc5ff; }
  textarea:disabled { opacity: 0.5; }
  .input-area button { min-width: 44px; min-height: 44px; border-radius: 10px; border: none; color: white; cursor: pointer; display: flex; align-items: center; justify-content: center; align-self: flex-end; }
  .send-button { background: #3276bd; font-size: 1.1rem; }
  .cancel-button { background: #7f1d1d; border: 1px solid #dc2626; padding: 0.5rem 0.85rem; white-space: nowrap; }
  button:disabled { opacity: 0.3; cursor: not-allowed; }
  .send-button:hover:not(:disabled) { background: #5a9fe9; }
  .cancel-button:hover:not(:disabled) { background: #991b1b; }
  @media (max-width: 700px) {
      .input-area { flex-wrap: wrap; }
  }
</style>
