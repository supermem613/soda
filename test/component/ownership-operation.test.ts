import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import path from "node:path";
import { describe, it, mock } from "node:test";
import { z } from "zod";
import { createOwnershipCheckpoint, parseOwnershipTransition, type OwnershipCheckpoint } from "../../src/chunks/checkpoint.js";
import {
  ownershipPendingRevision,
  readOwnershipOperation,
  resumeOwnershipOperation,
  stageOwnershipOperation,
} from "../../src/chunks/operation.js";
import { prepareOwnershipTransition, type OwnershipTransitionPreparation } from "../../src/chunks/transition.js";
import type { OpenedFile, PendingStateV3 } from "../../src/domain/types.js";
import { SodaError } from "../../src/errors.js";
import { readHeadDirect } from "../../src/git/head.js";
import { fs, getHostFs } from "../../src/platform/hostFs.js";
import { pendingPath } from "../../src/workspace/paths.js";
import { parsePendingV3, writeJsonAtomic } from "../../src/workspace/pending.js";
import { installRunnerGitBackend } from "../support/testBackend.js";

const digest = (bytes: Buffer) => createHash("sha256").update(bytes).digest("hex");

installRunnerGitBackend("memory");
const { TestRepo } = await import("./harness.js");

const STAMP = "2026-01-01T00:00:00.000Z";
const recoveryDetailSchema = z.object({
  code: z.literal("OWNERSHIP_RECOVERY_REQUIRED"),
  completedPaths: z.array(z.string()).optional(),
  pendingPaths: z.array(z.string()).optional(),
}).passthrough();

function opened(repo: InstanceType<typeof TestRepo>, rel: string): OpenedFile {
  return {
    workspacePath: path.join(repo.cwd, rel),
    depotPath: `//repo/${rel.replaceAll("\\", "/")}`,
    action: "edit",
    type: "text",
    haveRev: "head",
    openedAt: STAMP,
    auto: false,
  };
}

function fixture(repo: InstanceType<typeof TestRepo>, ownersByPath: Record<string, string[]> = {}) {
  const ctx = { repoRoot: repo.cwd, workspaceDir: path.join(repo.cwd, ".sd"), wtName: "main" };
  const changelists: PendingStateV3["changelists"] = {
    default: { description: "default", files: [], createdAt: STAMP, updatedAt: STAMP },
  };
  for (const [rel, owners] of Object.entries(ownersByPath)) {
    for (const owner of owners) {
      changelists[owner] ??= { description: owner, files: [], createdAt: STAMP, updatedAt: STAMP };
      changelists[owner]!.files.push(opened(repo, rel));
    }
  }
  const pending: PendingStateV3 = { version: 3, changelists };
  const file = pendingPath(ctx.workspaceDir, ctx.wtName);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, JSON.stringify(pending));
  return { ctx, pending, pendingFile: file };
}

function writeDelta(
  repo: InstanceType<typeof TestRepo>,
  rel: string,
  before: Buffer | null,
  after: Buffer | null,
  owners: { before: string[]; after: string[] } = { before: ["A"], after: ["A"] },
  extra: Partial<OwnershipTransitionPreparation["files"][number]> = {},
): OwnershipTransitionPreparation["files"][number] {
  return {
    path: rel,
    depotPath: `//repo/${rel}`,
    beforeCheckpoint: null,
    afterCheckpoint: null,
    beforeOwners: owners.before,
    afterOwners: owners.after,
    workBefore: before,
    write: { before, after },
    ...extra,
  };
}

function request(
  state: ReturnType<typeof fixture>,
  files: OwnershipTransitionPreparation["files"],
  options: {
    operationId?: string;
    command?: string;
    args?: string[];
    refs?: OwnershipTransitionPreparation["refs"];
    operation?: OwnershipTransitionPreparation["operation"];
  } = {},
): OwnershipTransitionPreparation {
  const head = readHeadDirect(state.ctx.repoRoot);
  return {
    operationId: options.operationId ?? "test-operation",
    command: options.command ?? "revert",
    args: options.args ?? ["-c", "A"],
    sourcePending: digest(fs.readFileSync(state.pendingFile)),
    stagedPending: ownershipPendingRevision(state.pending),
    head: { sha: head.sha, ref: head.ref },
    refs: options.refs ?? [],
    operation: options.operation,
    files,
  };
}

