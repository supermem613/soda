import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { randomUUID } from "node:crypto";
import { z } from "zod";
import { ResultSet } from "../domain/ResultSet.js";
import { DEFAULT_STREAM, type SdGlobalOpts } from "../domain/types.js";
import { isObjectOrNull } from "../domain/runtime-type.js";
import { formatResult } from "../formatters/index.js";
import { withRepositoryUnsubmitGuards, writeJournalEnd } from "../runtime.js";
import { auditBrokenSidequests, auditOrphanedWorktreeLedgers, auditProfileSd, auditRepoSd, type AuditIssue } from "../doctor/audit.js";
import { repairBrokenSidequests, repairProfileSd, repairRepoSd, type RepairResult } from "../doctor/repair.js";
import { auditSidequestIdentity, repairSidequestIdentity } from "../doctor/identityBackfill.js";
import { auditSidequestMetadata, repairSidequestMetadata } from "../doctor/metadataHygiene.js";
import { worktreeName } from "../git/head.js";
import { productionHost } from "../platform/host.js";
import { refreshStaleCheckout } from "../reconcile/staleCheckout.js";
import { auditSidecarOpened, auditStaleOpened, repairSidecarOpened, repairStaleOpened } from "../reconcile/selfHeal.js";
import { auditMissingWorkspaceOpened, repairMissingWorkspaceOpened } from "../reconcile/missingWorkspaceOpened.js";
import { phantomDirtyPaths, healPhantomDirtyPaths } from "../reconcile/phantomHeal.js";
import { ensureWorkspaceFsParity, inspectWorkspaceFsParity } from "../workspace/fsParity.js";
import { carryJournalPath, findRepoRoot, pendingPath, repoWorkspaceDir, worktreeDir } from "../workspace/paths.js";
import { assertNoOwnershipTransition, mutatePendingIfChanged, normalizePath, parsePendingV3, readPending, resetPendingChangelistOwnership, resetPendingOwnershipToV3, writeJsonAtomic } from "../workspace/pending.js";
import { parseCarryJournalV2, withCarryGuard } from "../workspace/carryJournal.js";
import { ownershipStateEvidenceEntries } from "../chunks/evidence.js";
import { workspaceToDepot } from "../domain/depotPath.js";
import { withLock } from "../workspace/locks.js";
import { journalDir } from "../journal/paths.js";
import { writeVerifiedStateSubset } from "./stateArchive.js";
import { SodaError } from "../errors.js";
import type { JsonObject } from "../domain/json.js";
import { repoIdentity } from "../workspace/repoIdentity.js";
import { initializeOrAdopt } from "../workspace/initialize.js";
import { resolveStreamIdentity } from "../workspace/streamIdentity.js";
import { inspectStreamsFile, repairStreamsState, readStreams } from "../workspace/streams.js";
import { resolveSidequestRoot, auditSidequestRoot } from "../workspace/sidequestReclaim.js";
import { readMeta } from "../workspace/repoMeta.js";
import { discoverRegisteredTempResidue, inspectSchemaTrackedStores, migratePersistentStore, persistentStoreDescriptor } from "../workspace/persistentStores.js";
import { reclaimReviewSessions } from "../review/sessionStore.js";
import { scanRecoveryArtifacts } from "./recoveryScan.js";
import { inspectGitInterlock } from "../git/interlock.js";
import { firstCommit, originUrl, caseCollidingEntries, dirtyCollisionVariant, isAncestor, resetIndexToRef } from "../git/plumbing.js";
import { readIndexPathBlobs } from "../git/indexRead.js";
import { createGitIgnoreMatcher } from "../git/ignore.js";
import { reclaimUndoHygiene, scanUndoHygiene } from "../journal/undo.js";
import type { UndoHygieneProgress } from "../journal/undo.js";
import { createProgressRenderer } from "../cli/progress.js";
import { readHeadDirect, resolveGitDir, resolveRefDirect } from "../git/head.js";
import { currentStream } from "../workspace/streams.js";
import {
  listOversizedObjectsInRange,
  STREAM_COMPACT_HARD_BLOB_BYTES,
  STREAM_COMPACT_WARN_BLOB_BYTES,
} from "./streamCompact.js";
import type { PersistentStoreMigrationResult } from "../workspace/schemaRegistry.js";

type OwnershipMigrationContext = {
  repoRoot: string;
  workspaceDir: string;
  wtName: string;
  homeDir?: string;
};

interface MigrationWorkImage {
  kind: "file" | "symlink" | "other" | "absent";
  bytes: Buffer | null;
}

function migrationWorkImage(file: string): MigrationWorkImage {
  try {
    const stat = fs.lstatSync(file);
    if (stat.isSymbolicLink()) {
      return { kind: "symlink", bytes: fs.readlinkSync(file, { encoding: "buffer" }) };
    }
    if (stat.isFile()) {
      return { kind: "file", bytes: fs.readFileSync(file) };
    }
    return { kind: "other", bytes: null };
  } catch (error) {
    if ((/* SAFETY: host filesystem failures use the Node error contract. */ error as NodeJS.ErrnoException).code === "ENOENT") {
      return { kind: "absent", bytes: null };
    }
    throw error;
  }
}

function migrationChanged(archive: string, file: string, store = "pending-state"): never {
  throw new SodaError({
    code: "OWNERSHIP_CHANGED",
    sdMessage: `soda: ${file} changed while preparing ${store} migration.`,
    hint: `Keep the verified archive ${archive}, then run sd doctor fix again.`,
    detail: { code: "OWNERSHIP_CHANGED", path: file, archive },
  });
}

export async function migratePendingOwnershipStore(ctx: OwnershipMigrationContext): Promise<PersistentStoreMigrationResult> {
  return withRepositoryUnsubmitGuards([ctx.repoRoot], () =>
    withCarryGuard(ctx.workspaceDir, ctx.wtName, () =>
      withLock(ctx.workspaceDir, () =>
        withLock(worktreeDir(ctx.workspaceDir, ctx.wtName), () => migratePendingOwnershipLocked(ctx)),
      ),
    ), "exclusive",
  );
}

async function migratePendingOwnershipLocked(ctx: OwnershipMigrationContext): Promise<PersistentStoreMigrationResult> {
  const file = pendingPath(ctx.workspaceDir, ctx.wtName);
  if (!fs.existsSync(file)) {
    return { changed: false, detail: "pending changelists are absent.", path: file };
  }
  const source = fs.readFileSync(file);
  let raw: JsonObject;
  try {
    raw = /* SAFETY: legacy/current codecs below validate the complete parsed envelope. */ JSON.parse(source.toString("utf8")) as JsonObject;
  } catch (cause) {
    throw new SodaError({
      code: "PENDING_STATE_INVALID",
      sdMessage: `${file}: invalid pending state JSON.`,
      hint: "Run sd doctor. Restore the verified pending-state archive before retrying.",
      detail: { code: "PENDING_STATE_INVALID", store: file },
      cause,
    });
  }
  if (!raw || !isObjectOrNull(raw) || Array.isArray(raw) || (raw.version !== 1 && raw.version !== 2)) {
    parsePendingV3(raw, file);
    return { changed: false, detail: "pending changelists are already version 3.", path: file };
  }
  const migrated = resetPendingOwnershipToV3(raw, file);
  const head = readHeadDirect(ctx.repoRoot);
  const entries = new Map<string, Buffer>([
    [`workspace/${path.relative(ctx.workspaceDir, file).split(path.sep).join("/")}`, source],
  ]);
  const carryFile = carryJournalPath(ctx.workspaceDir, ctx.wtName);
  const carry = fs.existsSync(carryFile) ? fs.readFileSync(carryFile) : null;
  if (carry !== null) {
    entries.set(`workspace/${path.relative(ctx.workspaceDir, carryFile).split(path.sep).join("/")}`, carry);
  }
  const observed = new Map<string, ReturnType<typeof migrationWorkImage>>();
  for (const opened of migrated.changelists.default.files) {
    const rel = path.relative(ctx.repoRoot, opened.workspacePath);
    if (rel === "" || rel === ".." || rel.startsWith(`..${path.sep}`) || path.isAbsolute(rel)) {
      throw new SodaError({
        code: "PENDING_STATE_INVALID",
        sdMessage: `${file}: pending path ${opened.workspacePath} is outside this worktree.`,
        hint: "Run sd doctor. Restore the verified pending-state archive before retrying.",
        detail: { code: "PENDING_STATE_INVALID", store: file, path: opened.workspacePath },
      });
    }
    const repoRel = rel.split(path.sep).join("/");
    const work = migrationWorkImage(opened.workspacePath);
    observed.set(opened.workspacePath, work);
    if (work.bytes !== null) {
      entries.set(work.kind === "file" ? `worktree/${repoRel}` : `evidence/${work.kind}/${repoRel}`, work.bytes);
    }
  }
  if (carry !== null) {
    let carryValue: unknown;
    try {
      carryValue = JSON.parse(carry.toString("utf8"));
    } catch (cause) {
      invalidOwnershipMigrationJson(carryFile, "CARRY_STATE_INVALID", cause);
    }
    const carryHeader = z.object({ version: z.number() }).passthrough().safeParse(carryValue);
    if (!carryHeader.success || carryHeader.data.version !== 1) {
      const journal = parseCarryJournalV2(carryValue, carryFile);
      // Current v3 carry snapshots can reference their own recovery evidence.
      const root = Buffer.from(JSON.stringify(journal));
      for (const [name, bytes] of await ownershipStateEvidenceEntries(ctx.workspaceDir, [root])) {
        entries.set(name, bytes);
      }
    }
  }
  const archive = path.join(journalDir(ctx.workspaceDir), `pending-migration-${randomUUID()}.dpk`);
  await writeVerifiedStateSubset(ctx, archive, entries, "pending ownership migration");
  if (!fs.readFileSync(file).equals(source)) {
    migrationChanged(archive, file);
  }
  const currentHead = readHeadDirect(ctx.repoRoot);
  if (currentHead.sha !== head.sha || currentHead.ref !== head.ref) {
    migrationChanged(archive, "HEAD");
  }
  const currentCarry = fs.existsSync(carryFile) ? fs.readFileSync(carryFile) : null;
  if (carry === null ? currentCarry !== null : currentCarry === null || !carry.equals(currentCarry)) {
    migrationChanged(archive, carryFile);
  }
  for (const [abs, before] of observed) {
    const after = migrationWorkImage(abs);
    if (before.kind !== after.kind || (before.bytes === null ? after.bytes !== null : after.bytes === null || !before.bytes.equals(after.bytes))) {
      migrationChanged(archive, abs);
    }
  }
  writeJsonAtomic(file, migrated);
  return { changed: true, detail: `migrated pending changelists to version 3; verified backup: ${archive}.`, path: file, archive };
}

function invalidOwnershipMigrationJson(store: string, code: "CARRY_STATE_INVALID" | "PENDING_STATE_INVALID", cause: unknown): never {
  throw new SodaError({
    code,
    sdMessage: `${store}: invalid ownership state JSON.`,
    hint: "Keep the original state and recovery archives. Run sd doctor before retrying.",
    detail: { code, store },
    cause,
  });
}

function invalidCarryMigration(store: string, reason: string): never {
  throw new SodaError({
    code: "CARRY_STATE_INVALID",
    sdMessage: `${store}: cannot migrate carry journal (${reason}).`,
    hint: "Keep the original carry journal and pending state. Restore their verified recovery archive before retrying.",
    detail: { code: "CARRY_STATE_INVALID", store, reason },
  });
}

export async function migrateCarryOwnershipStore(ctx: OwnershipMigrationContext): Promise<PersistentStoreMigrationResult> {
  return withRepositoryUnsubmitGuards([ctx.repoRoot], () =>
    withCarryGuard(ctx.workspaceDir, ctx.wtName, () =>
      withLock(ctx.workspaceDir, () =>
        withLock(worktreeDir(ctx.workspaceDir, ctx.wtName), () => migrateCarryOwnershipLocked(ctx)),
      ),
    ), "exclusive",
  );
}

