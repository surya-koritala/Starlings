// A stable place in a 100×50 sky for a name.
export function starPoint(name) {
  let hash = 2166136261;
  for (const char of String(name)) hash = Math.imul(hash ^ char.codePointAt(0), 16777619) >>> 0;
  return { x: 2 + (hash % 9600) / 100, y: 2 + ((hash >>> 14) % 4600) / 100 };
}
