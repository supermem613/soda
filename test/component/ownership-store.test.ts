import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import path from "node:path";
import { describe, it, mock } from "node:test";
import { createOwnershipCheckpoint } from "../../src/chunks/checkpoint.js";
import { projectCheckpointOwnership, resolveCheckpointOwnership } from "../../src/chunks/ownership.js";
import { assignTextOwnership, readTextOwnershipSnapshot } from "../../src/chunks/store.js";
import { readArchive } from "../../src/pack/zip.js";
import { fs, getHostFs } from "../../src/platform/hostFs.js";
import { pendingPath } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

function fixture(repo: TestRepo) {
  const ctx = { repoRoot: repo.cwd, workspaceDir: path.join(repo.cwd, ".sd"), wtName: "main", homeDir: repo.home };
  const file = { workspacePath: path.join(repo.cwd, "f.txt"), depotPath: "//repo/f.txt",
    action: "edit", type: "text", haveRev: "head", openedAt: "" };
  const changelist = { description: "original A", files: [file], createdAt: "", updatedAt: "" };
  const pending = { version: 3, changelists: { default: { ...changelist, files: [] }, A: changelist } };
  const pendingFile = pendingPath(ctx.workspaceDir, ctx.wtName);
  fs.mkdirSync(path.dirname(pendingFile), { recursive: true });
  fs.writeFileSync(pendingFile, JSON.stringify(pending));
  fs.writeFileSync(file.workspacePath, "B\n");
  return { ctx, file, pendingFile, pending };
}

function unresolvedFixture(repo: TestRepo) {
  const setup = fixture(repo);
  const { ctx, file, pendingFile, pending } = setup;
  const current = readTextOwnershipSnapshot(ctx, file.depotPath);
  const previous = createOwnershipCheckpoint({
    kind: "text", baseIdentity: current.input.baseIdentity, base: current.input.base.toString("base64"),
    work: Buffer.from("A\n2\nB\nC\n5\n").toString("base64"),
    regions: [
      { id: "a", kind: "edit", cl: "A", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 },
      { id: "k2", kind: "keep", baseStart: 1, baseLines: 1, workStart: 1, workLines: 1 },
      { id: "b", kind: "edit", cl: "B", baseStart: 2, baseLines: 1, workStart: 2, workLines: 1 },
      { id: "c", kind: "edit", cl: "C", baseStart: 3, baseLines: 1, workStart: 3, workLines: 1 },
      { id: "k5", kind: "keep", baseStart: 4, baseLines: 1, workStart: 4, workLines: 1 },
    ],
  });
  const original = { ...pending, ownership: { [file.depotPath]: previous } };
  fs.writeFileSync(pendingFile, JSON.stringify(original));
  fs.writeFileSync(file.workspacePath, "A\n2\nBC\n5\n");
  return { ...setup, original, previous };
}

