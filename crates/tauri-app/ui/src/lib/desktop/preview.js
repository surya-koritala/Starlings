// What the preview pane may show: a page served on this computer, or a
// file path ending in .html, .htm or .svg. Anything else is null.
export function previewTarget(text) {
  const value = text.trim();
  if (!value) return null;
  if (/^https?:\/\//i.test(value)) {
    let url;
    try { url = new URL(value); } catch { return null; }
    if (url.protocol !== 'http:' || !['localhost', '127.0.0.1'].includes(url.hostname)) return null;
    return { kind: 'url', value: url.href };
  }
  if (/^(localhost|127\.0\.0\.1)(:\d+)?(\/.*)?$/i.test(value)) return previewTarget(`http://${value}`);
  return /\.(html?|svg)$/i.test(value) ? { kind: 'file', value } : null;
}
