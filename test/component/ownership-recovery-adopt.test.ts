import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { fs as nodeFs, getHostFs } from "../../src/platform/hostFs.js";
import path from "node:path";
import test from "node:test";
import { createOwnershipCheckpoint, type OwnershipCheckpoint } from "../../src/chunks/checkpoint.js";
import { ownershipPendingRevision, stageOwnershipOperation } from "../../src/chunks/operation.js";
import { readHeadDirect, worktreeName } from "../../src/git/head.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";
import { parsePendingV3, readPending, writeJsonAtomic } from "../../src/workspace/pending.js";
import { pendingPath, repoWorkspaceDir } from "../../src/workspace/paths.js";
import { writeCarryJournal } from "../../src/workspace/carryJournal.js";
import { readArchive } from "../../src/pack/zip.js";
import { validateImportedOwnershipEvidence } from "../../src/chunks/evidence.js";
import type { OpenedFile } from "../../src/domain/types.js";
import { TestRepo } from "./harness.js";
import { z } from "zod";

const recoveryScanSchema = z.object({
  data: z.object({
    ownershipOperations: z.array(z.object({
      operationId: z.string(),
      command: z.string(),
      args: z.array(z.string()),
      adoptCommand: z.string(),
    }).passthrough()),
    carryJournals: z.array(z.object({ worktree: z.string() }).passthrough()),
  }).passthrough(),
}).passthrough();

interface Fixture {
  repo: TestRepo;
  repoRoot: string;
  workspaceDir: string;
  wtName: string;
  pendingFile: string;
  operationId: string;
  originalPending: Buffer;
  workBefore: Buffer;
  binaryBefore: Buffer;
  expectedAfterRef: string;
}

interface FixtureOptions {
  includeUncheckpointedBaselineTargets?: boolean;
  includeUnrelatedOpenedFile?: boolean;
}

interface CurrentBaselineImages {
  committedText: Buffer;
  workText: Buffer;
  workDeleted: Buffer;
  textBlob: string;
}

interface MissingWorkBaseline {
  committedText: Buffer;
  textBlob: string;
}

const DELETED_BASELINE_BYTES = Buffer.from("base deleted text\n");

function git(repo: TestRepo, ...args: string[]): string {
  const result = repo.runGit(args);
  assert.equal(result.status, 0, result.stderr);
  return result.stdout.trim();
}

function indexEntries(fixture: Fixture): string {
  return git(fixture.repo, "ls-files", "--stage", "-z");
}

function sha256(bytes: Buffer): string {
  return createHash("sha256").update(bytes).digest("hex");
}

function openedFile(repoRoot: string, file: string, action: OpenedFile["action"], type: string, depotPath: string): OpenedFile {
  return {
    workspacePath: path.join(repoRoot, file),
    depotPath,
    action,
    type,
    haveRev: "head",
    openedAt: new Date(0).toISOString(),
    auto: false,
  };
}

function makeTextCheckpoint(
  base: Buffer,
  commit: string,
  blob: string,
  cl: string,
  work = base,
): OwnershipCheckpoint {
  return createOwnershipCheckpoint({
    kind: "text",
    baseIdentity: { commit, blob, digest: sha256(base) },
    base: base.toString("base64"),
    work: work.toString("base64"),
    regions: [{
      id: `region-${cl}`,
      kind: "edit",
      cl,
      baseStart: 0,
      baseLines: 1,
      workStart: 0,
      workLines: 1,
    }],
  });
}

function makeOpaqueCheckpoint(
  base: Buffer | null,
  work: Buffer | null,
  commit: string | null,
  blob: string | null,
  claim: string,
): OwnershipCheckpoint {
  return createOwnershipCheckpoint({
    kind: "unresolved-file",
    baseIdentity: base === null || commit === null || blob === null
      ? null
      : { commit, blob, digest: sha256(base) },
    base: base?.toString("base64") ?? null,
    work: work?.toString("base64") ?? null,
    claims: [{ id: `claim-${claim}`, cl: claim }],
  });
}

async function runSd(repo: TestRepo, args: string[]): Promise<{ code: number; output: string; error: string }> {
  const result = await repo.runSd(args);
  return { code: result.status, output: result.stdout, error: result.stderr };
}

