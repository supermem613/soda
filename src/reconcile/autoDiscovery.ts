import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { lookupBlobsAtBatch, phantomEditPaths, caseCollidingEntries } from "../git/plumbing.js";
import { pal } from "../git/pal.js";
import { readHeadDirect, worktreeName } from "../git/head.js";
import { mutatePendingIfChanged, normalizePath, writeJsonAtomic } from "../workspace/pending.js";
import { workspaceToDepot } from "../domain/depotPath.js";
import { pendingPath, repoWorkspaceDir } from "../workspace/paths.js";
import { detectFileType } from "../domain/fileType.js";
import { DEFAULT_CL } from "../domain/types.js";
import { isOrphanedSidequestWorktree } from "../sidequest/active.js";
import type { OpenAction, OpenedFile, PendingState } from "../domain/types.js";

const LARGE_BATCH_THRESHOLD = 100;

interface DiscoveredEntry {
  rel: string;
  abs: string;
  depot: string;
  action: OpenAction;
}

/**
 * Auto-discovery is THE source of "what's opened in default CL". Every
 * runCommand path calls this through buildContext so `sd opened`, `sd
 * status`, `sd submit`, etc. all see a workspace that mirrors git working
 * tree state without requiring explicit `sd edit/add/delete` calls.
 *
 * Invariants:
 *  - Auto-entries live ONLY in the default changelist.
 *  - Explicit entries (auto !== true) are NEVER touched here. User intent
 *    in numbered CLs, or explicit default-CL edits the user made, are
 *    preserved across reconciles.
 *  - Idempotent. A second run with no workspace changes is a no-op and
 *    skips the pending.json write.
 *  - Best-effort. If git status fails we return silently rather than
 *    blocking every command.
 *
 * Classification:
 *  - List of "interesting" paths comes from `git status --porcelain=v1
 *    -z --no-renames --untracked-files=all --ignore-submodules=all`.
 *  - For each path we use file-existence + HEAD-presence to derive action:
 *      not-in-HEAD + in-worktree  → add
 *      in-HEAD     + not-in-worktree → delete
 *      in-HEAD     + in-worktree   → edit
 *  - Unmerged (U/* or AA/DD), type-change (T), and ignored (!!) entries
 *    are skipped with a stderr warning. Directories (untracked dir
 *    reported as `dir/`) and other non-regular-files are skipped silently.
 */
export function previewAutoDiscoveredPending(pending: PendingState, repoRoot: string): {
  pending: PendingState;
  warnings: string[];
  addedCount: number;
} {
  const discovery = collectAutoDiscovery(repoRoot);
  if (!discovery) {
    return { pending: structuredClone(pending), warnings: [], addedCount: 0 };
  }
  const preview = structuredClone(pending);
  const { rebasedExplicit, addedCount } = applyAutoDiscovery(preview, repoRoot, discovery.byKey, discovery.headBlobs);
  if (rebasedExplicit) {
    const workspaceDir = repoWorkspaceDir(repoRoot);
    const wtName = worktreeName(repoRoot);
    writeJsonAtomic(pendingPath(workspaceDir, wtName), preview);
  }
  return { pending: preview, warnings: discovery.warnings, addedCount };
}

export async function autoDiscoverPending(
  workspaceDir: string,
  wtName: string,
  repoRoot: string,
): Promise<void> {
  const discovery = collectAutoDiscovery(repoRoot);
  if (!discovery) {
    return;
  }

  let addedCount = 0;
  await mutatePendingIfChanged(workspaceDir, wtName, (state) => {
    const applied = applyAutoDiscovery(state, repoRoot, discovery.byKey, discovery.headBlobs);
    addedCount = applied.addedCount;
    return applied.changed;
  });

  emitAutoDiscoveryWarnings(discovery.warnings, addedCount);
}

