import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { runChecks } from "../../src/commands/doctor.js";
import { pendingPath } from "../../src/workspace/paths.js";
import { testGitBackend } from "../support/testBackend.js";
import type { JsonObject } from "../../src/domain/json.js";

function createFixture() {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-schema-pending-migration-")));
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

describe("pending state schema migration", () => {
  it("doctor fix migrates legacy pending state", async () => {
    const fixture = createFixture();
    try {
      const pendingFile = pendingPath(fixture.workspaceDir, "main");
      fs.mkdirSync(path.dirname(pendingFile), { recursive: true });
      fs.writeFileSync(
        pendingFile,
        JSON.stringify({
          version: 1,
          changelists: {
            default: {
              description: "<created by soda; use 'sd change' to add description>",
              files: [],
              createdAt: new Date(0).toISOString(),
              updatedAt: new Date(0).toISOString(),
            },
          },
        }, null, 2),
        "utf8",
      );

      const checks = await runChecks(
        { workingDir: fixture.repo, host: createHost(fixture.home) },
        true,
        undefined,
        ["persistent-state-schema"],
      );
      const schemaCheck = checks.find((entry) => entry.name === "persistent-state-schema");
      assert.ok(schemaCheck, "persistent-state-schema check is present");
      assert.equal(schemaCheck!.ok, true);
      const pendingRecord = (schemaCheck!.records ?? []).find((record) => record.issueKind === "worktree-pending");
      assert.ok(pendingRecord, "legacy pending state is handled by doctor fix");
      assert.equal(pendingRecord!.ok, true);
      assert.equal(pendingRecord!.action, "migrated");

      const migrated = /* SAFETY: asserted as { version: number; chunkOwnership?: JsonObject }. */ JSON.parse(fs.readFileSync(pendingFile, "utf8")) as { version: number; chunkOwnership?: JsonObject };
      assert.equal(migrated.version, 2);
      assert.deepEqual(migrated.chunkOwnership, {});
    } finally {
      fs.rmSync(fixture.root, { recursive: true, force: true });
    }
  });
});