async function migrateCarryOwnershipLocked(ctx: OwnershipMigrationContext): Promise<PersistentStoreMigrationResult> {
  const file = carryJournalPath(ctx.workspaceDir, ctx.wtName);
  if (!fs.existsSync(file)) {
    return { changed: false, detail: "carry journal is absent.", path: file };
  }
  const source = fs.readFileSync(file);
  let raw: unknown;
  try {
    raw = JSON.parse(source.toString("utf8"));
  } catch (cause) {
    invalidOwnershipMigrationJson(file, "CARRY_STATE_INVALID", cause);
  }
  const header = z.object({ version: z.number() }).passthrough().safeParse(raw);
  if (!header.success || header.data.version !== 1) {
    parseCarryJournalV2(raw, file);
    return { changed: false, detail: "carry journal is already version 2.", path: file };
  }
  const legacy = z.object({ version: z.literal(1), files: z.array(z.unknown()) }).strict().safeParse(raw);
  if (!legacy.success) {
    invalidCarryMigration(file, legacy.error.message);
  }
  const pendingFile = pendingPath(ctx.workspaceDir, ctx.wtName);
  const pendingSource = fs.existsSync(pendingFile) ? fs.readFileSync(pendingFile) : null;
  let pendingValue: unknown;
  if (pendingSource !== null) {
    try {
      pendingValue = JSON.parse(pendingSource.toString("utf8"));
    } catch (cause) {
      invalidOwnershipMigrationJson(pendingFile, "PENDING_STATE_INVALID", cause);
    }
  }
  const sourcePending = pendingSource === null
    ? readPending(ctx.workspaceDir, ctx.wtName)
    : resetPendingOwnershipToV3(pendingValue, pendingFile);
  assertNoOwnershipTransition(sourcePending);
  const captured = parseCarryJournalV2({ version: 2, files: legacy.data.files, pending: sourcePending }, file);
  const head = readHeadDirect(ctx.repoRoot);
  const entries = new Map<string, Buffer>([
    [`workspace/worktrees/${ctx.wtName}/carry-journal.json`, source],
  ]);
  if (pendingSource !== null) {
    entries.set(`workspace/worktrees/${ctx.wtName}/pending.json`, pendingSource);
  }
  const observed = new Map<string, MigrationWorkImage>();
  const snapshot = resetPendingChangelistOwnership(sourcePending.changelists, pendingFile);
  for (const carried of captured.files) {
    const absolute = path.join(ctx.repoRoot, ...carried.repoRel.split("/"));
    const depotPath = workspaceToDepot(absolute, ctx.repoRoot);
    const opened = Object.values(sourcePending.changelists).flatMap((change) => change.files)
      .filter((entry) => entry.depotPath === depotPath);
    if (opened.length === 0 || opened.some((entry) => normalizePath(entry.workspacePath) !== normalizePath(absolute))) {
      invalidCarryMigration(file, `${carried.repoRel} has no matching opened metadata`);
    }
    const work = migrationWorkImage(absolute);
    observed.set(absolute, work);
    if (work.bytes !== null) {
      entries.set(work.kind === "file" ? `worktree/${carried.repoRel}` : `evidence/${work.kind}/${carried.repoRel}`, work.bytes);
    }
  }
  for (const [name, bytes] of await ownershipStateEvidenceEntries(ctx.workspaceDir, [Buffer.from(JSON.stringify(sourcePending))])) {
    entries.set(name, bytes);
  }
  const archive = path.join(journalDir(ctx.workspaceDir), `carry-migration-${randomUUID()}.dpk`);
  const migrated = parseCarryJournalV2({
    version: 2,
    files: captured.files.map((carried) => ({ ...carried, cls: ["default"] })),
    pending: snapshot,
  }, file);
  await writeVerifiedStateSubset(ctx, archive, entries, "carry ownership migration");
  const currentSource = fs.existsSync(file) ? fs.readFileSync(file) : null;
  if (currentSource === null || !currentSource.equals(source)) {
    migrationChanged(archive, file, "carry-state");
  }
  const currentPending = fs.existsSync(pendingFile) ? fs.readFileSync(pendingFile) : null;
  if (pendingSource === null ? currentPending !== null : currentPending === null || !currentPending.equals(pendingSource)) {
    migrationChanged(archive, pendingFile, "carry-state");
  }
  const currentHead = readHeadDirect(ctx.repoRoot);
  if (currentHead.sha !== head.sha || currentHead.ref !== head.ref) {
    migrationChanged(archive, "HEAD", "carry-state");
  }
  for (const [absolute, before] of observed) {
    const after = migrationWorkImage(absolute);
    if (before.kind !== after.kind || (before.bytes === null ? after.bytes !== null : after.bytes === null || !before.bytes.equals(after.bytes))) {
      migrationChanged(archive, absolute, "carry-state");
    }
  }
  writeJsonAtomic(file, migrated);
  return { changed: true, detail: `migrated carry journal to version 2; verified backup: ${archive}.`, path: file, archive };
}

// CheckResult shape is the convention across rotunda/reflux/kash/sp-tools.
// Keep it stable: JSON consumers depend on it.
export interface CheckResult {
  name: string;
  ok: boolean;
  detail: string;
  hint?: string;
  records?: DoctorRecord[];
}

interface DoctorRecord {
  recordType?: string;
  name: string;
  ok: boolean;
  detail: string;
  hint?: string;
  issueKind?: string;
  path?: string;
  action?: string;
  fixStatus?: string;
  error?: string;
  orphanDirs?: number;
  pendingOrphanDirs?: number;
  staleTempFiles?: number;
  pendingTempFiles?: number;
  reclaimedBytes?: number;
}

export interface DoctorOptions {
  fix?: boolean;
  /** When set, run only these check names and skip stream diagnostics. Test/support use. */
  only?: readonly string[];
}

function describeStructureIssues(issues: AuditIssue[]): string {
  if (issues.length === 0) {
    return "";
  }
  return issues.map((issue) => `${issue.path} (${issue.detail})`).join("; ");
}

function summarizeStructureIssues(label: string, issues: AuditIssue[]): string {
  if (issues.length === 0) {
    return `${label} layout is healthy`;
  }
  return `${issues.length} ${label} issue(s): ${describeStructureIssues(issues)}`;
}

type SummarizeStructureRepairResultContract = { detail: string; hint?: string };
function summarizeStructureRepair(label: string, issues: AuditIssue[], repair: RepairResult): SummarizeStructureRepairResultContract {
  const detailParts = [`${label}: removed ${repair.removed.length}, retained ${repair.retained.length}, skipped ${repair.skipped.length}`];
  const issueByPath = new Map(issues.map((issue) => [issue.path, issue]));
  const removedDetails = repair.removed.map((issuePath) => {
    const issue = issueByPath.get(issuePath);
    return `${issuePath}: ${issue?.detail ?? "removed"}`;
  });
  if (removedDetails.length > 0) {
    detailParts.push(`removed ${removedDetails.join("; ")}`);
  }
  const retainedDetails = repair.retained.map((issuePath) => {
    const issue = issueByPath.get(issuePath);
    return `${issuePath}: ${issue?.detail ?? "retained"}`;
  });
  if (retainedDetails.length > 0) {
    detailParts.push(`retained ${retainedDetails.join("; ")}`);
  }
  const skippedDetails = repair.skipped.map((issuePath) => `${issuePath}: could not be removed`);
  if (skippedDetails.length > 0) {
    detailParts.push(`skipped ${skippedDetails.join("; ")}`);
  }
  const detail = detailParts.join(" | ");
  const hint = retainedDetails.length > 0
    ? `manual action required: ${retainedDetails.join("; ")}. Remove the retained path after emptying it or move it to a supported location, then re-run \`sd doctor fix\`.`
    : undefined;
  return { detail, hint };
}

function structureIssueRecords(name: string, issues: AuditIssue[]): DoctorRecord[] {
  return issues.map((issue) => ({
    recordType: "issue",
    name,
    ok: false,
    issueKind: issue.kind,
    path: issue.path,
    detail: issue.detail,
    action: "run sd doctor fix",
  }));
}

function structureRepairRecords(name: string, issues: AuditIssue[], repair: RepairResult): DoctorRecord[] {
  return issues.map((issue) => {
    let fixStatus = "retained";
    let ok = false;
    let action = "manual action required";
    let error: string | undefined;
    if (repair.removed.includes(issue.path)) {
      fixStatus = "removed";
      ok = true;
      action = "removed";
    } else if (repair.skipped.includes(issue.path)) {
      fixStatus = "failed";
      action = "retry after clearing filesystem blocker";
      error = "could not remove directory";
    }
    return {
      recordType: "issue",
      name,
      ok,
      issueKind: issue.kind,
      path: issue.path,
      detail: issue.detail,
      action,
      fixStatus,
      error,
    };
  });
}

function sidequestRootRecords(audit: { reclaimable: string[]; removed: string[]; retained: string[] }, fix: boolean): DoctorRecord[] {
  const paths = fix ? [...audit.removed, ...audit.retained] : audit.reclaimable;
  return paths.map((issuePath) => {
    const removed = audit.removed.includes(issuePath);
    const retained = audit.retained.includes(issuePath);
    return {
      recordType: "issue",
      name: "sidequest-root",
      ok: fix ? removed : false,
      issueKind: "reclaimable-directory",
      path: issuePath,
      detail: fix ? "sidequest root directory repair result" : "sidequest root directory can be reclaimed",
      action: fix
        ? (removed
          ? "removed"
          : "close the process holding this directory open; soda auto-reclaims it at the next `sd sidequest start`")
        : "run sd doctor fix",
      fixStatus: fix ? (removed ? "removed" : retained ? "failed" : "skipped") : undefined,
      error: fix && retained ? "a live process is holding a file in this directory open, so it cannot be removed yet" : undefined,
    };
  });
}

function staleOpenedRecords(
  records: Array<{ clName: string; workspacePath: string; depotPath: string; action: string }>,
  fix: boolean,
): DoctorRecord[] {
  return records.map((record) => ({
    recordType: "issue",
    name: "stale-opened",
    ok: fix,
    issueKind: "stale-opened",
    path: record.workspacePath,
    detail: `${record.depotPath} in change ${record.clName} is stale opened metadata`,
    action: fix ? "removed" : "run sd doctor fix",
    fixStatus: fix ? "removed" : undefined,
  }));
}

async function checkWorktreeLedgers(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "worktree-ledger", ok: true, detail: "not in a repo; skipped" };
  }

  const workspaceDir = repoWorkspaceDir(repoRoot);
  let inspection: ReturnType<typeof inspectStreamsFile>;
  try {
    inspection = inspectStreamsFile(workspaceDir);
  } catch (error) {
    const errorMessage = error instanceof Error ? error.message : String(error);
    return {
      name: "worktree-ledger",
      ok: true,
      detail: `worktree-ledger audit skipped: workspace stream store could not be inspected; persistent-state diagnostics own this error (${errorMessage})`,
    };
  }
  if (inspection.legacySchemaVersion !== null) {
    return {
      name: "worktree-ledger",
      ok: true,
      detail: `worktree-ledger audit skipped: streams.json uses legacy schema version ${inspection.legacySchemaVersion}; ledger audit waits for stream schema repair`,
    };
  }

  const audit = auditOrphanedWorktreeLedgers(repoRoot);
  if (audit.reclaimable.length === 0 && audit.retained.length === 0) {
    return { name: "worktree-ledger", ok: true, detail: "no orphan worktree ledgers" };
  }

  if (!fix) {
    const records: DoctorRecord[] = [
      ...audit.reclaimable.map((entry) => ({
        recordType: "issue",
        name: "worktree-ledger",
        ok: false,
        issueKind: "orphaned-worktree-ledger",
        path: entry.path,
        detail: `reclaimable orphan worktree ledger at ${entry.path}; remove it with sd doctor fix`,
        action: "run sd doctor fix to remove this reclaimable ledger",
      })),
      ...audit.retained.map((entry) => ({
        recordType: "issue",
        name: "worktree-ledger",
        ok: false,
        issueKind: "orphaned-worktree-ledger",
        path: entry.path,
        detail: `retained orphan worktree ledger at ${entry.path}; pending changelist files remain and it requires manual inspection`,
        action: "inspect the pending changelist work and remove this ledger manually",
        hint: entry.reason,
      })),
    ];
    return {
      name: "worktree-ledger",
      ok: false,
      detail: `${audit.reclaimable.length} reclaimable orphan worktree ledger(s); ${audit.retained.length} retained pending-bearing ledger(s)`,
      hint: "run `sd doctor fix` to remove reclaimable orphan ledgers; retained ledgers need manual inspection",
      records,
    };
  }

  const records: DoctorRecord[] = [];
  let removed = 0;
  let failed = 0;
  for (const entry of audit.reclaimable) {
    try {
      fs.rmSync(entry.path, { recursive: true, force: true });
      removed += 1;
      records.push({
        recordType: "fix",
        name: "worktree-ledger",
        ok: true,
        issueKind: "orphaned-worktree-ledger",
        path: entry.path,
        detail: `removed orphan worktree ledger at ${entry.path}`,
        action: "removed",
        fixStatus: "removed",
      });
    } catch (error) {
      failed += 1;
      const errorMessage = error instanceof Error ? error.message : String(error);
      records.push({
        recordType: "fix",
        name: "worktree-ledger",
        ok: false,
        issueKind: "orphaned-worktree-ledger",
        path: entry.path,
        detail: `failed to remove orphan worktree ledger at ${entry.path}: ${errorMessage}`,
        action: "manual action required",
        fixStatus: "failed",
        error: errorMessage,
      });
    }
  }

  for (const entry of audit.retained) {
    records.push({
      recordType: "fix",
      name: "worktree-ledger",
      ok: false,
      issueKind: "orphaned-worktree-ledger",
      path: entry.path,
      detail: `retained orphan worktree ledger at ${entry.path}; pending changelist files remain so it was not removed`,
      action: "manual inspection required; retain pending work",
      fixStatus: "retained",
      hint: entry.reason,
    });
  }

  const ok = removed === audit.reclaimable.length && failed === 0 && audit.retained.length === 0;
  const detailParts: string[] = [];
  if (removed > 0) {
    detailParts.push(`removed ${removed} reclaimable ledger(s)`);
  }
  if (audit.retained.length > 0) {
    detailParts.push(`retained ${audit.retained.length} pending-bearing ledger(s)`);
  }
  if (failed > 0) {
    detailParts.push(`failed ${failed} removal(s)`);
  }
  const detail = detailParts.length > 0 ? detailParts.join("; ") : "no orphan worktree ledgers";
  const hint = audit.retained.length > 0 || failed > 0
    ? "some orphan worktree ledgers still require manual inspection or retry after a filesystem error"
    : undefined;
  return {
    name: "worktree-ledger",
    ok,
    detail,
    hint,
    records,
  };
}