function collectAutoDiscovery(repoRoot: string): {
  byKey: Map<string, DiscoveredEntry>;
  headBlobs: Map<string, string | null>;
  warnings: string[];
} | null {
  // An orphaned sidequest is a terminal husk: a from-inside finish hollowed its
  // checkout but kept `.git`, so git status reports the emptied tree as a wall of
  // deletions. The work is already folded, so discover nothing — otherwise a
  // `sd submit` from inside the husk would record a delete-everything commit.
  if (isOrphanedSidequestWorktree(repoRoot, worktreeName(repoRoot))) {
    return null;
  }
  const status = pal.index.statusFull(repoRoot);
  if (status.status !== 0) {
    return null;
  }

  const head = readHeadDirect(repoRoot);
  const warnings: string[] = [];
  const raw = parseStatus(status.stdout, warnings);

  // Batch every HEAD-presence + haveRev lookup into one `git cat-file
  // --batch-check`. The previous per-file `ls-tree` loop dominated wall time
  // on dirty workspaces (one spawn × ~70ms × N paths). Filter to file paths
  // only — directories (path ends with `/`) and paths that workspaceToDepot
  // rejects don't belong in the lookup set.
  const lookupPaths: string[] = [];
  for (const r of raw) {
    const rel = r.pathRel.split("\\").join("/");
    if (rel.endsWith("/")) {
      continue;
    }
    lookupPaths.push(rel);
  }
  const headBlobs = head.sha
    ? lookupBlobsAtBatch(head.sha, lookupPaths, repoRoot)
    : new Map<string, string | null>();

  const discovered = classify(raw, repoRoot, headBlobs, warnings);

  // Content-truth guard: git status reports a file " M" from a stale non-zero
  // index stat even when it is byte-identical to HEAD. Such a phantom edit has
  // an empty diff, so auto-opening it creates a no-op record that `sd revert`
  // clears yet the next command re-discovers. Drop edit candidates absent from
  // git's own HEAD diff; add and delete candidates are never phantoms here.
  const editRels = discovered.filter((d) => d.action === "edit").map((d) => d.rel);
  const phantoms = phantomEditPaths(repoRoot, editRels);
  const trueChanges = phantoms.size === 0
    ? discovered
    : discovered.filter((d) => !(d.action === "edit" && phantoms.has(d.rel)));

  // Index-level case collision: two entries in the git index differ only by
  // case, so a case-insensitive filesystem can hold at most one physical file.
  // The present file then reports as a spurious edit against its sibling's
  // committed blob. Auto-opening it would let a later submit rewrite HEAD, so
  // drop every index-collision path here and leave resolution to the explicit
  // `sd revert <path> -f`.
  const indexCollisions = caseCollidingEntries(repoRoot);
  const indexCollisionKeys = new Set(
    indexCollisions.flatMap((c) => c.variants.map((v) => normalizePath(path.resolve(repoRoot, v.path)))),
  );
  const nonColliding = indexCollisionKeys.size === 0
    ? trueChanges
    : trueChanges.filter((d) => !indexCollisionKeys.has(normalizePath(d.abs)));
  for (const c of indexCollisions) {
    warnings.push(
      `soda: index case collision at ${c.lowerKey} (${c.variants.map((v) => v.path).join(", ")}); not auto-opening. Resolve with: sd revert <path> -f`,
    );
  }

  // Collapse case-insensitive path collisions on the discovered set. If two
  // raw paths normalize to the same key, neither is auto-managed; the user
  // resolves via explicit commands.
  const byKey = new Map<string, DiscoveredEntry>();
  const collisions = new Set<string>();
  for (const d of nonColliding) {
    const key = normalizePath(d.abs);
    if (byKey.has(key)) {
      const prev = byKey.get(key)!;
      if (prev.rel !== d.rel || prev.action !== d.action) {
        collisions.add(key);
      }
      continue;
    }
    byKey.set(key, d);
  }
  for (const key of collisions) {
    byKey.delete(key);
    warnings.push(`soda: path case collision at ${key}; skipping auto-discovery for this path.`);
  }

  return { byKey, headBlobs, warnings };
}

function applyAutoDiscovery(
  state: PendingState,
  repoRoot: string,
  byKey: Map<string, DiscoveredEntry>,
  headBlobs: Map<string, string | null>,
): { changed: boolean; rebasedExplicit: boolean; addedCount: number } {
  void repoRoot;
  const explicit = new Set<string>();
  const discoveredByDepot = new Map<string, DiscoveredEntry>();
  for (const d of byKey.values()) {
    discoveredByDepot.set(d.depot, d);
  }

  let changed = false;
  let rebasedExplicit = false;
  let addedCount = 0;

  for (const [cl, ch] of Object.entries(state.changelists)) {
    for (const f of ch.files) {
      if (cl === DEFAULT_CL && f.auto) {
        continue;
      }
      const discovered = f.auto !== true ? discoveredByDepot.get(f.depotPath) : undefined;
      if (discovered && normalizePath(f.workspacePath) !== normalizePath(discovered.abs)) {
        f.workspacePath = discovered.abs;
        changed = true;
        rebasedExplicit = true;
      }
      explicit.add(normalizePath(f.workspacePath));
    }
  }

  const defaultCh = state.changelists[DEFAULT_CL];
  if (defaultCh) {
    const before = defaultCh.files.length;
    defaultCh.files = defaultCh.files.filter((f) => {
      if (!f.auto) {
        return true;
      }
      const key = normalizePath(f.workspacePath);
      const want = byKey.get(key);
      if (!want) {
        return false;
      }
      if (want.action !== f.action) {
        return false;
      }
      return true;
    });
    if (defaultCh.files.length !== before) {
      changed = true;
    }
  }

  const haveAuto = new Set<string>(
    (state.changelists[DEFAULT_CL]?.files ?? [])
      .filter((f) => f.auto)
      .map((f) => normalizePath(f.workspacePath)),
  );

  for (const [key, d] of byKey) {
    if (explicit.has(key)) {
      continue;
    }
    if (haveAuto.has(key)) {
      continue;
    }
    ensureDefault(state);
    const haveRev = headBlobs.get(d.rel) ?? "0";
    const type = d.action === "delete" ? "text" : safeDetectType(d.abs);
    const entry: OpenedFile = {
      workspacePath: d.abs,
      depotPath: d.depot,
      action: d.action,
      type,
      haveRev,
      openedAt: new Date().toISOString(),
      auto: true,
    };
    state.changelists[DEFAULT_CL].files.push(entry);
    state.changelists[DEFAULT_CL].updatedAt = new Date().toISOString();
    addedCount += 1;
    changed = true;
  }

  return { changed, rebasedExplicit, addedCount };
}

