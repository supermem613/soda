import path from "node:path";

import { fs, isRealHostFs } from "../platform/hostFs.js";
import { requireGitBackend } from "../platform/proc.js";
import { isObjectOrNull, isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";
import { pal } from "./pal.js";
import { retryIndexWrite } from "./indexRefresh.js";
import { readIndexStageEntries } from "./indexRead.js";
import { resolveGitDir } from "./head.js";

export interface OwnershipIndexEntry {
  mode: string;
  oid: string;
  stage: number;
}

export type OwnershipIndexSnapshot = Partial<Record<string, OwnershipIndexEntry[]>>;

interface IndexedOwnershipEntry extends OwnershipIndexEntry {
  path: string;
}

interface OwnershipIndexTransition {
  path: string;
  before: OwnershipIndexEntry[];
  after: OwnershipIndexEntry[];
}

interface OwnershipIndexFile {
  path: string;
  index?: {
    before: OwnershipIndexEntry[];
    after: OwnershipIndexEntry[];
  };
}

export class OwnershipIndexError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.name = code;
    this.code = code;
  }
}

export function captureOwnershipIndex(
  repoRoot: string,
  paths: readonly string[],
): OwnershipIndexSnapshot {
  const requested = paths.map(validateRepoPath);
  const result: OwnershipIndexSnapshot = Object.fromEntries(
    [...new Set(requested)].map((repoPath): [string, OwnershipIndexEntry[]] => [repoPath, []]),
  );
  if (requested.length === 0) {
    return result;
  }

  try {
    const native = usesNativeIndex(repoRoot);
    const allEntries = readAllIndexEntries(repoRoot, native);
    const selected = new Set(requested);
    for (const entry of allEntries) {
      if (selected.has(entry.path)) {
        result[entry.path]!.push({ mode: entry.mode, oid: entry.oid, stage: entry.stage });
      }
    }
    for (const repoPath of requested) {
      result[repoPath]!.sort(compareEntries);
    }
    return result;
  } catch (error) {
    if (error instanceof OwnershipIndexError) {
      throw error;
    }
    throw new OwnershipIndexError(
      "OWNERSHIP_INDEX_READ_FAILED",
      `OWNERSHIP_INDEX_READ_FAILED: could not read the Git index for ${repoRoot}: ${String(error)}`,
    );
  }
}

export function refreshOwnershipIndex(repoRoot: string, files: readonly OwnershipIndexFile[]): void {
  const transitions: OwnershipIndexTransition[] = [];
  const seenPaths = new Set<string>();
  for (const file of files) {
    if (file.index === undefined) {
      continue;
    }
    const repoPath = validateRepoPath(file.path);
    if (seenPaths.has(repoPath)) {
      throw invalidIndex(`duplicate selected path ${JSON.stringify(repoPath)}`);
    }
    seenPaths.add(repoPath);
    transitions.push({
      path: repoPath,
      before: normalizeEntryList(file.index.before, `before entries for ${JSON.stringify(repoPath)}`),
      after: normalizeEntryList(file.index.after, `after entries for ${JSON.stringify(repoPath)}`),
    });
  }
  if (transitions.length === 0) {
    return;
  }

  let native: boolean;
  try {
    native = usesNativeIndex(repoRoot);
  } catch (error) {
    throw new OwnershipIndexError(
      "OWNERSHIP_INDEX_READ_FAILED",
      `OWNERSHIP_INDEX_READ_FAILED: could not select the Git index backend for ${repoRoot}: ${String(error)}`,
    );
  }
  if (native) {
    refreshNativeIndex(repoRoot, transitions);
  } else {
    refreshAdapterIndex(repoRoot, transitions);
  }
}

export async function refreshOwnershipIndexWithRetry(
  repoRoot: string,
  files: readonly OwnershipIndexFile[],
): Promise<void> {
  let failure: OwnershipIndexError | null = null;
  const result = await retryIndexWrite(() => {
    try {
      refreshOwnershipIndex(repoRoot, files);
      return { status: 0, stdout: "", stderr: "" };
    } catch (error) {
      if (!(error instanceof OwnershipIndexError) ||
        error.code !== "OWNERSHIP_INDEX_LOCKED" &&
        !(error.code === "OWNERSHIP_INDEX_UPDATE_FAILED" && /index[.]lock/i.test(error.message))) {
        throw error;
      }
      failure = error;
      return { status: 1, stdout: "", stderr: error.message };
    }
  });
  if (result.status !== 0) {
    throw failure ?? new OwnershipIndexError("OWNERSHIP_INDEX_UPDATE_FAILED", result.stderr);
  }
}

function usesNativeIndex(repoRoot: string): boolean {
  const backend = requireGitBackend();
  return isRealHostFs() && backend.hasRepo?.(repoRoot) !== true;
}

