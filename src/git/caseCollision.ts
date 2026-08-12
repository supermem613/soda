export interface CaseVariant {
  path: string;
  blob: string;
  /** Six-digit git mode when known (index/tree). Collision grouping ignores it. */
  mode?: string;
}

export interface CaseCollision {
  dir: string;
  lowerKey: string;
  variants: CaseVariant[];
}

function posixDir(p: string): string {
  const i = p.lastIndexOf("/");
  return i < 0 ? "" : p.slice(0, i);
}

/**
 * Group tracked entries that differ only by case into collisions. On a
 * case-insensitive filesystem such entries cannot both exist as physical
 * files, so at most one can ever match the working tree. A group is a collision
 * only when it holds two or more distinct actual paths. A repeated identical
 * path is not a collision.
 */
export function parseCaseCollisions(entries: CaseVariant[]): CaseCollision[] {
  const groups = new Map<string, CaseVariant[]>();
  for (const entry of entries) {
    const key = entry.path.toLowerCase();
    const bucket = groups.get(key);
    if (bucket) {
      bucket.push(entry);
    } else {
      groups.set(key, [entry]);
    }
  }
  const collisions: CaseCollision[] = [];
  for (const [lowerKey, variants] of groups) {
    const distinctPaths = new Set(variants.map((v) => v.path));
    if (distinctPaths.size < 2) {
      continue;
    }
    const sorted = [...variants].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
    collisions.push({ dir: posixDir(sorted[0].path), lowerKey, variants: sorted });
  }
  collisions.sort((a, b) => (a.lowerKey < b.lowerKey ? -1 : a.lowerKey > b.lowerKey ? 1 : 0));
  return collisions;
}
