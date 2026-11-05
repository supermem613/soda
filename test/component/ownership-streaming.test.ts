import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import path from "node:path";
import { describe, it, type TestContext } from "node:test";
import { ownershipWorkDigest } from "../../src/chunks/workDigest.js";
import {
  ownershipPendingRevision,
  readOwnershipOperation,
  resumeOwnershipOperation,
  stageOwnershipOperation,
} from "../../src/chunks/operation.js";
import type { OwnershipTransitionPreparation } from "../../src/chunks/transition.js";
import type { OpenedFile, PendingStateV3 } from "../../src/domain/types.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";
import { readHeadDirect } from "../../src/git/head.js";
import { fs, getHostFs } from "../../src/platform/hostFs.js";
import { pendingPath } from "../../src/workspace/paths.js";
import { installRunnerGitBackend } from "../support/testBackend.js";

const digest = (bytes: Buffer) => createHash("sha256").update(bytes).digest("hex");

installRunnerGitBackend("memory");
const { TestRepo } = await import("./harness.js");

const STAMP = "2026-01-01T00:00:00.000Z";

function opened(repo: InstanceType<typeof TestRepo>, rel: string): OpenedFile {
  return {
    workspacePath: path.join(repo.cwd, rel),
    depotPath: `//repo/${rel.replaceAll("\\", "/")}`,
    action: "edit",
    type: "binary",
    haveRev: "head",
    openedAt: STAMP,
    auto: false,
  };
}

function fixture(repo: InstanceType<typeof TestRepo>, rel: string) {
  const ctx = { repoRoot: repo.cwd, workspaceDir: path.join(repo.cwd, ".sd"), wtName: "main" };
  const pending: PendingStateV3 = {
    version: 3,
    changelists: {
      A: { description: "A", files: [opened(repo, rel)], createdAt: STAMP, updatedAt: STAMP },
    },
  };
  const file = pendingPath(ctx.workspaceDir, ctx.wtName);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, JSON.stringify(pending));
  return { ctx, pending, pendingFile: file };
}

function request(
  state: ReturnType<typeof fixture>,
  rel: string,
  workDigest: string | null,
): OwnershipTransitionPreparation {
  const head = readHeadDirect(state.ctx.repoRoot);
  return {
    operationId: "stream-observation",
    command: "submit",
    args: ["-c", "A"],
    sourcePending: digest(fs.readFileSync(state.pendingFile)),
    stagedPending: ownershipPendingRevision(state.pending),
    head: { sha: head.sha, ref: head.ref },
    refs: [],
    files: [{
      path: rel,
      depotPath: `//repo/${rel}`,
      beforeCheckpoint: null,
      afterCheckpoint: null,
      beforeOwners: ["A"],
      afterOwners: ["A"],
      workDigest,
    }],
  };
}

async function withoutTargetReads(context: TestContext, targets: string[], run: () => Promise<void>): Promise<void> {
  const host = getHostFs();
  const original = host.readFileSync;
  const targetSet = new Set(targets.map((target) => path.resolve(target)));
  const mockedRead = context.mock.method(host, "readFileSync", (...args: Parameters<typeof host.readFileSync>) => {
    const target = args[0];
    if (isRuntimeString(target) && targetSet.has(path.resolve(target))) {
      throw new Error(`full target read forbidden: ${target}`);
    }
    return original(...args);
  });
  try {
    await run();
  } finally {
    mockedRead.mock.restore();
  }
}

