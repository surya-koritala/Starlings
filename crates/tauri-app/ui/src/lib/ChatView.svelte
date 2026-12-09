<script>
  // The chat window of the desktop app and the web dashboard: conversations,
  // a streaming conversation with live tool cards and one-click decisions,
  // steering and stop, the terminal's slash commands with a palette, image
  // attachments, cost and context in the header, and the side panels.
  import { onMount, tick } from 'svelte';
  import { get } from 'svelte/store';
  import { invoke } from '@tauri-apps/api/core';
  import { call, isDesktop } from './backend.js';
  import UiOverlay from './UiOverlay.svelte';
  import { appearance } from './theme.js';
  import { askFrame } from './previewAgent.js';
  import { preview, previewFrame, terminals, tip, tourState } from './workbench.js';
  import {
    DEFAULT_THEME,
    TOUR_TARGETS,
    changeTheme,
    closeTerminal,
    mirrorTerminal,
    react,
    readTerminal,
    runUiAction,
    tour,
  } from './uiActions.js';
  import TurnView from './TurnView.svelte';
  import CommandPalette from './CommandPalette.svelte';
  import SidePanels from './SidePanels.svelte';
  import { TURN_MODES, answerFor, applyItem, createTurn } from './turnState.js';
  import {
    applyBatch,
    checkImages,
    contextText,
    dollars,
    filterCommands,
    frameBatcher,
    historyTurns,
    isCommand,
    paletteInsert,
  } from './chatLogic.js';
  import { locale, t } from './i18n.js';
  import { currentThread, openRequest, turnRunning } from './shared.js';
  import { canListen, listen, speak, voicePrefs } from './voice.js';
  import { buzz } from './haptics.js';

  export let boot;

  // Commands that only read, so they may run while a turn does.
  const DURING_TURN = new Set(['/help', '/?', '/id', '/status', '/cost', '/usage', '/memory', '/skills', '/mcp', '/receipt']);

  let thread = null;
  let sessions = [];
  let turns = [];
  let header = null;
  let input = '';
  let mode = 'direct';
  let active = null;
  let interruptPending = false;
  let answering = false;
  let status = '';
  let images = [];
  let paletteOpen = false;
  let suggestion = 0;
  let panelsOpen = true;
  let panelTab = 'memory';
  let messagesEl;
  let composer;
  let fileInput;
  let afterTurn = null;
  const THEME_KEY = 'starlings-theme';
  let theme = loadTheme();
  let stopListening = null;
  let requested = false;

  $: currentThread.set(thread);
  $: turnRunning.set(Boolean(active));
  // A request waiting for the person (an approval, a question) buzzes once.
  let buzzedFor = null;
  $: if (current?.pending && buzzedFor !== current.pending) { buzzedFor = current.pending; buzz('approval'); }
  $: if ($openRequest) {
    const request = $openRequest;
    openRequest.set(null);
    requested = true;
    if (request.fresh) newSession(); else openSession(request.thread);
  }

  function toggleVoice() {
    if (stopListening) { stopListening(); stopListening = null; return; }
    const before = input ? `${input} ` : '';
    stopListening = listen($locale, text => { input = before + text; }, failure => {
      stopListening = null;
      if (failure && failure !== 'no-speech' && failure !== 'aborted') status = $t('Voice input failed: {error}', { error: failure });
      composer?.focus();
    });
  }

  function readAloud(outcome) {
    if (!$voicePrefs.readAloud || !outcome?.content) return;
    speak(outcome.content, { language: $locale, rate: $voicePrefs.rate, voice: $voicePrefs.voice });
  }

  $: current = active ? turns.find(turn => turn.turnId === active.turnId) : null;
  $: steering = Boolean(current && current.mode === 'direct' && !current.pending);
  $: suggestions = /^\/\S*$/.test(input) ? filterCommands(boot.commands, input).slice(0, 8) : [];
  $: if (suggestion >= suggestions.length) suggestion = 0;

  onMount(async () => {
    await loadSessions();
    if (sessions.length && !requested) await openSession(sessions[0].thread);
    const keys = event => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
        event.preventDefault();
        paletteOpen = true;
      }
    };
    window.addEventListener('keydown', keys);
    return () => window.removeEventListener('keydown', keys);
  });

  async function loadSessions() {
    try {
      sessions = await call('sessions', { current: thread });
    } catch (error) {
      status = $t('Conversations unavailable: {error}', { error });
    }
  }

  async function refreshHeader() {
    if (!thread) return;
    try { header = await call('header', { thread }); } catch {}
  }

  async function openSession(id) {
    if (active || id === thread) return;
    try {
      const opened = await call('open_session', { thread: id });
      thread = opened.thread;
      turns = historyTurns(opened.history);
      status = '';
      await refreshHeader();
      await loadSessions();
      scrollDown();
    } catch (error) {
      status = String(error);
    }
  }

  async function newSession() {
    if (active) return;
    try {
      const created = await call('new_session');
      thread = created.thread;
      turns = [];
      header = null;
      await refreshHeader();
      await loadSessions();
      composer?.focus();
    } catch (error) {
      status = $t('Could not start a conversation: {error}', { error });
    }
  }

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

  async function ensureThread() {
    if (!thread) await newSession();
    return thread;
  }

  async function send() {
    const text = input.trim();
    if (isCommand(text) && !images.length) return runCommand(text);
    if (!text) return;
    if (active) {
      if (steering) await steer(text);
      return;
    }
    await startTurn(text);
  }

  async function startTurn(text) {
    if (!(await ensureThread())) return;
    const turnId = crypto.randomUUID();
    const target = { turnId, threadId: thread };
    const attached = images;
    input = '';
    images = [];
    status = '';
    turns = [...turns, { ...createTurn(turnId, mode, text), images: attached.map(image => ({ url: image.url })) }];
    active = target;
    scrollDown();
    try {
      const outcome = await call(
        'start_turn',
        {
          thread: target.threadId,
          turn_id: turnId,
          input: text,
          mode,
          images: attached.map(image => ({ media_type: image.media_type, data: image.data })),
        },
        item => {
          if (item.item === 'ui_action') { answerUi(item); return; }
          terminals.update(list => mirrorTerminal(list, item));
          batcher.push([turnId, item]);
        },
      );
      batcher.flush();
      updateTurn(turnId, turn => (turn.running ? applyItem(turn, { item: 'turn_completed', ...outcome }) : turn));
      header = outcome.header ?? header;
      readAloud(outcome);
      buzz('finished');
    } catch (error) {
      batcher.flush();
      updateTurn(turnId, turn => ({
        ...turn,
        running: false,
        pending: null,
        stopReason: turn.stopReason ?? 'failed',
        entries: [...turn.entries, { kind: 'error', text: String(error) }],
      }));
    } finally {
      active = null;
      interruptPending = false;
      answering = false;
      loadSessions();
      const next = afterTurn;
      afterTurn = null;
      if (next) await next();
    }
  }

  // --- the agent's `desktop_ui` tools (see uiActions.js) ---

  function loadTheme() {
    try { return { ...DEFAULT_THEME, ...JSON.parse(localStorage.getItem(THEME_KEY) ?? '{}') }; } catch { return DEFAULT_THEME; }
  }

  async function showPanel(pane) {
    panelsOpen = true;
    panelTab = pane;
    await tick();
    document.getElementById(`tab-${pane}`)?.focus();
  }

  // The frame of a file preview, once its page answers.
  async function pageFrame() {
    const shown = get(preview);
    if (!shown) throw new Error('the preview pane shows no page; open one with desktop_preview');
    if (shown.kind !== 'html') throw new Error('this works on file previews; for a served page use the browser tools');
    if (!panelsOpen || panelTab !== 'preview') await showPanel('preview');
    for (let attempt = 0; attempt < 20; attempt += 1) {
      try {
        await askFrame(previewFrame(), 'read', { count: 0 }, 300);
        return previewFrame();
      } catch {}
    }
    throw new Error('the page in the preview pane does not answer');
  }

  const uiHandlers = {
    read_terminal: args => readTerminal(get(terminals), args),
    close_terminal: ({ terminal }) => {
      terminals.set(closeTerminal(get(terminals), terminal));
      return { closed: terminal };
    },
    desktop_preview: async args => {
      if (args.action === 'open') {
        preview.set({ kind: args.kind, target: args.target, content: args.content, label: args.label });
        await showPanel('preview');
        return { opened: args.target, kind: args.kind };
      }
      if (args.action === 'close') { preview.set(null); return { closed: true }; }
      return askFrame(await pageFrame(), 'read', args);
    },
    drive_preview: async args => {
      if (args.action !== 'reload') return askFrame(await pageFrame(), 'drive', args);
      preview.update(shown => (shown ? { ...shown } : shown));
      return { done: 'reload' };
    },
    annotate_preview: async args => askFrame(await pageFrame(), 'annotate', args),
    read_window_below: () => {
      if (!isDesktop()) throw new Error('read_window_below works in the desktop app only');
      return invoke('desktop_window_below');
    },
    focus_pane: async ({ pane }) => {
      if (pane === 'chat') composer?.focus();
      else if (pane === 'conversations') document.querySelector('.sessions button')?.focus();
      else await showPanel(pane);
      return { focused: pane };
    },
    react_to_message: args => {
      const reacted = react(turns, args);
      turns = reacted.turns;
      return reacted.result;
    },
    gui_tour: args => {
      if (args.action === 'targets') {
        return { targets: Object.entries(TOUR_TARGETS).filter(([, selector]) => document.querySelector(selector)).map(([name, selector]) => ({ name, selector })) };
      }
      const next = tour(get(tourState), args);
      tourState.set(next);
      return { step: next.at, steps: next.steps.length };
    },
    show_tip: args => { tip.set(args); return { shown: true }; },
    set_theme: args => {
      theme = changeTheme(theme, args);
      if (args.mode) appearance.update(value => ({ ...value, theme: args.mode }));
      try { localStorage.setItem(THEME_KEY, JSON.stringify(theme)); } catch {}
      return { theme };
    },
    desktop_project: args => {
      if (args.action === 'open') {
        afterTurn = newSession;
        status = `Project folder is now ${args.path}; a new conversation opens there when this turn ends.`;
        return { project: args.path, opens: 'when this turn ends' };
      }
      afterTurn = () => openSession(args.thread);
      status = `Switching to “${args.title}” when this turn ends.`;
      return { conversation: args.thread, opens: 'when this turn ends' };
    },
  };

  async function answerUi(item) {
    const answer = await runUiAction(item.tool, item.arguments, uiHandlers);
    try { await call('ui_answer', { id: item.id, ...answer }); } catch (error) { status = `Could not answer the agent: ${error}`; }
  }

  async function runCommand(line) {
    const name = line.split(/\s/)[0];
    if (active && !DURING_TURN.has(name)) {
      status = $t('{command} waits until the turn ends.', { command: name });
      return;
    }
    if (!(await ensureThread())) return;
    input = '';
    try {
      const result = await call('command', { thread, line, mode });
      const shown = {
        ...createTurn(`command-${crypto.randomUUID()}`, 'direct', line),
        running: false,
        stopReason: 'command',
        entries: result.lines.length ? [{ kind: 'lines', text: result.lines.join('\n') }] : [],
      };
      const effect = result.effect;
      if (effect?.kind === 'switched') {
        thread = result.thread;
        turns = [...historyTurns(effect.history), shown];
        await loadSessions();
      } else {
        turns = [...turns, shown];
      }
      if (effect?.kind === 'pick') status = $t('Pick a conversation from the list.');
      await refreshHeader();
      scrollDown();
      if (effect?.kind === 'turn') await startTurn(effect.input || 'Continue.');
    } catch (error) {
      status = $t('{command} failed: {error}', { command: name, error });
    }
  }

  async function steer(text) {
    const target = active;
    input = '';
    try {
      const queued = await call('steer', { thread: target.threadId, turn_id: target.turnId, text });
      status = queued ? $t('Message queued for the running turn') : $t('The turn no longer takes messages');
    } catch (error) {
      status = $t('Steering failed: {error}', { error });
    }
  }

  async function interrupt() {
    if (!active || interruptPending) return;
    const target = active;
    interruptPending = true;
    status = $t('Stopping…');
    try {
      const accepted = await call('interrupt', { thread: target.threadId, turn_id: target.turnId });
      status = accepted ? $t('Stop accepted; the turn is ending…') : $t('The turn already ended.');
    } catch (error) {
      status = $t('Stop failed: {error}', { error });
      interruptPending = false;
    }
  }

  async function answer({ request, choice, text }) {
    if (answering) return;
    answering = true;
    try {
      const resolution = await call('answer', {
        thread: request.thread_id,
        request_id: request.request_id,
        answer: answerFor(request, choice, text),
      });
      status = $t('Request {resolution}', { resolution });
    } catch (error) {
      status = $t('Answer failed: {error}', { error });
    } finally {
      answering = false;
    }
  }

  function choosePalette(command) {
    paletteOpen = false;
    const { text, runNow } = paletteInsert(command);
    if (runNow) {
      runCommand(text);
    } else {
      input = text;
      tick().then(() => composer?.focus());
    }
  }

  function keydown(event) {
    if (suggestions.length && !(suggestions.length === 1 && suggestions[0].usage.split(/\s/)[0] === input)) {
      if (event.key === 'ArrowDown') { event.preventDefault(); suggestion = (suggestion + 1) % suggestions.length; return; }
      if (event.key === 'ArrowUp') { event.preventDefault(); suggestion = (suggestion - 1 + suggestions.length) % suggestions.length; return; }
      if (event.key === 'Tab') { event.preventDefault(); input = paletteInsert(suggestions[suggestion]).text; return; }
    }
    if (event.key === 'Escape' && active) { event.preventDefault(); interrupt(); return; }
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      send();
    }
  }

  function readImage(file) {
    return new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve({
        media_type: file.type,
        data: String(reader.result).split(',', 2)[1],
        url: URL.createObjectURL(file),
        name: file.name || $t('pasted image'),
      });
      reader.onerror = () => reject(reader.error);
      reader.readAsDataURL(file);
    });
  }

  async function attach(files) {
    const { accepted, refused } = checkImages(Array.from(files), boot, images.length);
    status = refused.join('; ');
    images = [...images, ...(await Promise.all(accepted.map(readImage)))];
  }

  // Images dragged onto the conversation are attached like pasted ones.
  let dropping = false;
  function dragOver(event) {
    if (!Array.from(event.dataTransfer?.types ?? []).includes('Files')) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = 'copy';
    dropping = true;
  }

  function drop(event) {
    if (!event.dataTransfer?.files?.length) return;
    event.preventDefault();
    dropping = false;
    if (!active) attach(event.dataTransfer.files);
  }

  function paste(event) {
    const files = Array.from(event.clipboardData?.files ?? []).filter(file => file.type.startsWith('image/'));
    if (files.length) {
      event.preventDefault();
      attach(files);
    }
  }

  function removeImage(index) {
    URL.revokeObjectURL(images[index].url);
    images = images.filter((_, at) => at !== index);
  }