async function createFixture(operationId: string, options: FixtureOptions = {}): Promise<Fixture> {
  const repo = new TestRepo();
  const repoRoot = repo.cwd;

  const workBefore = Buffer.from("base text\n");
  const binaryBefore = Buffer.from([0, 0xff, 0x41, 0x00]);
  nodeFs.writeFileSync(path.join(repoRoot, "text.txt"), workBefore);
  nodeFs.writeFileSync(path.join(repoRoot, "binary.dat"), binaryBefore);
  nodeFs.writeFileSync(path.join(repoRoot, "other.txt"), "base other\n");
  if (options.includeUncheckpointedBaselineTargets) {
    nodeFs.writeFileSync(path.join(repoRoot, "deleted.txt"), DELETED_BASELINE_BYTES);
  }
  git(repo, "add", "-A");
  git(repo, "commit", "-qm", "initial");
  const initialized = await runSd(repo, ["init"]);
  assert.equal(initialized.code, 0, initialized.output || initialized.error);

  const workspaceDir = repoWorkspaceDir(repoRoot);
  const wtName = worktreeName(repoRoot);
  const pendingFile = pendingPath(workspaceDir, wtName);
  const pending = parsePendingV3(readPending(workspaceDir, wtName));
  const head = readHeadDirect(repoRoot);
  assert.ok(head.sha);
  assert.ok(head.ref);
  const transitionHead = { sha: head.sha, ref: head.ref };
  const textDepot = "//depot/text.txt";
  const binaryDepot = "//depot/binary.dat";
  const deletedDepot = "//depot/deleted.txt";
  const missingDepot = "//depot/missing.txt";
  const textBlob = git(repo, "rev-parse", `HEAD:text.txt`);
  const binaryBlob = git(repo, "rev-parse", `HEAD:binary.dat`);
  const deletedBlob = options.includeUncheckpointedBaselineTargets
    ? git(repo, "rev-parse", "HEAD:deleted.txt") : null;
  const textBefore = makeTextCheckpoint(workBefore, head.sha, textBlob, "default");
  const binaryBeforeCheckpoint = makeOpaqueCheckpoint(binaryBefore, binaryBefore, head.sha, binaryBlob, "default");
  const textOpened = openedFile(repoRoot, "text.txt", "edit", "text", textDepot);
  const binaryOpened = openedFile(repoRoot, "binary.dat", "edit", "binary", binaryDepot);
  if (options.includeUncheckpointedBaselineTargets) {
    textOpened.haveRev = textBlob;
  }
  pending.changelists.default!.files = [
    textOpened,
    binaryOpened,
    ...(deletedBlob === null ? [] : [
      openedFile(repoRoot, "deleted.txt", "edit", "text", deletedDepot),
    ]),
  ];
  if (deletedBlob !== null) {
    pending.changelists.default!.files.at(-1)!.haveRev = deletedBlob;
  }
  const now = new Date(0).toISOString();
  for (const cl of ["feat", "binary", "new", "unrelated", ...(deletedBlob === null ? [] : ["deleted"])]) {
    pending.changelists[cl] = {
      description: `unrelated metadata ${cl}`,
      files: [],
      createdAt: now,
      updatedAt: now,
    };
  }
  if (options.includeUnrelatedOpenedFile) {
    pending.changelists.unrelated!.files.push(
      openedFile(repoRoot, "other.txt", "edit", "text", "//depot/other.txt"),
    );
  }
  pending.ownership = deletedBlob === null
    ? { [textDepot]: textBefore, [binaryDepot]: binaryBeforeCheckpoint }
    : { [binaryDepot]: binaryBeforeCheckpoint };
  writeJsonAtomic(pendingFile, pending);

  const tree = git(repo, "rev-parse", "HEAD^{tree}");
  const expectedAfterRef = git(repo, "commit-tree", tree, "-p", head.sha, "-m", "recorded after ref");
  const rawPending = nodeFs.readFileSync(pendingFile);
  await stageOwnershipOperation(
    { repoRoot, workspaceDir, wtName },
    {
      operationId,
      command: "assign",
      args: ["-c", "feat", "text.txt"],
      sourcePending: sha256(rawPending),
      stagedPending: ownershipPendingRevision(parsePendingV3(readPending(workspaceDir, wtName))),
      head: transitionHead,
      refs: [{ kind: "ref", name: head.ref, before: head.sha, after: expectedAfterRef }],
      files: [
        {
          path: "text.txt",
          depotPath: textDepot,
          beforeCheckpoint: options.includeUncheckpointedBaselineTargets ? null : textBefore,
          afterCheckpoint: makeTextCheckpoint(workBefore, head.sha, textBlob, "feat", Buffer.from("operation text\n")),
          beforeOwners: ["default"],
          afterOwners: ["feat"],
          workBefore,
        },
        {
          path: "binary.dat",
          depotPath: binaryDepot,
          beforeCheckpoint: binaryBeforeCheckpoint,
          afterCheckpoint: makeOpaqueCheckpoint(binaryBefore, binaryBefore, head.sha, binaryBlob, "binary"),
          beforeOwners: ["default"],
          afterOwners: ["binary"],
          workBefore: binaryBefore,
        },
        {
          path: "missing.txt",
          depotPath: missingDepot,
          beforeCheckpoint: null,
          afterCheckpoint: makeOpaqueCheckpoint(null, null, null, null, "new"),
          beforeOwners: [],
          afterOwners: ["new"],
          workBefore: null,
          afterFile: openedFile(repoRoot, "missing.txt", "add", "text", missingDepot),
        },
        ...(deletedBlob === null ? [] : [{
          path: "deleted.txt",
          depotPath: deletedDepot,
          beforeCheckpoint: null,
          afterCheckpoint: makeTextCheckpoint(
            DELETED_BASELINE_BYTES,
            head.sha,
            deletedBlob,
            "deleted",
            Buffer.from("interrupted deleted-file assignment\n"),
          ),
          beforeOwners: ["default"],
          afterOwners: ["deleted"],
          workBefore: DELETED_BASELINE_BYTES,
        }]),
      ],
    },
  );
  const stagedRaw = nodeFs.readFileSync(pendingFile);
  const stagedPending = parsePendingV3(JSON.parse(stagedRaw.toString("utf8")), pendingFile);
  assert.equal(stagedPending.transition?.operationId, operationId);

  return {
    repo,
    repoRoot,
    workspaceDir,
    wtName,
    pendingFile,
    operationId,
    originalPending: stagedRaw,
    workBefore,
    binaryBefore,
    expectedAfterRef,
  };
}