function checkNode(): CheckResult {
  const major = parseInt(process.versions.node.split(".")[0], 10);
  if (major < 22) {
    return {
      name: "node",
      ok: false,
      detail: `Node ${process.versions.node} (need >=22)`,
      hint: "Install Node 22 or later from https://nodejs.org",
    };
  }
  return { name: "node", ok: true, detail: `Node ${process.versions.node}` };
}

async function checkProfileSdStructure(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  const homeDir = globals.host?.homeDir?.();
  const audit = auditProfileSd(homeDir);
  if (!audit.available) {
    return { name: "profile-sd-structure", ok: true, detail: "profile sd layout not present; skipped" };
  }
  if (!fix) {
    if (audit.issues.length === 0) {
      return { name: "profile-sd-structure", ok: true, detail: "profile sd layout is healthy" };
    }
    return {
      name: "profile-sd-structure",
      ok: false,
      detail: summarizeStructureIssues("profile sd structure", audit.issues),
      hint: "run `sd doctor fix` to remove safe stray directories; retained paths may need manual action",
      records: structureIssueRecords("profile-sd-structure", audit.issues),
    };
  }
  const repair = await repairProfileSd(audit);
  const ok = repair.retained.length === 0 && repair.skipped.length === 0;
  const summary = summarizeStructureRepair("profile sd structure", audit.issues, repair);
  const result: CheckResult = {
    name: "profile-sd-structure",
    ok,
    detail: summary.detail,
  };
  if (!ok) {
    result.hint = summary.hint ?? "some profile ~/.sd structure issues could not be removed safely";
  }
  result.records = structureRepairRecords("profile-sd-structure", audit.issues, repair);
  return result;
}

async function checkRepoSdStructure(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "repo-sd-structure", ok: true, detail: "not in a repo; skipped" };
  }
  const audit = auditRepoSd(repoRoot);
  if (!audit.available) {
    return { name: "repo-sd-structure", ok: true, detail: "repo sd workspace not present; skipped" };
  }
  const issues = audit.issues.filter((issue) => path.basename(issue.path) !== "journal");
  const filteredAudit = { ...audit, issues };
  if (!fix) {
    if (issues.length === 0) {
      return { name: "repo-sd-structure", ok: true, detail: "repo sd layout is healthy" };
    }
    return {
      name: "repo-sd-structure",
      ok: false,
      detail: summarizeStructureIssues("repo sd structure", issues),
      hint: "run `sd doctor fix` to remove safe stray directories; retained paths may need manual action",
      records: structureIssueRecords("repo-sd-structure", issues),
    };
  }
  const repair = await repairRepoSd(filteredAudit);
  const ok = repair.retained.length === 0 && repair.skipped.length === 0;
  const summary = summarizeStructureRepair("repo sd structure", issues, repair);
  const result: CheckResult = {
    name: "repo-sd-structure",
    ok,
    detail: summary.detail,
  };
  if (!ok) {
    result.hint = summary.hint ?? "some repo .sd structure issues could not be removed safely";
  }
  result.records = structureRepairRecords("repo-sd-structure", issues, repair);
  return result;
}

async function checkSidequestIntegrity(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  const homeDir = globals.host?.homeDir?.();
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "sidequest-integrity", ok: true, detail: "not in a repo; skipped" };
  }
  const audit = auditBrokenSidequests(homeDir, { repoRoot });
  if (!fix) {
    if (audit.issues.length === 0) {
      return { name: "sidequest-integrity", ok: true, detail: "no broken active sidequest worktree bookkeeping" };
    }
    return {
      name: "sidequest-integrity",
      ok: false,
      detail: `${audit.issues.length} broken active sidequest worktree issue(s)`,
      hint: "run `sd doctor fix` to remove stale sidequest bookkeeping",
    };
  }
  const repair = await repairBrokenSidequests(audit);
  const ok = repair.retained.length === 0 && repair.skipped.length === 0;
  const result: CheckResult = {
    name: "sidequest-integrity",
    ok,
    detail: `active sidequest worktree integrity: removed ${repair.removed.length}, retained ${repair.retained.length}, skipped ${repair.skipped.length}`,
  };
  if (!ok) {
    result.hint = "some broken sidequest entries could not be removed safely";
  }
  return result;
}

/**
 * A sidequest is matched to the repo you are in by its canonical repo identity,
 * not by its repoRoot path spelling. An entry written before the identity field
 * existed carries only the repoRoot backlink, so identity-scoped resolution
 * silently hides it from every `sd sidequest` subcommand. This check reports
 * such entries for the current repo and, with `fix`, backfills the identity
 * computed from each entry's own repoRoot so they resolve again. Skipped when
 * not in a repo or when the repo has no resolvable identity yet.
 */
async function checkSidequestIdentity(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  const homeDir = globals.host?.homeDir?.();
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "sidequest-identity", ok: true, detail: "not in a repo; skipped" };
  }
  const candidates = auditSidequestIdentity(homeDir, repoRoot);
  if (!fix) {
    if (candidates.length === 0) {
      return { name: "sidequest-identity", ok: true, detail: "all active sidequests carry a repo identity" };
    }
    return {
      name: "sidequest-identity",
      ok: false,
      detail: `${candidates.length} active sidequest(s) missing a repo identity backlink`,
      hint: "run `sd doctor fix` to backfill the repo identity so `sd sidequest` can resolve them",
      records: candidates.map((candidate) => ({
        recordType: "issue",
        name: "sidequest-identity",
        ok: false,
        path: candidate.entryName,
        detail: `sidequest ${candidate.entryName} is missing repoIdentity and is hidden from sd sidequest resolution`,
        action: "run `sd doctor fix` to backfill it",
      })),
    };
  }
  const repair = await repairSidequestIdentity(homeDir, repoRoot);
  return {
    name: "sidequest-identity",
    ok: true,
    detail: `backfilled repo identity for ${repair.backfilled.length} sidequest(s)`,
    records: repair.backfilled.map((entryName) => ({
      recordType: "fix",
      name: "sidequest-identity",
      ok: true,
      path: entryName,
      detail: "backfilled missing repoIdentity from the entry's repoRoot",
      fixStatus: "fixed",
    })),
  };
}

async function checkSidequestMetadata(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  const homeDir = globals.host?.homeDir?.();
  const findings = auditSidequestMetadata(homeDir);
  if (!fix) {
    if (findings.length === 0) {
      return { name: "sidequest-metadata", ok: true, detail: "sidequest metadata bags are valid" };
    }
    return {
      name: "sidequest-metadata",
      ok: false,
      detail: `${findings.length} sidequest metadata finding(s)`,
      hint: "run `sd doctor fix` to drop invalid pairs and clear orphan bags",
      records: findings.map((finding) => ({
        recordType: "issue",
        name: "sidequest-metadata",
        ok: false,
        path: finding.entryName,
        detail: `${finding.className}: ${finding.detail}`,
        action: "run `sd doctor fix` to repair metadata",
      })),
    };
  }
  const repair = await repairSidequestMetadata(homeDir);
  return {
    name: "sidequest-metadata",
    ok: true,
    detail: `repaired metadata on ${repair.repaired.length} sidequest(s)`,
    records: repair.repaired.map((entryName) => ({
      recordType: "fix",
      name: "sidequest-metadata",
      ok: true,
      path: entryName,
      detail: "dropped invalid/oversized metadata pairs or cleared orphan bags",
      fixStatus: "fixed",
    })),
  };
}


function schemaAction(descriptor: { doctorAction: string }, status: string, fix: boolean): string {
  if (status === "future") {
    return "upgrade soda";
  }
  if (status === "unreadable") {
    return fix ? "restore or repair manually" : "repair manually";
  }
  if (descriptor.doctorAction === "migrate" || descriptor.doctorAction === "repair") {
    return fix ? "manual action required" : "run sd doctor fix";
  }
  return fix ? "manual action required" : "inspect and repair manually";
}

function schemaHint(descriptor: { doctorAction: string }, status: string, fix: boolean): string | undefined {
  if (status === "future") {
    return "upgrade soda to read this newer persistent state";
  }
  if (status === "unreadable") {
    return "restore from backup or repair the unreadable state manually";
  }
  if (descriptor.doctorAction === "migrate") {
    return fix ? "automatic migration did not finish cleanly; repair this store manually" : "run `sd doctor fix` to migrate this store";
  }
  if (descriptor.doctorAction === "repair") {
    return fix ? "automatic repair did not finish cleanly; inspect this store manually" : "run `sd doctor fix` to repair this store";
  }
  return "manual repair is required for this store";
}

// Registered atomic-write temps younger than this may still be in-flight writes
// rather than settled residue. Doctor skips them so a prune never races a live
// writer between its temp write and its rename. Matches the undo-hygiene grace
// window.
const REGISTERED_TEMP_RESIDUE_GRACE_MS = 5 * 60_000;

async function checkRegisteredTempResidue(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  const homeDir = globals.host?.homeDir?.();
  let repoRoot: string | undefined;
  let workspaceDir: string | undefined;
  let wtName: string | undefined;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
    workspaceDir = repoWorkspaceDir(repoRoot);
    wtName = worktreeName(repoRoot);
  } catch {
    repoRoot = undefined;
    workspaceDir = undefined;
    wtName = undefined;
  }
  const ctx = { homeDir, repoRoot, workspaceDir, wtName };
  const residues = discoverRegisteredTempResidue(ctx);
  if (residues.length === 0) {
    return { name: "registered-temp-residue", ok: true, detail: "no registered atomic temp residue" };
  }
  const nowMs = Date.now();
  const records: DoctorRecord[] = [];
  let stale = 0;
  let manual = 0;
  let failed = 0;
  let removed = 0;
  for (const residue of residues) {
    const descriptor = persistentStoreDescriptor(residue.descriptorId);
    const ownsPath = descriptor.ownsPath;

    // Residue whose descriptor is not auto-prunable, or that fails its ownership
    // guard, is a real issue a human must resolve. Plain doctor and fix surface
    // it identically. Neither deletes it, so fix never claims it was fixed.
    if (descriptor.doctorAction !== "prune" || !ownsPath || !ownsPath(residue.path, ctx)) {
      manual += 1;
      records.push({
        recordType: "issue",
        name: "registered-temp-residue",
        ok: false,
        issueKind: "registered-temp-residue",
        path: residue.path,
        detail: `registered atomic temp residue at ${residue.path} requires manual action`,
        action: "manual action required",
      });
      continue;
    }

    let mtimeMs: number;
    try {
      mtimeMs = fs.statSync(residue.path).mtimeMs;
    } catch (error) {
      const code = (/* SAFETY: asserted as NodeJS.ErrnoException | null. */ error as NodeJS.ErrnoException | null)?.code;
      if (code === "ENOENT") {
        // The temp vanished between discovery and now, so a concurrent writer
        // renamed or removed it. There is nothing to report.
        continue;
      }
      // The temp is present but unreadable, so its age cannot be judged. Surface
      // it as an issue in both modes rather than silently passing.
      failed += 1;
      const errorMessage = error instanceof Error ? error.message : String(error);
      records.push({
        recordType: "issue",
        name: "registered-temp-residue",
        ok: false,
        issueKind: "registered-temp-residue",
        path: residue.path,
        detail: `failed to inspect registered atomic temp residue at ${residue.path}: ${errorMessage}`,
        action: "manual action required",
      });
      continue;
    }

    if (nowMs - mtimeMs < REGISTERED_TEMP_RESIDUE_GRACE_MS) {
      // Younger than the grace window, so it may still be an in-flight atomic
      // write rather than settled residue. That is not a problem, so it is
      // reported in neither mode. A genuine orphan ages past the window and is
      // reclaimed on a later run.
      continue;
    }

    // Settled, owned, prune-eligible residue is a real problem. Plain doctor
    // reports it, fix removes it and reports only what it actually deleted.
    if (!fix) {
      stale += 1;
      records.push({
        recordType: "issue",
        name: "registered-temp-residue",
        ok: false,
        issueKind: "registered-temp-residue",
        path: residue.path,
        detail: `registered atomic temp residue at ${residue.path}`,
        action: "run sd doctor fix",
      });
      continue;
    }
    try {
      fs.unlinkSync(residue.path);
      removed += 1;
      records.push({
        recordType: "fix",
        name: "registered-temp-residue",
        ok: true,
        issueKind: "registered-temp-residue",
        path: residue.path,
        detail: `removed registered atomic temp residue at ${residue.path}`,
        action: "removed",
        fixStatus: "removed",
      });
    } catch (error) {
      const code = (/* SAFETY: asserted as NodeJS.ErrnoException | null. */ error as NodeJS.ErrnoException | null)?.code;
      if (code === "ENOENT") {
        // A concurrent doctor already removed this same settled residue between
        // our stat and unlink. The desired end state, the temp being gone, holds,
        // so this is convergence rather than a failure. Count it as removed so
        // the check stays green instead of falsely reporting an error.
        removed += 1;
        records.push({
          recordType: "fix",
          name: "registered-temp-residue",
          ok: true,
          issueKind: "registered-temp-residue",
          path: residue.path,
          detail: `registered atomic temp residue at ${residue.path} was already removed`,
          action: "removed",
          fixStatus: "removed",
        });
        continue;
      }
      failed += 1;
      const errorMessage = error instanceof Error ? error.message : String(error);
      records.push({
        recordType: "fix",
        name: "registered-temp-residue",
        ok: false,
        issueKind: "registered-temp-residue",
        path: residue.path,
        detail: `failed to remove registered atomic temp residue at ${residue.path}: ${errorMessage}`,
        action: "manual action required",
        fixStatus: "failed",
        error: errorMessage,
      });
    }
  }
  const ok = stale === 0 && manual === 0 && failed === 0;
  const summaryParts: string[] = [];
  if (removed > 0) {
    summaryParts.push(`removed ${removed} registered atomic temp residue file(s)`);
  }
  if (stale > 0) {
    summaryParts.push(`${stale} registered atomic temp residue file(s) to reclaim`);
  }
  if (manual > 0) {
    summaryParts.push(`${manual} require manual action`);
  }
  if (failed > 0) {
    summaryParts.push(`${failed} could not be removed`);
  }
  return {
    name: "registered-temp-residue",
    ok,
    detail: summaryParts.length > 0
      ? summaryParts.join("; ")
      : "no registered atomic temp residue requires action",
    records,
  };
}

