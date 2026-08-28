import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { SodaError } from "../../src/errors.js";
import {
  assertCurrentPersistentStoreById,
  inspectPersistentStore,
  migratePersistentStore,
} from "../../src/workspace/persistentStores.js";
import {
  conflictsPath,
  resolutionCachePath,
  streamsPath,
} from "../../src/workspace/paths.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

function tmpWorkspace(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-schema-registry-migrations-")));
}

function assertDoctorFixError<TUnparsed>(error: TUnparsed, expectedStore: string): void {
  assert.ok(error instanceof SodaError, `${expectedStore} should raise a SodaError`);
  assert.match(error.sdMessage, /legacy schema/i, `${expectedStore} should report a legacy schema problem`);
  assert.ok(isRuntimeString(error.hint) && /sd doctor fix/i.test(error.hint), `${expectedStore} should point at doctor fix`);
}

describe("persistent state registry migrations", () => {
  it("doctor fix migrates legacy streams conflicts and resolution cache", () => {
    const workspaceDir = tmpWorkspace();
    const wtName = "main";
    try {
      const streamFile = streamsPath(workspaceDir);
      fs.writeFileSync(
        streamFile,
        JSON.stringify(
          {
            version: 2,
            streams: {
              default: {
                name: "default",
                createdAt: "2024-01-01T00:00:00.000Z",
              },
              feature: {
                name: "feature",
                createdAt: "2024-01-02T00:00:00.000Z",
                tip: "deadbeef",
                remote: "origin",
                remoteBranch: "main",
              },
            },
            bindings: {
              main: "feature",
            },
          },
          null,
          2,
        ),
        "utf8",
      );

      const conflictFile = conflictsPath(workspaceDir, wtName);
      fs.mkdirSync(path.dirname(conflictFile), { recursive: true });
      fs.writeFileSync(
        conflictFile,
        JSON.stringify(
          {
            version: 1,
            conflicts: [
              {
                path: "legacy.txt",
                cls: ["default"],
                base: "Yg==",
                ours: "bw==",
                theirs: "dA==",
                createdAt: "2024-01-01T00:00:00.000Z",
              },
            ],
          },
          null,
          2,
        ),
        "utf8",
      );

      const cacheFile = resolutionCachePath(workspaceDir);
      fs.writeFileSync(
        cacheFile,
        JSON.stringify(
          {
            version: 1,
            entries: {
              legacyhash: {
                resolution: Buffer.from("keep\n").toString("base64"),
                mode: "100644",
                provenance: "take-worktree",
                recordedAt: "2024-01-01T00:00:00.000Z",
              },
            },
          },
          null,
          2,
        ),
        "utf8",
      );

      assert.throws(
        () => assertCurrentPersistentStoreById("workspace-streams", { workspaceDir, wtName }),
        <TUnparsed>(error: TUnparsed) => {
          assertDoctorFixError(error, "workspace-streams");
          return true;
        },
      );
      assert.throws(
        () => assertCurrentPersistentStoreById("worktree-conflicts", { workspaceDir, wtName }),
        <TUnparsed>(error: TUnparsed) => {
          assertDoctorFixError(error, "worktree-conflicts");
          return true;
        },
      );
      assert.throws(
        () => assertCurrentPersistentStoreById("workspace-resolution-cache", { workspaceDir }),
        <TUnparsed>(error: TUnparsed) => {
          assertDoctorFixError(error, "workspace-resolution-cache");
          return true;
        },
      );

      const streamMigration = migratePersistentStore("workspace-streams", { workspaceDir, wtName });
      const conflictMigration = migratePersistentStore("worktree-conflicts", { workspaceDir, wtName });
      const resolutionMigration = migratePersistentStore("workspace-resolution-cache", { workspaceDir });

      assert.ok(streamMigration?.changed, "streams migration should be recorded");
      assert.ok(conflictMigration?.changed, "conflicts migration should be recorded");
      assert.ok(resolutionMigration?.changed, "resolution cache migration should be recorded");

      assert.equal(inspectPersistentStore("workspace-streams", { workspaceDir, wtName }).status, "current");
      assert.equal(inspectPersistentStore("worktree-conflicts", { workspaceDir, wtName }).status, "current");
      assert.equal(inspectPersistentStore("workspace-resolution-cache", { workspaceDir }).status, "current");

      const migratedStreams = /* SAFETY: asserted as { schemaVersion: number; streams: Record<string, { tip?: string; remote?: string; remoteBranch?: string }>; current: Record<string, string> }. */ JSON.parse(fs.readFileSync(streamFile, "utf8")) as { schemaVersion: number; streams: Record<string, { tip?: string; remote?: string; remoteBranch?: string }>; current: Record<string, string> };
      assert.equal(migratedStreams.schemaVersion, 4);
      assert.equal(migratedStreams.streams.feature.tip, "deadbeef");
      assert.equal(migratedStreams.streams.feature.remote, "origin");
      assert.equal(migratedStreams.streams.feature.remoteBranch, "main");
      assert.equal(migratedStreams.current.main, "feature");

      const migratedConflicts = /* SAFETY: asserted as { version: number; conflicts: Array<{ path: string; cls: string[] }> }. */ JSON.parse(fs.readFileSync(conflictFile, "utf8")) as { version: number; conflicts: Array<{ path: string; cls: string[] }> };
      assert.equal(migratedConflicts.version, 3);
      assert.equal(migratedConflicts.conflicts[0].path, "legacy.txt");
      assert.deepEqual(migratedConflicts.conflicts[0].cls, ["default"]);

      const migratedCache = /* SAFETY: asserted as { version: number; entries: Record<string, { provenance: string }> }. */ JSON.parse(fs.readFileSync(cacheFile, "utf8")) as { version: number; entries: Record<string, { provenance: string }> };
      assert.equal(migratedCache.version, 2);
      assert.equal(migratedCache.entries["file:legacyhash"]?.provenance, "take-worktree");
      assert.equal(migratedCache.entries.legacyhash, undefined);

      assert.doesNotThrow(() => assertCurrentPersistentStoreById("workspace-streams", { workspaceDir, wtName }));
      assert.doesNotThrow(() => assertCurrentPersistentStoreById("worktree-conflicts", { workspaceDir, wtName }));
      assert.doesNotThrow(() => assertCurrentPersistentStoreById("workspace-resolution-cache", { workspaceDir }));
    } finally {
      fs.rmSync(workspaceDir, { recursive: true, force: true });
    }
  });
});
