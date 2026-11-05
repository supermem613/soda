import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { migratePendingOwnershipStore, runChecks } from "../../src/commands/doctor.js";
import { pendingPath } from "../../src/workspace/paths.js";
import { testGitBackend } from "../support/testBackend.js";
import { readArchive } from "../../src/pack/zip.js";
import { parsePendingV3 } from "../../src/workspace/pending.js";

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
  it("backs up original bytes before resetting all ownership to default", async () => {
    const fixture = createFixture();
    try {
      const file = path.join(fixture.repo, "a.txt");
      fs.writeFileSync(file, "A\n", "utf8");
      const pendingFile = pendingPath(fixture.workspaceDir, "main");
      const assignments = [{ headStart: 0, headLines: 1, cl: "A", sig: "legacy" }];
      const changelists = {
        default: {
          description: "work",
          files: [],
          createdAt: "", updatedAt: "",
        },
        A: {
          description: "named work",
          files: [{ workspacePath: file, depotPath: "//depot/a.txt", action: "edit", type: "text", haveRev: "head", openedAt: "" }],
          createdAt: "", updatedAt: "",
        },
      };
      const before = JSON.stringify({ version: 2, changelists, chunkOwnership: { "//depot/a.txt": assignments } }, null, 2);
      fs.mkdirSync(path.dirname(pendingFile), { recursive: true });
      fs.writeFileSync(pendingFile, before, "utf8");
      const result = await migratePendingOwnershipStore({
        repoRoot: fixture.repo, workspaceDir: fixture.workspaceDir, wtName: "main", homeDir: fixture.home,
      });
      if (!result.archive) {
        assert.fail("migration must return its verified backup archive");
      }
      const archive = await readArchive(result.archive);
      const migrated = parsePendingV3(JSON.parse(fs.readFileSync(pendingFile, "utf8")));
      const pendingEntry = `workspace/${path.relative(fixture.workspaceDir, pendingFile).split(path.sep).join("/")}`;
      assert.deepEqual({
        changed: result.changed,
        path: result.path,
        originalPending: archive.get(pendingEntry)?.toString("utf8"),
        originalWork: archive.get("worktree/a.txt")?.toString("utf8"),
        currentWork: fs.readFileSync(file, "utf8"),
        pending: migrated,
      }, {
        changed: true,
        path: pendingFile,
        originalPending: before,
        originalWork: "A\n",
        currentWork: "A\n",
        pending: {
          version: 3,
          changelists: {
            default: { ...changelists.default, files: changelists.A.files },
            A: { ...changelists.A, files: [] },
          },
        },
      });
    } finally {
      fs.rmSync(fixture.root, { recursive: true, force: true });
    }
  });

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

      const migrated = parsePendingV3(JSON.parse(fs.readFileSync(pendingFile, "utf8")), pendingFile);
      assert.deepEqual(migrated, {
        version: 3,
        changelists: {
          default: {
            description: "<created by soda; use 'sd change' to add description>",
            files: [],
            createdAt: new Date(0).toISOString(),
            updatedAt: new Date(0).toISOString(),
          },
        },
      });
    } finally {
      fs.rmSync(fixture.root, { recursive: true, force: true });
    }
  });
});