async function checkUndoHygiene(
  globals: SdGlobalOpts,
  fix: boolean,
  onProgress?: (update: UndoHygieneProgress) => void,
): Promise<CheckResult> {
  let workspaceDir: string;
  try {
    const repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
    workspaceDir = repoWorkspaceDir(repoRoot);
  } catch {
    return { name: "undo-hygiene", ok: true, detail: "not in a repo; skipped" };
  }
  if (fix) {
    const reclaim = reclaimUndoHygiene(workspaceDir, { onProgress });
    const ok = reclaim.acquired && reclaim.errors.length === 0;
    const reclaimedSomething = reclaim.removedObjects > 0 || reclaim.reclaimedBytes > 0;
    const detail = reclaim.acquired
      ? `undo hygiene: removed ${reclaim.removedObjects} object(s), reclaimed ${reclaim.reclaimedBytes} byte(s)`
      : "undo hygiene: writer lease is active; no objects removed";
    // A clean run that reclaimed nothing is not a finding, so doctor stays
    // silent instead of printing a green no-op record. It reports only when it
    // actually removed residue or could not do its job.
    if (ok && !reclaimedSomething) {
      return { name: "undo-hygiene", ok: true, detail };
    }
    const record: DoctorRecord = {
      recordType: "fix",
      name: "undo-hygiene",
      ok,
      issueKind: ok ? undefined : "undo-hygiene",
      detail,
      action: ok ? "removed grace-expired unreachable undo residue" : "retry sd doctor fix",
      fixStatus: ok ? "fixed" : "blocked",
      orphanDirs: reclaim.scan.orphanSnapshotDirs,
      pendingOrphanDirs: reclaim.scan.pendingOrphanSnapshotDirs,
      staleTempFiles: reclaim.scan.staleTempFiles,
      pendingTempFiles: reclaim.scan.pendingTempFiles,
      reclaimedBytes: reclaim.reclaimedBytes,
    };
    if (reclaim.errors.length > 0) {
      record.error = reclaim.errors.join("; ");
    }
    return { name: "undo-hygiene", ok, detail: record.detail, records: [record] };
  }
  const scan = scanUndoHygiene(workspaceDir, { onProgress });
  const ok = scan.orphanSnapshotDirs === 0 && scan.staleTempFiles === 0;
  const detail = `undo hygiene: ${scan.orphanSnapshotDirs} orphan snapshot dir(s), ${scan.staleTempFiles} stale temp file(s) to reclaim`;
  // Nothing to reclaim is not a problem, so doctor emits no record. In-grace
  // pending objects are benign and likewise stay silent. A record appears only
  // when there is genuine unreachable residue to reclaim.
  if (ok) {
    return { name: "undo-hygiene", ok: true, detail };
  }
  const record: DoctorRecord = {
    recordType: "issue",
    name: "undo-hygiene",
    ok: false,
    issueKind: "undo-hygiene",
    detail,
    action: "run `sd doctor fix`",
    orphanDirs: scan.orphanSnapshotDirs,
    pendingOrphanDirs: scan.pendingOrphanSnapshotDirs,
    staleTempFiles: scan.staleTempFiles,
    pendingTempFiles: scan.pendingTempFiles,
  };
  return { name: "undo-hygiene", ok: false, detail: record.detail, records: [record] };
}

async function checkPersistentStateSchemas(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  const homeDir = globals.host?.homeDir?.();
  let repoRoot: string | undefined;
  let workspaceDir: string | undefined;
  let wtName: string | undefined;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
    workspaceDir = repoWorkspaceDir(repoRoot);
    wtName = worktreeName(repoRoot);
  } catch {
    repoRoot = undefined;
    workspaceDir = undefined;
    wtName = undefined;
  }
  const ctx = { homeDir, repoRoot, workspaceDir, wtName };
  const tracked = inspectSchemaTrackedStores(ctx, { skipIds: ["workspace-streams"] });
  const problems = tracked.filter(({ inspection }) => inspection.status !== "absent" && inspection.status !== "current" && inspection.status !== "unversioned");
  if (!fix) {
    if (problems.length === 0) {
      return { name: "persistent-state-schema", ok: true, detail: "registered persistent state schemas are current" };
    }
    return {
      name: "persistent-state-schema",
      ok: false,
      detail: `${problems.length} registered persistent store(s) need schema attention`,
      hint: "run `sd doctor fix` to migrate doctor-owned stores and inspect any remaining manual repairs",
      records: problems.map(({ descriptor, inspection }) => ({
        recordType: "issue",
        name: "persistent-state-schema",
        ok: false,
        issueKind: descriptor.id,
        path: inspection.path ?? undefined,
        detail: inspection.detail,
        action: schemaAction(descriptor, inspection.status, false),
        hint: schemaHint(descriptor, inspection.status, false),
      })),
    };
  }

  const records: DoctorRecord[] = [];
  let migrated = 0;
  let unresolved = 0;
  for (const problem of problems) {
    const { descriptor } = problem;
    let inspection = problem.inspection;
    if ((inspection.status === "legacy" || inspection.status === "mixed") && descriptor.migrate) {
      try {
        const migration = descriptor.id === "worktree-pending" && repoRoot && workspaceDir && wtName
          ? await migratePendingOwnershipStore({ repoRoot, workspaceDir, wtName })
          : descriptor.id === "worktree-carry-journal" && repoRoot && workspaceDir && wtName
            ? await migrateCarryOwnershipStore({ repoRoot, workspaceDir, wtName })
            : migratePersistentStore(descriptor.id, ctx);
        inspection = descriptor.inspect(ctx);
        if (inspection.status === "current" || inspection.status === "absent" || inspection.status === "unversioned") {
          migrated += migration?.changed ? 1 : 0;
          records.push({
            recordType: "fix",
            name: "persistent-state-schema",
            ok: true,
            issueKind: descriptor.id,
            path: migration?.path ?? inspection.path ?? undefined,
            detail: migration?.detail ?? inspection.detail,
            action: "migrated",
            fixStatus: migration?.changed ? "migrated" : "noop",
          });
          continue;
        }
      } catch (err) {
        inspection = {
          ...inspection,
          status: "unreadable",
          detail: err instanceof Error ? err.message : String(err),
        };
      }
    }
    unresolved += 1;
    records.push({
      recordType: "issue",
      name: "persistent-state-schema",
      ok: false,
      issueKind: descriptor.id,
      path: inspection.path ?? undefined,
      detail: inspection.detail,
      action: schemaAction(descriptor, inspection.status, true),
      hint: schemaHint(descriptor, inspection.status, true),
      fixStatus: descriptor.migrate ? "failed" : undefined,
    });
  }

  if (records.length === 0) {
    return { name: "persistent-state-schema", ok: true, detail: "registered persistent state schemas are current" };
  }
  return {
    name: "persistent-state-schema",
    ok: unresolved === 0,
    detail: `persistent state schema repair: migrated ${migrated}, unresolved ${unresolved}`,
    hint: unresolved === 0 ? undefined : "some registered persistent state still needs manual repair or a newer soda",
    records,
  };
}

async function checkReviewSessions(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  let workspaceDir: string | undefined;
  try {
    const repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
    workspaceDir = repoWorkspaceDir(repoRoot);
  } catch {
    return { name: "review-sessions", ok: true, detail: "no soda workspace in scope for review sessions" };
  }
  if (!workspaceDir || !fs.existsSync(workspaceDir)) {
    return { name: "review-sessions", ok: true, detail: "no soda workspace in scope for review sessions" };
  }

  const result = reclaimReviewSessions({ workspaceDir, fix });
  const reclaimable = result.deadCount + result.malformedCount;
  if (reclaimable === 0 && result.failed.length === 0) {
    return {
      name: "review-sessions",
      ok: true,
      detail: `review sessions healthy: ${result.liveCount} live`,
    };
  }

  const records: DoctorRecord[] = result.items
    .filter((item) => item.action === "dispose-dead" || item.action === "remove-malformed")
    .map((item) => {
      const removed = result.removed.includes(item.sessionId);
      const failed = result.failed.includes(item.sessionId);
      return {
        recordType: "issue",
        name: "review-sessions",
        ok: removed,
        issueKind: item.action,
        path: item.path,
        detail: item.detail,
        action: fix
          ? (removed ? "removed" : failed ? "retry after clearing filesystem blocker" : "manual action required")
          : "run sd doctor fix",
        fixStatus: fix
          ? (removed ? "removed" : failed ? "failed" : undefined)
          : undefined,
      };
    });

  if (fix) {
    const unresolved = reclaimable - result.removed.length + result.failed.length;
    return {
      name: "review-sessions",
      ok: unresolved === 0 && result.failed.length === 0,
      detail: `review sessions reclaim: removed ${result.removed.length}, failed ${result.failed.length}`,
      hint: result.failed.length > 0
        ? `could not reclaim: ${result.failed.join(", ")}`
        : undefined,
      records,
    };
  }

  return {
    name: "review-sessions",
    ok: false,
    detail: `review sessions reclaim needed: ${result.deadCount} dead runtime(s), ${result.malformedCount} malformed`,
    hint: "run `sd doctor fix` to dispose dead review sessions and remove malformed session dirs",
    records,
  };
}

export async function runChecks(
  globals: SdGlobalOpts,
  fix: boolean,
  onProgress?: (update: UndoHygieneProgress) => void,
  only?: readonly string[],
): Promise<CheckResult[]> {
  // Lazy runners so unit tests can request a subset without paying every check.
  // Order matches the public doctor surface; keep it stable for JSON consumers.
  const runners: Array<{ name: string; run: () => CheckResult | Promise<CheckResult> }> = [
    { name: "node", run: () => checkNode() },
    { name: "profile-sd-structure", run: () => checkProfileSdStructure(globals, fix) },
    { name: "repo-sd-structure", run: () => checkRepoSdStructure(globals, fix) },
    { name: "registered-temp-residue", run: () => checkRegisteredTempResidue(globals, fix) },
    { name: "review-sessions", run: () => checkReviewSessions(globals, fix) },
    { name: "undo-hygiene", run: () => checkUndoHygiene(globals, fix, onProgress) },
    { name: "persistent-state-schema", run: () => checkPersistentStateSchemas(globals, fix) },
    { name: "repo-meta", run: () => checkRepoMeta(globals, fix) },
    { name: "repo-identity", run: () => checkRepoIdentity(globals, fix) },
    { name: "workspace-fs-parity", run: () => checkWorkspaceFsParity(globals, fix) },
    { name: "sidequest-identity", run: () => checkSidequestIdentity(globals, fix) },
    { name: "sidequest-metadata", run: () => checkSidequestMetadata(globals, fix) },
    { name: "sidequest-integrity", run: () => checkSidequestIntegrity(globals, fix) },
    { name: "worktree-ledger", run: () => checkWorktreeLedgers(globals, fix) },
    { name: "sidequest-root", run: () => checkSidequestRoot(globals, fix) },
    { name: "perf-reports", run: () => checkPerfReports(globals, fix) },
    { name: "stale-opened", run: () => checkStaleOpened(globals, fix) },
    { name: "sidecar-opened", run: () => checkSidecarOpened(globals, fix) },
    { name: "missing-workspace-opened", run: () => checkMissingWorkspaceOpened(globals, fix) },
    { name: "phantom-dirty", run: () => checkPhantomDirty(globals, fix) },
    { name: "case-collision", run: () => checkCaseCollision(globals, fix) },
    { name: "git-index", run: () => checkGitIndex(globals, fix) },
    { name: "ignored-opened", run: () => checkIgnoredOpened(globals, fix) },
    { name: "git-interlock", run: () => checkGitInterlock(globals, fix) },
    { name: "semantic-recovery", run: () => checkSemanticRecovery(globals, fix) },
    { name: "oversized-publish-range", run: () => checkOversizedPublishRange(globals) },
  ];
  const selected = only?.length
    ? runners.filter((runner) => only.includes(runner.name))
    : runners;
  if (only?.length) {
    const known = new Set(runners.map((runner) => runner.name));
    const missing = only.filter((name) => !known.has(name));
    if (missing.length > 0) {
      throw new Error(`unknown doctor check name(s): ${missing.join(", ")}`);
    }
  }
  const checks: CheckResult[] = [];
  for (const runner of selected) {
    checks.push(await runner.run());
  }
  return checks;
}