function currentHeadBeyondRecordedRefs(fixture: Fixture): void {
  const head = readHeadDirect(fixture.repoRoot);
  assert.ok(head.sha);
  assert.ok(head.ref);
  git(fixture.repo, "update-ref", head.ref, fixture.expectedAfterRef, head.sha);
  nodeFs.writeFileSync(path.join(fixture.repoRoot, "other.txt"), "later HEAD commit\n");
  git(fixture.repo, "add", "other.txt");
  git(fixture.repo, "commit", "-m", "head beyond transition refs");
  nodeFs.writeFileSync(path.join(fixture.repoRoot, "other.txt"), "staged unrelated index\n");
  git(fixture.repo, "add", "other.txt");
  const current = readHeadDirect(fixture.repoRoot);
  assert.ok(current.sha);
  assert.notEqual(current.sha, fixture.expectedAfterRef);
  assert.notEqual(current.sha, head.sha);
}

function advanceHeadWithCurrentBaselineImages(fixture: Fixture): CurrentBaselineImages {
  const before = readHeadDirect(fixture.repoRoot);
  assert.ok(before.sha);
  assert.ok(before.ref);
  git(fixture.repo, "update-ref", before.ref, fixture.expectedAfterRef, before.sha);

  const workText = Buffer.from("uncommitted text after current HEAD\n");
  const workDeleted = Buffer.from("uncommitted bytes for deleted target\n");
  nodeFs.writeFileSync(path.join(fixture.repoRoot, "text.txt"), "current committed text\n");
  git(fixture.repo, "rm", "deleted.txt");
  git(fixture.repo, "add", "text.txt");
  git(fixture.repo, "commit", "-m", "advance current target baselines");
  const current = readHeadDirect(fixture.repoRoot);
  assert.ok(current.sha);
  assert.notEqual(current.sha, before.sha);
  assert.notEqual(current.sha, fixture.expectedAfterRef);
  assert.equal(git(fixture.repo, "ls-tree", "--name-only", "HEAD", "--", "deleted.txt"), "");

  // The restore contract uses checkout-form bytes, including Git EOL conversion.
  git(fixture.repo, "checkout", "HEAD", "--", "text.txt");
  const committedText = nodeFs.readFileSync(path.join(fixture.repoRoot, "text.txt"));
  nodeFs.writeFileSync(path.join(fixture.repoRoot, "text.txt"), workText);
  nodeFs.writeFileSync(path.join(fixture.repoRoot, "deleted.txt"), workDeleted);
  nodeFs.writeFileSync(path.join(fixture.repoRoot, "other.txt"), "staged unrelated index\n");
  git(fixture.repo, "add", "other.txt");
  return {
    committedText,
    workText,
    workDeleted,
    textBlob: git(fixture.repo, "rev-parse", "HEAD:text.txt"),
  };
}