function readAllIndexEntries(repoRoot: string, native: boolean): IndexedOwnershipEntry[] {
  if (native) {
    const fromFs = readIndexStageEntries(repoRoot);
    if (fromFs !== null) {
      return normalizeObservedEntries(fromFs);
    }
  }

  let result;
  try {
    const env = native ? { GIT_INDEX_FILE: path.join(resolveGitDir(repoRoot), "index") } : undefined;
    result = pal.index.lsFilesStageZ({ cwd: repoRoot, env });
  } catch (error) {
    throw new OwnershipIndexError(
      "OWNERSHIP_INDEX_READ_FAILED",
      `OWNERSHIP_INDEX_READ_FAILED: git ls-files --stage -z failed: ${String(error)}`,
    );
  }
  if (result.status !== 0) {
    throw new OwnershipIndexError(
      "OWNERSHIP_INDEX_READ_FAILED",
      `OWNERSHIP_INDEX_READ_FAILED: git ls-files --stage -z exited ${result.status}: ${result.stderr.trim()}`,
    );
  }
  return parseLsFilesStageZ(result.stdout);
}

function parseLsFilesStageZ(output: string): IndexedOwnershipEntry[] {
  if (output.length === 0) {
    return [];
  }
  if (!output.endsWith("\0")) {
    throw new OwnershipIndexError(
      "OWNERSHIP_INDEX_READ_FAILED",
      "OWNERSHIP_INDEX_READ_FAILED: ls-files --stage -z output is not NUL terminated",
    );
  }
  const records = output.slice(0, -1).split("\0");
  const entries: IndexedOwnershipEntry[] = [];
  for (const record of records) {
    const tab = record.indexOf("\t");
    if (tab <= 0) {
      throw new OwnershipIndexError(
        "OWNERSHIP_INDEX_READ_FAILED",
        "OWNERSHIP_INDEX_READ_FAILED: malformed ls-files --stage -z record",
      );
    }
    const match = record.slice(0, tab).match(/^([0-7]{6}) ([0-9a-f]{40}|[0-9a-f]{64}) ([0-3])$/i);
    if (!match) {
      throw new OwnershipIndexError(
        "OWNERSHIP_INDEX_READ_FAILED",
        "OWNERSHIP_INDEX_READ_FAILED: malformed ls-files --stage -z metadata",
      );
    }
    const repoPath = validateObservedPath(record.slice(tab + 1));
    entries.push({
      path: repoPath,
      mode: match[1]!,
      oid: match[2]!.toLowerCase(),
      stage: Number(match[3]),
    });
  }
  return entries.sort(compareIndexedEntries);
}

function normalizeObservedEntries(
  entries: readonly { path: string; mode: string; oid: string; stage: number }[],
): IndexedOwnershipEntry[] {
  return entries
    .map((entry) => ({
      path: validateObservedPath(entry.path),
      ...normalizeEntry(entry, `native index entry for ${JSON.stringify(entry.path)}`),
    }))
    .sort(compareIndexedEntries);
}

function refreshAdapterIndex(repoRoot: string, transitions: readonly OwnershipIndexTransition[]): void {
  const actual = readAllIndexEntries(repoRoot, false);
  const updates = compareTransitions(transitions, actual);
  if (updates.length === 0) {
    return;
  }
  const input = buildIndexInfo(updates, actual);
  const result = pal.index.updateIndexInfo(input, { cwd: repoRoot, nul: true });
  if (result.status !== 0) {
    throw new OwnershipIndexError(
      "OWNERSHIP_INDEX_UPDATE_FAILED",
      `OWNERSHIP_INDEX_UPDATE_FAILED: git update-index -z --index-info exited ${result.status}: ${result.stderr.trim()}`,
    );
  }
}

