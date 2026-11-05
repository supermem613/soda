import { fs, isRealHostFs } from "../platform/hostFs.js";
import { AsyncLocalStorage } from "node:async_hooks";
import type { OperationLockMode } from "../platform/operationLock.js";
import { assertRepoRelativePath } from "../git/plumbing.js";
import type { PendingStateV3 } from "../domain/types.js";
import { carryJournalPath, carryGuardDir, unsubmitGuardDir } from "./paths.js";
import { parsePendingV3, readPending, writeJsonAtomic } from "./pending.js";
import { withIndependentHeartbeatLock, withLock, withMemoryOperationLock } from "./locks.js";
import { SodaError } from "../errors.js";
import type { RepoIdentity } from "./repoIdentity.js";
import { z } from "zod";
import { parseOwnershipTransition, type OwnershipTransition } from "../chunks/checkpoint.js";

/**
 * Durable journal of an in-flight carry across a stream rebase.
 *
 * `sd pull` captures each opened file's pending edit (`ours`) and pre-rebase
 * base into memory, cleans the worktree, rebases, then re-applies. Before the
 * conflicts.json record exists, `ours` lives only in memory: a crash there would
 * lose it and finalize the rebased base. This journal persists `ours`/`base` to
 * disk BEFORE the worktree is cleaned. Replay retains this authority until
 * work, conflicts and ownership metadata have all completed. Unknown editor
 * changes and interrupted Git rebases require inspection before replay.
 * Version 2 also carries a validated pending-state snapshot so checkpoints and
 * opened/CL metadata remain in custody if live pending metadata is pruned.
 *
 * Versioned and fail-loud on an unknown version, like conflicts.json: a carry in
 * progress is unresolved user work and must never be silently dropped.
 */
const CARRY_JOURNAL_VERSION = 2 as const;

export interface CarryJournalFile {
  repoRel: string;
  cls: string[];
  action: string;
  /** Merge base (pre-rebase HEAD / stored conflict base) as base64, or null. */
  base: string | null;
  /** The carried pending edit ("ours") as base64, or null for a delete. */
  ours: string | null;
  live?: string | null;
}

export interface CarryJournal {
  version: 2;
  files: CarryJournalFile[];
  pending: PendingStateV3;
  transition?: OwnershipTransition;
}

const carryJournalFileSchema = z.object({
  repoRel: z.string(),
  cls: z.array(z.string()),
  action: z.enum(["edit", "add", "delete", "branch", "integrate"]),
  base: z.string().nullable(),
  ours: z.string().nullable(),
  live: z.string().nullable().optional(),
}).strict();
const carryJournalSchema = z.object({
  version: z.literal(CARRY_JOURNAL_VERSION),
  files: z.array(carryJournalFileSchema),
  pending: z.unknown(),
  transition: z.unknown().optional(),
}).strict();

function carryErrorMessage(error: Error): string {
  return error.message;
}

function invalidCarryJournal(store: string, issues: string[], cause?: Error): never {
  throw new SodaError({
    code: "CARRY_STATE_INVALID",
    sdMessage: `${store}: invalid carry journal (${issues.join("; ")}).`,
    hint: "Run sd doctor. Restore the verified carry-state archive before retrying.",
    detail: { code: "CARRY_STATE_INVALID", store, issues },
    cause,
  });
}

function unsupportedCarrySchema(store: string, version: number): never {
  throw new SodaError({
    code: "CARRY_SCHEMA_UNSUPPORTED",
    sdMessage: `${store}: carry journal schema version ${version} is not supported.`,
    hint: version < CARRY_JOURNAL_VERSION
      ? "Run sd doctor fix with the upgraded Soda CLI. Keep the in-flight carry journal until migration is verified."
      : "Run sd doctor to inspect the state, then upgrade Soda to a version that supports it.",
    detail: {
      code: "CARRY_SCHEMA_UNSUPPORTED",
      store,
      version,
      currentVersion: CARRY_JOURNAL_VERSION,
    },
  });
}

function schemaIssues(error: z.ZodError): string[] {
  return error.issues.map((issue) => `${issue.path.map((part) => String(part)).join(".") || "root"}: ${issue.message}`);
}

function isCanonicalBase64(value: string): boolean {
  return Buffer.from(value, "base64").toString("base64") === value;
}

