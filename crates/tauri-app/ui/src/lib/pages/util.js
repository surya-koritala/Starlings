// Helpers the pages share.

export function bytes(size) {
  if (size == null) return '';
  if (size < 1024) return `${size} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let value = size / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) { value /= 1024; unit += 1; }
  return `${value >= 10 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`;
}

export function tokens(count) {
  if (count == null) return '';
  if (count < 1000) return String(count);
  if (count < 1_000_000) return `${(count / 1000).toFixed(count < 10_000 ? 1 : 0)}k`;
  return `${(count / 1_000_000).toFixed(1)}M`;
}

export function cost(usd, estimated = false) {
  if (usd == null) return '';
  const text = usd > 0 && usd < 0.01 ? '<$0.01' : `$${usd.toFixed(2)}`;
  return estimated ? `~${text}` : text;
}

export function shortTime(rfc3339) {
  if (!rfc3339) return '';
  const time = new Date(rfc3339);
  return Number.isNaN(time.getTime()) ? rfc3339 : time.toLocaleString();
}

// Save text (or base64 bytes) as a file from the browser or the app.
export function download(filename, mime, content, base64 = false) {
  const data = base64 ? Uint8Array.from(atob(content), c => c.charCodeAt(0)) : content;
  const url = URL.createObjectURL(new Blob([data], { type: mime }));
  const link = document.createElement('a');
  link.href = url;
  link.download = filename;
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export function toBase64(buffer) {
  const view = new Uint8Array(buffer);
  let binary = '';
  for (let at = 0; at < view.length; at += 0x8000) {
    binary += String.fromCharCode(...view.subarray(at, at + 0x8000));
  }
  return btoa(binary);
}

// A value typed into a settings field, as the kind the key has.
export function parseSetting(kind, text) {
  if (kind === 'boolean') return { value: text === true || text === 'true' };
  if (kind === 'integer') {
    if (!/^-?\d+$/.test(String(text).trim())) throw new Error('a whole number is expected');
    return { value: Number(String(text).trim()) };
  }
  if (kind === 'number') {
    const value = Number(String(text).trim());
    if (String(text).trim() === '' || Number.isNaN(value)) throw new Error('a number is expected');
    return { value };
  }
  if (kind === 'string') return { value: String(text) };
  // Lists, tables and unset keys are written as TOML.
  return { toml: String(text) };
}

// How a value is shown in a text field for its kind.
export function settingText(kind, value) {
  if (value == null) return '';
  if (kind === 'list' || kind === 'table' || kind === 'unset') return toToml(value);
  return String(value);
}

export function toToml(value) {
  if (value == null) return '';
  if (typeof value === 'string') return JSON.stringify(value);
  if (typeof value === 'number' || typeof value === 'boolean') return String(value);
  if (Array.isArray(value)) return `[${value.map(toToml).join(', ')}]`;
  return `{ ${Object.entries(value).filter(([, item]) => item != null).map(([key, item]) => `${/^[\w-]+$/.test(key) ? key : JSON.stringify(key)} = ${toToml(item)}`).join(', ')} }`;
}

// Achievements earned from recorded usage; nothing is invented.
export function achievements(insights, sessionCount) {
  const { turns = 0, tokens: used = 0, tool_calls: tools = 0, active_days: days = 0, by_model: models = [] } = insights ?? {};
  const goal = (id, title, detail, value, target) => ({ id, title, detail, value: Math.min(value, target), target, earned: value >= target });
  return [
    goal('first-turn', 'First answer', 'Finish one turn', turns, 1),
    goal('hundred-turns', 'Regular', 'Finish 100 turns', turns, 100),
    goal('thousand-turns', 'Veteran', 'Finish 1,000 turns', turns, 1000),
    goal('tools-50', 'Hands on', 'Run 50 tool calls', tools, 50),
    goal('tools-1000', 'Power tools', 'Run 1,000 tool calls', tools, 1000),
    goal('million-tokens', 'Millionaire', 'Use one million tokens', used, 1_000_000),
    goal('week', 'A full week', 'Be active on 7 days', days, 7),
    goal('month', 'A full month', 'Be active on 30 days', days, 30),
    goal('models-3', 'Polyglot', 'Use 3 different models', models.length, 3),
    goal('sessions-10', 'Many threads', 'Keep 10 conversations', sessionCount ?? 0, 10),
  ];
}