function refreshNativeIndex(repoRoot: string, transitions: readonly OwnershipIndexTransition[]): void {
  let gitDir: string;
  try {
    gitDir = resolveGitDir(repoRoot);
  } catch (error) {
    throw new OwnershipIndexError(
      "OWNERSHIP_INDEX_READ_FAILED",
      `OWNERSHIP_INDEX_READ_FAILED: could not resolve the Git directory: ${String(error)}`,
    );
  }
  const indexPath = path.join(gitDir, "index");
  const lockPath = `${indexPath}.lock`;
  let lockFd: number;
  try {
    lockFd = fs.openSync(lockPath, "wx");
  } catch (error) {
    throw new OwnershipIndexError(
      "OWNERSHIP_INDEX_LOCKED",
      `OWNERSHIP_INDEX_LOCKED: could not acquire ${lockPath}: ${String(error)}`,
    );
  }

  let ownsLock = true;
  let openFd: number | null = lockFd;
  let scratchDir: string | null = null;
  try {
    let originalIndex: Buffer;
    try {
      originalIndex = fs.readFileSync(indexPath);
    } catch (error) {
      const missingIndex = error instanceof Error && "code" in error && error.code === "ENOENT";
      if (!missingIndex) {
        throw new OwnershipIndexError(
          "OWNERSHIP_INDEX_READ_FAILED",
          `OWNERSHIP_INDEX_READ_FAILED: could not read ${indexPath}: ${String(error)}`,
        );
      }
      scratchDir = fs.mkdtempSync(path.join(gitDir, ".sd-ownership-index-"));
      const scratchIndex = path.join(scratchDir, "index");
      const empty = pal.index.readTreeEmpty({
        cwd: repoRoot,
        env: { GIT_INDEX_FILE: scratchIndex },
      });
      if (empty.status !== 0) {
        throw new OwnershipIndexError(
          "OWNERSHIP_INDEX_READ_FAILED",
          `OWNERSHIP_INDEX_READ_FAILED: could not build an empty alternate index: ${empty.stderr.trim()}`,
        );
      }
      originalIndex = fs.readFileSync(scratchIndex);
    }

    fs.writeSync(openFd, originalIndex, 0, originalIndex.length, 0);
    fs.ftruncateSync(openFd, originalIndex.length);
    fs.fsyncSync(openFd);
    fs.closeSync(openFd);
    openFd = null;

    const actual = readAllIndexEntries(repoRoot, true);
    const updates = compareTransitions(transitions, actual);
    if (updates.length === 0) {
      return;
    }

    const result = pal.index.updateIndexInfo(buildIndexInfo(updates, actual), {
      cwd: repoRoot,
      env: { GIT_INDEX_FILE: lockPath },
      nul: true,
    });
    if (result.status !== 0) {
      throw new OwnershipIndexError(
        "OWNERSHIP_INDEX_UPDATE_FAILED",
        `OWNERSHIP_INDEX_UPDATE_FAILED: git update-index -z --index-info exited ${result.status}: ${result.stderr.trim()}`,
      );
    }
    fs.renameSync(lockPath, indexPath);
    ownsLock = false;
  } catch (error) {
    if (
      error instanceof OwnershipIndexError
    ) {
      throw error;
    }
    throw new OwnershipIndexError(
      "OWNERSHIP_INDEX_UPDATE_FAILED",
      `OWNERSHIP_INDEX_UPDATE_FAILED: selected index refresh failed: ${String(error)}`,
    );
  } finally {
    if (openFd !== null) {
      try {
        fs.closeSync(openFd);
      } catch {
        // Preserve the original failure; the owned lock cleanup below remains authoritative.
      }
    }
    if (ownsLock) {
      try {
        fs.unlinkSync(lockPath);
      } catch {
        // The lock may have been removed by a failed Git update already.
      }
    }
    if (scratchDir !== null) {
      cleanupScratchIndex(scratchDir);
    }
  }
}

function compareTransitions(
  transitions: readonly OwnershipIndexTransition[],
  actual: readonly IndexedOwnershipEntry[],
): OwnershipIndexTransition[] {
  const byPath = new Map<string, OwnershipIndexEntry[]>();
  for (const entry of actual) {
    const entries = byPath.get(entry.path) ?? [];
    entries.push({ mode: entry.mode, oid: entry.oid, stage: entry.stage });
    byPath.set(entry.path, entries);
  }

  const updates: OwnershipIndexTransition[] = [];
  for (const transition of transitions) {
    const current = normalizeEntryList(byPath.get(transition.path) ?? [], `current entries for ${JSON.stringify(transition.path)}`);
    if (sameEntries(current, transition.after)) {
      continue;
    }
    if (sameEntries(current, transition.before)) {
      updates.push(transition);
      continue;
    }
    throw new OwnershipIndexError(
      "OWNERSHIP_RECOVERY_REQUIRED",
      `OWNERSHIP_RECOVERY_REQUIRED: selected path ${JSON.stringify(transition.path)} has index entries different from both recorded before and after states`,
    );
  }
  return updates;
}

function buildIndexInfo(
  updates: readonly OwnershipIndexTransition[],
  actual: readonly IndexedOwnershipEntry[],
): Buffer {
  const actualByPath = new Map<string, IndexedOwnershipEntry[]>();
  for (const entry of actual) {
    const entries = actualByPath.get(entry.path) ?? [];
    entries.push(entry);
    actualByPath.set(entry.path, entries);
  }

  const records: string[] = [];
  for (const update of updates) {
    const oidLength = findOidLength(update, actualByPath.get(update.path) ?? []);
    const zeroOid = "0".repeat(oidLength);
    records.push(`000000 ${zeroOid} 0\t${update.path}\0`);
    for (const entry of update.after) {
      records.push(`${entry.mode} ${entry.oid} ${entry.stage}\t${update.path}\0`);
    }
  }
  return Buffer.from(records.join(""), "utf8");
}

