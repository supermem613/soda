import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { lookupBlobsAtBatch, phantomEditPaths, caseCollidingEntries, dirtyCollisionVariant } from "../git/plumbing.js";
import { pal } from "../git/pal.js";
import { statusPorcelainV1ZStream, statusPorcelainV1ZScopedStream } from "../git/ops.js";
import { readHeadDirect, worktreeName } from "../git/head.js";
import { mutatePendingIfChanged, normalizePath, pendingRecordBlocksDefaultDiscovery, readPending, writeJsonAtomic } from "../workspace/pending.js";
import { workspaceToDepot } from "../domain/depotPath.js";
import { pendingPath, repoWorkspaceDir } from "../workspace/paths.js";
import { guessTypeByExtension, resolveFileType } from "../domain/fileType.js";
import { DEFAULT_CL } from "../domain/types.js";
import { isOrphanedSidequestWorktree } from "../sidequest/active.js";
import type { OpenAction, OpenedFile, PendingState } from "../domain/types.js";

// Above this many status paths, auto-discovery switches from per-file work
// (a cat-file probe per path, a byte sniff per add) to a bulk strategy that
// enumerates HEAD's own tree once and types adds by extension. Normal working
// trees stay far below this and keep the exact old behavior; the fast path only
// engages on pathological trees (e.g. ~1M untracked files) where the per-file
// cost is otherwise minutes. See collectAutoDiscovery.
const UNTRACKED_FAST_PATH_THRESHOLD = 10_000;

