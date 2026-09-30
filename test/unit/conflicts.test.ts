import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { SodaError } from "../../src/errors.js";
import { readConflicts, writeConflictsDirect } from "../../src/workspace/conflicts.js";
import { conflictsPath } from "../../src/workspace/paths.js";
import { migratePersistentStore } from "../../src/workspace/persistentStores.js";

function tmpWorkspace(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-conf-")));
}

describe("conflicts workspace store (versioned)", () => {
  it("defaults to an empty, version-stamped store when absent", () => {
    const dir = tmpWorkspace();
    try {
      const s = readConflicts(dir, "wt");
      assert.equal(s.version, 3);
      assert.deepEqual(s.conflicts, []);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("round-trips a structured carry conflict with all three sides", () => {
    const dir = tmpWorkspace();
    try {
      writeConflictsDirect(dir, "wt", {
        version: 2,
        conflicts: [
          {
            path: "a.txt",
            cls: ["default"],
            base: "YmFzZQ==",
            ours: "b3Vycw==",
            theirs: "dGhlaXJz",
            createdAt: "2026-01-01T00:00:00.000Z",
          },
        ],
      });
      const read = readConflicts(dir, "wt");
      assert.equal(read.version, 3);
      assert.equal(read.conflicts.length, 1);
      assert.equal(read.conflicts[0].path, "a.txt");
      assert.equal(read.conflicts[0].base, "YmFzZQ==");
      assert.equal(read.conflicts[0].ours, "b3Vycw==");
      assert.equal(read.conflicts[0].theirs, "dGhlaXJz");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("round-trips the additive v2 fields (origin, side refs, tripleHash)", () => {
    const dir = tmpWorkspace();
    try {
      writeConflictsDirect(dir, "wt", {
        version: 2,
        conflicts: [
          {
            path: "a.txt",
            cls: ["default"],
            base: "YmFzZQ==",
            ours: "b3Vycw==",
            theirs: "dGhlaXJz",
            createdAt: "t",
            origin: "branch-divergence",
            currentRef: { ref: "feature-a", name: "stream feature-a", kind: "stream", location: "local", current: true, commit: "aaa" },
            otherRef: { ref: "origin/main", name: "origin/main", kind: "remote-branch", location: "remote", current: false, commit: "bbb" },
            tripleHash: "deadbeef",
          },
        ],
      });

      const read = readConflicts(dir, "wt");
      assert.equal(read.conflicts[0].origin, "branch-divergence");
      assert.equal(read.conflicts[0].currentRef?.ref, "feature-a");
      assert.equal(read.conflicts[0].otherRef?.ref, "origin/main");
      assert.equal(read.conflicts[0].tripleHash, "deadbeef");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("round-trips default-branch pull and sync conflict origins with branch side refs", () => {
    const dir = tmpWorkspace();
    try {
      writeConflictsDirect(dir, "wt", {
        version: 2,
        conflicts: [
          {
            path: "pull.txt",
            cls: ["default"],
            base: "YmFzZQ==",
            ours: "b3Vycw==",
            theirs: "dGhlaXJz",
            createdAt: "t",
            origin: "pull",
            currentRef: { ref: "main", name: "branch main", kind: "branch", location: "local", current: true, commit: "111" },
            otherRef: { ref: "origin/main", name: "origin/main", kind: "remote-branch", location: "remote", current: false, commit: "222" },
          },
          {
            path: "sync.txt",
            cls: ["default"],
            base: "YmFzZQ==",
            ours: "b3Vycw==",
            theirs: "dGhlaXJz",
            createdAt: "t",
            origin: "sync-step",
            currentRef: { ref: "main", name: "branch main", kind: "branch", location: "local", current: true, commit: "333" },
            otherRef: { ref: "origin/main", name: "origin/main", kind: "remote-branch", location: "remote", current: false, commit: "444" },
          },
        ],
      });
      const read = readConflicts(dir, "wt");
      assert.equal(read.conflicts[0].origin, "pull");
      assert.equal(read.conflicts[0].currentRef?.kind, "branch");
      assert.equal(read.conflicts[0].otherRef?.kind, "remote-branch");
      assert.equal(read.conflicts[1].origin, "sync-step");
      assert.equal(read.conflicts[1].currentRef?.ref, "main");
      assert.equal(read.conflicts[1].otherRef?.ref, "origin/main");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("round-trips per-chunk decisions (v3)", () => {
    const dir = tmpWorkspace();
    try {
      writeConflictsDirect(dir, "wt", {
        version: 3,
        conflicts: [
          {
            path: "a.txt",
            cls: ["default"],
            base: "YmFzZQ==",
            ours: "b3Vycw==",
            theirs: "dGhlaXJz",
            createdAt: "t",
            decisions: { abc: { kind: "take-ref", ref: "ours" }, def: { kind: "take-ref", ref: "theirs" } },
          },
        ],
      });
      const read = readConflicts(dir, "wt");
      assert.equal(read.conflicts[0].decisions?.abc?.ref, "ours");
      assert.equal(read.conflicts[0].decisions?.def?.ref, "theirs");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("reads a canonical v3 record unchanged, including side refs, modes, and additive fields", () => {
    const dir = tmpWorkspace();
    try {
      const record = {
        path: "canonical.txt",
        cls: ["default", "42"],
        base: null,
        ours: "b3Vycw==",
        theirs: "dGhlaXJz",
        createdAt: "2026-01-01T00:00:00.000Z",
        materialized: null,
        viewFlushed: true,
        origin: "stream-rebase",
        currentRef: {
          ref: "feature-a",
          name: "stream feature-a",
          kind: "stream",
          location: "local",
          current: true,
          commit: "aaa",
        },
        otherRef: {
          ref: "origin/main",
          name: "origin/main",
          kind: "remote-branch",
          location: "remote",
          current: false,
          commit: "bbb",
        },
        tripleHash: "deadbeef",
        baseMode: "120000",
        oursMode: "100644",
        theirsMode: "160000",
        decisions: { chunk1: { kind: "take-ref", ref: "ours" } },
        additiveMetadata: { preserved: true },
      };
      const p = conflictsPath(dir, "wt");
      fs.mkdirSync(path.dirname(p), { recursive: true });
      fs.writeFileSync(p, JSON.stringify({ version: 3, conflicts: [record] }));

      const read = readConflicts(dir, "wt");
      assert.deepEqual(read.conflicts[0], record);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("rejects malformed v3 records with the invalid path and field", () => {
    const malformed = [
      {
        name: "legacy string side ref",
        record: {
          path: "legacy-ref.txt",
          cls: ["default"],
          base: null,
          ours: "bw==",
          theirs: "dA==",
          createdAt: "t",
          currentRef: "feature-a",
        },
        field: "currentRef",
      },
      {
        name: "integer mode",
        record: {
          path: "integer-mode.txt",
          cls: ["default"],
          base: null,
          ours: "bw==",
          theirs: "dA==",
          createdAt: "t",
          oursMode: 100644,
        },
        field: "oursMode",
      },
      {
        name: "missing cls",
        record: {
          path: "missing-cls.txt",
          base: null,
          ours: "bw==",
          theirs: "dA==",
          createdAt: "t",
        },
        field: "cls",
      },
      {
        name: "missing createdAt",
        record: {
          path: "missing-created-at.txt",
          cls: ["default"],
          base: null,
          ours: "bw==",
          theirs: "dA==",
        },
        field: "createdAt",
      },
      {
        name: "incomplete side ref",
        record: {
          path: "incomplete-ref.txt",
          cls: ["default"],
          base: null,
          ours: "bw==",
          theirs: "dA==",
          createdAt: "t",
          currentRef: {
            ref: "feature-a",
            name: "stream feature-a",
            kind: "stream",
            location: "local",
            current: true,
          },
        },
        field: "currentRef.commit",
      },
    ];

    for (const item of malformed) {
      const dir = tmpWorkspace();
      try {
        const p = conflictsPath(dir, "wt");
        fs.mkdirSync(path.dirname(p), { recursive: true });
        fs.writeFileSync(p, JSON.stringify({ version: 3, conflicts: [item.record] }));

        assert.throws(
          () => readConflicts(dir, "wt"),
          <TUnparsed>(error: TUnparsed) =>
            error instanceof Error && error.message.includes(`conflicts[0].${item.field}`),
          item.name,
        );
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    }
  });

  it("requires doctor fix for a legacy v2 record before reading it", () => {
    const dir = tmpWorkspace();
    try {
      const p = conflictsPath(dir, "wt");
      fs.mkdirSync(path.dirname(p), { recursive: true });
      fs.writeFileSync(
        p,
        JSON.stringify({
          version: 2,
          conflicts: [{ path: "v2.txt", cls: ["default"], base: "Yg==", ours: "bw==", theirs: "dA==", createdAt: "t" }],
        }),
      );
      assert.throws(
        () => readConflicts(dir, "wt"),
        <TUnparsed>(error: TUnparsed) => error instanceof SodaError && /legacy schema state version 2/i.test(error.sdMessage) && /sd doctor fix/i.test(error.hint ?? ""),
      );
      const migration = migratePersistentStore("worktree-conflicts", { workspaceDir: dir, wtName: "wt" });
      assert.ok(migration?.changed);
      const read = readConflicts(dir, "wt");
      assert.equal(read.version, 3);
      assert.equal(read.conflicts[0].decisions, undefined, "a legacy record has no decisions");
      const onDisk = /* SAFETY: asserted as { version: number }. */ JSON.parse(fs.readFileSync(p, "utf8")) as { version: number };
      assert.equal(onDisk.version, 3);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("migrates a legacy v1 store through doctor fix, preserving its records", () => {
    const dir = tmpWorkspace();
    try {
      const p = conflictsPath(dir, "wt");
      fs.mkdirSync(path.dirname(p), { recursive: true });
      fs.writeFileSync(
        p,
        JSON.stringify({
          version: 1,
          conflicts: [{ path: "legacy.txt", cls: ["default"], base: "Yg==", ours: "bw==", theirs: "dA==", createdAt: "t" }],
        }),
      );
      assert.throws(
        () => readConflicts(dir, "wt"),
        <TUnparsed>(error: TUnparsed) => error instanceof SodaError && /legacy schema state version 1/i.test(error.sdMessage) && /sd doctor fix/i.test(error.hint ?? ""),
      );
      const migration = migratePersistentStore("worktree-conflicts", { workspaceDir: dir, wtName: "wt" });
      assert.ok(migration?.changed);
      const read = readConflicts(dir, "wt");
      assert.equal(read.version, 3);
      assert.equal(read.conflicts.length, 1);
      assert.equal(read.conflicts[0].path, "legacy.txt");
      const onDisk = /* SAFETY: asserted as { version: number }. */ JSON.parse(fs.readFileSync(p, "utf8")) as { version: number };
      assert.equal(onDisk.version, 3);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("preserves a null side (add has no base; delete has no ours)", () => {
    const dir = tmpWorkspace();
    try {
      writeConflictsDirect(dir, "wt", {
        version: 2,
        conflicts: [{ path: "added.txt", cls: ["default"], base: null, ours: "bw==", theirs: "dA==", createdAt: "t" }],
      });
      const read = readConflicts(dir, "wt");
      assert.equal(read.conflicts[0].base, null);
      assert.equal(read.conflicts[0].ours, "bw==");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("refuses a store written by a newer version instead of misreading it", () => {
    const dir = tmpWorkspace();
    try {
      const p = conflictsPath(dir, "wt");
      fs.mkdirSync(path.dirname(p), { recursive: true });
      fs.writeFileSync(p, JSON.stringify({ version: 4, conflicts: [] }));
      assert.throws(() => readConflicts(dir, "wt"), /version 4/);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