function advanceHeadWithMissingTargetWork(fixture: Fixture): MissingWorkBaseline {
  const before = readHeadDirect(fixture.repoRoot);
  assert.ok(before.sha);
  assert.ok(before.ref);
  git(fixture.repo, "update-ref", before.ref, fixture.expectedAfterRef, before.sha);

  const committedText = Buffer.from("present in current HEAD\n");
  const textPath = path.join(fixture.repoRoot, "text.txt");
  nodeFs.writeFileSync(textPath, committedText);
  git(fixture.repo, "add", "text.txt");
  git(fixture.repo, "commit", "-m", "advance current target HEAD");
  const current = readHeadDirect(fixture.repoRoot);
  assert.ok(current.sha);
  assert.notEqual(current.sha, before.sha);
  assert.notEqual(current.sha, fixture.expectedAfterRef);
  assert.equal(git(fixture.repo, "ls-tree", "--name-only", "HEAD", "--", "text.txt"), "text.txt");
  const currentCheckoutText = nodeFs.readFileSync(textPath);
  const textBlob = git(fixture.repo, "rev-parse", "HEAD:text.txt");

  nodeFs.unlinkSync(textPath);
  nodeFs.writeFileSync(path.join(fixture.repoRoot, "other.txt"), "staged unrelated index\n");
  git(fixture.repo, "add", "other.txt");
  assert.ok(git(fixture.repo, "status", "--porcelain=v1", "-z", "-uall").split("\0").includes(" D text.txt"));
  return { committedText: currentCheckoutText, textBlob };
}

