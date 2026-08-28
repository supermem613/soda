import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import type { JsonObject } from "../../src/domain/json.js";

import { buildConflictsResult } from "../../src/commands/conflicts.js";
import { formatResultOrStructured } from "../../src/formatters/index.js";
import type { CarryConflict, PendingState } from "../../src/domain/types.js";
import { fs } from "../../src/platform/hostFs.js";
import { writeJsonAtomic } from "../../src/workspace/pending.js";
import { writeConflictsDirect } from "../../src/workspace/conflicts.js";
import { pendingPath } from "../../src/workspace/paths.js";
import { installMemFs } from "../support/memfs.js";

installMemFs();

const WT = "wt";

function tmpWorkspace(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-conflicts-command-")));
}

function conflict(pathName: string, cls = ["default"], sides: Partial<Pick<CarryConflict, "base" | "ours" | "theirs">> = {}): CarryConflict {
  return {
    path: pathName,
    cls,
    base: "base" in sides ? sides.base! : "YmFzZQ==",
    ours: "ours" in sides ? sides.ours! : "b3Vycw==",
    theirs: "theirs" in sides ? sides.theirs! : "dGhlaXJz",
    createdAt: "2026-01-01T00:00:00.000Z",
  };
}

function pending(filesByCl: Record<string, string[]>): PendingState {
  const changelists: PendingState["changelists"] = {
    default: {
      description: "",
      files: [],
      createdAt: "2026-01-01T00:00:00.000Z",
      updatedAt: "2026-01-01T00:00:00.000Z",
    },
  };
  for (const [cl, files] of Object.entries(filesByCl)) {
    changelists[cl] = {
      description: "",
      files: files.map((file) => ({
        workspacePath: `C:\\repo\\${file}`,
        depotPath: `//depot/${file}`,
        action: "edit",
        type: "text",
        haveRev: "HEAD",
        openedAt: "2026-01-01T00:00:00.000Z",
      })),
      createdAt: "2026-01-01T00:00:00.000Z",
      updatedAt: "2026-01-01T00:00:00.000Z",
    };
  }
  return { version: 2, changelists };
}

function writeState(workspaceDir: string, conflicts: CarryConflict[], state: PendingState = pending({})): void {
  writeJsonAtomic(pendingPath(workspaceDir, WT), state);
  writeConflictsDirect(workspaceDir, WT, { version: 2, conflicts });
}

function conflictsJson(workspaceDir: string): { ok: boolean; command: string; data: Array<JsonObject> } {
  return JSON.parse(formatResultOrStructured(buildConflictsResult(workspaceDir, WT)));
}

describe("sd conflicts command result from sidecar state", () => {
  it("returns the standard empty command envelope when no carried conflicts exist", () => {
    const workspaceDir = tmpWorkspace();
    try {
      const out = conflictsJson(workspaceDir);
      assert.equal(out.ok, true);
      assert.equal(out.command, "conflicts");
      assert.deepEqual(out.data, []);
    } finally {
      fs.rmSync(workspaceDir, { recursive: true, force: true });
    }
  });

  it("reports structured side presence and recorded owner when the conflict has no live opened entry", () => {
    const workspaceDir = tmpWorkspace();
    try {
      writeState(workspaceDir, [conflict("conf.txt", ["default"], { base: null })]);

      const out = conflictsJson(workspaceDir);
      assert.deepEqual(out.data, [
        { path: "conf.txt", cls: ["default"], currentRef: null, otherRef: null, base: null, ours: "b3Vycw==", theirs: "dGhlaXJz" },
      ]);
    } finally {
      fs.rmSync(workspaceDir, { recursive: true, force: true });
    }
  });

  it("reports every live owner for a chunk-split conflict", () => {
    const workspaceDir = tmpWorkspace();
    try {
      writeState(
        workspaceDir,
        [conflict("m.txt", ["default"])],
        pending({ default: ["m.txt"], feat: ["m.txt"] }),
      );

      const out = conflictsJson(workspaceDir);
      assert.deepEqual(out.data, [
        { path: "m.txt", cls: ["default", "feat"], currentRef: null, otherRef: null, base: "YmFzZQ==", ours: "b3Vycw==", theirs: "dGhlaXJz" },
      ]);
    } finally {
      fs.rmSync(workspaceDir, { recursive: true, force: true });
    }
  });

  it("prefers the live assigned owner over the stale recorded owner", () => {
    const workspaceDir = tmpWorkspace();
    try {
      writeState(workspaceDir, [conflict("conf.txt", ["default"])], pending({ feat: ["conf.txt"] }));

      const out = conflictsJson(workspaceDir);
      assert.deepEqual(out.data, [
        { path: "conf.txt", cls: ["feat"], currentRef: null, otherRef: null, base: "YmFzZQ==", ours: "b3Vycw==", theirs: "dGhlaXJz" },
      ]);
    } finally {
      fs.rmSync(workspaceDir, { recursive: true, force: true });
    }
  });

  it("reports missing sides without dropping the record", () => {
    const workspaceDir = tmpWorkspace();
    try {
      writeState(workspaceDir, [conflict("deleted.txt", ["default"], { ours: null, theirs: null })]);

      const out = conflictsJson(workspaceDir);
      assert.deepEqual(out.data, [
        { path: "deleted.txt", cls: ["default"], currentRef: null, otherRef: null, base: "YmFzZQ==", ours: null, theirs: null },
      ]);
    } finally {
      fs.rmSync(workspaceDir, { recursive: true, force: true });
    }
  });
});
