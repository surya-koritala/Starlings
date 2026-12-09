// Markdown as plain data for Svelte to render (never as HTML): blocks of
// headings, paragraphs, lists, quotes, code and tables, and inline spans
// of text, code, emphasis and links.

export function inline(text) {
  const spans = [];
  const pattern = /`([^`]+)`|\*\*([^*]+)\*\*|\[([^\]]+)\]\(([^)\s]+)\)/g;
  let at = 0;
  for (const match of text.matchAll(pattern)) {
    if (match.index > at) spans.push({ kind: 'text', text: text.slice(at, match.index) });
    if (match[1] != null) spans.push({ kind: 'code', text: match[1] });
    else if (match[2] != null) spans.push({ kind: 'strong', text: match[2] });
    else spans.push({ kind: 'link', text: match[3], href: match[4] });
    at = match.index + match[0].length;
  }
  if (at < text.length) spans.push({ kind: 'text', text: text.slice(at) });
  return spans;
}

const slug = text => text.toLowerCase().replace(/[^\w\s-]/g, '').trim().replace(/\s+/g, '-');

export function blocks(markdown) {
  const lines = String(markdown ?? '').replace(/\r\n?/g, '\n').split('\n');
  const out = [];
  let index = 0;
  const isBlockStart = line => /^(#{1,6}\s|```|>\s?|\s*([-*+]|\d+\.)\s|\|)/.test(line);
  while (index < lines.length) {
    const line = lines[index];
    if (!line.trim()) { index += 1; continue; }
    const fence = /^```(\S*)/.exec(line);
    if (fence) {
      const code = [];
      index += 1;
      while (index < lines.length && !lines[index].startsWith('```')) code.push(lines[index++]);
      index += 1;
      out.push({ kind: 'code', language: fence[1], text: code.join('\n') });
      continue;
    }
    const heading = /^(#{1,6})\s+(.*)$/.exec(line);
    if (heading) {
      out.push({ kind: 'heading', level: heading[1].length, id: slug(heading[2]), spans: inline(heading[2]) });
      index += 1;
      continue;
    }
    if (line.startsWith('|')) {
      const rows = [];
      while (index < lines.length && lines[index].startsWith('|')) {
        const cells = lines[index].trim().replace(/^\||\|$/g, '').split('|').map(cell => cell.trim());
        if (!cells.every(cell => /^:?-{2,}:?$/.test(cell))) rows.push(cells.map(inline));
        index += 1;
      }
      out.push({ kind: 'table', head: rows[0] ?? [], rows: rows.slice(1) });
      continue;
    }
    if (/^>\s?/.test(line)) {
      const quoted = [];
      while (index < lines.length && /^>\s?/.test(lines[index])) quoted.push(lines[index++].replace(/^>\s?/, ''));
      out.push({ kind: 'quote', spans: inline(quoted.join(' ')) });
      continue;
    }
    const item = /^\s*([-*+]|\d+\.)\s+(.*)$/.exec(line);
    if (item) {
      const items = [];
      const ordered = /\d/.test(item[1]);
      while (index < lines.length) {
        const next = /^\s*([-*+]|\d+\.)\s+(.*)$/.exec(lines[index]);
        if (next) { items.push(next[2]); index += 1; }
        else if (lines[index].trim() && /^\s{2,}/.test(lines[index]) && items.length) { items[items.length - 1] += ` ${lines[index].trim()}`; index += 1; }
        else break;
      }
      out.push({ kind: 'list', ordered, items: items.map(inline) });
      continue;
    }
    const paragraph = [];
    while (index < lines.length && lines[index].trim() && !isBlockStart(lines[index])) paragraph.push(lines[index++].trim());
    if (!paragraph.length) { paragraph.push(line.trim()); index += 1; }
    out.push({ kind: 'paragraph', spans: inline(paragraph.join(' ')) });
  }
  return out;
}
