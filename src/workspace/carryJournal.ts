import { fs, isRealHostFs } from "../platform/hostFs.js";
import { AsyncLocalStorage } from "node:async_hooks";
import type { OperationLockMode } from "../platform/operationLock.js";
import { carryJournalPath, carryGuardDir, unsubmitGuardDir } from "./paths.js";
import { writeJsonAtomic } from "./pending.js";
import { withIndependentHeartbeatLock, withLock, withMemoryOperationLock } from "./locks.js";
import { SodaError } from "../errors.js";
import type { RepoIdentity } from "./repoIdentity.js";

/**
 * Durable journal of an in-flight carry across a stream rebase.
 *
 * `sd pull` captures each opened file's pending edit (`ours`) and pre-rebase
 * base into memory, cleans the worktree, rebases, then re-applies. Before the
 * conflicts.json record exists, `ours` lives only in memory: a crash there would
 * lose it and finalize the rebased base. This journal persists `ours`/`base` to
 * disk BEFORE the worktree is cleaned, and is deleted once the conflict record
 * is durable. The next pull detects the journal, aborts any half-finished
 * rebase, and re-applies `ours` from it, so the carried edit is never lost.
 *
 * Versioned and fail-loud on an unknown version, like conflicts.json: a carry in
 * progress is unresolved user work and must never be silently dropped.
 */
const CARRY_JOURNAL_VERSION = 1 as const;

export interface CarryJournalFile {
  repoRel: string;
  cls: string[];
  action: string;
  /** Merge base (pre-rebase HEAD / stored conflict base) as base64, or null. */
  base: string | null;
  /** The carried pending edit ("ours") as base64, or null for a delete. */
  ours: string | null;
}

export interface CarryJournal {
  version: 1;
  files: CarryJournalFile[];
}

export function readCarryJournal(workspaceDir: string, wtName: string): CarryJournal | null {
  const p = carryJournalPath(workspaceDir, wtName);
  if (!fs.existsSync(p)) {
    return null;
  }
  const journal = /* SAFETY: asserted as CarryJournal. */ JSON.parse(fs.readFileSync(p, "utf8")) as CarryJournal;
  if (journal.version !== CARRY_JOURNAL_VERSION) {
    throw new Error(
      `workspace carry-journal.json is version ${journal.version}, but this soda speaks version ${CARRY_JOURNAL_VERSION}. ` +
        `Upgrade soda; it will not silently drop an in-flight carry.`,
    );
  }
  return journal;
}

export function writeCarryJournal(workspaceDir: string, wtName: string, files: CarryJournalFile[]): void {
  writeJsonAtomic(carryJournalPath(workspaceDir, wtName), { version: CARRY_JOURNAL_VERSION, files });
}

export function deleteCarryJournal(workspaceDir: string, wtName: string): void {
  fs.rmSync(carryJournalPath(workspaceDir, wtName), { force: true });
}

export function carryJournalExists(workspaceDir: string, wtName: string): boolean {
  return fs.existsSync(carryJournalPath(workspaceDir, wtName));
}

/**
 * Refuse a worktree- or ref-mutating command while an interrupted carry journal
 * is present. The journal means a prior `sd pull` crashed before its conflict
 * record was durable; the carried edit lives only in the journal until the next
 * `sd pull` re-applies it. Any command that overwrites the journaled path or
 * moves HEAD off the recovery path would either clobber that edit or strand the
 * journal so recovery never runs. Fail closed until `sd pull` recovers it.
 *
 * Centralized so every mutator shares one gate: hand-placed checks already
 * missed commands.
 *
 * @param action the present-tense verb phrase for the hint, e.g. "submitting".
 */
export function assertNoCarryJournal(workspaceDir: string, wtName: string, action: string): void {
  if (carryJournalExists(workspaceDir, wtName)) {
    throw new SodaError({
      sdMessage: "soda: a previous pull was interrupted with carried work not yet recorded.",
      hint: `Run 'sd pull' to recover the in-flight edit before ${action}.`,
    });
  }
}

/**
 * Hold the per-worktree carry guard while `fn` runs. The guard is the OUTERMOST
 * lock: pull holds it across its whole reconcile (the only window the journal is
 * live, written and deleted under it), and every worktree/ref mutator holds it
 * across its whole body. Because it is a dedicated lock distinct from the WORKSPACE
 * and WORKTREE locks, a mutator can re-enter those inner locks (nextCl,
 * mutateStreams, mutatePending) without proper-lockfile's non-reentrancy biting.
 */
export function withCarryGuard<T>(workspaceDir: string, wtName: string, fn: () => Promise<T>): Promise<T> {
  return withLock(carryGuardDir(workspaceDir, wtName), fn);
}

interface OperationOwnership {
  mode: OperationLockMode;
  worktrees: ReadonlySet<string>;
  active: boolean;
}

const operationScope = new AsyncLocalStorage<ReadonlyMap<string, OperationOwnership>>();

export function withUnsubmitGuard<T>(
  workspaceDir: string,
  fn: () => Promise<T>,
  mode: OperationLockMode = "exclusive",
  worktree?: string,
  identity?: RepoIdentity,
): Promise<T> {
  const dir = unsubmitGuardDir(workspaceDir);
  fs.mkdirSync(dir, { recursive: true });
  const key = identity ?? dir;
  const held = operationScope.getStore();
  const existing = held?.get(key);
  if (existing?.active) {
    if (existing.mode === "shared" && mode === "exclusive") {
      return Promise.reject(new SodaError({
        sdMessage: "soda: cannot unsubmit from inside an ordinary sd operation.",
        hint: "Finish the ordinary operation before running sd unsubmit.",
        code: "ELOCKED",
        exitCode: 2,
      }));
    }
    if (existing.mode === "exclusive" || !worktree || existing.worktrees.has(worktree)) {
      return fn();
    }
  }
  const scope = new Map(held);
  const ownership: OperationOwnership = {
    mode,
    worktrees: new Set([...(existing?.active ? existing.worktrees : []), ...(worktree ? [worktree] : [])]),
    active: true,
  };
  scope.set(key, ownership);
  const run = () => operationScope.run(scope, async () => {
    try {
      return await fn();
    } finally {
      ownership.active = false;
    }
  });
  return isRealHostFs()
    ? withIndependentHeartbeatLock(dir, run, mode, worktree)
    : withMemoryOperationLock(dir, mode, run, worktree);
}

/**
 * Run a worktree/ref mutation under the carry guard, refusing atomically if an
 * interrupted carry journal is present. The check and the mutation share one
 * held guard, so a concurrent same-worktree pull cannot write the journal in the
 * gap between the gate and the mutation.
 */
export function guardedMutation<T>(
  workspaceDir: string,
  wtName: string,
  action: string,
  fn: () => Promise<T>,
): Promise<T> {
  return withCarryGuard(workspaceDir, wtName, async () => {
    assertNoCarryJournal(workspaceDir, wtName, action);
    return fn();
  });
}
