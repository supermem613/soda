import { normalizePath } from "../workspace/pending.js";

// A directory holding more than this many opened files collapses to a single
// summary line in `sd opened` output. Drill into it with `sd opened <dir>`.
export const OPENED_COLLAPSE_THRESHOLD = 1024;

export type OpenedCollapseEntry = {
  rel: string;
  dirKey: string;
};

export type CollapsedOpenedDir = {
  dir: string;
  count: number;
};

export type OpenedCollapseSnapshot<T extends OpenedCollapseEntry> = {
  buffered: T[];
  collapsedDirs: CollapsedOpenedDir[];
  visibleCount: number;
};

export type OpenedCollapse<T extends OpenedCollapseEntry> = {
  consider: (cand: T) => void;
  snapshot: () => OpenedCollapseSnapshot<T>;
};

export function createOpenedCollapse<T extends OpenedCollapseEntry>(
  scopeRel = "",
  threshold = OPENED_COLLAPSE_THRESHOLD,
): OpenedCollapse<T> {
  const scopeRelNorm = normalizePath(scopeRel);
  const scopeDepth = scopeRel ? scopeRel.split("/").length : 0;
  const groups = new Map<string, { dir: string; count: number }>();
  const collapsedKeys = new Set<string>();
  let buffered: T[] = [];
  let visibleCount = 0;

  const inScope = (rel: string): boolean => {
    if (!scopeRelNorm) {
      return true;
    }
    const n = normalizePath(rel);
    return n === scopeRelNorm || n.startsWith(`${scopeRelNorm}/`);
  };

  const consider = (cand: T): void => {
    if (!inScope(cand.rel)) {
      return;
    }
    visibleCount += 1;
    const segs = cand.rel.split("/");
    if (segs.length <= scopeDepth + 1) {
      buffered.push(cand);
      return;
    }
    const dir = segs.slice(0, scopeDepth + 1).join("/");
    const key = normalizePath(dir);
    const entry = groups.get(key);
    const nextCount = (entry?.count ?? 0) + 1;
    if (entry) {
      entry.count = nextCount;
    } else {
      groups.set(key, { dir, count: nextCount });
    }
    if (collapsedKeys.has(key)) {
      return;
    }
    if (nextCount > threshold) {
      collapsedKeys.add(key);
      buffered = buffered.filter((c) => c.dirKey !== key);
      return;
    }
    cand.dirKey = key;
    buffered.push(cand);
  };

  const snapshot = (): OpenedCollapseSnapshot<T> => ({
    buffered,
    collapsedDirs: [...collapsedKeys]
      .flatMap((key) => {
        const group = groups.get(key);
        return group === undefined ? [] : [{ dir: group.dir, count: group.count }];
      })
      .sort((a, b) => a.dir.localeCompare(b.dir)),
    visibleCount,
  });

  return { consider, snapshot };
}