export function emitAutoDiscoveryWarnings(warnings: string[], addedCount: number): void {
  for (const w of warnings) {
    process.stderr.write(`${w}\n`);
  }
  if (addedCount >= LARGE_BATCH_THRESHOLD) {
    process.stderr.write(
      `soda: auto-discovered ${addedCount} files into default changelist. ` +
        `Check .gitignore if this is unexpected.\n`,
    );
  }
}

function ensureDefault(state: PendingState): void {
  if (!state.changelists[DEFAULT_CL]) {
    const now = new Date().toISOString();
    state.changelists[DEFAULT_CL] = {
      description: "",
      files: [],
      createdAt: now,
      updatedAt: now,
    };
  }
}

interface RawStatus {
  xy: string;
  pathRel: string;
}

function parseStatus(raw: string, warnings: string[]): RawStatus[] {
  const out: RawStatus[] = [];
  let i = 0;
  while (i < raw.length) {
    if (i + 3 > raw.length) {
      break;
    }
    const xy = raw.substring(i, i + 2);
    // raw[i+2] is a space delimiter
    i += 3;
    const nul = raw.indexOf("\0", i);
    if (nul < 0) {
      break;
    }
    const pathRel = raw.substring(i, nul);
    i = nul + 1;

    const x = xy[0];
    const y = xy[1];

    if (x === "!" && y === "!") {
      continue;
    }
    if (x === "U" || y === "U" || (x === "A" && y === "A") || (x === "D" && y === "D")) {
      warnings.push(`soda: skipping unmerged path ${pathRel}; resolve the conflict first.`);
      continue;
    }
    if (x === "T" || y === "T") {
      warnings.push(`soda: skipping type-change at ${pathRel}; not yet supported.`);
      continue;
    }
    out.push({ xy, pathRel });
  }
  return out;
}

function classify(
  raw: RawStatus[],
  repoRoot: string,
  headBlobs: Map<string, string | null>,
  warnings: string[],
): DiscoveredEntry[] {
  const out: DiscoveredEntry[] = [];
  for (const r of raw) {
    const rel = r.pathRel.split("\\").join("/");
    // Untracked directories show as "dir/"; skip them. Individual files
    // already appear because we pass --untracked-files=all.
    if (rel.endsWith("/")) {
      continue;
    }
    const abs = path.resolve(repoRoot, rel);

    let depot: string;
    try {
      depot = workspaceToDepot(abs, repoRoot);
    } catch {
      continue;
    }

    const inHead = (headBlobs.get(rel) ?? null) !== null;
    const inWorktree = isRegularFile(abs);

    let action: OpenAction;
    if (!inHead && inWorktree) {
      action = "add";
    } else if (inHead && !inWorktree) {
      action = "delete";
    } else if (inHead && inWorktree) {
      action = "edit";
    } else {
      warnings.push(`soda: ${rel} reported by git status but neither in HEAD nor workspace; skipping.`);
      continue;
    }

    out.push({ rel, abs, depot, action });
  }
  return out;
}

function isRegularFile(abs: string): boolean {
  try {
    const st = fs.lstatSync(abs);
    return st.isFile() || st.isSymbolicLink();
  } catch {
    return false;
  }
}

function safeDetectType(abs: string): string {
  try {
    // Never dereference a symlink to sniff its target's bytes. soda treats a
    // symlink as its own type and refuses to round-trip it (use git directly);
    // classifying it here keeps it from being reported and packed as text.
    if (fs.lstatSync(abs).isSymbolicLink()) {
      return "symlink";
    }
    return detectFileType(abs);
  } catch {
    return "text";
  }
}
