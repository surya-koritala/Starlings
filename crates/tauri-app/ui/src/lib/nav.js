// The pages of the app: [id, icon, English label]; desktop-only pages
// follow. The label is also the translation key.
export const PAGES = [
  ['chat', '💬', 'Chat'],
  ['sessions', '🗂', 'Sessions'],
  ['analytics', '📈', 'Analytics'],
  ['usage', '💲', 'Usage'],
  ['jobs', '⏱', 'Jobs'],
  ['models', '🧠', 'Models'],
  ['config', '🛠', 'Configuration'],
  ['keys', '🔑', 'Keys'],
  ['channels', '📨', 'Channels'],
  ['extensions', '🧩', 'Plugins'],
  ['skills', '📚', 'Skills'],
  ['mcp', '🔌', 'MCP'],
  ['profiles', '👤', 'Profiles'],
  ['files', '📁', 'Files'],
  ['backups', '💾', 'Backups'],
  ['computer_use', '🖱', 'Computer use'],
  ['logs', '📜', 'Logs'],
  ['workbench', '🧪', 'Terminal and preview'],
  ['system', '🖥', 'System'],
  ['docs', '📖', 'Docs'],
  ['preferences', '🎨', 'Preferences'],
];
export const DESKTOP_PAGES = [
  ['dashboard', '📊', 'Dashboard'],
  ['status', '📡', 'Agent status'],
  ['settings', '⚙️', 'Settings'],
];
const ALL = new Set([...PAGES, ...DESKTOP_PAGES].map(([id]) => id).concat('agent'));

// The page named in the address (`#/files`), or null.
export function pageFromHash(hash, desktop) {
  const match = /^#\/([\w-]+)$/.exec(hash ?? '');
  if (!match || !ALL.has(match[1])) return null;
  return !desktop && DESKTOP_PAGES.some(([id]) => id === match[1]) ? null : match[1];
}
