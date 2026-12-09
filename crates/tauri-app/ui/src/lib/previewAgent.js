// The preview pane shows a file's HTML in a frame sandboxed without the
// window's origin, so the window cannot reach into it. This script, added to
// the page, does the agent's `drive_preview` and `annotate_preview` actions
// inside the frame and answers by message; it can reach nothing outside it.

function agent() {
  const refs = new Map();
  let serial = 0;
  let previous = new Map();
  const marks = new Map();
  const PICK = 'a[href],button,input,select,textarea,summary,[role=button],[role=link],[role=checkbox],[role=tab],[onclick],[contenteditable=true]';
  const label = el => (el.getAttribute('aria-label') || el.labels?.[0]?.innerText || el.innerText || el.value || el.placeholder || el.title || el.name || '').trim().replace(/\s+/g, ' ').slice(0, 80);
  const role = el => el.getAttribute('role') || (el.tagName === 'A' ? 'link' : el.tagName === 'INPUT' ? (el.type || 'text') : el.tagName.toLowerCase());
  function inventory(max) {
    const rows = new Map();
    for (const el of document.querySelectorAll(PICK)) {
      const box = el.getBoundingClientRect();
      if (!box.width && !box.height) continue;
      let ref = el.dataset.sref;
      if (!ref) {
        const words = (label(el) || role(el)).toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '').slice(0, 24);
        ref = `${role(el).slice(0, 6)}-${words || 'item'}-${serial += 1}`;
        el.dataset.sref = ref;
      }
      refs.set(ref, el);
      const row = { ref, role: role(el), label: label(el) };
      if ('value' in el && el.value !== undefined && el.tagName !== 'BUTTON') row.value = String(el.value).slice(0, 200);
      rows.set(ref, row);
      if (max && rows.size >= max) break;
    }
    return rows;
  }
  function find(args) {
    if (args.ref) {
      const el = refs.get(args.ref) || document.querySelector(`[data-sref="${CSS.escape(args.ref)}"]`);
      if (!el || !el.isConnected) throw new Error(`ref '${args.ref}' is gone; call elements again`);
      return el;
    }
    if (args.selector) {
      const el = document.querySelector(args.selector);
      if (!el) throw new Error(`nothing matches ${args.selector}`);
      return el;
    }
    return null;
  }
  function delta() {
    const now = inventory();
    const added = [...now.values()].filter(row => !previous.has(row.ref));
    const removed = [...previous.keys()].filter(ref => !now.has(ref));
    const changed = [...now.values()].filter(row => previous.has(row.ref) && JSON.stringify(previous.get(row.ref)) !== JSON.stringify(row));
    previous = now;
    return { added, changed, removed };
  }
  const key = (el, type, name) => el.dispatchEvent(new KeyboardEvent(type, { key: name, bubbles: true, cancelable: true }));
  function act(args) {
    const el = find(args);
    switch (args.action) {
      case 'elements': {
        previous = inventory(args.max);
        return { title: document.title, elements: [...previous.values()] };
      }
      case 'click': el.scrollIntoView({ block: 'center' }); el.click(); break;
      case 'hover': for (const type of ['pointerover', 'mouseover', 'mouseenter']) el.dispatchEvent(new MouseEvent(type, { bubbles: true })); break;
      case 'type': {
        el.focus();
        if (el.isContentEditable) el.textContent = args.text; else el.value = args.text;
        el.dispatchEvent(new Event('input', { bubbles: true }));
        el.dispatchEvent(new Event('change', { bubbles: true }));
        if (args.submit) { key(el, 'keydown', 'Enter'); el.form?.requestSubmit(); }
        break;
      }
      case 'press': { const target = el || document.activeElement || document.body; key(target, 'keydown', args.key); key(target, 'keyup', args.key); break; }
      case 'scroll': {
        const box = el || document.scrollingElement;
        if (args.to) box.scrollTop = args.to === 'top' ? 0 : box.scrollHeight;
        else box.scrollBy(0, args.amount ?? window.innerHeight * 0.9);
        break;
      }
      case 'back': history.back(); break;
      case 'forward': history.forward(); break;
      default: throw new Error(`unknown action ${args.action}`);
    }
    return new Promise(resolve => setTimeout(() => resolve({ done: args.action, ...delta() }), 150));
  }
  function annotate(args) {
    if (args.action === 'clear') { for (const mark of marks.values()) mark.remove(); marks.clear(); return { marks: 0 }; }
    if (args.action === 'remove') {
      const mark = marks.get(args.id);
      if (!mark) throw new Error(`no mark '${args.id}'`);
      mark.remove(); marks.delete(args.id);
      return { removed: args.id, marks: marks.size };
    }
    const el = find(args);
    const box = el.getBoundingClientRect();
    const mark = document.createElement('div');
    const id = `mark-${marks.size + 1}-${serial += 1}`;
    mark.setAttribute('style', `position:absolute;z-index:2147483647;pointer-events:none;left:${box.left + scrollX - 3}px;top:${box.top + scrollY - 3}px;width:${box.width + 6}px;height:${box.height + 6}px;border:3px solid #f59e0b;border-radius:6px;box-shadow:0 0 0 9999px rgba(0,0,0,0.08)`);
    if (args.label) {
      const caption = document.createElement('span');
      caption.textContent = args.label;
      caption.setAttribute('style', 'position:absolute;top:-1.6em;left:0;background:#f59e0b;color:#111;font:600 12px sans-serif;padding:2px 6px;border-radius:4px;white-space:nowrap');
      mark.append(caption);
    }
    document.body.append(mark);
    marks.set(id, mark);
    return { id, marks: marks.size };
  }
  function read(args) {
    const text = document.body ? document.body.innerText : '';
    const start = args.start ?? 0;
    const count = args.count ?? 20000;
    return { title: document.title, total_chars: text.length, start, text: text.slice(start, start + count) };
  }
  addEventListener('message', async event => {
    if (event.source !== parent || !event.data || event.data.starlingsUi == null) return;
    const { starlingsUi: id, op, args } = event.data;
    try {
      const result = op === 'drive' ? await act(args) : op === 'annotate' ? annotate(args) : read(args);
      parent.postMessage({ starlingsUi: id, result }, '*');
    } catch (error) {
      parent.postMessage({ starlingsUi: id, error: String(error && error.message || error) }, '*');
    }
  });
}

// The page with the agent script added.
export function withAgent(html) {
  return `${html}\n<script>(${agent.toString()})();</` + 'script>';
}

// Ask the agent in `frame` to run one operation.
export function askFrame(frame, op, args, timeout = 10000) {
  return new Promise((resolve, reject) => {
    if (!frame?.contentWindow) { reject(new Error('the preview pane shows no page')); return; }
    const id = `${Date.now()}-${Math.random()}`;
    const timer = setTimeout(() => { removeEventListener('message', onMessage); reject(new Error('the page did not answer')); }, timeout);
    function onMessage(event) {
      if (event.source !== frame.contentWindow || event.data?.starlingsUi !== id) return;
      clearTimeout(timer);
      removeEventListener('message', onMessage);
      if ('error' in event.data) reject(new Error(event.data.error)); else resolve(event.data.result);
    }
    addEventListener('message', onMessage);
    frame.contentWindow.postMessage({ starlingsUi: id, op, args }, '*');
  });
}