/**
 * Scan blobs reachable only from the local ahead range (upstream..HEAD). Reports
 * GitHub-risky sizes and points at `sd stream compact` when the range is non-empty.
 * Read-only: compact is opt-in and never auto-run from doctor fix.
 *
 * Base tip resolution is filesystem-only. Doctor runs on every contract fixture;
 * failed `rev-parse` of missing upstreams is a real git process and must not tax
 * the sealed attributed ledger. When no base tip exists on disk, skip with zero
 * git spawns. Object walk runs only after a real base tip differs from HEAD.
 */
async function checkOversizedPublishRange(globals: SdGlobalOpts): Promise<CheckResult> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "oversized-publish-range", ok: true, detail: "not in a repo; skipped" };
  }

  const workspaceDir = repoWorkspaceDir(repoRoot);
  const head = readHeadDirect(repoRoot);
  if (!head.sha) {
    return { name: "oversized-publish-range", ok: true, detail: "unborn HEAD; skipped" };
  }

  const base = resolvePublishBaseTipFs(repoRoot, workspaceDir, head.sha, head.ref);
  if (!base) {
    return {
      name: "oversized-publish-range",
      ok: true,
      detail: "no upstream/base tip to compare; skipped",
      hint: "bind a remote branch or pass -b to sd stream compact when collapsing history",
    };
  }
  // Empty range is the common doctor path. Compare before ancestry so a tip
  // already equal to HEAD does not spend an is-ancestor spawn.
  if (base === head.sha) {
    return { name: "oversized-publish-range", ok: true, detail: "publish range is empty" };
  }
  if (!isAncestor(base, head.sha, repoRoot)) {
    return {
      name: "oversized-publish-range",
      ok: false,
      detail: `upstream tip ${base.slice(0, 12)} is not an ancestor of HEAD`,
      hint: "sd pull to reconcile before publish, or sd stream compact -b <rev> only after ancestry is valid",
    };
  }

  const oversized = listOversizedObjectsInRange(base, head.sha, repoRoot, STREAM_COMPACT_WARN_BLOB_BYTES);
  if (oversized.length === 0) {
    return {
      name: "oversized-publish-range",
      ok: true,
      detail: `no blobs >= ${STREAM_COMPACT_WARN_BLOB_BYTES} bytes in ${base.slice(0, 12)}..${head.sha.slice(0, 12)}`,
    };
  }

  const blocking = oversized.filter((o) => o.bytes >= STREAM_COMPACT_HARD_BLOB_BYTES);
  const ok = blocking.length === 0;
  return {
    name: "oversized-publish-range",
    ok,
    detail: `${oversized.length} large blob(s) in publish range (${blocking.length} >= ${STREAM_COMPACT_HARD_BLOB_BYTES} bytes)`,
    hint: 'sd stream compact -n -b <upstream> then sd stream compact -d "…" to collapse the ahead range onto the tip tree',
    records: oversized.slice(0, 20).map((o) => ({
      recordType: "issue",
      name: o.path || o.oid.slice(0, 12),
      ok: o.severity !== "block",
      detail: `${o.bytes} bytes (${o.severity}) oid=${o.oid.slice(0, 12)} path=${o.path || "(object)"}`,
      action: "sd stream compact",
      hint: 'sd stream compact -d "drop oversized intermediate blobs"',
    })),
  };
}

/** Resolve publish base without spawning git. Missing refs return null. */
function resolvePublishBaseTipFs(
  repoRoot: string,
  workspaceDir: string,
  headSha: string,
  headRef: string | null,
): string | null {
  try {
    const streams = readStreams(workspaceDir);
    const wt = worktreeName(repoRoot);
    const streamName = currentStream(streams, wt);
    const binding = streams.streams[streamName];
    if (binding?.lastPushedTip) {
      const tip = binding.lastPushedTip.trim();
      if (/^[0-9a-f]{40}$/i.test(tip)) {
        return tip.toLowerCase();
      }
    }
    const gitDir = resolveGitDir(repoRoot);
    if (binding?.remoteBranch) {
      const remote = binding.remote ?? "origin";
      const remoteTip = resolveRefDirect(gitDir, `refs/remotes/${remote}/${binding.remoteBranch}`);
      if (remoteTip) {
        return remoteTip.toLowerCase();
      }
    }
    if (headRef?.startsWith("refs/heads/")) {
      const branch = headRef.slice("refs/heads/".length);
      const originTip = resolveRefDirect(gitDir, `refs/remotes/origin/${branch}`);
      if (originTip) {
        return originTip.toLowerCase();
      }
    }
    // No on-disk base tip. Do not call rev-parse: failed resolves are real git
    // processes on every doctor fixture and would break the sealed ledger.
    void headSha;
    return null;
  } catch {
    return null;
  }
}

// The perf breakdown (`-z`, `sd dev perf`) writes one JSON report per capture
// under `.sd/perf/`, so an always-available opt-in flag accumulates reports
// without bound. Doctor caps the directory at the newest reports and prunes the
// rest under `fix`. Newest is decided by filename: reports are named with a
// leading ISO timestamp, so a lexical sort is chronological.
const PERF_REPORT_RETENTION = 20;

async function checkPerfReports(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "perf-reports", ok: true, detail: "not in a repo; skipped" };
  }
  let perfDir: string;
  try {
    perfDir = path.join(repoWorkspaceDir(repoRoot), "perf");
  } catch {
    return { name: "perf-reports", ok: true, detail: "not in a repo; skipped" };
  }
  if (!fs.existsSync(perfDir)) {
    return { name: "perf-reports", ok: true, detail: "no perf reports; skipped" };
  }
  const reports = fs.readdirSync(perfDir).filter((name) => name.endsWith(".json")).sort();
  const total = reports.length;
  if (total <= PERF_REPORT_RETENTION) {
    return {
      name: "perf-reports",
      ok: true,
      detail: `${total} perf report(s) within retention of ${PERF_REPORT_RETENTION}`,
    };
  }
  const stale = reports.slice(0, total - PERF_REPORT_RETENTION);
  if (!fix) {
    return {
      name: "perf-reports",
      ok: false,
      detail: `${total} perf reports exceed retention of ${PERF_REPORT_RETENTION}; ${stale.length} prunable`,
      hint: "run `sd doctor fix` to prune old perf reports",
      records: [{
        recordType: "issue",
        name: "perf-reports",
        ok: false,
        path: perfDir,
        detail: `${stale.length} perf report(s) beyond the newest ${PERF_REPORT_RETENTION}`,
        action: "run `sd doctor fix` to prune old perf reports",
      }],
    };
  }
  let removed = 0;
  for (const name of stale) {
    try {
      fs.rmSync(path.join(perfDir, name), { force: true });
      removed += 1;
    } catch {
      // Best-effort prune. A failed unlink is forensic, not fatal: the report is
      // debug output, so leaving it never corrupts repo state.
    }
  }
  const ok = removed === stale.length;
  const result: CheckResult = {
    name: "perf-reports",
    ok,
    detail: `pruned ${removed} old perf report(s), kept newest ${PERF_REPORT_RETENTION}`,
    records: [{
      recordType: "fix",
      name: "perf-reports",
      ok,
      path: perfDir,
      detail: `pruned ${removed} perf report(s) beyond the newest ${PERF_REPORT_RETENTION}`,
      fixStatus: "pruned",
    }],
  };
  if (!ok) {
    result.hint = "some perf reports could not be removed";
  }
  return result;
}

async function checkRepoMeta(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "repo-meta", ok: true, detail: "not in a repo; skipped" };
  }

  const workspaceDir = repoWorkspaceDir(repoRoot);
  let meta = readMeta(workspaceDir);
  if (!meta && fix) {
    await initializeOrAdopt(repoRoot, { homeDir: globals.host?.homeDir?.() });
    meta = readMeta(workspaceDir);
  }

  const issues: Array<{ name: string; detail: string }> = [];
  const liveOriginUrl = originUrl(repoRoot);
  const liveFirstCommitSha = firstCommit(repoRoot);

  if (meta?.repoPath !== repoRoot) {
    issues.push({
      name: "repo-meta-path",
      detail: `repo meta repoPath ${JSON.stringify(meta?.repoPath)} does not match current repo root ${JSON.stringify(repoRoot)}`,
    });
  }
  if (liveOriginUrl !== null && meta?.originUrl !== liveOriginUrl) {
    issues.push({
      name: "repo-meta-origin-url",
      detail: `repo meta originUrl ${JSON.stringify(meta?.originUrl)} does not match live originUrl ${JSON.stringify(liveOriginUrl)}`,
    });
  }
  if (liveFirstCommitSha !== null && meta?.firstCommitSha !== liveFirstCommitSha) {
    issues.push({
      name: "repo-meta-first-commit",
      detail: `repo meta firstCommitSha ${JSON.stringify(meta?.firstCommitSha)} does not match live first commit ${JSON.stringify(liveFirstCommitSha)}`,
    });
  }

  if (!fix) {
    if (issues.length === 0) {
      return { name: "repo-meta", ok: true, detail: "repo metadata is healthy" };
    }
    return {
      name: "repo-meta",
      ok: false,
      detail: `${issues.length} repo metadata issue(s)`,
      hint: "run `sd doctor fix` to repair stale repo metadata",
      records: issues.map((issue) => ({
        recordType: "issue",
        name: issue.name,
        ok: false,
        detail: issue.detail,
        action: "run sd doctor fix",
        hint: "run `sd doctor fix` to repair stale repo metadata",
      })),
    };
  }

  if (issues.length === 0) {
    return { name: "repo-meta", ok: true, detail: "repo metadata is healthy" };
  }

  await initializeOrAdopt(repoRoot, { homeDir: globals.host?.homeDir?.() });
  return {
    name: "repo-meta",
    ok: true,
    detail: `${issues.length} repo metadata issue(s) repaired`,
    records: issues.map((issue) => ({
      recordType: "fix",
      name: issue.name,
      ok: true,
      detail: `repaired ${issue.name} from stale metadata`,
      action: "repaired",
      fixStatus: "repaired",
    })),
  };
}

/**
 * Private-workspace filesystem parity with `.git`: clone-local `/.sd/` exclude
 * and, on Windows, Hidden on the real `.sd` directory root. Skipped when not in
 * a repo or when no `.sd` workspace exists yet. `fix` is best-effort and never
 * blocks other repairs when attributes cannot be set.
 */
async function checkWorkspaceFsParity(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "workspace-fs-parity", ok: true, detail: "not in a repo; skipped" };
  }
  let workspaceDir: string;
  try {
    workspaceDir = repoWorkspaceDir(repoRoot);
  } catch {
    return { name: "workspace-fs-parity", ok: true, detail: "not in a repo; skipped" };
  }
  if (!fs.existsSync(workspaceDir)) {
    return { name: "workspace-fs-parity", ok: true, detail: "no soda workspace yet; skipped" };
  }

  const before = inspectWorkspaceFsParity(repoRoot);
  if (!fix) {
    if (before.ok) {
      return { name: "workspace-fs-parity", ok: true, detail: "workspace exclude and visibility are healthy" };
    }
    return {
      name: "workspace-fs-parity",
      ok: false,
      detail: `workspace filesystem parity degraded: ${before.issues.join("; ")}`,
      hint: "run `sd doctor fix` to restore exclude and Windows Hidden settings",
      records: before.issues.map((issue) => ({
        recordType: "issue",
        name: "workspace-fs-parity",
        ok: false,
        path: workspaceDir,
        detail: issue,
        action: "run `sd doctor fix` to restore exclude and Windows Hidden settings",
      })),
    };
  }

  if (before.ok) {
    return { name: "workspace-fs-parity", ok: true, detail: "workspace exclude and visibility are healthy" };
  }

  const after = ensureWorkspaceFsParity(repoRoot);
  if (after.ok) {
    return {
      name: "workspace-fs-parity",
      ok: true,
      detail: "restored workspace exclude and visibility settings",
      records: [{
        recordType: "fix",
        name: "workspace-fs-parity",
        ok: true,
        path: workspaceDir,
        detail: `repaired: ${before.issues.join("; ")}`,
        fixStatus: "fixed",
      }],
    };
  }
  return {
    name: "workspace-fs-parity",
    ok: false,
    detail: `workspace filesystem parity degraded: ${after.issues.join("; ")}`,
    hint: "re-run `sd doctor fix` after resolving attribute/permission blockers",
    records: after.issues.map((issue) => ({
      recordType: "issue",
      name: "workspace-fs-parity",
      ok: false,
      path: workspaceDir,
      detail: issue,
      action: "re-run `sd doctor fix` after resolving attribute/permission blockers",
      fixStatus: "failed",
    })),
  };
}