describe("text ownership store", () => {
  it("captures exact pending, Git base and work identities without changing state", () => {
    const repo = new TestRepo({ seed: [["f.txt", "b\n", "seed"]] });
    try {
      const { ctx, file, pendingFile, pending } = fixture(repo);
      const before = fs.readFileSync(pendingFile);
      const snapshot = readTextOwnershipSnapshot(ctx, file.depotPath);
      assert.deepEqual(snapshot.pending, pending);
      assert.deepEqual(snapshot.input.base, Buffer.from("b\n"));
      assert.deepEqual(snapshot.input.work, Buffer.from("B\n"));
      assert.deepEqual(snapshot.input.basis, { kind: "whole-file", cl: "A" });
      assert.equal(snapshot.input.pendingRevision, createHash("sha256").update(before).digest("hex"));
      assert.equal(snapshot.input.baseIdentity.blob, createHash("sha1").update("blob 2\0b\n").digest("hex"));
      assert.deepEqual(fs.readFileSync(pendingFile), before);
      assert.equal(fs.readFileSync(file.workspacePath, "utf8"), "B\n");
    } finally {
      repo.destroy();
    }
  });

  it("keeps the existing unsupported-file guard on region ownership", () => {
    const repo = new TestRepo({ seed: [["f.txt", "b\n", "seed"]] });
    try {
      const { ctx, file, pendingFile, pending } = fixture(repo);
      pending.changelists.A.files[0].type = "binary";
      fs.writeFileSync(pendingFile, JSON.stringify(pending));
      assert.throws(() => readTextOwnershipSnapshot(ctx, file.depotPath), { code: "CHUNK_UNSUPPORTED_FILE" });
    } finally {
      repo.destroy();
    }
  });

  it("reports the recorded recovery operation before resolving current file ownership", () => {
    const repo = new TestRepo({ seed: [["f.txt", "b\n", "seed"]] });
    try {
      const { ctx, file, pendingFile, pending } = fixture(repo);
      fs.writeFileSync(pendingFile, JSON.stringify({ ...pending, transition: {
        version: 1, operationId: "interrupted-submit", command: "submit", args: ["-c", "A"],
        sourcePending: "1".repeat(64), stagedPending: "2".repeat(64),
        head: { sha: "a".repeat(40), ref: "refs/heads/main" }, refs: [], files: [],
      } }));
      assert.throws(() => readTextOwnershipSnapshot(ctx, file.depotPath), {
        code: "OWNERSHIP_RECOVERY_REQUIRED",
        detail: { code: "OWNERSHIP_RECOVERY_REQUIRED", operationId: "interrupted-submit",
          command: "submit", args: ["-c", "A"] },
      });
    } finally {
      repo.destroy();
    }
  });

  it("commits move and unassign metadata while preserving both outside owners and all work bytes", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "seed"]] });
    try {
      const { ctx, file } = fixture(repo);
      const work = Buffer.from("A\n2\nB\n4\nC\n");
      fs.writeFileSync(file.workspacePath, work);
      const first = resolveCheckpointOwnership(readTextOwnershipSnapshot(ctx, file.depotPath).input);
      await assignTextOwnership(ctx, file.depotPath, {
        sourceToken: first.sourceToken, selector: { kind: "range", start: 3, end: 3 }, cl: "B",
      });
      const afterMove = readTextOwnershipSnapshot(ctx, file.depotPath);
      const moved = resolveCheckpointOwnership(afterMove.input);
      assert.deepEqual(projectCheckpointOwnership(moved, "A", "include"), Buffer.from("A\n2\n3\n4\nC\n"));
      assert.deepEqual(projectCheckpointOwnership(moved, "B", "include"), Buffer.from("1\n2\nB\n4\n5\n"));
      await assignTextOwnership(ctx, file.depotPath, {
        sourceToken: moved.sourceToken, selector: { kind: "range", start: 3, end: 3 }, cl: "default",
      });
      const afterUnassign = readTextOwnershipSnapshot(ctx, file.depotPath);
      const unassigned = resolveCheckpointOwnership(afterUnassign.input);
      assert.deepEqual(projectCheckpointOwnership(unassigned, "A", "include"), Buffer.from("A\n2\n3\n4\nC\n"));
      assert.deepEqual(projectCheckpointOwnership(unassigned, "default", "include"), Buffer.from("1\n2\nB\n4\n5\n"));
      assert.equal(afterUnassign.pending.changelists.A.description, "original A");
      assert.deepEqual(fs.readFileSync(file.workspacePath), work);
    } finally {
      repo.destroy();
    }
  });

  it("publishes disjoint ownership with verified original evidence and both unresolved owner memberships", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "seed"]] });
    try {
      const { ctx, file, previous } = unresolvedFixture(repo);
      const before = resolveCheckpointOwnership(readTextOwnershipSnapshot(ctx, file.depotPath).input);
      const committed = await assignTextOwnership(ctx, file.depotPath, {
        sourceToken: before.sourceToken, selector: { kind: "range", start: 1, end: 1 }, cl: "D",
      });
      assert.equal(committed.status, "committed");
      const after = readTextOwnershipSnapshot(ctx, file.depotPath);
      const resolution = resolveCheckpointOwnership(after.input);
      assert.deepEqual(projectCheckpointOwnership(resolution, "D", "include"), Buffer.from("A\n2\n3\n4\n5\n"));
      assert.deepEqual(Object.entries(after.pending.changelists).filter(([, cl]) =>
        cl.files.some((entry) => entry.depotPath === file.depotPath)).map(([cl]) => cl).sort(), ["B", "C", "D"]);
      const checkpoint = after.pending.ownership?.[file.depotPath];
      assert.ok(checkpoint?.kind === "text" && checkpoint.archive !== undefined);
      const unresolved = checkpoint.regions.filter((region) => region.kind === "unresolved");
      assert.deepEqual(unresolved.flatMap((region) => region.claims.map((claim) => claim.cl)).sort(), ["B", "C"]);
      const archive = await readArchive(path.join(ctx.workspaceDir, ...checkpoint.archive.split("/")));
      const evidence = archive.get("ownership.json");
      assert.ok(evidence);
      assert.deepEqual(JSON.parse(evidence.toString("utf8")), { checkpoints: { [file.depotPath]: previous } });
      assert.equal(fs.readFileSync(file.workspacePath, "utf8"), "A\n2\nBC\n5\n");
    } finally {
      repo.destroy();
    }
  });

  for (const drift of ["pending", "work"]) {
    it(`preserves newer ${drift} state that appears after archival and refuses the stale assignment`, async () => {
      const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "seed"]] });
      try {
        const { ctx, file, pendingFile, original } = unresolvedFixture(repo);
        const before = resolveCheckpointOwnership(readTextOwnershipSnapshot(ctx, file.depotPath).input);
        const newer = structuredClone(original);
        newer.changelists.A.description = "newer description";
        const rename = getHostFs().renameSync.bind(getHostFs());
        const hook = mock.method(getHostFs(), "renameSync", (...args: Parameters<typeof rename>) => {
          rename(...args);
          if (/[\\/]ownership-[0-9a-f]{64}\.dpk$/.test(String(args[1]))) {
            if (drift === "pending") {
              fs.writeFileSync(pendingFile, JSON.stringify(newer));
            } else {
              fs.writeFileSync(file.workspacePath, "new A\n2\nBC\n5\n");
            }
          }
        });
        try {
          await assert.rejects(assignTextOwnership(ctx, file.depotPath, {
            sourceToken: before.sourceToken, selector: { kind: "range", start: 1, end: 1 }, cl: "D",
          }), { code: "OWNERSHIP_CHANGED" });
          assert.deepEqual(JSON.parse(fs.readFileSync(pendingFile, "utf8")), drift === "pending" ? newer : original);
          assert.equal(fs.readFileSync(file.workspacePath, "utf8"), drift === "work" ? "new A\n2\nBC\n5\n" : "A\n2\nBC\n5\n");
        } finally {
          hook.mock.restore();
        }
      } finally {
        repo.destroy();
      }
    });
  }
});
