<script>
  // One conversation turn: the input, then what the agent said and did,
  // with the decision buttons of a request that is still pending.
  import { createEventDispatcher } from 'svelte';
  import { offersSessionRule, reportText } from './turnState.js';

  export let turn;
  export let answering = false;

  const dispatch = createEventDispatcher();
  let feedback = '';
  let answerText = '';

  function answer(request, choice, text = '') {
    dispatch('answer', { request, choice, text });
    feedback = '';
    answerText = '';
  }
</script>

<div class="message user">
  <div class="avatar" aria-hidden="true">👤</div>
  <div class="bubble">
    <span class="visually-hidden">You:</span>
    <div class="content">{turn.input}</div>
    {#if turn.reactions?.length}
      <div class="reactions" aria-label="Reactions from Starlings">{turn.reactions.join(' ')}</div>
    {/if}
    {#if turn.images?.length}
      <div class="thumbs">
        {#each turn.images as image, index}
          <img src={image.url} alt={`Attached image ${index + 1}`} />
        {/each}
      </div>
    {/if}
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
      {:else if entry.kind === 'lines'}
        <pre class="command-output">{entry.text}</pre>
      {:else}
        <div class="note">{entry.text}</div>
      {/if}
    {/each}
    {#if turn.streaming}<div class="content">{turn.streaming}</div>{/if}
    {#if !turn.running && turn.stopReason !== 'earlier' && turn.stopReason !== 'command'}
      <div class="meta">
        <span>turn {turn.stopReason}</span>
        {#if turn.usage}<span>· {turn.usage.tool_calls} tool call{turn.usage.tool_calls === 1 ? '' : 's'} · {turn.usage.total_tokens} tokens</span>{/if}
        {#if turn.receiptId}<span>· receipt <code>{turn.receiptId}</code></span>{/if}
      </div>
    {/if}
  </div>
</div>

<style>
  .reactions { margin-top: 0.3rem; font-size: 1.1rem; }
  .message { display: flex; gap: 0.75rem; align-items: flex-start; }
  .avatar { width: 32px; height: 32px; border-radius: 8px; background: #1a1a2e; display: flex; align-items: center; justify-content: center; font-size: 0.9rem; flex-shrink: 0; }
  .message.user { flex-direction: row-reverse; }
  .message.user .avatar { background: #1e2a44; }
  .bubble { max-width: 75%; padding: 0.75rem 1rem; border-radius: 12px; display: flex; flex-direction: column; gap: 0.4rem; min-width: 0; }
  .message.user .bubble { background: #1e2a44; border: 1px solid #2a3a55; }
  .message.assistant .bubble { background: #1a1a2e; border: 1px solid #2a2a44; }
  .content { white-space: pre-wrap; line-height: 1.5; overflow-wrap: anywhere; }
  .meta, .note, .tool-status { font-size: 0.75rem; color: #b9b9c8; display: flex; gap: 0.25rem; flex-wrap: wrap; }
  .tool, .subagent { font-size: 0.8rem; color: #d6d6e4; overflow-wrap: anywhere; border-left: 3px solid #3a4a6a; padding-left: 0.5rem; }
  .tool.running { border-color: #4a90d9; }
  .tool.done { border-color: #2f9e5b; }
  .tool.refused { color: #fca5a5; border-color: #dc2626; }
  .error-text { color: #f87171; }
  .request { border: 1px solid #6b531c; background: #241d0c; border-radius: 8px; padding: 0.6rem 0.75rem; display: flex; flex-direction: column; gap: 0.4rem; }
  .request h4 { margin: 0; font-size: 0.85rem; color: #fde68a; }
  .request p { margin: 0; }
  pre { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; font-size: 0.75rem; background: #0f0f1a; padding: 0.5rem; border-radius: 6px; }
  .actions { display: flex; gap: 0.5rem; flex-wrap: wrap; }
  .actions button { min-height: 36px; padding: 0.35rem 0.75rem; border-radius: 8px; border: 1px solid #66667a; background: #1e2a44; color: #eee; cursor: pointer; }
  .actions button.danger { background: #7f1d1d; border-color: #dc2626; }
  .actions button:disabled { opacity: 0.3; cursor: not-allowed; }
  .request input, .request textarea { padding: 0.4rem 0.6rem; border-radius: 6px; border: 1px solid #66667a; background: #1a1a2e; color: #eee; font: inherit; }
  .thumbs { display: flex; gap: 0.4rem; flex-wrap: wrap; }
  .thumbs img { max-width: 120px; max-height: 90px; border-radius: 6px; }
  @media (max-width: 700px) { .bubble { max-width: 100%; } }
</style>