/**
 * Every soda workspace must carry a durable repo identity (`.sd/repo-id`), the
 * path- and history-independent id sidequest resolution matches on. A workspace
 * created before that schema is missing it; `fix` mints one. Skipped when not
 * in a repo or when the repo has no `.sd` workspace yet (nothing to initialize).
 */
async function checkRepoIdentity(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "repo-identity", ok: true, detail: "not in a repo; skipped" };
  }
  let workspaceDir: string;
  try {
    workspaceDir = repoWorkspaceDir(repoRoot);
  } catch {
    return { name: "repo-identity", ok: true, detail: "not in a repo; skipped" };
  }
  const idFile = path.join(workspaceDir, "repo-id");
  const present = fs.existsSync(idFile) && fs.readFileSync(idFile, "utf8").trim().length > 0;
  if (present) {
    return { name: "repo-identity", ok: true, detail: "repo identity is initialized" };
  }
  // A single `fix` must fully adopt a git-only repo. Adoption runs through the
  // one initializeOrAdopt primitive so doctor produces the same complete `.sd`
  // workspace (durable id, meta, and interlock hooks) that `sd init` does. It is
  // identity-first and idempotent, so the run converges healthy in one pass and
  // the later interlock check sees a workspace it never has to half-create.
  if (fix) {
    await initializeOrAdopt(repoRoot, { homeDir: globals.host?.homeDir?.() });
    const identity = repoIdentity(repoRoot);
    return {
      name: "repo-identity",
      ok: true,
      detail: `initialized repo identity ${identity}`,
      records: [{ recordType: "fix", name: "repo-identity", ok: true, path: idFile, detail: "minted missing repo identity", fixStatus: "fixed" }],
    };
  }
  if (!fs.existsSync(workspaceDir)) {
    return { name: "repo-identity", ok: true, detail: "no soda workspace yet; nothing to initialize" };
  }
  return {
    name: "repo-identity",
    ok: false,
    detail: "repo identity file .sd/repo-id is missing",
    hint: "run `sd doctor fix` to initialize it",
    records: [{ recordType: "issue", name: "repo-identity", ok: false, path: idFile, detail: "repo identity file .sd/repo-id is missing", action: "run `sd doctor fix` to initialize it" }],
  };
}

/**
 * Scan this repo's sidequest root for worktree directories not backed by a live
 * (active/finishing) sidequest. Read-only by default; with `fix` it reclaims
 * each husk best-effort and drops a matching registry entry. Skipped (ok) when
 * the command is not run inside a repo.
 */
async function checkSidequestRoot(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  const homeDir = globals.host?.homeDir?.();
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "sidequest-root", ok: true, detail: "not in a repo; skipped" };
  }
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const root = resolveSidequestRoot(repoRoot, workspaceDir, undefined, homeDir);
  const audit = await auditSidequestRoot(repoRoot, root, { fix, homeDir });

  if (fix) {
    const ok = audit.retained.length === 0;
    const detail = `reclaimed ${audit.removed.length}, retained ${audit.retained.length} stray sidequest dir(s)`;
    const records = sidequestRootRecords(audit, true);
    if (ok) {
      return { name: "sidequest-root", ok, detail, records };
    }
    return {
      name: "sidequest-root",
      ok,
      detail,
      hint: "a retained dir is held open by a live process (a shell cwd inside it or a running executable); it is auto-reclaimed once that process exits",
      records,
    };
  }
  const ok = audit.reclaimable.length === 0;
  if (ok) {
    return { name: "sidequest-root", ok, detail: "no reclaimable sidequest dirs" };
  }
  return {
    name: "sidequest-root",
    ok,
    detail: `${audit.reclaimable.length} reclaimable sidequest dir(s)`,
    hint: "run `sd doctor fix` to reclaim them",
    records: sidequestRootRecords(audit, false),
  };
}

function missingWorkspaceOpenedRecords(
  records: Array<{ clName: string; workspacePath: string; depotPath: string; action: string; heal: string; repoRel: string }>,
  fix: boolean,
): DoctorRecord[] {
  return records.map((record) => ({
    recordType: "issue",
    name: "missing-workspace-opened",
    ok: fix,
    issueKind: "missing-workspace-opened",
    path: record.repoRel,
    detail: `${record.depotPath} in change ${record.clName} is opened for ${record.action} but missing from the workspace`,
    action: fix
      ? (record.heal === "restore-head" ? "restored-from-head" : "removed")
      : "run sd doctor fix",
    fixStatus: fix
      ? (record.heal === "restore-head" ? "restored" : "removed")
      : undefined,
  }));
}

async function checkMissingWorkspaceOpened(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "missing-workspace-opened", ok: true, detail: "not in a repo; skipped" };
  }

  const workspaceDir = repoWorkspaceDir(repoRoot);
  if (!fs.existsSync(workspaceDir)) {
    return { name: "missing-workspace-opened", ok: true, detail: "not a soda workspace; skipped" };
  }
  const wtName = worktreeName(repoRoot);
  const audit = auditMissingWorkspaceOpened(workspaceDir, wtName, repoRoot);

  if (!fix) {
    if (audit.records.length === 0) {
      return { name: "missing-workspace-opened", ok: true, detail: "no missing workspace opened files" };
    }
    return {
      name: "missing-workspace-opened",
      ok: false,
      detail: `${audit.records.length} opened file(s) missing from workspace`,
      hint: "run `sd doctor fix` to drop ghost adds and restore or drop missing edits",
      records: missingWorkspaceOpenedRecords(audit.records, false),
    };
  }

  const repair = await repairMissingWorkspaceOpened(workspaceDir, wtName, repoRoot);
  const fixed = [...repair.dropped, ...repair.restored];
  return {
    name: "missing-workspace-opened",
    ok: repair.retained.length === 0,
    detail: `dropped ${repair.dropped.length}, restored ${repair.restored.length}, retained ${repair.retained.length} missing workspace opened file(s)`,
    hint: repair.retained.length > 0
      ? "some missing edits could not be restored from HEAD; restore or revert them manually"
      : undefined,
    records: missingWorkspaceOpenedRecords(fixed, true),
  };
}

function sidecarOpenedRecords(count: number, fix: boolean): DoctorRecord[] {
  if (count === 0) {
    return [];
  }
  return [{
    recordType: fix ? "fix" : "issue",
    name: "sidecar-opened",
    ok: fix,
    issueKind: "sidecar-opened",
    path: ".sd",
    detail: fix
      ? `dropped ${count} soda-owned pending record(s) under .sd/`
      : `${count} soda-owned pending record(s) under .sd/`,
    action: fix ? "removed" : "run sd doctor fix",
    fixStatus: fix ? "removed" : undefined,
    hint: fix ? undefined : "run `sd doctor fix` to drop soda-owned pending records without deleting workspace files",
  }];
}

async function checkSidecarOpened(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "sidecar-opened", ok: true, detail: "not in a repo; skipped" };
  }

  const workspaceDir = repoWorkspaceDir(repoRoot);
  if (!fs.existsSync(workspaceDir)) {
    return { name: "sidecar-opened", ok: true, detail: "not a soda workspace; skipped" };
  }
  const wtName = worktreeName(repoRoot);

  if (!fix) {
    const audit = auditSidecarOpened(workspaceDir, wtName);
    if (audit.records.length === 0) {
      return { name: "sidecar-opened", ok: true, detail: "no soda-owned pending records" };
    }
    return {
      name: "sidecar-opened",
      ok: false,
      detail: `${audit.records.length} soda-owned pending record(s)`,
      hint: "run `sd doctor fix` to drop soda-owned pending records without deleting workspace files",
      records: sidecarOpenedRecords(audit.records.length, false),
    };
  }

  const repair = await repairSidecarOpened(workspaceDir, wtName);
  if (repair.removed.length === 0) {
    return { name: "sidecar-opened", ok: true, detail: "no soda-owned pending records" };
  }
  return {
    name: "sidecar-opened",
    ok: true,
    detail: `dropped ${repair.removed.length} soda-owned pending record(s)`,
    records: sidecarOpenedRecords(repair.removed.length, true),
  };
}

async function checkStaleOpened(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "stale-opened", ok: true, detail: "not in a repo; skipped" };
  }

  const workspaceDir = repoWorkspaceDir(repoRoot);
  const wtName = worktreeName(repoRoot);
  const audit = await auditStaleOpened(workspaceDir, wtName, repoRoot);

  if (!fix) {
    if (audit.safe.length === 0) {
      return { name: "stale-opened", ok: true, detail: "no safe stale opened metadata found" };
    }
    return {
      name: "stale-opened",
      ok: false,
      detail: `${audit.safe.length} safe stale opened record(s)`,
      hint: "run `sd doctor fix` to remove safe stale pending metadata",
      records: staleOpenedRecords(audit.safe, false),
    };
  }

  const repair = await repairStaleOpened(workspaceDir, wtName, repoRoot);
  return {
    name: "stale-opened",
    ok: true,
    detail: `removed ${repair.removed.length} safe stale opened record(s); left ${repair.retained.length} unsafe stale opened record(s) intact`,
    hint: repair.retained.length > 0 ? "unsafe stale opened metadata remains; review it before removing" : undefined,
    records: staleOpenedRecords(repair.removed, true),
  };
}

function phantomDirtyRecords(paths: string[], fix: boolean): DoctorRecord[] {
  return paths.map((rel) => ({
    recordType: "issue",
    name: "phantom-dirty",
    ok: fix,
    issueKind: "phantom-dirty",
    path: rel,
    detail: fix
      ? "restored a working-tree file that git reported modified but is byte-identical to HEAD after filters"
      : "git reports this path modified but it is byte-identical to HEAD after filters",
    action: fix ? "restored" : "run sd doctor fix",
    fixStatus: fix ? "restored" : undefined,
  }));
}

async function checkPhantomDirty(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "phantom-dirty", ok: true, detail: "not in a repo; skipped" };
  }

  if (!fix) {
    const phantoms = phantomDirtyPaths(repoRoot);
    if (phantoms.length === 0) {
      return { name: "phantom-dirty", ok: true, detail: "no phantom-dirty working-tree paths found" };
    }
    return {
      name: "phantom-dirty",
      ok: false,
      detail: `${phantoms.length} phantom-dirty working-tree path(s)`,
      hint: "run `sd doctor fix` to restore them from HEAD",
      records: phantomDirtyRecords(phantoms, false),
    };
  }

  const healed = healPhantomDirtyPaths(repoRoot);
  if (healed.length === 0) {
    return { name: "phantom-dirty", ok: true, detail: "no phantom-dirty working-tree paths found" };
  }
  return {
    name: "phantom-dirty",
    ok: true,
    detail: `restored ${healed.length} phantom-dirty working-tree path(s) from HEAD`,
    records: phantomDirtyRecords(healed, true),
  };
}

// Case collision resolution rewrites HEAD, so this check is read-only even under
// fix. A case-insensitive filesystem cannot hold two tracked entries that
// differ only by case, so one is permanently git-dirty. Only the explicit
// `sd revert <path> -f` may drop the colliding entry and rewrite HEAD. Doctor
// names the collision and hints that command but never performs it.
async function checkCaseCollision(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  void fix;
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "case-collision", ok: true, detail: "not in a repo; skipped" };
  }

  const collisions = caseCollidingEntries(repoRoot);
  if (collisions.length === 0) {
    return { name: "case-collision", ok: true, detail: "no case-only path collisions in the index" };
  }

  const records: DoctorRecord[] = collisions.map((collision) => {
    const dirtyPath = dirtyCollisionVariant(repoRoot, collision);
    const siblings = collision.variants.map((v) => v.path).join(" and ");
    return {
      recordType: "issue",
      name: "case-collision",
      ok: false,
      issueKind: "case-collision",
      path: dirtyPath,
      detail: `the index tracks case-only siblings ${siblings} that a case-insensitive filesystem cannot both materialize`,
      hint: `resolve with \`sd revert ${dirtyPath} -f\``,
      action: `run \`sd revert ${dirtyPath} -f\``,
    };
  });

  return {
    name: "case-collision",
    ok: false,
    detail: `${collisions.length} case-only path collision(s) in the index`,
    hint: "resolve each with `sd revert <path> -f`; soda will not rewrite HEAD automatically",
    records,
  };
}

function describeRecoverySidequest(sq: import("./recoveryScan.js").RecoverySidequest): string {
  if (sq.issue === "missing-worktree") {
    return `sidequest "${sq.name}" (stream ${sq.stream}) has no worktree at ${sq.path}`;
  }
  return `sidequest "${sq.name}" is missing its stream ref refs/sd/streams/${sq.stream}`;
}

function recommendRecoverySidequest(sq: import("./recoveryScan.js").RecoverySidequest): string {
  if (sq.issue === "missing-worktree") {
    return sq.streamTip
      ? `restore the worktree with \`sd sidequest recover ${sq.name} -t ${sq.streamTip}\``
      : `restore the worktree with \`sd sidequest recover ${sq.name} -t <known-good-commit>\``;
  }
  return sq.mergedCommit
    ? `the merged work is safe at ${sq.mergedCommit}; inspect it with \`sd sidequest inspect ${sq.mergedCommit}\`, then abandon the husk with \`sd sidequest abandon ${sq.name}\``
    : `recover the stream with \`sd sidequest recover ${sq.name} -t <known-good-commit>\``;
}

