/** True when a blob still contains git-style conflict markers (unresolved). */
export function hasConflictMarkers(buf: Buffer): boolean {
  const text = buf.toString("utf8");
  return /^<{7}/m.test(text) && /^>{7}/m.test(text);
}
