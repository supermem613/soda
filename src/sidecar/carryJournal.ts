import fs from "node:fs";
import { carryJournalPath, carryGuardDir } from "./paths.js";
import { writeJsonAtomic } from "./pending.js";
import { withLock } from "./locks.js";
import { SodaError } from "../errors.js";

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

export function readCarryJournal(sidecarDir: string, wtName: string): CarryJournal | null {
  const p = carryJournalPath(sidecarDir, wtName);
  if (!fs.existsSync(p)) {
    return null;
  }
  const journal = JSON.parse(fs.readFileSync(p, "utf8")) as CarryJournal;
  if (journal.version !== CARRY_JOURNAL_VERSION) {
    throw new Error(
      `sidecar carry-journal.json is version ${journal.version}, but this soda speaks version ${CARRY_JOURNAL_VERSION}. ` +
        `Upgrade soda; it will not silently drop an in-flight carry.`,
    );
  }
  return journal;
}

export function writeCarryJournal(sidecarDir: string, wtName: string, files: CarryJournalFile[]): void {
  writeJsonAtomic(carryJournalPath(sidecarDir, wtName), { version: CARRY_JOURNAL_VERSION, files });
}

export function deleteCarryJournal(sidecarDir: string, wtName: string): void {
  fs.rmSync(carryJournalPath(sidecarDir, wtName), { force: true });
}

export function carryJournalExists(sidecarDir: string, wtName: string): boolean {
  return fs.existsSync(carryJournalPath(sidecarDir, wtName));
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
export function assertNoCarryJournal(sidecarDir: string, wtName: string, action: string): void {
  if (carryJournalExists(sidecarDir, wtName)) {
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
 * across its whole body. Because it is a dedicated lock distinct from the SIDECAR
 * and WORKTREE locks, a mutator can re-enter those inner locks (nextCl,
 * mutateStreams, mutatePending) without proper-lockfile's non-reentrancy biting.
 */
export function withCarryGuard<T>(sidecarDir: string, wtName: string, fn: () => Promise<T>): Promise<T> {
  return withLock(carryGuardDir(sidecarDir, wtName), fn);
}

/**
 * Run a worktree/ref mutation under the carry guard, refusing atomically if an
 * interrupted carry journal is present. The check and the mutation share one
 * held guard, so a concurrent same-worktree pull cannot write the journal in the
 * gap between the gate and the mutation.
 */
export function guardedMutation<T>(
  sidecarDir: string,
  wtName: string,
  action: string,
  fn: () => Promise<T>,
): Promise<T> {
  return withCarryGuard(sidecarDir, wtName, async () => {
    assertNoCarryJournal(sidecarDir, wtName, action);
    return fn();
  });
}
