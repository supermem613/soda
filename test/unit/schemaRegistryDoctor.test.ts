import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createHash } from "node:crypto";
import { createOwnershipCheckpoint } from "../../src/chunks/checkpoint.js";
import { runChecks } from "../../src/commands/doctor.js";
import { assertCurrentPersistentStoreById } from "../../src/workspace/persistentStores.js";
import { conflictsPath, pendingPath } from "../../src/workspace/paths.js";
import { testGitBackend } from "../support/testBackend.js";

function createFixture() {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-schema-doctor-")));
  const repo = path.join(root, "repo");
  const home = path.join(root, "home");
  fs.mkdirSync(repo, { recursive: true });
  fs.mkdirSync(home, { recursive: true });
  testGitBackend.run(["init"], { cwd: repo });
  return { root, repo, home, workspaceDir: path.join(repo, ".sd") };
}

function createHost(home: string) {
  return {
    out: () => {},
    err: () => {},
    setExitCode: () => {},
    exit: (code: number) => {
      throw new Error(`unexpected exit ${code}`);
    },
    exitCode: () => 0,
    homeDir: () => home,
  };
}

function isDoctorFixError<TUnparsed>(err: TUnparsed): boolean {
  return err instanceof Error
    && /legacy schema state|legacy schema version/i.test(err.message)
    && "hint" in err
    && /sd doctor fix/.test(String((/* SAFETY: asserted as { hint?: unknown }. */ err as { hint?: unknown }).hint));
}

describe("persistent state doctor inspection", () => {
  it("doctor reports legacy registered state without mutating", async () => {
    const fixture = createFixture();
    try {
      const conflictFile = conflictsPath(fixture.workspaceDir, "main");
      fs.mkdirSync(path.dirname(conflictFile), { recursive: true });
      fs.writeFileSync(
        conflictFile,
        JSON.stringify({ version: 1, conflicts: [{ path: "legacy.txt", cls: ["default"], base: "Yg==", ours: "bw==", theirs: "dA==", createdAt: "t" }] }, null, 2),
        "utf8",
      );
      const before = fs.readFileSync(conflictFile, "utf8");

      const checks = await runChecks({ workingDir: fixture.repo, host: createHost(fixture.home) }, false);
      const schemaCheck = checks.find((entry) => entry.name === "persistent-state-schema");
      assert.ok(schemaCheck, "persistent-state-schema check is present");
      assert.equal(schemaCheck!.ok, false);
      const conflictRecord = (schemaCheck!.records ?? []).find((record) => record.path === conflictFile);
      assert.ok(conflictRecord, "legacy conflicts store is reported");
      assert.match(String(conflictRecord!.detail), /legacy/i);

      const after = fs.readFileSync(conflictFile, "utf8");
      assert.equal(after, before, "inspection must not mutate bytes");

      assert.throws(
        () => assertCurrentPersistentStoreById("worktree-conflicts", { workspaceDir: fixture.workspaceDir, wtName: "main" }),
        isDoctorFixError,
      );
    } finally {
      fs.rmSync(fixture.root, { recursive: true, force: true });
    }
  });

  it("accepts chunk-owned pending state as current", async () => {
    const fixture = createFixture();
    try {
      const pendingFile = pendingPath(fixture.workspaceDir, "main");
      fs.mkdirSync(path.dirname(pendingFile), { recursive: true });
      const base = Buffer.from("base\n");
      const checkpoint = createOwnershipCheckpoint({
        kind: "text",
        baseIdentity: { commit: null, blob: "b".repeat(40), digest: createHash("sha256").update(base).digest("hex") },
        base: base.toString("base64"),
        work: Buffer.from("work\n").toString("base64"),
        regions: [{ id: "owned", kind: "edit", cl: "default", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 }],
      });
      fs.writeFileSync(
        pendingFile,
        JSON.stringify({
          version: 3,
          changelists: {
            default: {
              description: "<created by soda; use 'sd change' to add description>",
              files: [{
                workspacePath: path.join(fixture.repo, "tracked.txt"),
                depotPath: "//depot/tracked.txt",
                action: "edit",
                type: "text",
                haveRev: "b".repeat(40),
                openedAt: new Date(0).toISOString(),
                auto: false,
              }],
              createdAt: new Date(0).toISOString(),
              updatedAt: new Date(0).toISOString(),
            },
          },
          ownership: { "//depot/tracked.txt": checkpoint },
        }, null, 2),
        "utf8",
      );

      const checks = await runChecks({ workingDir: fixture.repo, host: createHost(fixture.home) }, false);
      const schemaCheck = checks.find((entry) => entry.name === "persistent-state-schema");
      assert.ok(schemaCheck, "persistent-state-schema check is present");
      assert.equal(schemaCheck!.ok, true);
      assertCurrentPersistentStoreById("worktree-pending", { workspaceDir: fixture.workspaceDir, wtName: "main" });
    } finally {
      fs.rmSync(fixture.root, { recursive: true, force: true });
    }
  });
});