test("adopts missing work as a deletion that can be assigned and submitted", async (t) => {
  const fixture = await createFixture("adopt-missing-work-submit", {
    includeUncheckpointedBaselineTargets: true,
    includeUnrelatedOpenedFile: true,
  });
  t.after(() => fixture.repo.destroy());
  const stagedPending = parsePendingV3(readPending(fixture.workspaceDir, fixture.wtName));
  assert.deepEqual(
    Object.entries(stagedPending.ownership ?? {}).map(([depotPath, checkpoint]) => [depotPath, checkpoint.kind]),
    [["//depot/binary.dat", "unresolved-file"]],
  );
  assert.equal(
    stagedPending.transition?.files.find((file) => file.path === "text.txt")?.beforeCheckpoint,
    null,
  );
  const initialHead = readHeadDirect(fixture.repoRoot);
  assert.ok(initialHead.sha);
  const oldTextBlob = git(fixture.repo, "rev-parse", `${initialHead.sha}:text.txt`);
  const oldTextOpened = Object.values(stagedPending.changelists)
    .flatMap((changelist) => changelist.files)
    .find((file) => file.depotPath === "//depot/text.txt");
  assert.ok(oldTextOpened);
  assert.equal(oldTextOpened.action, "edit");
  assert.equal(oldTextOpened.haveRev, oldTextBlob);

  const current = advanceHeadWithMissingTargetWork(fixture);
  const beforeHead = readHeadDirect(fixture.repoRoot);
  const beforeIndex = indexEntries(fixture);
  const beforeRefs = git(fixture.repo, "show-ref", "--head");
  const beforeWork = git(fixture.repo, "status", "--porcelain=v1", "-uall");
  const beforeUnrelatedDescription = stagedPending.changelists.unrelated?.description;
  assert.equal(beforeUnrelatedDescription, "unrelated metadata unrelated");
  assert.ok(beforeHead.sha);
  assert.notEqual(beforeHead.sha, initialHead.sha);
  assert.notEqual(beforeHead.sha, fixture.expectedAfterRef);

  const adopted = await runSd(fixture.repo, ["recovery", "adopt", fixture.operationId]);
  assert.equal(adopted.code, 0, adopted.output || adopted.error);
  const adoptedPending = parsePendingV3(readPending(fixture.workspaceDir, fixture.wtName));
  const checkpoint = adoptedPending.ownership?.["//depot/text.txt"];
  assert.equal(checkpoint?.kind, "unresolved-file");
  assert.equal(checkpoint?.kind === "unresolved-file" ? checkpoint.baseIdentity?.blob : undefined, current.textBlob);
  assert.equal(adoptedPending.changelists.unrelated?.description, beforeUnrelatedDescription);
  const adoptedFile = Object.values(adoptedPending.changelists)
    .flatMap((changelist) => changelist.files)
    .find((file) => file.depotPath === "//depot/text.txt");
  assert.ok(adoptedFile);
  assert.equal(adoptedFile.action, "delete");
  assert.equal(adoptedFile.haveRev, current.textBlob);
  assert.ok(checkpoint?.archive);
  const archive = await readArchive(path.join(fixture.workspaceDir, checkpoint.archive));
  assert.deepEqual(archive.get(`workspace/worktrees/${fixture.wtName}/pending.json`), fixture.originalPending);
  assert.equal(indexEntries(fixture), beforeIndex);
  assert.equal(git(fixture.repo, "show-ref", "--head"), beforeRefs);
  assert.deepEqual(readHeadDirect(fixture.repoRoot), beforeHead);
  assert.equal(git(fixture.repo, "status", "--porcelain=v1", "-uall"), beforeWork);

  const assigned = await runSd(fixture.repo, ["assign", "-c", "recovered", "text.txt"]);
  assert.equal(assigned.code, 0, assigned.output || assigned.error);
  const assignedPending = parsePendingV3(readPending(fixture.workspaceDir, fixture.wtName));
  const assignedFile = assignedPending.changelists.recovered?.files.find((file) => file.depotPath === "//depot/text.txt");
  assert.ok(assignedFile);
  assert.equal(assignedFile.action, "delete");
  assert.equal(assignedFile.haveRev, current.textBlob);
  assert.equal(assignedPending.changelists.unrelated?.description, beforeUnrelatedDescription);

  const submitted = await runSd(fixture.repo, ["submit", "-c", "recovered"]);
  const submitOutput = `${submitted.output}\n${submitted.error}`;
  assert.equal(submitted.code, 0, submitOutput);
  assert.deepEqual(
    git(fixture.repo, "ls-tree", "-r", "--name-only", "HEAD").split(/\r?\n/),
    ["binary.dat", "deleted.txt", "other.txt"],
  );
  assert.equal(git(fixture.repo, "show", "HEAD:other.txt"), "base other");
});