async function recoveryFailure(promise: Promise<unknown>): Promise<SodaError> {
  let failure: SodaError | undefined;
  try {
    await promise;
  } catch (error) {
    if (!(error instanceof SodaError)) {
      throw error;
    }
    failure = error;
  }
  assert.ok(failure, "expected ownership recovery to be refused");
  assert.equal(failure.code, "OWNERSHIP_RECOVERY_REQUIRED");
  return failure;
}

async function countWritesTo(targets: string[], run: () => Promise<void>, failTarget?: string) {
  const host = getHostFs();
  const original = host.writeFileSync;
  const counts = new Map(targets.map((target) => [path.resolve(target), 0]));
  const writeMock = mock.method(host, "writeFileSync", (...args: Parameters<typeof original>) => {
    const target = targets.find((candidate) => candidate === args[0]);
    if (target !== undefined) {
      const key = path.resolve(target);
      counts.set(key, counts.get(key)! + 1);
      if (failTarget !== undefined && target === failTarget && counts.get(key) === 1) {
        throw Object.assign(new Error("injected late write failure"), { code: "EIO" });
      }
    }
    return original.call(host, ...args);
  });
  try {
    await run();
  } finally {
    writeMock.mock.restore();
  }
  return counts;
}

function textCheckpoint(commit: string, blob: string, bytes: Buffer): OwnershipCheckpoint {
  return createOwnershipCheckpoint({
    kind: "text",
    baseIdentity: { commit, blob, digest: digest(bytes) },
    base: bytes.toString("base64"),
    work: bytes.toString("base64"),
    regions: [{ id: "keep", kind: "keep", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 }],
  });
}