function findOidLength(update: OwnershipIndexTransition, actual: readonly IndexedOwnershipEntry[]): number {
  const candidates = [
    ...update.after.map((entry) => entry.oid),
    ...update.before.map((entry) => entry.oid),
    ...actual.map((entry) => entry.oid),
  ];
  const length = candidates[0]?.length;
  if (length !== 40 && length !== 64) {
    throw invalidIndex(`cannot determine object-id width for ${JSON.stringify(update.path)}`);
  }
  if (candidates.some((oid) => oid.length !== length)) {
    throw invalidIndex(`mixed object-id widths for ${JSON.stringify(update.path)}`);
  }
  return length;
}

function normalizeEntryList(
  entries: readonly OwnershipIndexEntry[],
  label: string,
): OwnershipIndexEntry[] {
  if (!Array.isArray(entries)) {
    throw invalidIndex(`${label} must be an array`);
  }
  const normalized = entries.map((entry) => normalizeEntry(entry, label)).sort(compareEntries);
  for (let i = 1; i < normalized.length; i += 1) {
    if (normalized[i - 1]!.stage === normalized[i]!.stage) {
      throw invalidIndex(`${label} contains duplicate stage ${normalized[i]!.stage}`);
    }
  }
  const oidLengths = new Set(normalized.map((entry) => entry.oid.length));
  if (oidLengths.size > 1) {
    throw invalidIndex(`${label} mixes SHA-1 and SHA-256 object ids`);
  }
  return normalized;
}

function normalizeEntry(entry: OwnershipIndexEntry, label: string): OwnershipIndexEntry {
  if (!entry || !isObjectOrNull(entry)) {
    throw invalidIndex(`${label} contains a non-object entry`);
  }
  if (!isRuntimeString(entry.mode) || !/^[0-7]{6}$/.test(entry.mode) || Number.parseInt(entry.mode, 8) === 0) {
    throw invalidIndex(`${label} contains invalid mode ${JSON.stringify(entry.mode)}`);
  }
  if (!isRuntimeString(entry.oid) || !/^(?:[0-9a-f]{40}|[0-9a-f]{64})$/i.test(entry.oid)) {
    throw invalidIndex(`${label} contains invalid object id`);
  }
  if (!isRuntimeNumber(entry.stage) || !Number.isInteger(entry.stage) || entry.stage < 0 || entry.stage > 3) {
    throw invalidIndex(`${label} contains invalid stage`);
  }
  return { mode: entry.mode, oid: entry.oid.toLowerCase(), stage: entry.stage };
}

function sameEntries(left: readonly OwnershipIndexEntry[], right: readonly OwnershipIndexEntry[]): boolean {
  return (
    left.length === right.length &&
    left.every((entry, index) => {
      const other = right[index];
      return other !== undefined && entry.mode === other.mode && entry.oid === other.oid && entry.stage === other.stage;
    })
  );
}

function compareEntries(left: OwnershipIndexEntry, right: OwnershipIndexEntry): number {
  return left.stage - right.stage || left.mode.localeCompare(right.mode) || left.oid.localeCompare(right.oid);
}

function compareIndexedEntries(left: IndexedOwnershipEntry, right: IndexedOwnershipEntry): number {
  return left.path < right.path ? -1 : left.path > right.path ? 1 : compareEntries(left, right);
}

function validateRepoPath(repoPath: string): string {
  if (
    !isRuntimeString(repoPath) ||
    repoPath.length === 0 ||
    repoPath.includes("\0") ||
    repoPath.includes("\\") ||
    repoPath.startsWith("/") ||
    /^[a-zA-Z]:/.test(repoPath) ||
    repoPath.split("/").some((segment) => segment === "" || segment === "." || segment === "..")
  ) {
    throw invalidIndex(`invalid repo-relative path ${JSON.stringify(repoPath)}`);
  }
  return repoPath;
}

function validateObservedPath(repoPath: string): string {
  try {
    return validateRepoPath(repoPath);
  } catch {
    throw new OwnershipIndexError(
      "OWNERSHIP_INDEX_READ_FAILED",
      `OWNERSHIP_INDEX_READ_FAILED: invalid path in Git index ${JSON.stringify(repoPath)}`,
    );
  }
}

function invalidIndex(message: string): OwnershipIndexError {
  return new OwnershipIndexError("OWNERSHIP_INDEX_INVALID", `OWNERSHIP_INDEX_INVALID: ${message}`);
}

function cleanupScratchIndex(scratchDir: string): void {
  const scratchIndex = path.join(scratchDir, "index");
  try {
    fs.unlinkSync(scratchIndex);
  } catch {
    // The alternate index may not have been created.
  }
  try {
    fs.rmdirSync(scratchDir);
  } catch {
    // Do not remove any nested lock file that Git or another process may own.
  }
}