test("adoption rebases whole-file repair to current HEAD, including a target absent from HEAD", async (t) => {
  const fixture = await createFixture("adopt-current-baseline", { includeUncheckpointedBaselineTargets: true });
  t.after(() => fixture.repo.destroy());

  const stagedPending = parsePendingV3(readPending(fixture.workspaceDir, fixture.wtName));
  assert.deepEqual(
    Object.entries(stagedPending.ownership ?? {}).map(([depotPath, checkpoint]) => [depotPath, checkpoint.kind]),
    [["//depot/binary.dat", "unresolved-file"]],
  );
  const initialHead = readHeadDirect(fixture.repoRoot);
  assert.ok(initialHead.sha);
  const oldTextBlob = git(fixture.repo, "rev-parse", `${initialHead.sha}:text.txt`);
  const oldDeletedBlob = git(fixture.repo, "rev-parse", `${initialHead.sha}:deleted.txt`);
  const openedBefore = Object.values(stagedPending.changelists).flatMap((changelist) => changelist.files);
  assert.equal(openedBefore.find((file) => file.depotPath === "//depot/text.txt")?.haveRev, oldTextBlob);
  assert.equal(openedBefore.find((file) => file.depotPath === "//depot/deleted.txt")?.haveRev, oldDeletedBlob);

  const current = advanceHeadWithCurrentBaselineImages(fixture);
  const beforeHead = readHeadDirect(fixture.repoRoot);
  const beforeIndex = indexEntries(fixture);
  const beforeRefs = git(fixture.repo, "show-ref", "--head");
  assert.ok(beforeHead.sha);
  assert.notEqual(beforeHead.sha, initialHead.sha);
  assert.notEqual(beforeHead.sha, fixture.expectedAfterRef);

  const adopted = await runSd(fixture.repo, ["recovery", "adopt", fixture.operationId]);
  assert.equal(adopted.code, 0, adopted.output || adopted.error);
  const pending = parsePendingV3(readPending(fixture.workspaceDir, fixture.wtName));
  const textCheckpoint = pending.ownership?.["//depot/text.txt"];
  const deletedCheckpoint = pending.ownership?.["//depot/deleted.txt"];
  assert.equal(textCheckpoint?.kind, "unresolved-file");
  assert.equal(deletedCheckpoint?.kind, "unresolved-file");
  assert.deepEqual(
    new Set(textCheckpoint?.kind === "unresolved-file" ? textCheckpoint.claims.map((claim) => claim.cl) : []),
    new Set(["default", "feat"]),
  );
  assert.deepEqual(
    new Set(deletedCheckpoint?.kind === "unresolved-file" ? deletedCheckpoint.claims.map((claim) => claim.cl) : []),
    new Set(["default", "deleted"]),
  );
  const openedAfter = Object.values(pending.changelists).flatMap((changelist) => changelist.files);
  const textEntries = openedAfter.filter((file) => file.depotPath === "//depot/text.txt");
  const deletedEntries = openedAfter.filter((file) => file.depotPath === "//depot/deleted.txt");
  assert.ok(textEntries.length > 0);
  assert.ok(deletedEntries.length > 0);
  assert.ok(textEntries.every((file) => file.action === "edit"));
  assert.ok(deletedEntries.every((file) => file.action === "add"));
  assert.ok(textEntries.every((file) => file.haveRev === current.textBlob));
  assert.ok(deletedEntries.every((file) => file.haveRev === "0"));
  assert.equal(textCheckpoint?.archive, deletedCheckpoint?.archive);
  assert.ok(textCheckpoint?.archive);
  const archive = await readArchive(path.join(fixture.workspaceDir, textCheckpoint.archive));
  assert.deepEqual(archive.get(`workspace/worktrees/${fixture.wtName}/pending.json`), fixture.originalPending);
  assert.deepEqual(archive.get("worktree/text.txt"), current.workText);
  assert.deepEqual(archive.get("worktree/deleted.txt"), current.workDeleted);
  assert.deepEqual(nodeFs.readFileSync(path.join(fixture.repoRoot, "text.txt")), current.workText);
  assert.deepEqual(nodeFs.readFileSync(path.join(fixture.repoRoot, "deleted.txt")), current.workDeleted);
  assert.equal(indexEntries(fixture), beforeIndex);
  assert.equal(git(fixture.repo, "show-ref", "--head"), beforeRefs);
  assert.deepEqual(readHeadDirect(fixture.repoRoot), beforeHead);

  const assigned = await runSd(fixture.repo, [
    "assign", "-c", "resolved", "text.txt", "deleted.txt",
  ]);
  assert.equal(assigned.code, 0, assigned.output || assigned.error);
  const reverted = await runSd(fixture.repo, ["revert", "text.txt", "deleted.txt"]);
  assert.equal(reverted.code, 0, reverted.output || reverted.error);
  assert.deepEqual(nodeFs.readFileSync(path.join(fixture.repoRoot, "text.txt")), current.committedText);
  assert.equal(nodeFs.existsSync(path.join(fixture.repoRoot, "deleted.txt")), false);
  assert.equal(indexEntries(fixture), beforeIndex);
  assert.equal(git(fixture.repo, "show-ref", "--head"), beforeRefs);
  assert.deepEqual(readHeadDirect(fixture.repoRoot), beforeHead);
});

