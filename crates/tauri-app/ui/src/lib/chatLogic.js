// Pure helpers of the chat window: the command palette, image attachments,
// the header line and resumed history.

// Palette entries matching `query` (with or without the leading slash),
// commands whose name starts with it first; descriptions are searched from
// three letters on.
export function filterCommands(commands, query) {
  const wanted = query.trim().replace(/^\//, '').toLowerCase();
  const name = command => command.usage.split(/\s/)[0].slice(1).toLowerCase();
  if (!wanted) return commands;
  const starts = commands.filter(command => name(command).startsWith(wanted));
  const rest = commands.filter(
    command => !starts.includes(command)
      && (name(command).includes(wanted)
        || (wanted.length >= 3 && command.description.toLowerCase().includes(wanted))),
  );
  return [...starts, ...rest];
}

// What the composer puts in the box for a palette choice: the bare command
// and a space when it takes arguments, else the command to run at once.
export function paletteInsert(command) {
  const [name, ...rest] = command.usage.split(/\s/);
  return { text: rest.length ? `${name} ` : name, runNow: rest.length === 0 };
}

export const isCommand = text => /^\/\S/.test(text.trim());

// Check pasted or chosen files against the kernel's image limits; returns
// the accepted files and one message per refusal.
export function checkImages(files, limits, already = 0) {
  const accepted = [];
  const refused = [];
  for (const file of files) {
    if (!limits.image_types.includes(file.type)) {
      refused.push(`${file.name || 'pasted file'}: not ${limits.image_types.join(', ')}`);
    } else if (file.size > limits.max_image_bytes) {
      refused.push(`${file.name || 'pasted image'}: larger than ${Math.round(limits.max_image_bytes / 1048576)} MB`);
    } else if (already + accepted.length >= limits.max_images) {
      refused.push(`at most ${limits.max_images} images per message`);
    } else {
      accepted.push(file);
    }
  }
  return { accepted, refused };
}

// "$0.0123" / "≈$0.0123" / "" like the terminal's cost text.
export function dollars(usd, estimated) {
  if (usd === null || usd === undefined) return '';
  const text = usd >= 1 ? usd.toFixed(2) : usd >= 0.01 ? usd.toFixed(3) : usd.toFixed(4);
  return `${estimated ? '≈' : ''}$${text}`;
}

// The header's context meter: "12% of 200k" or the prompt size alone.
export function contextText(header) {
  if (!header?.prompt_tokens) return 'no request yet';
  const k = value => (value >= 1000 ? `${Math.round(value / 1000)}k` : String(value));
  if (!header.context_window) return `${k(header.prompt_tokens)} tokens`;
  const percent = Math.min(100, Math.round((header.prompt_tokens / header.context_window) * 100));
  return `${percent}% of ${k(header.context_window)}`;
}

// A resumed conversation's messages as finished turns of the chat view.
export function historyTurns(history) {
  const turns = [];
  for (const message of history ?? []) {
    if (message.role === 'user') {
      turns.push({
        turnId: `history-${turns.length}`,
        mode: 'direct',
        input: message.content,
        entries: [],
        streaming: '',
        pending: null,
        running: false,
        stopReason: 'earlier',
        usage: null,
        receiptId: null,
        images: [],
      });
    } else if (turns.length) {
      turns[turns.length - 1].entries.push({ kind: 'agent', text: message.content });
    }
  }
  return turns;
}

// Collect what arrives between two frames and hand it over once per frame,
// so a fast stream costs one render a frame rather than one per token.
// `flush` hands over what is waiting at once (a turn's end).
export function frameBatcher(applyBatch, schedule = requestAnimationFrame, cancel = cancelAnimationFrame) {
  let queue = [];
  let frame = 0;
  const flush = () => {
    if (frame) cancel(frame);
    frame = 0;
    const batch = queue;
    queue = [];
    if (batch.length) applyBatch(batch);
  };
  return {
    push(entry) {
      queue.push(entry);
      if (!frame) frame = schedule(flush);
    },
    flush,
  };
}

// Apply a batch of `[turnId, item]` with `applyItem`, each turn once.
export function applyBatch(turns, batch, applyItem) {
  const byTurn = new Map();
  for (const [turnId, item] of batch) {
    if (!byTurn.has(turnId)) byTurn.set(turnId, []);
    byTurn.get(turnId).push(item);
  }
  return turns.map(turn => (byTurn.has(turn.turnId) ? byTurn.get(turn.turnId).reduce(applyItem, turn) : turn));
}