async function checkGitIndex(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "git-index", ok: true, detail: "not in a repo; skipped" };
  }

  let gitDir: string;
  try {
    gitDir = resolveGitDir(repoRoot);
  } catch {
    return { name: "git-index", ok: true, detail: "not in a repo; skipped" };
  }
  const indexPath = path.join(gitDir, "index");
  try {
    fs.statSync(indexPath);
  } catch {
    return { name: "git-index", ok: true, detail: "no git index; skipped" };
  }

  const parsed = readIndexPathBlobs(repoRoot);
  if (parsed) {
    return { name: "git-index", ok: true, detail: "git index is readable" };
  }

  const hint = "run `sd doctor fix` to rebuild the git index from HEAD without changing the worktree";
  const issue: DoctorRecord = {
    recordType: "issue",
    name: "git-index",
    ok: false,
    issueKind: "git-index-unreadable",
    path: indexPath,
    detail: "the git index is unreadable (DIRC parse failed)",
    hint,
    action: "run sd doctor fix",
  };

  if (!fix) {
    return {
      name: "git-index",
      ok: false,
      detail: "git index is unreadable",
      hint,
      records: [issue],
    };
  }

  try {
    resetIndexToRef(repoRoot, "HEAD");
  } catch (error) {
    const errorMessage = error instanceof Error ? error.message : String(error);
    return {
      name: "git-index",
      ok: false,
      detail: `git index rebuild from HEAD failed: ${errorMessage}`,
      hint,
      records: [{ ...issue, error: errorMessage, action: "rebuild from HEAD failed" }],
    };
  }

  const after = readIndexPathBlobs(repoRoot);
  if (after === null) {
    return {
      name: "git-index",
      ok: false,
      detail: "git index rebuild from HEAD left the index unreadable",
      hint,
      records: [{ ...issue, error: "index still unreadable after rebuild", action: "rebuild from HEAD failed" }],
    };
  }

  return {
    name: "git-index",
    ok: true,
    detail: "rebuilt the git index from HEAD",
    records: [{
      recordType: "fix",
      name: "git-index",
      ok: true,
      issueKind: "git-index-unreadable",
      path: indexPath,
      detail: "rebuilt the git index from HEAD without changing the worktree",
      action: "rebuilt",
      fixStatus: "rebuilt",
    }],
  };
}

function repoRelFromWorkspace(repoRoot: string, workspacePath: string): string | null {
  const rel = path.relative(repoRoot, workspacePath);
  if (rel === "" || rel.startsWith("..") || path.isAbsolute(rel)) {
    return null;
  }
  return rel.split(path.sep).join("/");
}

function sodaWorkspaceRel(repoRel: string): boolean {
  const top = repoRel.split("/")[0] ?? "";
  return top.toLowerCase() === ".sd";
}

function isIgnoredAutoRel(
  matcher: ReturnType<typeof createGitIgnoreMatcher>,
  repoRel: string,
): boolean {
  // Soda state is never auto-opened on purpose. Drop it even when exclude is missing.
  return sodaWorkspaceRel(repoRel) || matcher.isIgnored(repoRel, false);
}

function collectIgnoredAutoOpened(
  repoRoot: string,
  gitDir: string,
  workspaceDir: string,
  wtName: string,
): Array<{ workspacePath: string; repoRel: string }> {
  const matcher = createGitIgnoreMatcher(repoRoot, gitDir);
  const pending = readPending(workspaceDir, wtName);
  const found: Array<{ workspacePath: string; repoRel: string }> = [];
  for (const changelist of Object.values(pending.changelists)) {
    for (const file of changelist.files) {
      if (file.auto !== true) {
        continue;
      }
      const repoRel = repoRelFromWorkspace(repoRoot, file.workspacePath);
      if (repoRel === null) {
        continue;
      }
      if (isIgnoredAutoRel(matcher, repoRel)) {
        found.push({ workspacePath: file.workspacePath, repoRel });
      }
    }
  }
  return found;
}

function groupIgnoredOpened(
  entries: Array<{ repoRel: string }>,
): Array<{ repoRel: string; count: number }> {
  const counts = new Map<string, number>();
  for (const entry of entries) {
    const prefix = entry.repoRel.split("/")[0] ?? entry.repoRel;
    counts.set(prefix, (counts.get(prefix) ?? 0) + 1);
  }
  const prefixes = Array.from(counts.keys());
  prefixes.sort((left, right) => left.localeCompare(right));
  const groups: Array<{ repoRel: string; count: number }> = [];
  for (const prefix of prefixes) {
    groups.push({ repoRel: prefix, count: counts.get(prefix) ?? 0 });
  }
  return groups;
}

function ignoredOpenedRecords(
  entries: Array<{ repoRel: string }>,
  fix: boolean,
): DoctorRecord[] {
  // Live incident: 146,781 auto-opened ignored paths. One record per path
  // would reprint that set on every doctor run. Group by top-level prefix.
  return groupIgnoredOpened(entries).map((group) => ({
    recordType: fix ? "fix" : "issue",
    name: "ignored-opened",
    ok: fix,
    issueKind: "ignored-opened",
    path: group.repoRel,
    detail: fix
      ? `dropped ${group.count} auto-opened ignored path(s) under ${group.repoRel}/`
      : `${group.count} auto-opened ignored path(s) under ${group.repoRel}/`,
    action: fix ? "removed" : "run sd doctor fix",
    fixStatus: fix ? "removed" : undefined,
    hint: fix ? undefined : "run `sd doctor fix` to drop auto-opened ignored paths from pending",
  }));
}

async function checkIgnoredOpened(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "ignored-opened", ok: true, detail: "not in a repo; skipped" };
  }

  const workspaceDir = repoWorkspaceDir(repoRoot);
  if (!fs.existsSync(workspaceDir)) {
    return { name: "ignored-opened", ok: true, detail: "not a soda workspace; skipped" };
  }

  let gitDir: string;
  try {
    gitDir = resolveGitDir(repoRoot);
  } catch {
    return { name: "ignored-opened", ok: true, detail: "not in a repo; skipped" };
  }

  const wtName = worktreeName(repoRoot);
  const found = collectIgnoredAutoOpened(repoRoot, gitDir, workspaceDir, wtName);
  const hint = "run `sd doctor fix` to drop auto-opened ignored paths from pending";

  if (!fix) {
    if (found.length === 0) {
      return { name: "ignored-opened", ok: true, detail: "no auto-opened ignored paths" };
    }
    return {
      name: "ignored-opened",
      ok: false,
      detail: `${found.length} auto-opened ignored path(s)`,
      hint,
      records: ignoredOpenedRecords(found, false),
    };
  }

  const dropKeys = new Set(found.map((entry) => path.normalize(entry.workspacePath)));
  await mutatePendingIfChanged(workspaceDir, wtName, (state) => {
    let changed = false;
    for (const changelist of Object.values(state.changelists)) {
      const before = changelist.files.length;
      changelist.files = changelist.files.filter((file) => {
        if (file.auto !== true) {
          return true;
        }
        return !dropKeys.has(path.normalize(file.workspacePath));
      });
      if (changelist.files.length !== before) {
        changed = true;
      }
    }
    return changed;
  });

  const remaining = collectIgnoredAutoOpened(repoRoot, gitDir, workspaceDir, wtName);
  if (remaining.length > 0) {
    return {
      name: "ignored-opened",
      ok: false,
      detail: `dropped auto-opened ignored paths but ${remaining.length} remain`,
      hint,
      records: ignoredOpenedRecords(remaining, false),
    };
  }

  return {
    name: "ignored-opened",
    ok: true,
    detail: found.length === 0
      ? "no auto-opened ignored paths"
      : `dropped ${found.length} auto-opened ignored path(s)`,
    records: ignoredOpenedRecords(found, true),
  };
}

async function checkGitInterlock(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "git-interlock", ok: true, detail: "not in a repo; skipped" };
  }

  const inspection = inspectGitInterlock(repoRoot);
  if (inspection.healthy) {
    return { name: "git-interlock", ok: true, detail: "git interlock hooks are healthy" };
  }

  if (!fix) {
    let detail = "managed git interlock hooks are missing or stale";
    let hint = "run `sd doctor fix` to recreate the managed git interlock hooks";
    if (inspection.status === "missing-core-hooks-path") {
      detail = "git interlock hooks are not configured; core.hooksPath is unset";
      hint = "run `sd doctor fix` to install the managed git interlock hooks";
    } else if (inspection.status === "developer-disabled") {
      detail = inspection.developerDisabledReason
        ? `git interlock hooks are disabled by a developer (${inspection.developerDisabledReason})`
        : "git interlock hooks are disabled by a developer";
      hint = "re-enable the hooks with `sd dev git-interlock enable` or remove the developer-disabled marker before running `sd doctor fix`";
    } else if (inspection.status === "user-owned-hooks-path") {
      detail = `git interlock hooks are not protected: core.hooksPath is set to a user-owned hooksPath (${inspection.configuredHooksPath})`;
      hint = "soda restores core.hooksPath on the next sd command";
    }

    return {
      name: "git-interlock",
      ok: false,
      detail,
      hint,
      records: [{
        recordType: "issue",
        name: "git-interlock",
        ok: false,
        issueKind: inspection.status,
        path: inspection.hooksDir,
        detail: inspection.status === "user-owned-hooks-path"
          ? `core.hooksPath is set to ${inspection.configuredHooksPath}; hooks are not protected`
          : inspection.status === "developer-disabled"
            ? `developer-disabled marker at ${inspection.hooksDir}`
            : "managed git interlock hooks need repair",
        action: inspection.status === "user-owned-hooks-path" ? "auto-reconcile on next sd command" : "run sd doctor fix",
        hint,
      }],
    };
  }

  if (inspection.status === "developer-disabled") {
    return {
      name: "git-interlock",
      ok: false,
      detail: inspection.developerDisabledReason
        ? `git interlock hooks are disabled by a developer (${inspection.developerDisabledReason})`
        : "git interlock hooks are disabled by a developer",
      hint: "re-enable the hooks with `sd dev git-interlock enable` or remove the developer-disabled marker before running `sd doctor fix`",
      records: [{
        recordType: "issue",
        name: "git-interlock",
        ok: false,
        issueKind: inspection.status,
        path: inspection.hooksDir,
        detail: `developer-disabled marker at ${inspection.hooksDir}`,
        action: "re-enable with sd dev git-interlock enable",
        hint: "re-enable the hooks with `sd dev git-interlock enable` or remove the developer-disabled marker before running `sd doctor fix`",
      }],
    };
  }

  // Repair also routes through initializeOrAdopt so a repo that kept its id but
  // lost hooks (or meta) comes back to the same complete workspace, with exactly
  // one adoption codepath. It is idempotent, so durable identity is preserved.
  await initializeOrAdopt(repoRoot, { homeDir: globals.host?.homeDir?.() });
  const repaired = inspectGitInterlock(repoRoot);
  if (repaired.healthy) {
    return {
      name: "git-interlock",
      ok: true,
      detail: "git interlock hooks restored",
    };
  }

  return {
    name: "git-interlock",
    ok: false,
    detail: `git interlock repair could not be applied: ${repaired.status}`,
    hint: repaired.status === "user-owned-hooks-path"
      ? "soda restores core.hooksPath on the next sd command"
      : "manual action required",
    records: [{
      recordType: "issue",
      name: "git-interlock",
      ok: false,
      issueKind: repaired.status,
      path: repaired.hooksDir,
      detail: repaired.status === "user-owned-hooks-path"
        ? `core.hooksPath is still set to ${repaired.configuredHooksPath}; hooks are not protected`
        : "managed git interlock hooks could not be repaired",
      action: repaired.status === "user-owned-hooks-path" ? "auto-reconcile on next sd command" : "run sd doctor fix",
    }],
  };
}

