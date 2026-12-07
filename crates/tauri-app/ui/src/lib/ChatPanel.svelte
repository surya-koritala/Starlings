<script>
  import { Channel, invoke } from '@tauri-apps/api/core';
  import { createEventDispatcher, tick } from 'svelte';
  import {
    TURN_MODES,
    answerFor,
    applyItem,
    createTurn,
    offersSessionRule,
    reportText,
  } from './turnState.js';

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
  let feedback = '';
  let answerText = '';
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
    onItem.onmessage = item => updateTurn(turnId, turn => applyItem(turn, item));
    try {
      const outcome = await invoke('start_turn', { agentId: threadId, turnId, input: text, mode, onItem });
      updateTurn(turnId, turn => (turn.running ? applyItem(turn, { item: 'turn_completed', ...outcome }) : turn));
      dispatch('messageSent');
    } catch (error) {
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
      status = queued ? 'Message queued for the running turn' : 'The turn no longer takes messages';
    } catch (error) {
      status = `Steering failed: ${String(error)}`;
    }
  }

  async function interrupt() {
    if (!active || interruptPending) return;
    const target = active;
    interruptPending = true;
    status = 'Requesting interruption…';
    try {
      const accepted = await invoke('interrupt_turn', { threadId: target.threadId, turnId: target.turnId });
      status = accepted
        ? 'Interruption accepted; waiting for the turn to end…'
        : 'The turn already ended.';
    } catch (error) {
      status = `Interruption failed: ${String(error)}`;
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
      status = `Request ${resolution}`;
      feedback = '';
      answerText = '';
    } catch (error) {
      status = `Answer failed: ${String(error)}`;
    } finally {
      answering = false;
    }
  }

  async function showFiles() {
    try {
      files = await invoke('list_thread_files', { threadId: agentId });
      openFile = null;
    } catch (error) {
      status = `Session files unavailable: ${String(error)}`;
    }
  }

  async function readFile(name) {
    try {
      openFile = await invoke('read_thread_file', { threadId: agentId, name });
    } catch (error) {
      status = `Could not read ${name}: ${String(error)}`;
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
      <p>Select an agent to start chatting</p>
    </div>
  {:else}
    <div class="chat-header">
      <h3>Chat</h3>
      <button class="secondary" on:click={showFiles}>Session files</button>
    </div>
    {#if files}
      <section class="files" aria-labelledby="session-files-heading">
        <h4 id="session-files-heading">Session files</h4>
        {#if files.length === 0}
          <p>No session files yet. An orchestrated turn writes them.</p>
        {:else}
          <ul>
            {#each files as file (file.name)}
              <li><button class="link" on:click={() => readFile(file.name)}>{file.name}</button> version {file.version}</li>
            {/each}
          </ul>
        {/if}
        {#if openFile}
          <h5>{openFile.file.name}, version {openFile.file.version}</h5>
          <pre>{openFile.content}</pre>
        {/if}
        <button class="secondary" on:click={() => { files = null; openFile = null; }}>Close session files</button>
      </section>
    {/if}
    <div class="messages" bind:this={messagesEl} role="log" aria-live="polite" aria-relevant="additions text">
      {#each turns as turn (turn.turnId)}
        <div class="message user">
          <div class="avatar" aria-hidden="true">👤</div>
          <div class="bubble">
            <span class="visually-hidden">You:</span>
            <div class="content">{turn.input}</div>
            {#if turn.mode !== 'direct'}<div class="meta">mode: {turn.mode}</div>{/if}
          </div>
        </div>
        <div class="message assistant">
          <div class="avatar" aria-hidden="true">🤖</div>
          <div class="bubble">
            <span class="visually-hidden">Agent:</span>
            {#each turn.entries as entry}
              {#if entry.kind === 'agent'}
                <div class="content">{entry.text}</div>
              {:else if entry.kind === 'tool'}
                <div class="tool {entry.status}">
                  <span aria-hidden="true">🔧</span> {entry.name} <code>{entry.arguments}</code>
                  <span class="tool-status">{entry.status}{entry.detail ? ` · ${entry.detail}` : ''}</span>
                </div>
              {:else if entry.kind === 'subagent'}
                <div class="subagent">
                  Sub-agent {entry.role} on step {entry.stepId}{entry.readOnly ? ' (read-only)' : ''}:
                  {entry.status ?? 'running'}{entry.summary ? ` · ${entry.summary}` : ''}
                </div>
              {:else if entry.kind === 'report'}
                <details class="report">
                  <summary>Report, plan version {entry.report.plan_version}</summary>
                  <pre>{reportText(entry.report)}</pre>
                </details>
              {:else if entry.kind === 'error'}
                <div class="error-text" role="alert">{entry.text}</div>
              {:else if entry.kind === 'request'}
                {@const request = entry.request}
                {@const body = request.body}
                <div class="request" role="group" aria-labelledby={`request-${request.request_id}`}>
                  <h4 id={`request-${request.request_id}`}>
                    {#if body.kind === 'tool_approval'}
                      Approve {body.tool}?{body.origin ? ` Asked by the ${body.origin.role} sub-agent on step ${body.origin.step_id}.` : ''}
                    {:else if body.kind === 'plan_approval'}
                      Plan version {body.plan_version} needs a decision
                    {:else}
                      The agent asks
                    {/if}
                  </h4>
                  {#if body.kind === 'tool_approval'}
                    <pre>{body.arguments_summary}</pre>
                  {:else if body.kind === 'plan_approval'}
                    <p>{body.prompt}</p>
                    <pre>{reportText(body.report)}</pre>
                  {:else}
                    <p>{body.question}</p>
                  {/if}
                  {#if entry.resolution}
                    <p class="meta">Resolved: {entry.resolution}</p>
                  {:else if turn.pending?.request_id === request.request_id}
                    {#if body.kind === 'tool_approval'}
                      <div class="actions">
                        <button on:click={() => answer(request, 'approve')} disabled={answering}>Allow once</button>
                        {#if offersSessionRule(request)}
                          <button on:click={() => answer(request, 'approve_session')} disabled={answering}>Allow for this session</button>
                        {/if}
                        <button class="danger" on:click={() => answer(request, 'deny')} disabled={answering}>Deny</button>
                      </div>
                    {:else if body.kind === 'plan_approval'}
                      <label for={`feedback-${request.request_id}`}>What to change (for "Request changes")</label>
                      <textarea id={`feedback-${request.request_id}`} bind:value={feedback} rows="2"></textarea>
                      <div class="actions">
                        <button on:click={() => answer(request, 'approve')} disabled={answering}>Approve plan</button>
                        <button on:click={() => answer(request, 'request_changes', feedback.trim())} disabled={answering || !feedback.trim()}>Request changes</button>
                        <button class="danger" on:click={() => answer(request, 'reject')} disabled={answering}>Reject plan</button>
                      </div>
                    {:else}
                      {#if body.choices?.length}
                        <div class="actions">
                          {#each body.choices as choice}
                            <button on:click={() => answer(request, 'answer', choice)} disabled={answering}>{choice}</button>
                          {/each}
                        </div>
                      {/if}
                      <label for={`answer-${request.request_id}`}>Your answer</label>
                      <input id={`answer-${request.request_id}`} bind:value={answerText} />
                      <div class="actions">
                        <button on:click={() => answer(request, 'answer', answerText.trim())} disabled={answering || !answerText.trim()}>Send answer</button>
                      </div>
                    {/if}
                  {/if}
                </div>
              {:else}
                <div class="note">{entry.text}</div>
              {/if}
            {/each}
            {#if turn.streaming}<div class="content">{turn.streaming}</div>{/if}
            {#if !turn.running}
              <div class="meta">
                <span>turn {turn.stopReason}</span>
                {#if turn.usage}<span>· {turn.usage.tool_calls} tool call{turn.usage.tool_calls === 1 ? '' : 's'} · {turn.usage.total_tokens} tokens</span>{/if}
                {#if turn.receiptId}<span>· receipt <code>{turn.receiptId}</code></span>{/if}
              </div>
            {/if}
          </div>
        </div>
      {/each}
      {#if current && !current.pending}
        <div class="message assistant" role="status">
          <div class="avatar" aria-hidden="true">🤖</div>
          <div class="bubble">
            <div class="thinking">
              <span class="dot-pulse" aria-hidden="true"></span> {status || 'Agent is working…'}
            </div>
          </div>
        </div>
      {:else if status}
        <p class="status-line" role="status">{status}</p>
      {/if}
    </div>
    <div class="input-area">
      <label class="visually-hidden" for="turn-mode">Turn mode</label>
      <select id="turn-mode" bind:value={mode} disabled={Boolean(active)}>
        {#each TURN_MODES as option}
          <option value={option.value}>{option.label}</option>
        {/each}
      </select>
      <label class="visually-hidden" for="chat-message">Message to the selected agent</label>
      <textarea
        id="chat-message"
        bind:value={input}
        on:keydown={handleKeydown}
        placeholder={active ? 'Steer the running turn… (Enter to send)' : 'Ask anything… (Enter to send)'}
        rows="1"
        disabled={Boolean(active) && !steering}
      ></textarea>
      {#if active}
        {#if steering}
          <button class="send-button" aria-label="Steer the running turn" on:click={send} disabled={!input.trim()}>
            <span aria-hidden="true">↪</span>
          </button>
        {/if}
        <button class="cancel-button" on:click={interrupt} disabled={interruptPending}>
          {interruptPending ? 'Interrupting…' : 'Interrupt turn'}
        </button>
      {:else}
        <button class="send-button" aria-label="Send message" on:click={send} disabled={!input.trim()}>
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
  .message.user { flex-direction: row-reverse; }
  .message.user .avatar { background: #1e2a44; }
  .bubble { max-width: 75%; padding: 0.75rem 1rem; border-radius: 12px; display: flex; flex-direction: column; gap: 0.4rem; min-width: 0; }
  .message.user .bubble { background: #1e2a44; border: 1px solid #2a3a55; }
  .message.assistant .bubble { background: #1a1a2e; border: 1px solid #2a2a44; }
  .content { white-space: pre-wrap; line-height: 1.5; }
  .meta, .note, .tool-status { font-size: 0.75rem; color: #b9b9c8; display: flex; gap: 0.25rem; flex-wrap: wrap; }
  .tool, .subagent { font-size: 0.8rem; color: #d6d6e4; overflow-wrap: anywhere; }
  .tool.refused { color: #fca5a5; }
  .error-text { color: #f87171; }
  .request { border: 1px solid #6b531c; background: #241d0c; border-radius: 8px; padding: 0.6rem 0.75rem; display: flex; flex-direction: column; gap: 0.4rem; }
  .request h4 { margin: 0; font-size: 0.85rem; color: #fde68a; }
  .request p { margin: 0; }
  pre { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; font-size: 0.75rem; background: #0f0f1a; padding: 0.5rem; border-radius: 6px; }
  .actions { display: flex; gap: 0.5rem; flex-wrap: wrap; }
  .actions button, .secondary { min-height: 36px; padding: 0.35rem 0.75rem; border-radius: 8px; border: 1px solid #66667a; background: #1e2a44; color: #eee; cursor: pointer; }
  .actions button.danger { background: #7f1d1d; border-color: #dc2626; }
  .link { background: none; border: none; color: #8bc5ff; text-decoration: underline; cursor: pointer; padding: 0; min-height: 24px; }
  .request input, .request textarea { padding: 0.4rem 0.6rem; border-radius: 6px; border: 1px solid #66667a; background: #1a1a2e; color: #eee; }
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
    .bubble { max-width: 100%; }
    .input-area { flex-wrap: wrap; }
  }
</style>