interface DiscoveredEntry {
  rel: string;
  abs: string;
  depot: string;
  action: OpenAction;
  type: string;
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
type PreviewAutoDiscoveredPendingResultContract = {
  pending: PendingState;
  warnings: string[];
  addedCount: number;
  large: boolean;
};
export function previewAutoDiscoveredPending(
  pending: PendingState,
  repoRoot: string,
  scopeRepoRel?: string,
  onProgress?: (message: string) => void,
  opts: { persistExplicitRebase?: boolean } = {},
): PreviewAutoDiscoveredPendingResultContract {
  const discovery = collectAutoDiscovery(repoRoot, scopeRepoRel, onProgress);
  if (!discovery) {
    return { pending: structuredClone(pending), warnings: [], addedCount: 0, large: false };
  }
  if (discovery.large) {
    onProgress?.("building changelist");
  }
  const preview = structuredClone(pending);
  const { rebasedExplicit, addedCount } = applyAutoDiscovery(preview, repoRoot, discovery.byKey, discovery.headBlobs);
  // A scoped preview only walks one subtree, so its discovery set is not
  // authoritative for the rest of the workspace. It is a read-only view: never
  // persist from it, or an explicit-path rebase computed from partial data
  // could clobber the on-disk pending state outside the scope.
  //
  // A caller that is exempt from undo capture must also opt out, because this
  // write persists the whole preview and would then change workspace state with
  // no undo record to restore it from.
  const persistExplicitRebase = opts.persistExplicitRebase !== false;
  if (rebasedExplicit && scopeRepoRel === undefined && persistExplicitRebase) {
    const workspaceDir = repoWorkspaceDir(repoRoot);
    const wtName = worktreeName(repoRoot);
    writeJsonAtomic(pendingPath(workspaceDir, wtName), preview);
  }
  return { pending: preview, warnings: discovery.warnings, addedCount, large: discovery.large };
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

  await mutatePendingIfChanged(workspaceDir, wtName, (state) => {
    const applied = applyAutoDiscovery(state, repoRoot, discovery.byKey, discovery.headBlobs);
    return applied.changed;
  });

  emitAutoDiscoveryWarnings(discovery.warnings);
}

export async function autoDiscoverUnknownPending(
  workspaceDir: string,
  wtName: string,
  repoRoot: string,
): Promise<void> {
  const pending = readPending(workspaceDir, wtName);
  const known = new Set(
    Object.entries(pending.changelists)
      .flatMap(([cl, changelist]) => changelist.files
        .filter((file) => pendingRecordBlocksDefaultDiscovery(pending, repoRoot, cl, file))
        .map((file) => normalizePath(file.workspacePath))),
  );
  const discovery = collectAutoDiscovery(repoRoot, undefined, undefined, known);
  if (!discovery) {
    return;
  }
  await mutatePendingIfChanged(workspaceDir, wtName, (state) => {
    const applied = applyAutoDiscovery(
      state,
      repoRoot,
      discovery.byKey,
      discovery.headBlobs,
      { preserveMissingAuto: true },
    );
    return applied.changed;
  });
  emitAutoDiscoveryWarnings(discovery.warnings);
}

function collectAutoDiscovery(
  repoRoot: string,
  scopeRepoRel?: string,
  onProgress?: (message: string) => void,
  skipKeys?: ReadonlySet<string>,
): {
  byKey: Map<string, DiscoveredEntry>;
  headBlobs: Map<string, string | null>;
  warnings: string[];
  large: boolean;
} | null {
  // An orphaned sidequest is a terminal husk: a from-inside finish hollowed its
  // checkout but kept `.git`, so git status reports the emptied tree as a wall of
  // deletions. The work is already folded, so discover nothing — otherwise a
  // `sd submit` from inside the husk would record a delete-everything commit.
  if (isOrphanedSidequestWorktree(repoRoot, worktreeName(repoRoot))) {
    return null;
  }
  // A scope limits git's worktree walk to one subtree. In a repo whose root
  // holds a pathological untracked set, a scoped `sd opened <dir>` returns in
  // milliseconds because git never stats the siblings.
  const scoped = scopeRepoRel !== undefined && scopeRepoRel !== "";
  const status = scoped
    ? pal.index.statusFullScoped(repoRoot, [/* SAFETY: asserted as string. */ scopeRepoRel as string])
    : pal.index.statusFull(repoRoot);
  if (status.status !== 0) {
    return null;
  }

  const head = readHeadDirect(repoRoot);
  const warnings: string[] = [];
  const raw = parseStatus(status.stdout, warnings);
  const candidates = skipKeys
    ? raw.filter((entry) => {
      const rel = entry.pathRel.split("\\").join("/");
      return !skipKeys.has(normalizePath(path.resolve(repoRoot, rel)));
    })
    : raw;

  // Batch every HEAD-presence + haveRev lookup into one `git cat-file
  // --batch-check`. The previous per-file `ls-tree` loop dominated wall time
  // on dirty workspaces (one spawn × ~70ms × N paths). Filter to file paths
  // only — directories (path ends with `/`) and paths that workspaceToDepot
  // rejects don't belong in the lookup set.
  const lookupPaths: string[] = [];
  for (const r of candidates) {
    const rel = r.pathRel.split("\\").join("/");
    if (rel.endsWith("/")) {
      continue;
    }
    lookupPaths.push(rel);
  }
  // Batch every HEAD-presence + haveRev lookup. Below the fast-path threshold,
  // one `git cat-file --batch-check` over all dirty paths is cheapest. Above it
  // (a pathological tree with a huge untracked set), that probe costs minutes
  // and is redundant for untracked files git already classified: enumerate
  // HEAD's own tree once and probe only the paths that actually exist at HEAD
  // (tracked edits/deletes, and the rare `git rm --cached` file that is both
  // untracked and in HEAD). The classification result is identical either way.
  const largeBatch = lookupPaths.length > UNTRACKED_FAST_PATH_THRESHOLD;
  // Progress goes to stderr only on a pathological tree, where the scan and
  // build take many seconds. Normal worktrees stay silent so stdout-clean,
  // stderr-clean callers and their tests see no noise.
  if (largeBatch) {
    onProgress?.(`discovered ${candidates.length} paths`);
  }
  let headBlobs: Map<string, string | null>;
  if (!head.sha) {
    headBlobs = new Map<string, string | null>();
  } else if (!largeBatch) {
    headBlobs = lookupBlobsAtBatch(head.sha, lookupPaths, repoRoot);
  } else {
    const headPaths = headTreePathSet(head.sha, repoRoot);
    const inHeadPaths = lookupPaths.filter((p) => headPaths.has(p));
    headBlobs = inHeadPaths.length > 0
      ? lookupBlobsAtBatch(head.sha, inHeadPaths, repoRoot)
      : new Map<string, string | null>();
  }

  const discovered = classify(candidates, repoRoot, headBlobs, warnings, largeBatch);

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
    const dirtyPath = dirtyCollisionVariant(repoRoot, c);
    warnings.push(
      `soda: index case collision at ${c.lowerKey} (${c.variants.map((v) => v.path).join(", ")}); not auto-opening. Resolve with: sd revert ${dirtyPath} -f`,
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

  return { byKey, headBlobs, warnings, large: largeBatch };
}

type ApplyAutoDiscoveryResultContract = { changed: boolean; rebasedExplicit: boolean; addedCount: number };
function applyAutoDiscovery(
  state: PendingState,
  repoRoot: string,
  byKey: Map<string, DiscoveredEntry>,
  headBlobs: Map<string, string | null>,
  options: { preserveMissingAuto?: boolean } = {},
): ApplyAutoDiscoveryResultContract {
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
      if (pendingRecordBlocksDefaultDiscovery(state, repoRoot, cl, f)) {
        explicit.add(normalizePath(f.workspacePath));
      }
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
        return options.preserveMissingAuto === true;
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

  const now = new Date().toISOString();
  for (const [key, d] of byKey) {
    if (explicit.has(key)) {
      continue;
    }
    if (haveAuto.has(key)) {
      continue;
    }
    ensureDefault(state);
    const haveRev = headBlobs.get(d.rel) ?? "0";
    const entry: OpenedFile = {
      workspacePath: d.abs,
      depotPath: d.depot,
      action: d.action,
      type: d.type,
      haveRev,
      openedAt: now,
      auto: true,
    };
    state.changelists[DEFAULT_CL].files.push(entry);
    state.changelists[DEFAULT_CL].updatedAt = now;
    addedCount += 1;
    changed = true;
  }

  return { changed, rebasedExplicit, addedCount };
}

export function emitAutoDiscoveryWarnings(warnings: string[]): void {
  for (const w of warnings) {
    process.stderr.write(`${w}\n`);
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

// Repo-relative paths tracked at HEAD, via one `git ls-tree -r --name-only -z`.
// Used only on the large-batch fast path to decide which of many untracked
// paths are actually in HEAD without a per-path cat-file. Bounded by HEAD tree
// size, which is small whenever the expensive case (a huge untracked set) is
// what triggered the fast path. -z keeps paths raw so names with odd bytes are
// not octal-quoted.
function headTreePathSet(headSha: string, repoRoot: string): Set<string> {
  const set = new Set<string>();
  const r = pal.commit.lsTreeNameOnlyZ(headSha, repoRoot);
  if (r.status !== 0) {
    return set;
  }
  for (const p of r.stdout.split("\0")) {
    if (p) {
      set.add(p);
    }
  }
  return set;
}

function classify(
  raw: RawStatus[],
  repoRoot: string,
  headBlobs: Map<string, string | null>,
  warnings: string[],
  largeBatch: boolean,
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

    const untracked = r.xy === "??";
    const inHead = (headBlobs.get(rel) ?? null) !== null;
    // On the fast path an untracked ("??") entry is already proof from git that
    // a worktree file exists, so skip the per-file lstat (~80s over ~1M paths).
    // Below the threshold, keep the exact legacy lstat so normal repos are
    // byte-for-byte unchanged, including rare non-regular files it filters out.
    const inWorktree = (largeBatch && untracked) ? true : isRegularFile(abs);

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

    // Type is content-derived. A delete has no worktree file, so it keeps the
    // legacy "text" default. Below the fast-path threshold every kept file is
    // byte-sniffed for an exact type. Above it, adds are typed by extension only
    // so discovery never opens a file per entry; `sd pack` re-derives the true
    // type from disk before writing a facet, so a binary add is never packed as
    // text. Edits are always byte-sniffed: they are few even on the fast path.
    let type: string;
    if (action === "delete") {
      type = "text";
    } else if (largeBatch && action === "add") {
      type = guessTypeByExtension(abs);
    } else {
      type = resolveFileType(abs);
    }

    out.push({ rel, abs, depot, action, type });
  }
  return out;
}

/**
 * Streaming, bounded-memory discovery for the read-only `sd opened` view. It
 * reproduces classify's per-entry decisions but never materializes the git
 * output, the parsed entry array, or a discovered array: each true change is
 * handed to onEntry as it is parsed from the git stream. Untracked adds, which
 * are the workload that grows without bound on a pathological tree, are emitted
 * inline; the few edits are buffered only so the same phantom-edit filter can
 * run, then emitted. Callers that need the persisted pending mutated must use
 * autoDiscoverPending; this path never writes.
 */
export async function streamDefaultDiscovery(
  repoRoot: string,
  scopeRepoRel: string | undefined,
  skipKeys: ReadonlySet<string>,
  skipDepots: ReadonlySet<string>,
  onEntry: (entry: DiscoveredEntry) => void,
  onProgress?: (message: string) => void,
): Promise<{ warnings: string[]; large: boolean; rebase: Map<string, string> }> {
  const warnings: string[] = [];
  if (isOrphanedSidequestWorktree(repoRoot, worktreeName(repoRoot))) {
    return { warnings, large: false, rebase: new Map() };
  }
  const head = readHeadDirect(repoRoot);
  const headSet = head.sha ? headTreePathSet(head.sha, repoRoot) : new Set<string>();
  const collisions = caseCollidingEntries(repoRoot);
  const collisionKeys = new Set(
    collisions.flatMap((c) => c.variants.map((v) => normalizePath(path.resolve(repoRoot, v.path)))),
  );

  let count = 0;
  const editBuffer: DiscoveredEntry[] = [];
  const rebase = new Map<string, string>();

  const handle = (record: string): void => {
    if (record.length < 3) {
      return;
    }
    const xy = record.slice(0, 2);
    const pathRel = record.slice(3);
    const x = xy[0];
    const y = xy[1];
    if (x === "!" && y === "!") {
      return;
    }
    if (x === "U" || y === "U" || (x === "A" && y === "A") || (x === "D" && y === "D")) {
      warnings.push(`soda: skipping unmerged path ${pathRel}; resolve the conflict first.`);
      return;
    }
    if (x === "T" || y === "T") {
      warnings.push(`soda: skipping type-change at ${pathRel}; not yet supported.`);
      return;
    }
    const rel = pathRel.split("\\").join("/");
    if (rel.endsWith("/")) {
      return;
    }
    count += 1;
    if (count === UNTRACKED_FAST_PATH_THRESHOLD + 1) {
      onProgress?.("building changelist");
    }
    const abs = path.resolve(repoRoot, rel);
    let depot: string;
    try {
      depot = workspaceToDepot(abs, repoRoot);
    } catch {
      return;
    }
    const key = normalizePath(abs);
    if (skipKeys.has(key) || collisionKeys.has(key)) {
      return;
    }
    if (skipDepots.has(depot)) {
      // Already open under a different workspace path (its directory moved).
      // Record the current path so the caller can rebase the explicit record,
      // and do not re-list it as newly discovered.
      rebase.set(depot, abs);
      return;
    }
    const untracked = xy === "??";
    const inHead = headSet.has(rel);
    // Untracked entries skip the per-file lstat: git already proved the worktree
    // file exists, and probing a million paths is the cost this path avoids.
    const inWorktree = untracked ? true : isRegularFile(abs);
    let action: OpenAction;
    if (!inHead && inWorktree) {
      action = "add";
    } else if (inHead && !inWorktree) {
      action = "delete";
    } else if (inHead && inWorktree) {
      action = "edit";
    } else {
      warnings.push(`soda: ${rel} reported by git status but neither in HEAD nor workspace; skipping.`);
      return;
    }
    let type: string;
    if (action === "delete") {
      type = "text";
    } else if (action === "add") {
      type = guessTypeByExtension(abs);
    } else {
      type = resolveFileType(abs);
    }
    const entry: DiscoveredEntry = { rel, abs, depot, action, type };
    if (action === "edit") {
      editBuffer.push(entry);
      return;
    }
    onEntry(entry);
  };

  let carry = "";
  const onText = (text: string): void => {
    let start = 0;
    for (;;) {
      const nul = text.indexOf("\0", start);
      if (nul === -1) {
        break;
      }
      handle(carry + text.slice(start, nul));
      carry = "";
      start = nul + 1;
    }
    carry += text.slice(start);
  };
  const result = scopeRepoRel !== undefined && scopeRepoRel !== ""
    ? await statusPorcelainV1ZScopedStream(repoRoot, [scopeRepoRel], onText)
    : await statusPorcelainV1ZStream(repoRoot, onText);
  if (carry.length > 0) {
    handle(carry);
  }
  if (result.status !== 0) {
    return { warnings, large: false, rebase };
  }

  if (editBuffer.length > 0) {
    const phantoms = phantomEditPaths(repoRoot, editBuffer.map((e) => e.rel));
    for (const e of editBuffer) {
      if (!phantoms.has(e.rel)) {
        onEntry(e);
      }
    }
  }
  for (const c of collisions) {
    const dirtyPath = dirtyCollisionVariant(repoRoot, c);
    warnings.push(
      `soda: index case collision at ${c.lowerKey} (${c.variants.map((v) => v.path).join(", ")}); not auto-opening. Resolve with: sd revert ${dirtyPath} -f`,
    );
  }
  return { warnings, large: count > UNTRACKED_FAST_PATH_THRESHOLD, rebase };
}

function isRegularFile(abs: string): boolean {
  try {
    const st = fs.lstatSync(abs);
    return st.isFile() || st.isSymbolicLink();
  } catch {
    return false;
  }
}