async function checkSemanticRecovery(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  try {
    const repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
    const workspaceDir = repoWorkspaceDir(repoRoot);
    const wtName = worktreeName(repoRoot);
    const ctx = /* SAFETY: asserted as Parameters<typeof scanRecoveryArtifacts>[0]. */ {
      repoRoot,
      workspaceDir,
      wtName,
      homeDir: (globals.host ?? { homeDir: () => process.env.USERPROFILE ?? process.env.HOME ?? "" }).homeDir(),
    } as Parameters<typeof scanRecoveryArtifacts>[0];
    const artifacts = scanRecoveryArtifacts(ctx);
    // Only a LIVE sidequest (active or finishing) with a missing worktree or
    // stream ref is corrupt. An orphaned husk legitimately has its stream ref and
    // worktree gone (its terminal state after a finish or abandon); reclaiming it
    // is the sidequest-root check's job, not a semantic-recovery fault. A shelf or
    // a carry journal is normal recoverable state and never fails doctor. Details
    // are surfaced inline here so the operator does not have to run
    // `sd recovery scan` or `sd sidequest diagnose` to see what is wrong.
    const broken = artifacts.sidequests.filter((sq) => sq.issue !== null && sq.state !== "orphaned");
    const staleCheckouts = artifacts.staleCheckouts;
    const brokenRecords: DoctorRecord[] = broken.map((sq) => ({
      recordType: "issue",
      name: "semantic-recovery",
      ok: false,
      issueKind: sq.issue ?? undefined,
      path: sq.path,
      detail: describeRecoverySidequest(sq),
      action: recommendRecoverySidequest(sq),
    }));
    const markerRecords: DoctorRecord[] = staleCheckouts.map((marker) => ({
      recordType: fix ? "fix" : "issue",
      name: "semantic-recovery",
      ok: false,
      issueKind: "stale-checkout-marker",
      path: marker.worktree,
      detail: `stale checkout marker from ${marker.from} to ${marker.to} in worktree ${marker.worktree}`,
      action: marker.action,
    }));
    if (broken.length === 0 && staleCheckouts.length === 0) {
      return { name: "semantic-recovery", ok: true, detail: "no corrupt sidequest recovery state" };
    }
    if (fix) {
      const repaired = await Promise.all(staleCheckouts.map(async (marker) => {
        if (marker.worktree === wtName && ctx.staleCheckoutRefresh?.refreshed) {
          return {
            ...marker,
            refreshed: true,
          };
        }
        const result = await refreshStaleCheckout(workspaceDir, marker.worktree, repoRoot);
        return {
          ...marker,
          refreshed: result.refreshed,
        };
      }));
      const records: DoctorRecord[] = [
        ...brokenRecords,
        ...repaired.map((marker) => ({
          recordType: "fix",
          name: "semantic-recovery",
          ok: marker.refreshed,
          issueKind: "stale-checkout-marker",
          path: marker.worktree,
          detail: marker.refreshed
            ? `repaired stale checkout marker from ${marker.from} to ${marker.to} in worktree ${marker.worktree}`
            : `stale checkout marker from ${marker.from} to ${marker.to} in worktree ${marker.worktree} could not be repaired`,
          action: marker.refreshed ? "repaired stale checkout marker" : "manual action required",
          fixStatus: marker.refreshed ? "repaired" : "failed",
        })),
      ];
      return {
        name: "semantic-recovery",
        ok: broken.length === 0 && repaired.every((marker) => marker.refreshed),
        detail: broken.length === 0
          ? (repaired.length > 0 ? `${repaired.length} stale checkout marker(s) repaired` : "no corrupt sidequest recovery state")
          : `${broken.length} corrupt sidequest(s) need recovery`,
        records,
      };
    }
    const records: DoctorRecord[] = [...brokenRecords, ...markerRecords];
    return {
      name: "semantic-recovery",
      ok: false,
      detail: `${broken.length} corrupt sidequest(s) need recovery${staleCheckouts.length > 0 ? `; ${staleCheckouts.length} stale checkout marker(s) need repair` : ""}`,
      records,
    };
  } catch (err) {
    return { name: "semantic-recovery", ok: false, detail: `semantic recovery scan failed: ${(/* SAFETY: asserted as Error. */ err as Error).message}` };
  }
}

function normalizeBranchRef(ref: string | null | undefined): string | null {
  if (!ref) {
    return null;
  }
  const trimmed = ref.trim();
  if (!trimmed) {
    return null;
  }
  if (trimmed.startsWith("refs/heads/")) {
    return trimmed.slice("refs/heads/".length);
  }
  if (trimmed.startsWith("refs/remotes/")) {
    const rest = trimmed.slice("refs/remotes/".length);
    const slashIndex = rest.indexOf("/");
    return slashIndex >= 0 ? rest.slice(slashIndex + 1) : rest;
  }
  return trimmed;
}

function createStreamEntry(name: string) {
  return {
    name,
    createdAt: new Date(0).toISOString(),
    remote: undefined,
    remoteBranch: undefined,
    lastPushedTip: undefined,
  };
}

function writeStreamsFile<TUnparsed>(filePath: string, state: TUnparsed): void {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  const tmp = `${filePath}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, `${JSON.stringify(state, null, 2)}\n`, "utf8");
  fs.renameSync(tmp, filePath);
}

async function repairStreamIdentityDrift(workspaceDir: string, wtName: string, resolution: ReturnType<typeof resolveStreamIdentity>): Promise<boolean> {
  const currentStreamName = resolution.currentStreamName;
  const schemaInfo = inspectStreamsFile(workspaceDir);
  const hadLegacySchema = schemaInfo.legacySchemaVersion !== null;
  const initialState = readStreams(workspaceDir, { ensureDefaultStream: true, wtName, migrate: true });
  const beforeCurrentPointer = initialState.current[wtName];
  const beforeDefaultStreamEntry = initialState.streams[DEFAULT_STREAM];
  const beforeCurrentStreamEntry = initialState.streams[currentStreamName];
  const state = repairStreamsState(initialState, {
    wtName,
    ensureDefaultStream: true,
    repairCurrent: true,
  });

  let changed = hadLegacySchema;
  if (state.current[wtName] !== beforeCurrentPointer) {
    changed = true;
  }
  if (state.streams[DEFAULT_STREAM] !== beforeDefaultStreamEntry) {
    changed = true;
  }
  if (state.streams[currentStreamName] !== beforeCurrentStreamEntry) {
    changed = true;
  }

  const parsedStreams = schemaInfo.parsed && isObjectOrNull(schemaInfo.parsed.streams) && schemaInfo.parsed.streams !== null && !Array.isArray(schemaInfo.parsed.streams)
    ? schemaInfo.parsed.streams
    : null;
  if (state.streams[DEFAULT_STREAM] && (!parsedStreams || parsedStreams[DEFAULT_STREAM] === undefined)) {
    changed = true;
  }
  if (state.streams[currentStreamName] && (!parsedStreams || parsedStreams[currentStreamName] === undefined)) {
    changed = true;
  }

  if (!state.streams[DEFAULT_STREAM]) {
    state.streams[DEFAULT_STREAM] = /* SAFETY: asserted as never. */ createStreamEntry(DEFAULT_STREAM) as never;
    changed = true;
  }
  if (!state.streams[currentStreamName]) {
    state.streams[currentStreamName] = /* SAFETY: asserted as never. */ createStreamEntry(currentStreamName) as never;
    changed = true;
  }

  const attachedBranch = normalizeBranchRef(resolution.attachedBranchRef);
  if (currentStreamName !== DEFAULT_STREAM && attachedBranch) {
    state.current[wtName] = DEFAULT_STREAM;
    if (!state.streams[DEFAULT_STREAM]) {
      state.streams[DEFAULT_STREAM] = /* SAFETY: asserted as never. */ createStreamEntry(DEFAULT_STREAM) as never;
    }
    const reboundDefaultBranch = normalizeBranchRef(state.defaultBranch);
    if (!reboundDefaultBranch || reboundDefaultBranch !== attachedBranch) {
      state.defaultBranch = attachedBranch;
    }
    changed = true;
  }
  if (currentStreamName === DEFAULT_STREAM) {
    const currentDefaultBranch = normalizeBranchRef(state.defaultBranch);
    if (attachedBranch) {
      if (!currentDefaultBranch || currentDefaultBranch !== attachedBranch) {
        state.defaultBranch = attachedBranch;
        changed = true;
      }
    } else if (currentDefaultBranch) {
      state.defaultBranch = undefined;
      changed = true;
    }
  }

  if (!changed) {
    return false;
  }

  writeStreamsFile(path.join(workspaceDir, "streams.json"), state);
  return true;
}

async function runStreamDiagnostics(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult[]> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return [{ name: "streams", ok: true, detail: "not in a repo; skipped" }];
  }

  const workspaceDir = repoWorkspaceDir(repoRoot);
  const wtName = worktreeName(repoRoot);
  let schemaInfo = inspectStreamsFile(workspaceDir);
  if (schemaInfo.parsed === null) {
    return [];
  }
  let diagnostics: ReturnType<typeof resolveStreamIdentity>["diagnostics"] = [];

  if (fix || schemaInfo.legacySchemaVersion === null) {
    let resolution = resolveStreamIdentity(repoRoot, workspaceDir, wtName, { migrate: fix });
    if (fix) {
      await repairStreamIdentityDrift(workspaceDir, wtName, resolution);
      resolution = resolveStreamIdentity(repoRoot, workspaceDir, wtName, { migrate: true, ensureDefaultStream: true });
      schemaInfo = inspectStreamsFile(workspaceDir);
    }
    diagnostics = resolution.diagnostics;
  }

  const records: CheckResult[] = [];
  records.push({
    name: "streams-schema",
    ok: schemaInfo.legacySchemaVersion === null,
    detail: schemaInfo.legacySchemaVersion === null
      ? "workspace streams.json schema is current"
      : `workspace streams.json uses legacy schema version ${schemaInfo.legacySchemaVersion}`,
    hint: schemaInfo.legacySchemaVersion === null ? undefined : "run `sd doctor fix` to migrate the stream store",
  });

  const checkKinds = [
    { kind: "missing-current-pointer", name: "streams-current-pointer" },
    { kind: "missing-stream-entry", name: "streams-stream-entry" },
    { kind: "missing-default-binding", name: "streams-default-binding" },
    { kind: "branch-upstream-mismatch", name: "streams-branch-mismatch" },
    { kind: "detached-head", name: "streams-detached-head" },
    { kind: "named-stream-attached-head", name: "streams-named-attached-head" },
  ] as const;

  for (const checkKind of checkKinds) {
    const diagnostic = diagnostics.find((entry) => entry.kind === checkKind.kind);
    records.push({
      name: checkKind.name,
      ok: !diagnostic,
      detail: diagnostic ? diagnostic.message : `no ${checkKind.kind.replace(/-/g, " ")} issue detected`,
      hint: diagnostic ? (fix ? undefined : "run `sd doctor fix` to repair the stream binding") : undefined,
    });
  }

  return records;
}

export async function doctorCommand(opts: DoctorOptions, globals: SdGlobalOpts): Promise<void> {
  const io = globals.host ?? productionHost;
  const fix = opts.fix === true;
  void fix;
  // Doctor is recovery tooling. `doctor fix` must not snapshot the broken
  // state it is removing, especially retired journal trees that caused bloat.
  const capture = null;

  // Undo-hygiene scan and cleanup walk the whole snapshot backlog with no time
  // budget, so a live spinner on stderr shows the run is making progress while
  // the JSON envelope stays on stdout.
  const renderer = createProgressRenderer({
    err: {
      write: (chunk: string) => {
        io.err(chunk);
        return true;
      },
    },
    isTTY: process.stderr.isTTY,
    columns: process.stderr.columns,
  });
  const onProgress = (update: UndoHygieneProgress): void => {
    renderer.emit({
      command: "doctor",
      phase: update.phase,
      message: update.phase === "scan" ? "scanning undo residue" : "reclaiming undo residue",
      current: update.current,
      total: update.total,
    });
  };

  let results: CheckResult[];
  try {
    // `only` is the unit/support path: skip stream diagnostics and unselected checks.
    results = opts.only?.length
      ? await runChecks(globals, fix, onProgress, opts.only)
      : [...await runStreamDiagnostics(globals, fix), ...await runChecks(globals, fix, onProgress)];
  } finally {
    renderer.done();
  }

  // JSON-only, on the shared { ok, command, data } envelope. One record per
  // check so a generic agent consumer parses doctor like any other command.
  const rs = new ResultSet("doctor");
  let allOk = true;
  for (const r of results) {
    const records: DoctorRecord[] = r.records ?? (r.ok ? [] : [{
      recordType: "issue",
      name: r.name,
      ok: r.ok,
      detail: r.detail,
      hint: r.hint,
      action: r.hint ?? "inspect and repair manually",
    }]);
    for (const record of records) {
      allOk = allOk && record.ok;
      const fields = [
        ...(record.recordType ? [{ tag: "recordType", value: record.recordType }] : []),
        { tag: "name", value: record.name },
        { tag: "ok", value: record.ok },
        ...(record.issueKind ? [{ tag: "issueKind", value: record.issueKind }] : []),
        ...(record.path ? [{ tag: "path", value: record.path }] : []),
        { tag: "detail", value: record.detail },
        ...(record.action ? [{ tag: "action", value: record.action }] : []),
        ...(record.fixStatus ? [{ tag: "fixStatus", value: record.fixStatus }] : []),
        ...(record.error ? [{ tag: "error", value: record.error }] : []),
        ...(record.orphanDirs !== undefined ? [{ tag: "orphanDirs", value: record.orphanDirs }] : []),
        ...(record.pendingOrphanDirs !== undefined ? [{ tag: "pendingOrphanDirs", value: record.pendingOrphanDirs }] : []),
        ...(record.staleTempFiles !== undefined ? [{ tag: "staleTempFiles", value: record.staleTempFiles }] : []),
        ...(record.pendingTempFiles !== undefined ? [{ tag: "pendingTempFiles", value: record.pendingTempFiles }] : []),
        ...(record.reclaimedBytes !== undefined ? [{ tag: "reclaimedBytes", value: record.reclaimedBytes }] : []),
      ];
      if (record.hint) {
        fields.push({ tag: "hint", value: record.hint });
      }
      rs.addRecord(fields);
    }
  }
  const out = formatResult(rs);
  io.out(out);
  const exitCode = allOk ? 0 : 1;
  writeJournalEnd(capture, { status: allOk ? "ok" : "error", exitCode, outputPreview: out });
  io.setExitCode(exitCode);
}