export function parseCarryJournalV2<TUnparsed>(value: TUnparsed, store = "carry journal"): CarryJournal {
  const envelope = z.object({ version: z.number() }).passthrough().safeParse(value);
  if (envelope.success && envelope.data.version !== CARRY_JOURNAL_VERSION) {
    unsupportedCarrySchema(store, envelope.data.version);
  }

  const parsed = carryJournalSchema.safeParse(value);
  if (!parsed.success) {
    invalidCarryJournal(store, schemaIssues(parsed.error));
  }

  const issues: string[] = [];
  const seenPaths = new Set<string>();
  for (const [index, file] of parsed.data.files.entries()) {
    let repoRelAccepted = true;
    try {
      assertRepoRelativePath(file.repoRel);
    } catch (error) {
      repoRelAccepted = false;
      issues.push(`files.${index}.repoRel: ${error instanceof Error ? carryErrorMessage(error) : String(error)}`);
    }
    if (repoRelAccepted && file.repoRel.split("/").some((part) => part === "" || part === "." || part === "..")) {
      issues.push(`files.${index}.repoRel: must be a safe repo-relative POSIX path`);
    }
    if (seenPaths.has(file.repoRel)) {
      issues.push(`files.${index}.repoRel: duplicates another journal file`);
    }
    seenPaths.add(file.repoRel);

    if (file.cls.length === 0) {
      issues.push(`files.${index}.cls: must contain at least one changelist`);
    }
    const seenCls = new Set<string>();
    for (const [clIndex, cl] of file.cls.entries()) {
      if (cl.length === 0) {
        issues.push(`files.${index}.cls.${clIndex}: must be nonempty`);
      }
      if (seenCls.has(cl)) {
        issues.push(`files.${index}.cls.${clIndex}: duplicates another changelist label`);
      }
      seenCls.add(cl);
    }

    if (file.base !== null && !isCanonicalBase64(file.base)) {
      issues.push(`files.${index}.base: must be canonical base64`);
    }
    if (file.ours !== null && !isCanonicalBase64(file.ours)) {
      issues.push(`files.${index}.ours: must be canonical base64`);
    }
    if (file.live !== undefined && file.live !== null && !isCanonicalBase64(file.live)) {
      issues.push(`files.${index}.live: must be canonical base64`);
    }
  }
  if (issues.length > 0) {
    invalidCarryJournal(store, issues);
  }

  let pending: PendingStateV3;
  try {
    pending = parsePendingV3(parsed.data.pending, store);
  } catch (error) {
    const message = error instanceof Error ? carryErrorMessage(error) : String(error);
    invalidCarryJournal(store, [message], error instanceof Error ? error : undefined);
  }
  const journal: CarryJournal = { version: CARRY_JOURNAL_VERSION, files: parsed.data.files, pending };
  if (parsed.data.transition !== undefined) {
    journal.transition = parseOwnershipTransition(parsed.data.transition, `${store}:transition`);
    if (journal.transition.command !== "pull" || journal.transition.refs.length > 0 ||
      journal.transition.files.length !== journal.files.length ||
      journal.transition.files.some((file) => !seenPaths.has(file.path))) {
      invalidCarryJournal(store, ["transition: must describe exactly the captured carry paths without ref effects"]);
    }
  }
  return journal;
}

export function readCarryJournal(workspaceDir: string, wtName: string): CarryJournal | null {
  const p = carryJournalPath(workspaceDir, wtName);
  if (!fs.existsSync(p)) {
    return null;
  }
  let value: unknown;
  try {
    value = JSON.parse(fs.readFileSync(p, "utf8"));
  } catch (error) {
    const message = error instanceof Error ? carryErrorMessage(error) : String(error);
    invalidCarryJournal(p, [`invalid JSON: ${message}`], error instanceof Error ? error : undefined);
  }
  return parseCarryJournalV2(value, p);
}

export function writeCarryJournal(workspaceDir: string, wtName: string, files: CarryJournalFile[]): CarryJournal {
  const p = carryJournalPath(workspaceDir, wtName);
  let pending: unknown;
  try {
    pending = readPending(workspaceDir, wtName);
  } catch (error) {
    const message = error instanceof Error ? carryErrorMessage(error) : String(error);
    invalidCarryJournal(p, [message], error instanceof Error ? error : undefined);
  }
  const journal = parseCarryJournalV2({ version: CARRY_JOURNAL_VERSION, files, pending }, p);
  writeJsonAtomic(p, journal);
  return journal;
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
