// The window side of the agent's `desktop_ui` tools. The backend forwards
// each call as a `ui_action` turn item ({id, tool, arguments}); the window
// runs it with `runUiAction` and answers with the `ui_answer` command.
// Everything here is plain data so it can be tested without a window.

export const SCREEN_LINES = 40;

// Parts of the chat window the tour and tips can point at.
export const TOUR_TARGETS = {
  conversations: '.sessions',
  new_conversation: '.sessions-head .primary',
  messages: '.messages',
  composer: '.composer',
  commands: '.chat-header .tools button:first-child',
  panels_toggle: '.chat-header .tools button:last-child',
  header: '.chat-header .facts',
  panels: '.panels',
  memory: '#tab-memory',
  skills: '#tab-skills',
  mcp: '#tab-mcp',
  terminal: '#tab-terminal',
  preview: '#tab-preview',
};

export const BUILT_IN_TOUR = [
  { selector: 'conversations', title: 'Conversations', text: 'Every conversation is kept here; pick one to continue it.' },
  { selector: 'composer', title: 'Message box', text: 'Type a message, or / for commands. Enter sends, Esc stops a running turn.' },
  { selector: 'commands', title: 'Commands', text: 'The same slash commands as the terminal, with a searchable palette (Ctrl+K).' },
  { selector: 'header', title: 'Model and cost', text: 'The model in use, how full the context is and what this conversation has cost.' },
  { selector: 'panels', title: 'Panels', text: 'Memory, skills, MCP servers, the terminal and the preview of this conversation.' },
];

// A tour target name or a CSS selector.
export const resolveSelector = selector => (selector ? TOUR_TARGETS[selector] ?? selector : null);

// --- terminals -----------------------------------------------------------

// A terminal mirrors one command the agent ran in this window's turns.
export function mirrorTerminal(terminals, item) {
  if (item.item === 'tool_call_started' && item.name === 'run_command') {
    if (terminals.some(terminal => terminal.id === item.call_id)) return terminals;
    const command = item.arguments?.command ?? '';
    const args = Array.isArray(item.arguments?.args) ? ` ${item.arguments.args.join(' ')}` : '';
    const line = `$ ${command}${args}`;
    return [...terminals, { id: item.call_id, title: line.slice(2, 60), lines: [line], running: true }];
  }
  if (item.item === 'tool_call_completed') {
    return terminals.map(terminal => {
      if (terminal.id !== item.call_id) return terminal;
      const text = item.error ? `error: ${item.error}` : item.decision !== 'allowed' ? `${item.decision}: ${item.reason ?? ''}` : item.result_preview ?? '';
      return { ...terminal, running: false, lines: [...terminal.lines, ...String(text).split('\n')] };
    });
  }
  return terminals;
}

export function readTerminal(terminals, { terminal, start_line: start, count } = {}) {
  if (!terminals.length) throw new Error('no terminal is open in this window');
  const shown = terminal ? terminals.find(entry => entry.id === terminal) : terminals.at(-1);
  if (!shown) throw new Error(`no terminal '${terminal}'; open ones: ${terminals.map(entry => entry.id).join(', ')}`);
  const total = shown.lines.length;
  const first = start ?? Math.max(0, total - (count ?? SCREEN_LINES));
  const end = Math.min(total, first + (count ?? (start == null ? total : SCREEN_LINES)));
  return {
    terminal: shown.id,
    title: shown.title,
    total_lines: total,
    start: Math.min(first, total),
    end,
    running: Boolean(shown.running),
    text: shown.lines.slice(first, end).join('\n'),
    terminals: terminals.map(entry => ({ terminal: entry.id, title: entry.title, lines: entry.lines.length })),
  };
}

export function closeTerminal(terminals, id) {
  if (!terminals.some(terminal => terminal.id === id)) throw new Error(`no terminal '${id}'`);
  return terminals.filter(terminal => terminal.id !== id);
}

// --- reactions -----------------------------------------------------------

// `messages_back` counts back over the user's messages, 0 being the latest.
export function react(turns, { emoji, messages_back: back = 0, remove = false }) {
  const messages = turns.map((turn, index) => [turn, index]).filter(([turn]) => turn.input);
  const target = messages[messages.length - 1 - back];
  if (!target) throw new Error(`there are only ${messages.length} message(s)`);
  const [turn, index] = target;
  const others = (turn.reactions ?? []).filter(reaction => reaction !== emoji);
  const reactions = remove ? others : [...others, emoji];
  const next = [...turns];
  next[index] = { ...turn, reactions };
  return { turns: next, result: { message: turn.input.slice(0, 80), reactions } };
}

// --- theme ---------------------------------------------------------------

export const DEFAULT_THEME = { mode: 'dark', accent: 'default', density: 'comfortable' };
export const ACCENT_COLOURS = {
  default: '#4a90d9', blue: '#3b82f6', violet: '#8b5cf6', green: '#22c55e', amber: '#f59e0b', rose: '#f43f5e', slate: '#64748b',
};

export function changeTheme(theme, change) {
  const next = { ...DEFAULT_THEME, ...theme };
  for (const key of ['mode', 'accent', 'density']) if (change[key]) next[key] = change[key];
  return next;
}

// The mode actually shown: `system` follows the operating system.
export const shownMode = (theme, prefersLight) => (theme.mode === 'system' ? (prefersLight ? 'light' : 'dark') : theme.mode);

// --- tour ----------------------------------------------------------------

// The tour as {steps, at}; `at` is null when no step is shown.
export function tour(state, args) {
  const steps = state?.steps ?? [];
  const at = state?.at ?? null;
  switch (args.action) {
    case 'show':
      return { steps: [args], at: 0 };
    case 'start':
      return { steps: args.steps?.length ? args.steps : BUILT_IN_TOUR, at: 0 };
    case 'next':
      if (at == null) throw new Error('no tour is running');
      return { steps, at: at + 1 < steps.length ? at + 1 : null };
    case 'prev':
      if (at == null) throw new Error('no tour is running');
      return { steps, at: Math.max(0, at - 1) };
    case 'stop':
      return { steps: [], at: null };
    default:
      throw new Error(`unknown tour action '${args.action}'`);
  }
}

// --- dispatch ------------------------------------------------------------

// Run one action with the window's `handlers` (one function per tool);
// resolves to {result} or {error}.
export async function runUiAction(tool, args, handlers) {
  const handler = handlers[tool];
  if (!handler) return { error: `this window does not offer ${tool}` };
  try {
    return { result: (await handler(args ?? {})) ?? { done: true } };
  } catch (error) {
    return { error: error?.message ?? String(error) };
  }
}