test("public adopt archives exact drift, opaque binary and missing targets, then whole-file assignment works", async (t) => {
  const fixture = await createFixture("adopt-main");
  t.after(() => fixture.repo.destroy());
  const textCurrent = Buffer.from("external editor text\n");
  const binaryCurrent = Buffer.from([0xff, 0, 0x42, 0x00, 0x01]);
  nodeFs.writeFileSync(path.join(fixture.repoRoot, "text.txt"), textCurrent);
  nodeFs.writeFileSync(path.join(fixture.repoRoot, "binary.dat"), binaryCurrent);
  currentHeadBeyondRecordedRefs(fixture);

  const beforeIndex = indexEntries(fixture);
  const beforeRefs = git(fixture.repo, "show-ref", "--head");
  const beforeHead = readHeadDirect(fixture.repoRoot);
  const scan = await runSd(fixture.repo, ["recovery", "scan"]);
  assert.equal(scan.code, 0, scan.output || scan.error);

  const result = await runSd(fixture.repo, ["recovery", "adopt", fixture.operationId]);
  assert.equal(result.code, 0, result.output || result.error);
  const scanData = recoveryScanSchema.parse(JSON.parse(scan.output)).data;
  assert.equal(scanData.ownershipOperations[0]?.operationId, fixture.operationId);
  assert.equal(scanData.ownershipOperations[0]?.command, "assign");
  assert.deepEqual(scanData.ownershipOperations[0]?.args, ["-c", "feat", "text.txt"]);
  assert.equal(scanData.ownershipOperations[0]?.adoptCommand, `sd recovery adopt ${fixture.operationId}`);
  const pending = parsePendingV3(readPending(fixture.workspaceDir, fixture.wtName));
  assert.equal(pending.transition, undefined);
  const textCheckpoint = pending.ownership?.["//depot/text.txt"];
  const binaryCheckpoint = pending.ownership?.["//depot/binary.dat"];
  const missingCheckpoint = pending.ownership?.["//depot/missing.txt"];
  assert.equal(textCheckpoint?.kind, "unresolved-file");
  assert.equal(binaryCheckpoint?.kind, "unresolved-file");
  assert.equal(missingCheckpoint?.kind, "unresolved-file");
  assert.deepEqual(new Set(textCheckpoint?.kind === "unresolved-file" ? textCheckpoint.claims.map((claim) => claim.cl) : []), new Set(["default", "feat"]));
  assert.deepEqual(new Set(binaryCheckpoint?.kind === "unresolved-file" ? binaryCheckpoint.claims.map((claim) => claim.cl) : []), new Set(["default", "binary"]));
  assert.deepEqual(missingCheckpoint?.kind === "unresolved-file" ? missingCheckpoint.claims.map((claim) => claim.cl) : [], ["new"]);
  assert.deepEqual(nodeFs.readFileSync(path.join(fixture.repoRoot, "text.txt")), textCurrent);
  assert.deepEqual(nodeFs.readFileSync(path.join(fixture.repoRoot, "binary.dat")), binaryCurrent);
  assert.equal(nodeFs.existsSync(path.join(fixture.repoRoot, "missing.txt")), false);
  assert.equal(indexEntries(fixture), beforeIndex);
  assert.equal(git(fixture.repo, "show-ref", "--head"), beforeRefs);
  assert.deepEqual(readHeadDirect(fixture.repoRoot), beforeHead);

  const archivePath = path.join(fixture.workspaceDir, textCheckpoint!.archive!);
  assert.ok(textCheckpoint?.archive);
  assert.equal(binaryCheckpoint?.archive, textCheckpoint?.archive);
  assert.equal(missingCheckpoint?.archive, textCheckpoint?.archive);
  const archive = await readArchive(archivePath);
  const rawPendingEntry = archive.get(`workspace/worktrees/${fixture.wtName}/pending.json`);
  assert.ok(rawPendingEntry);
  assert.deepEqual(rawPendingEntry, fixture.originalPending);
  const archivedPending = parsePendingV3(JSON.parse(rawPendingEntry.toString("utf8")), "archived pending state");
  assert.ok(archivedPending.transition?.files.some((file) => file.path === "missing.txt"));
  const manifestEntry = archive.get("manifest.json");
  assert.ok(manifestEntry);
  const manifest = z.object({ head: z.string().nullable(), ref: z.string().nullable() })
    .parse(JSON.parse(manifestEntry.toString("utf8")));
  assert.deepEqual({ sha: manifest.head, ref: manifest.ref }, { sha: beforeHead.sha, ref: beforeHead.ref });
  assert.ok(archive.has("ownership.json"));
  assert.deepEqual(archive.get("worktree/text.txt"), textCurrent);
  assert.deepEqual(archive.get("worktree/binary.dat"), binaryCurrent);
  const archiveEntries = new Map(archive);
  archiveEntries.set(`workspace/${textCheckpoint!.archive!}`, nodeFs.readFileSync(archivePath));
  await validateImportedOwnershipEvidence(archiveEntries, [nodeFs.readFileSync(fixture.pendingFile)]);

  const assigned = await runSd(fixture.repo, ["assign", "-c", "resolved", "text.txt"]);
  assert.equal(assigned.code, 0, assigned.output || assigned.error);
});