</script>

<h1 class="visually-hidden">{$t('Chat')}</h1>
<UiOverlay {theme} />
<div class="chat-window" class:with-panels={panelsOpen}>
  <aside class="sessions" aria-labelledby="sessions-heading">
    <div class="sessions-head">
      <h2 id="sessions-heading">{$t('Conversations')}</h2>
      <button class="primary" on:click={newSession} disabled={Boolean(active)}>{$t('New')}</button>
    </div>
    <ul>
      {#each sessions as session (session.thread)}
        <li>
          <button
            class="session"
            class:current={session.thread === thread}
            aria-current={session.thread === thread ? 'true' : undefined}
            disabled={Boolean(active)}
            on:click={() => openSession(session.thread)}
          >
            <span class="title"><span class="visually-hidden">{$t('Open conversation:')} </span>{session.title}</span>
            <span class="when">{session.when}</span>
          </button>
        </li>
      {:else}
        <li class="muted">{$t('No conversations yet.')}</li>
      {/each}
    </ul>
  </aside>

  <section
    class="conversation"
    class:dropping
    aria-label={$t('Conversation')}
    on:dragover={dragOver}
    on:dragleave={() => (dropping = false)}
    on:drop={drop}
  >
    <header class="chat-header">
      <div class="facts" aria-label={$t('Model, context and cost')}>
        <span class="model" title={header?.provider ?? boot.provider}>{header?.model || boot.model || $t('no model')}</span>
        <span>{$t('context {value}', { value: contextText(header) })}</span>
        <span>{$t('{count} tokens', { count: header?.tokens ?? 0 })}{header?.cost_usd != null ? ` · ${dollars(header.cost_usd, header.cost_estimated)}` : ''}</span>
        {#if header?.dry_run}<span class="badge">{$t('dry run')}</span>{/if}
      </div>
      <div class="tools">
        <button class="secondary" on:click={() => (paletteOpen = true)} aria-keyshortcuts="Control+K Meta+K">{$t('Commands')}</button>
        <button class="secondary" aria-pressed={panelsOpen} on:click={() => (panelsOpen = !panelsOpen)}>{$t('Panels')}</button>
      </div>
    </header>

    <!-- A scrollable log must be reachable from the keyboard. -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="messages" bind:this={messagesEl} tabindex="0" aria-label={$t('Messages')} role="log" aria-live="polite" aria-relevant="additions text">
      {#if turns.length === 0}
        <div class="empty">
          <p>{$t('Ask anything.')} {$t('Type')} <kbd>/</kbd> {$t('for commands or press')} <kbd>Ctrl</kbd>+<kbd>K</kbd>.</p>
        </div>
      {/if}
      {#each turns as turn (turn.turnId)}
        <TurnView {turn} {answering} on:answer={event => answer(event.detail)} />
      {/each}
      {#if current && !current.pending && !current.streaming}
        <p class="working" role="status"><span class="dot-pulse" aria-hidden="true"></span> {status || $t('Working…')}</p>
      {:else if status}
        <p class="status-line" role="status">{status}</p>
      {/if}
    </div>

    {#if images.length}
      <ul class="attachments" aria-label={$t('Attached images')}>
        {#each images as image, index}
          <li>
            <img src={image.url} alt={image.name} />
            <button aria-label={$t('Remove {name}', { name: image.name })} on:click={() => removeImage(index)}><span aria-hidden="true">×</span></button>
          </li>
        {/each}
      </ul>
    {/if}
    {#if suggestions.length && !active}
      <ul class="suggestions" role="listbox" aria-label={$t('Matching commands')}>
        {#each suggestions as command, index (command.usage)}
          <li role="option" aria-selected={index === suggestion} class:selected={index === suggestion} on:click={() => choosePalette(command)} on:keydown={() => {}}>
            <code>{command.usage}</code> <span>{command.description}</span>
          </li>
        {/each}
      </ul>
    {/if}
    <div class="composer">
      <label class="visually-hidden" for="chat-mode">{$t('Turn mode')}</label>
      <select id="chat-mode" bind:value={mode} disabled={Boolean(active)}>
        {#each TURN_MODES as option}
          <option value={option.value}>{option.label}</option>
        {/each}
      </select>
      <input
        class="visually-hidden"
        type="file"
        accept={boot.image_types.join(',')}
        multiple
        bind:this={fileInput}
        on:change={event => { attach(event.currentTarget.files); event.currentTarget.value = ''; }}
        tabindex="-1"
        aria-hidden="true"
      />
      <button class="secondary attach" on:click={() => fileInput.click()} disabled={Boolean(active)} aria-label={$t('Attach images')}><span aria-hidden="true">📎</span></button>
      {#if canListen()}
        <button class="secondary attach" class:listening={Boolean(stopListening)} on:click={toggleVoice} disabled={Boolean(active) && !steering} aria-pressed={Boolean(stopListening)} aria-label={stopListening ? $t('Stop voice input') : $t('Speak a message')}><span aria-hidden="true">🎤</span></button>
      {/if}
      <label class="visually-hidden" for="chat-input">{$t('Message')}</label>
      <textarea
        id="chat-input"
        bind:this={composer}
        bind:value={input}
        on:keydown={keydown}
        on:paste={paste}
        rows="1"
        placeholder={active ? (steering ? $t('Steer the running turn… (Enter to send, Esc to stop)') : $t('Answer the request above')) : $t('Message, or / for commands')}
        disabled={Boolean(active) && !steering}
      ></textarea>
      {#if active}
        {#if steering}
          <button class="send" aria-label={$t('Steer the running turn')} on:click={send} disabled={!input.trim()}><span aria-hidden="true">↪</span></button>
        {/if}
        <button class="stop" on:click={interrupt} disabled={interruptPending}>{interruptPending ? $t('Stopping…') : $t('Stop')}</button>
      {:else}
        <button class="send" aria-label={$t('Send message')} on:click={send} disabled={!input.trim()}><span aria-hidden="true">↑</span></button>
      {/if}
    </div>
  </section>

  {#if panelsOpen}
    <aside class="side" aria-label={$t('Memory, skills, MCP, terminal and preview')}>
      <SidePanels {thread} bind:tab={panelTab} />
    </aside>
  {/if}
</div>

{#if paletteOpen}
  <CommandPalette commands={boot.commands} on:choose={event => choosePalette(event.detail)} on:close={() => { paletteOpen = false; composer?.focus(); }} />
{/if}

<style>
  .chat-window { display: grid; grid-template-columns: 230px minmax(0, 1fr); height: 100%; min-height: 0; }
  .chat-window.with-panels { grid-template-columns: 230px minmax(0, 1fr) 300px; }
  .sessions, .side { border-right: 1px solid #1e1e33; background: #12121f; display: flex; flex-direction: column; min-height: 0; }
  .side { border-right: 0; border-left: 1px solid #1e1e33; }
  .sessions-head { display: flex; justify-content: space-between; align-items: center; padding: 0.75rem; }
  .sessions-head h2 { margin: 0; font-size: 0.72rem; text-transform: uppercase; letter-spacing: 0.08em; color: #a7a7b8; }
  .sessions ul { list-style: none; margin: 0; padding: 0 0.5rem 0.5rem; overflow-y: auto; }
  .session { width: 100%; text-align: left; display: flex; flex-direction: column; gap: 0.1rem; padding: 0.45rem 0.6rem; min-height: 44px; border-radius: 8px; border: none; background: transparent; color: #c7c7d2; cursor: pointer; }
  .session:hover:not(:disabled) { background: #1a1a2e; }
  .session.current { background: #1e2a44; color: #9dccff; }
  .session .title { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 0.82rem; }
  .session .when { font-size: 0.7rem; color: #a7a7b8; }
  .conversation { display: flex; flex-direction: column; min-height: 0; min-width: 0; }
  .chat-header { display: flex; justify-content: space-between; align-items: center; gap: 0.75rem; padding: 0.6rem 1rem; border-bottom: 1px solid #1e1e33; flex-wrap: wrap; }
  .facts { display: flex; gap: 0.75rem; align-items: center; flex-wrap: wrap; font-size: 0.78rem; color: #b9b9c8; }
  .model { color: #9dccff; font-weight: 600; }
  .badge { font-size: 0.7rem; padding: 0.1rem 0.45rem; border-radius: 999px; background: #352a12; color: #fde68a; }
  .tools { display: flex; gap: 0.4rem; }
  .messages { flex: 1; overflow-y: auto; padding: 1.25rem; display: flex; flex-direction: column; gap: 1rem; contain: content; }
  .empty { margin: auto; color: #b9b9c8; text-align: center; }
  kbd { background: #1e1e33; border: 1px solid #3a3a5a; border-radius: 4px; padding: 0 0.3rem; font-size: 0.75rem; }
  .working, .status-line { margin: 0; color: #b9b9c8; font-size: 0.8rem; display: flex; gap: 0.5rem; align-items: center; }
  .dot-pulse { display: inline-block; width: 6px; height: 6px; border-radius: 50%; background: #4a90d9; animation: pulse 1s infinite; }
  @keyframes pulse { 0%, 100% { opacity: 0.3; } 50% { opacity: 1; } }
  .attachments { display: flex; gap: 0.5rem; list-style: none; margin: 0; padding: 0.5rem 1rem 0; }
  .attachments li { position: relative; }
  .attachments img { width: 64px; height: 64px; object-fit: cover; border-radius: 6px; border: 1px solid #3a3a5a; }
  .attachments button { position: absolute; top: -6px; right: -6px; width: 24px; height: 24px; border-radius: 50%; border: 1px solid #66667a; background: #1a1a2e; color: #eee; cursor: pointer; }
  .suggestions { list-style: none; margin: 0 1rem; padding: 0.3rem; background: #15152a; border: 1px solid #3a3a5a; border-radius: 8px; }
  .suggestions li { padding: 0.3rem 0.5rem; border-radius: 6px; cursor: pointer; font-size: 0.8rem; }
  .suggestions li.selected { background: #1e2a44; }
  .suggestions code { color: #9dccff; }
  .suggestions span { color: #c7c7d2; }
  .conversation.dropping { outline: 2px dashed #8bc5ff; outline-offset: -6px; }
  .listening { border-color: #f87171 !important; color: #f87171 !important; }
  .composer { display: flex; gap: 0.5rem; padding: 0.75rem 1rem; border-top: 1px solid #1e1e33; background: #12121f; align-items: flex-end; }
  .composer select { min-height: 44px; border-radius: 10px; border: 1px solid #66667a; background: #1a1a2e; color: #eee; padding: 0 0.5rem; }
  textarea { flex: 1; min-height: 44px; max-height: 30vh; resize: vertical; padding: 0.65rem 1rem; border-radius: 10px; border: 1px solid #66667a; background: #1a1a2e; color: #eee; font-size: 0.9rem; line-height: 1.4; }
  textarea:disabled { opacity: 0.5; }
  .composer button { min-width: 44px; min-height: 44px; border-radius: 10px; cursor: pointer; }
  .send { background: #1f5fa8; color: white; border: none; font-size: 1.1rem; }
  .stop { background: #7f1d1d; color: white; border: 1px solid #dc2626; padding: 0 0.9rem; }
  .secondary, .primary { min-height: 36px; padding: 0.3rem 0.7rem; border-radius: 8px; border: 1px solid #66667a; background: #1e2a44; color: #eee; cursor: pointer; }
  .primary { background: #1f5fa8; border-color: #1f5fa8; color: #fff; }
  button:disabled { opacity: 0.35; cursor: not-allowed; }
  .muted { color: #a7a7b8; font-size: 0.8rem; padding: 0.5rem; }
  @media (max-width: 1100px) {
    .chat-window.with-panels { grid-template-columns: 200px minmax(0, 1fr); }
    .chat-window.with-panels .side { grid-column: 1 / -1; border-left: 0; border-top: 1px solid #1e1e33; max-height: 45vh; }
  }
  @media (max-width: 700px) {
    .chat-window, .chat-window.with-panels { grid-template-columns: minmax(0, 1fr); }
    .sessions { max-height: 30vh; border-right: 0; border-bottom: 1px solid #1e1e33; }
    .composer { flex-wrap: wrap; }
  }
</style>