describe("streamed ownership work observations", () => {
  it("honors the string encoding overload for memory-backed streams", async () => {
    const repo = new TestRepo({ seed: [["encoded.txt", "hello", "seed"]] });
    try {
      const chunks: string[] = [];
      for await (const chunk of fs.createReadStream(path.join(repo.cwd, "encoded.txt"), "base64")) {
        chunks.push(String(chunk));
      }
      assert.equal(chunks.join(""), "aGVsbG8=");
    } finally {
      repo.destroy();
    }
  });

  it("hashes binary and empty files exactly and returns null only for an absent path", async (context) => {
    const repo = new TestRepo({ seed: [["binary.bin", "", "binary"], ["empty.bin", "", "empty"]] });
    try {
      const binary = Buffer.alloc(256 * 1024 + 19);
      for (let index = 0; index < binary.length; index += 1) {
        binary[index] = (index * 73 + 19) & 0xff;
      }
      repo.writeBytes("binary.bin", binary);
      const binaryPath = path.join(repo.cwd, "binary.bin");
      const emptyPath = path.join(repo.cwd, "empty.bin");
      const missingPath = path.join(repo.cwd, "missing.bin");

      await withoutTargetReads(context, [binaryPath, emptyPath], async () => {
        assert.equal(await ownershipWorkDigest(binaryPath), digest(binary));
        assert.equal(await ownershipWorkDigest(emptyPath), digest(Buffer.alloc(0)));
        assert.equal(await ownershipWorkDigest(missingPath), null);
      });
    } finally {
      repo.destroy();
    }
  });

  it("stages and replays a digest-only observation without reading the whole target", async (context) => {
    const before = Buffer.from([0, 0xff, 0x41, 0x00, 0x80, 0x0a]);
    const repo = new TestRepo({ seed: [["f.bin", before.toString("latin1"), "seed"]] });
    try {
      repo.writeBytes("f.bin", before);
      const state = fixture(repo, "f.bin");
      const target = path.join(repo.cwd, "f.bin");

      await withoutTargetReads(context, [target], async () => {
        const staged = await stageOwnershipOperation(state.ctx, request(state, "f.bin", digest(before)));
        assert.equal(readOwnershipOperation(state.ctx)?.operationId, staged.operationId);
        const result = await resumeOwnershipOperation(state.ctx, {
          operationId: staged.operationId,
          command: staged.command,
          args: staged.args,
        });
        assert.deepEqual(result, { status: "completed", operationId: staged.operationId, commit: null });
      });

      assert.deepEqual(repo.readBytes("f.bin"), before);
      assert.equal(readOwnershipOperation(state.ctx), null);
    } finally {
      repo.destroy();
    }
  });

  it("rejects a wrong staged digest without changing pending metadata or work", async () => {
    const before = Buffer.from("before\n");
    const repo = new TestRepo({ seed: [["f.bin", "before\n", "seed"]] });
    try {
      const state = fixture(repo, "f.bin");
      const pendingBefore = fs.readFileSync(state.pendingFile);
      await assert.rejects(stageOwnershipOperation(
        state.ctx,
        request(state, "f.bin", digest(Buffer.from("wrong\n"))),
      ), { code: "OWNERSHIP_CHANGED" });

      assert.deepEqual(fs.readFileSync(state.pendingFile), pendingBefore);
      assert.deepEqual(repo.readBytes("f.bin"), before);
      assert.equal(readOwnershipOperation(state.ctx), null);
    } finally {
      repo.destroy();
    }
  });

  it("rejects changed work on replay and preserves the staged transition and changed bytes", async () => {
    const before = Buffer.from("before\n");
    const changed = Buffer.from("changed after staging\n");
    const repo = new TestRepo({ seed: [["f.bin", "before\n", "seed"]] });
    try {
      const state = fixture(repo, "f.bin");
      const staged = await stageOwnershipOperation(state.ctx, request(state, "f.bin", digest(before)));
      const pendingAtStage = fs.readFileSync(state.pendingFile);
      repo.writeBytes("f.bin", changed);

      await assert.rejects(resumeOwnershipOperation(state.ctx, {
        operationId: staged.operationId,
        command: staged.command,
        args: staged.args,
      }), { code: "OWNERSHIP_RECOVERY_REQUIRED" });

      assert.deepEqual(fs.readFileSync(state.pendingFile), pendingAtStage);
      assert.deepEqual(repo.readBytes("f.bin"), changed);
      assert.equal(readOwnershipOperation(state.ctx)?.operationId, staged.operationId);
    } finally {
      repo.destroy();
    }
  });
});