test("scan reports adoption beside a coexisting carry journal and adoption leaves the journal untouched", async (t) => {
  const fixture = await createFixture("adopt-carry");
  t.after(() => fixture.repo.destroy());
  const carry = {
    version: 1 as const,
    files: [{ repoRel: "text.txt", cls: ["default"], action: "edit", base: fixture.workBefore.toString("base64"), ours: fixture.workBefore.toString("base64") }],
  };
  writeCarryJournal(fixture.workspaceDir, fixture.wtName, carry.files);
  const before = nodeFs.readFileSync(path.join(fixture.workspaceDir, "worktrees", fixture.wtName, "carry-journal.json"));
  const scan = await runSd(fixture.repo, ["recovery", "scan"]);
  assert.equal(scan.code, 0, scan.output || scan.error);
  const result = await runSd(fixture.repo, ["recovery", "adopt", fixture.operationId]);
  assert.equal(result.code, 0, result.output || result.error);
  const scanData = recoveryScanSchema.parse(JSON.parse(scan.output)).data;
  assert.ok(scanData.carryJournals.some((entry) => entry.worktree === fixture.wtName));
  assert.ok(scanData.ownershipOperations.some((entry) => entry.operationId === fixture.operationId));
  assert.deepEqual(nodeFs.readFileSync(path.join(fixture.workspaceDir, "worktrees", fixture.wtName, "carry-journal.json")), before);
  const pending = parsePendingV3(readPending(fixture.workspaceDir, fixture.wtName));
  const archivePath = path.join(fixture.workspaceDir, pending.ownership?.["//depot/text.txt"]?.archive ?? "");
  const archive = await readArchive(archivePath);
  assert.deepEqual(archive.get(`workspace/worktrees/${fixture.wtName}/carry-journal.json`), before);
});

test("archive write failure preserves the active ownership transition", async (t) => {
  const fixture = await createFixture("adopt-archive-failure");
  t.after(() => fixture.repo.destroy());
  const createWriteStream = nodeFs.createWriteStream.bind(nodeFs);
  const failingCreateWriteStream = (...args: Parameters<typeof nodeFs.createWriteStream>): ReturnType<typeof nodeFs.createWriteStream> => {
    const [file] = args;
    if (isRuntimeString(file) && file.endsWith(".tmp.dpk")) {
      throw new Error("forced DPK write failure");
    }
    return createWriteStream(...args);
  };
  t.mock.method(getHostFs(), "createWriteStream", failingCreateWriteStream);
  const result = await runSd(fixture.repo, ["recovery", "adopt", fixture.operationId]);
  assert.notEqual(result.code, 0);
  assert.match(`${result.output}\n${result.error}`, /forced DPK write failure/);
  const pending = parsePendingV3(readPending(fixture.workspaceDir, fixture.wtName));
  assert.equal(pending.transition?.operationId, fixture.operationId);
});

test("a pending revision change during verified export is rejected without consuming recovery", async (t) => {
  const fixture = await createFixture("adopt-pending-drift");
  t.after(() => fixture.repo.destroy());
  let injected = false;
  const readFileSync = nodeFs.readFileSync.bind(nodeFs);
  const racingReadFileSync = (...args: Parameters<typeof nodeFs.readFileSync>): ReturnType<typeof nodeFs.readFileSync> => {
    const value = readFileSync(...args);
    const [file] = args;
    if (!injected && isRuntimeString(file) && file.endsWith(".tmp.dpk")) {
      injected = true;
      const pending = parsePendingV3(JSON.parse(nodeFs.readFileSync(fixture.pendingFile, "utf8")), fixture.pendingFile);
      const unrelated = pending.changelists.unrelated;
      assert.ok(unrelated);
      unrelated.description = "external metadata during export";
      nodeFs.writeFileSync(fixture.pendingFile, JSON.stringify(pending, null, 2) + "\n");
    }
    return value;
  };
  t.mock.method(getHostFs(), "readFileSync", racingReadFileSync);
  const result = await runSd(fixture.repo, ["recovery", "adopt", fixture.operationId]);
  assert.ok(injected);
  assert.notEqual(result.code, 0);
  const pending = parsePendingV3(readPending(fixture.workspaceDir, fixture.wtName));
  assert.equal(pending.transition?.operationId, fixture.operationId);
  assert.equal(pending.changelists.unrelated?.description, "external metadata during export");
});