describe("ownership operation transition metadata", () => {
  it("accepts hash-only observations and refuses simultaneous byte and digest inputs", () => {
    const bytes = Buffer.from("observed\n");
    const source = {
      operationId: "hash-only-observation",
      command: "edit",
      args: [],
      sourcePending: "1".repeat(64),
      stagedPending: "2".repeat(64),
      head: { sha: "a".repeat(40), ref: "refs/heads/main" },
      refs: [],
    };
    const commonFile = {
      path: "f.txt",
      depotPath: "//repo/f.txt",
      beforeCheckpoint: null,
      afterCheckpoint: null,
      beforeOwners: ["A"],
      afterOwners: ["A"],
    };
    const prepared = prepareOwnershipTransition({
      ...source,
      files: [{ ...commonFile, workDigest: digest(bytes) }],
    });
    assert.equal(prepared.files[0]?.workBefore, digest(bytes));
    assert.throws(() => prepareOwnershipTransition({
      ...source,
      files: [{ ...commonFile, workBefore: bytes, workDigest: digest(bytes) }],
    }), { code: "OWNERSHIP_TRANSITION_INVALID" });
  });

  it("round-trips the selected file, changelist, and index deltas", () => {
    const bytes = Buffer.from("before\n");
    const staged = prepareOwnershipTransition({
      operationId: "operation-metadata",
      command: "edit",
      args: ["-c", "A"],
      sourcePending: "1".repeat(64),
      stagedPending: "2".repeat(64),
      head: { sha: "a".repeat(40), ref: "refs/heads/main" },
      refs: [],
      files: [{
        path: "f.txt",
        depotPath: "//repo/f.txt",
        beforeCheckpoint: null,
        afterCheckpoint: null,
        beforeOwners: ["A"],
        afterOwners: ["A"],
        workBefore: bytes,
      }],
    });
    const withDeltas = {
      ...staged,
      operation: {
        afterChangelists: {
          B: { description: "new B", createdAt: "now", updatedAt: "now" },
        },
      },
      files: [{
        ...staged.files[0],
        afterFile: {
          workspacePath: "C:\\repo\\f.txt",
          depotPath: "//repo/f.txt",
          action: "edit" as const,
          type: "text",
          haveRev: "head",
          openedAt: "now",
          auto: false,
        },
        index: {
          before: [{ mode: "100644", oid: "a".repeat(40), stage: 0 }],
          after: [{ mode: "100755", oid: "b".repeat(40), stage: 0 }],
        },
      }],
    };

    assert.deepEqual(parseOwnershipTransition(withDeltas), withDeltas);
    assert.equal(staged.files[0]?.workBefore, digest(bytes));
  });

  it("stages the exact transition before effects and reopens exact after bytes", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "before\n", "seed"]] });
    try {
      const state = fixture(repo, { "f.txt": ["A"] });
      const file = path.join(repo.cwd, "f.txt");
      const before = Buffer.from("before\n");
      const after = Buffer.from("after\n");
      const staged = await stageOwnershipOperation(state.ctx,
        request(state, [writeDelta(repo, "f.txt", before, after)]));

      assert.equal(readOwnershipOperation(state.ctx)?.operationId, staged.operationId);
      assert.deepEqual(fs.readFileSync(file), before, "staging must precede the first worktree write");

      const result = await resumeOwnershipOperation(state.ctx, {
        operationId: staged.operationId, command: staged.command, args: staged.args,
      });
      assert.deepEqual(result, { status: "completed", operationId: staged.operationId, commit: null });
      assert.deepEqual(fs.readFileSync(file), after, "reopened worktree bytes must equal the prepared image");
      assert.equal(readOwnershipOperation(state.ctx), null);
    } finally {
      repo.destroy();
    }
  });

  it("rejects a raw source-pending mismatch before staging", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "before\n", "seed"]] });
    try {
      const state = fixture(repo, { "f.txt": ["A"] });
      const before = Buffer.from("before\n");
      const staleRequest = request(state, [writeDelta(repo, "f.txt", before, Buffer.from("after\n"))]);
      const changed = structuredClone(state.pending);
      changed.changelists.A!.description = "changed after caller observation";
      writeJsonAtomic(state.pendingFile, changed);

      let failure: unknown;
      try {
        await stageOwnershipOperation(state.ctx, staleRequest);
      } catch (error) {
        failure = error;
      }
      assert.ok(failure instanceof SodaError);
      assert.equal(failure.code, "OWNERSHIP_CHANGED");
      assert.equal(readOwnershipOperation(state.ctx), null);
      assert.deepEqual(fs.readFileSync(path.join(repo.cwd, "f.txt")), before);
    } finally {
      repo.destroy();
    }
  });

  it("creates an absent nested restore path only after staging and reopens exact bytes", async () => {
    const repo = new TestRepo({ seed: [["seed.txt", "seed\n", "seed"]] });
    try {
      const state = fixture(repo);
      const rel = "new/deep/f.txt";
      const before = null;
      const after = Buffer.from("restored nested bytes\n");
      const afterFile = opened(repo, rel);
      const staged = await stageOwnershipOperation(state.ctx, request(state, [
        writeDelta(repo, rel, before, after, { before: [], after: ["B"] }, { afterFile }),
      ], {
        operation: {
          afterChangelists: {
            B: { description: "recorded B", createdAt: "recorded-create", updatedAt: "recorded-update" },
          },
        },
      }));

      assert.equal(repo.exists("new"), false, "staging must not create missing ancestors");
      assert.equal(repo.exists(rel), false, "staging must not create the target");
      assert.equal(readOwnershipOperation(state.ctx)?.operationId, staged.operationId);

      await resumeOwnershipOperation(state.ctx, {
        operationId: staged.operationId, command: staged.command, args: staged.args,
      });
      assert.deepEqual(repo.readBytes(rel), after);
      assert.equal(readOwnershipOperation(state.ctx), null);
    } finally {
      repo.destroy();
    }
  });

  it("refuses an identical-content target symlink before staging without changing its sibling or pending", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "same bytes\n", "seed"], ["sibling.txt", "same bytes\n", "seed sibling"]] });
    try {
      const state = fixture(repo, { "f.txt": ["A"] });
      const target = path.join(repo.cwd, "f.txt");
      const sibling = path.join(repo.cwd, "sibling.txt");
      const siblingBefore = fs.readFileSync(sibling);
      fs.unlinkSync(target);
      fs.symlinkSync("sibling.txt", target);
      const pendingBefore = fs.readFileSync(state.pendingFile);
      const stagedRequest = request(state, [
        writeDelta(repo, "f.txt", Buffer.from("same bytes\n"), Buffer.from("changed\n")),
      ]);

      let failure: unknown;
      try {
        await stageOwnershipOperation(state.ctx, stagedRequest);
      } catch (error) {
        failure = error;
      }
      assert.notEqual(failure, undefined, "a target symlink must be rejected");
      assert.equal(fs.lstatSync(target).isSymbolicLink(), true);
      assert.deepEqual(fs.readFileSync(sibling), siblingBefore);
      assert.deepEqual(fs.readFileSync(state.pendingFile), pendingBefore);
      assert.equal(readOwnershipOperation(state.ctx), null);
    } finally {
      repo.destroy();
    }
  });

  it("refuses a parent symlink introduced after staging without changing the sibling or pending", async () => {
    const repo = new TestRepo({
      seed: [["nested/f.txt", "before\n", "seed"], ["alternate/f.txt", "before\n", "sibling"]],
    });
    try {
      const state = fixture(repo, { "nested/f.txt": ["A"] });
      const target = path.join(repo.cwd, "nested", "f.txt");
      const parent = path.join(repo.cwd, "nested");
      const sibling = path.join(repo.cwd, "alternate", "f.txt");
      const before = Buffer.from("before\n");
      const siblingBefore = fs.readFileSync(sibling);
      const staged = await stageOwnershipOperation(state.ctx, request(state, [
        writeDelta(repo, "nested/f.txt", before, Buffer.from("after\n")),
      ]));
      const pendingAtStage = fs.readFileSync(state.pendingFile);
      fs.unlinkSync(target);
      fs.rmdirSync(parent);
      fs.symlinkSync("alternate", parent);

      let failure: unknown;
      try {
        await resumeOwnershipOperation(state.ctx, {
          operationId: staged.operationId, command: staged.command, args: staged.args,
        });
      } catch (error) {
        failure = error;
      }
      assert.notEqual(failure, undefined, "a parent symlink must be rejected during replay");
      assert.equal(fs.lstatSync(parent).isSymbolicLink(), true);
      assert.deepEqual(fs.readFileSync(sibling), siblingBefore);
      assert.deepEqual(fs.readFileSync(state.pendingFile), pendingAtStage);
      assert.equal(readOwnershipOperation(state.ctx)?.operationId, staged.operationId);
    } finally {
      repo.destroy();
    }
  });

  it("rechecks parent components after replay preflight and before a worktree write", async () => {
    const repo = new TestRepo({
      seed: [["nested/f.txt", "before\n", "seed"], ["alternate/f.txt", "before\n", "sibling"]],
    });
    try {
      const state = fixture(repo, { "nested/f.txt": ["A"] });
      const target = path.join(repo.cwd, "nested", "f.txt");
      const parent = path.join(repo.cwd, "nested");
      const sibling = path.join(repo.cwd, "alternate", "f.txt");
      const before = Buffer.from("before\n");
      const siblingBefore = fs.readFileSync(sibling);
      const staged = await stageOwnershipOperation(state.ctx, request(state, [
        writeDelta(repo, "nested/f.txt", before, Buffer.from("after\n")),
      ]));
      const pendingAtStage = fs.readFileSync(state.pendingFile);
      const host = getHostFs();
      const originalRead = host.readFileSync;
      let targetReads = 0;
      let redirected = false;
      const readMock = mock.method(host, "readFileSync", (...args: Parameters<typeof originalRead>) => {
        const result = originalRead.call(host, ...args);
        if (!redirected && args[0] === target) {
          targetReads += 1;
          if (targetReads === 2) {
            redirected = true;
            fs.unlinkSync(target);
            fs.rmdirSync(parent);
            fs.symlinkSync("alternate", parent);
          }
        }
        return result;
      });
      let failure: unknown;
      try {
        try {
          await resumeOwnershipOperation(state.ctx, {
            operationId: staged.operationId, command: staged.command, args: staged.args,
          });
        } catch (error) {
          failure = error;
        }
      } finally {
        readMock.mock.restore();
      }

      assert.equal(redirected, true, "the symlink is injected after full replay preflight");
      assert.notEqual(failure, undefined, "the changed parent must be rejected before the prepared write");
      assert.equal(fs.lstatSync(parent).isSymbolicLink(), true);
      assert.deepEqual(fs.readFileSync(sibling), siblingBefore);
      assert.deepEqual(fs.readFileSync(state.pendingFile), pendingAtStage);
      assert.equal(readOwnershipOperation(state.ctx)?.operationId, staged.operationId);
    } finally {
      repo.destroy();
    }
  });

  it("preflights every target before changing any target", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "f-before\n", "seed-f"], ["g.txt", "g-before\n", "seed-g"]] });
    try {
      const state = fixture(repo, { "f.txt": ["A"], "g.txt": ["A"] });
      const fBefore = Buffer.from("f-before\n");
      const gBefore = Buffer.from("g-before\n");
      const staged = await stageOwnershipOperation(state.ctx, request(state, [
        writeDelta(repo, "f.txt", fBefore, Buffer.from("f-after\n")),
        writeDelta(repo, "g.txt", gBefore, Buffer.from("g-after\n")),
      ]));
      const unknown = Buffer.from("unrecognized editor bytes\n");
      fs.writeFileSync(path.join(repo.cwd, "g.txt"), unknown);

      await recoveryFailure(resumeOwnershipOperation(state.ctx, {
        operationId: staged.operationId, command: staged.command, args: staged.args,
      }));
      assert.deepEqual(fs.readFileSync(path.join(repo.cwd, "f.txt")), fBefore);
      assert.deepEqual(fs.readFileSync(path.join(repo.cwd, "g.txt")), unknown);
      assert.equal(readOwnershipOperation(state.ctx)?.operationId, staged.operationId);
    } finally {
      repo.destroy();
    }
  });

  it("skips an already-after target without another write", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "before\n", "seed"]] });
    try {
      const state = fixture(repo, { "f.txt": ["A"] });
      const file = path.join(repo.cwd, "f.txt");
      const before = Buffer.from("before\n");
      const after = Buffer.from("after\n");
      const staged = await stageOwnershipOperation(state.ctx,
        request(state, [writeDelta(repo, "f.txt", before, after)]));
      fs.writeFileSync(file, after);

      const counts = await countWritesTo([file], async () => {
        await resumeOwnershipOperation(state.ctx, {
          operationId: staged.operationId, command: staged.command, args: staged.args,
        });
      });
      assert.equal(counts.get(path.resolve(file)), 0);
      assert.deepEqual(fs.readFileSync(file), after);
    } finally {
      repo.destroy();
    }
  });

  it("retains a late interrupted transition and resumes forward without rewriting completed targets", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "f-before\n", "seed-f"], ["g.txt", "g-before\n", "seed-g"]] });
    try {
      const state = fixture(repo, { "f.txt": ["A"], "g.txt": ["A"] });
      const f = path.join(repo.cwd, "f.txt");
      const g = path.join(repo.cwd, "g.txt");
      const staged = await stageOwnershipOperation(state.ctx, request(state, [
        writeDelta(repo, "f.txt", Buffer.from("f-before\n"), Buffer.from("f-after\n")),
        writeDelta(repo, "g.txt", Buffer.from("g-before\n"), Buffer.from("g-after\n")),
      ]));

      const firstCounts = await countWritesTo([f, g], async () => {
        const failure = await recoveryFailure(resumeOwnershipOperation(state.ctx, {
          operationId: staged.operationId, command: staged.command, args: staged.args,
        }));
        const detail = recoveryDetailSchema.parse(failure.detail);
        assert.deepEqual(detail.completedPaths, ["f.txt"]);
        assert.deepEqual(detail.pendingPaths, ["g.txt"]);
      }, g);
      assert.equal(firstCounts.get(path.resolve(f)), 1);
      assert.equal(firstCounts.get(path.resolve(g)), 1);
      assert.equal(readOwnershipOperation(state.ctx)?.operationId, staged.operationId);
      assert.deepEqual(fs.readFileSync(f), Buffer.from("f-after\n"));

      const retryCounts = await countWritesTo([f, g], async () => {
        await resumeOwnershipOperation(state.ctx, {
          operationId: staged.operationId, command: staged.command, args: staged.args,
        });
      });
      assert.equal(retryCounts.get(path.resolve(f)), 0);
      assert.equal(retryCounts.get(path.resolve(g)), 1);
      assert.equal(readOwnershipOperation(state.ctx), null);
      assert.deepEqual(fs.readFileSync(g), Buffer.from("g-after\n"));
    } finally {
      repo.destroy();
    }
  });

  it("refuses a recorded command or argument mismatch before effects", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "before\n", "seed"]] });
    try {
      const state = fixture(repo, { "f.txt": ["A"] });
      const before = Buffer.from("before\n");
      const staged = await stageOwnershipOperation(state.ctx,
        request(state, [writeDelta(repo, "f.txt", before, Buffer.from("after\n"))]));

      await recoveryFailure(resumeOwnershipOperation(state.ctx, {
        operationId: staged.operationId, command: "submit", args: ["-c", "A"],
      }));
      assert.deepEqual(fs.readFileSync(path.join(repo.cwd, "f.txt")), before);
      assert.equal(readOwnershipOperation(state.ctx)?.operationId, staged.operationId);
    } finally {
      repo.destroy();
    }
  });

  it("preflights every recorded ref before writing any worktree target", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "before\n", "seed"]] });
    try {
      const state = fixture(repo, { "f.txt": ["A"] });
      const before = Buffer.from("before\n");
      const head = readHeadDirect(repo.cwd).sha!;
      const staged = await stageOwnershipOperation(state.ctx, request(state, [
        writeDelta(repo, "f.txt", before, Buffer.from("after\n")),
      ], {
        refs: [{
          kind: "ref", name: "refs/heads/operation-target", before: null, after: "a".repeat(40),
        }],
      }));
      repo.runGit(["update-ref", "refs/heads/operation-target", head]);

      await recoveryFailure(resumeOwnershipOperation(state.ctx, {
        operationId: staged.operationId, command: staged.command, args: staged.args,
      }));
      assert.deepEqual(fs.readFileSync(path.join(repo.cwd, "f.txt")), before);
      assert.equal(readOwnershipOperation(state.ctx)?.operationId, staged.operationId);
    } finally {
      repo.destroy();
    }
  });

  it("preserves a staged transition and refuses pending metadata drift", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "before\n", "seed"]] });
    try {
      const state = fixture(repo, { "f.txt": ["A"] });
      const before = Buffer.from("before\n");
      const staged = await stageOwnershipOperation(state.ctx,
        request(state, [writeDelta(repo, "f.txt", before, Buffer.from("after\n"))]));
      const changed = parsePendingV3(JSON.parse(fs.readFileSync(state.pendingFile, "utf8")), state.pendingFile);
      changed.changelists.A!.description = "concurrent metadata change";
      writeJsonAtomic(state.pendingFile, changed);

      await recoveryFailure(resumeOwnershipOperation(state.ctx, {
        operationId: staged.operationId, command: staged.command, args: staged.args,
      }));
      const preserved = parsePendingV3(JSON.parse(fs.readFileSync(state.pendingFile, "utf8")), state.pendingFile);
      assert.equal(preserved.changelists.A?.description, "concurrent metadata change");
      assert.equal(preserved.transition?.operationId, staged.operationId);
      assert.deepEqual(fs.readFileSync(path.join(repo.cwd, "f.txt")), before);
    } finally {
      repo.destroy();
    }
  });

  it("refuses indexed transitions before effects when no verified index refresher is supplied", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "before\n", "seed"]] });
    try {
      const state = fixture(repo, { "f.txt": ["A"] });
      const before = Buffer.from("before\n");
      const staged = await stageOwnershipOperation(state.ctx, request(state, [
        writeDelta(repo, "f.txt", before, Buffer.from("after\n"), { before: ["A"], after: ["A"] }, {
          index: { before: [], after: [{ mode: "100644", oid: "a".repeat(40), stage: 0 }] },
        }),
      ]));

      const failure = await recoveryFailure(resumeOwnershipOperation(state.ctx, {
        operationId: staged.operationId, command: staged.command, args: staged.args,
      }));
      assert.match(String(failure.message), /index/i);
      assert.deepEqual(fs.readFileSync(path.join(repo.cwd, "f.txt")), before);
      assert.equal(readOwnershipOperation(state.ctx)?.operationId, staged.operationId);
    } finally {
      repo.destroy();
    }
  });

  it("installs the recorded submitted checkpoint without replacing later editor bytes", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "before\n", "seed"]] });
    try {
      const state = fixture(repo, { "f.txt": ["A"] });
      const file = path.join(repo.cwd, "f.txt");
      const before = Buffer.from("before\n");
      const submitted = Buffer.from("submitted\n");
      const oldHead = readHeadDirect(repo.cwd).sha!;
      repo.writeFile("f.txt", submitted.toString("utf8"));
      repo.runGit(["add", "f.txt"]);
      repo.runGit(["commit", "-qm", "prepared submit"]);
      const afterCommit = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      repo.runGit(["update-ref", "refs/heads/main", oldHead, afterCommit]);
      repo.writeFile("f.txt", before.toString("utf8"));
      const blob = repo.runGit(["rev-parse", `${afterCommit}:f.txt`]).stdout.trim();
      const checkpoint = textCheckpoint(afterCommit, blob, submitted);

      const staged = await stageOwnershipOperation(state.ctx, request(state, [
        writeDelta(repo, "f.txt", before, submitted, { before: ["A"], after: [] }, {
          afterCheckpoint: checkpoint,
        }),
      ], {
        command: "submit",
        refs: [{ kind: "ref", name: "refs/heads/main", before: oldHead, after: afterCommit }],
      }));

      repo.runGit(["update-ref", "refs/heads/main", afterCommit, oldHead]);
      const laterEditorBytes = Buffer.from("later editor bytes\n");
      fs.writeFileSync(file, laterEditorBytes);
      const result = await resumeOwnershipOperation(state.ctx, {
        operationId: staged.operationId, command: staged.command, args: staged.args,
      });

      assert.equal(result.commit, afterCommit);
      assert.deepEqual(fs.readFileSync(file), laterEditorBytes);
      const installed = parsePendingV3(JSON.parse(fs.readFileSync(state.pendingFile, "utf8")), state.pendingFile);
      assert.deepEqual(installed.ownership?.["//repo/f.txt"], checkpoint);
      assert.equal(installed.transition, undefined);
    } finally {
      repo.destroy();
    }
  });

  it("uses recorded after-file and changelist metadata to open a previously unopened path", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "before\n", "seed"]] });
    try {
      const state = fixture(repo);
      const before = Buffer.from("before\n");
      const after = Buffer.from("after\n");
      const openedFile = {
        ...opened(repo, "f.txt"),
        openedAt: "recorded-open-time",
      };
      const head = readHeadDirect(repo.cwd);
      const blob = repo.runGit(["rev-parse", "HEAD:f.txt"]).stdout.trim();
      const checkpoint = createOwnershipCheckpoint({
        kind: "text",
        baseIdentity: { commit: head.sha!, blob, digest: digest(before) },
        base: before.toString("base64"),
        work: after.toString("base64"),
        regions: [{ id: "B-edit", kind: "edit", cl: "B", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 }],
      });
      const staged = await stageOwnershipOperation(state.ctx, request(state, [
        writeDelta(repo, "f.txt", before, after, { before: [], after: ["B"] }, {
          afterCheckpoint: checkpoint,
          afterFile: openedFile,
        }),
      ], {
        operation: {
          afterChangelists: {
            B: { description: "recorded B", createdAt: "recorded-create", updatedAt: "recorded-update" },
          },
        },
      }));

      await resumeOwnershipOperation(state.ctx, {
        operationId: staged.operationId, command: staged.command, args: staged.args,
      });
      const installed = parsePendingV3(JSON.parse(fs.readFileSync(state.pendingFile, "utf8")), state.pendingFile);
      assert.equal(installed.changelists.B?.description, "recorded B");
      assert.deepEqual(installed.changelists.B?.files, [openedFile]);
      assert.deepEqual(installed.ownership?.["//repo/f.txt"], checkpoint);
    } finally {
      repo.destroy();
    }
  });
});
