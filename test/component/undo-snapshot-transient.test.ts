import { strict as assert } from "node:assert";
import path from "node:path";
import { describe, it } from "node:test";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

import { readUndoHistory } from "../../src/journal/undo.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { fs, getHostFs } from "../../src/platform/hostFs.js";
import { TestRepo } from "./harness.js";

describe("vdiff undo snapshot TOCTOU", () => {
  it("excludes .sd/vdiff runtime scratch from undo forensic snapshots", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "pending\n" });
      const ws = repoWorkspaceDir(repo.cwd);
      const vdiffDir = path.join(ws, "vdiff");
      fs.mkdirSync(vdiffDir, { recursive: true });
      fs.writeFileSync(path.join(vdiffDir, "session.json"), "{}\n");
      fs.writeFileSync(path.join(vdiffDir, "session.json.51196.1783908824785.ef4ea58e.tmp"), "partial");

      const submitted = await repo.runSd(["submit", "-d", "edit a"]);
      assert.equal(submitted.status, 0, submitted.stderr || submitted.stdout);

      const eventId = readUndoHistory(ws).undo.at(-1)?.eventId;
      assert.ok(eventId, "submit is recorded as undoable");
      const afterWorkspace = path.join(ws, "journal", "undo", "snapshots", `${eventId}-after`, "workspace");
      assert.ok(fs.existsSync(afterWorkspace), "after-snapshot workspace dir exists");
      assert.ok(
        !fs.existsSync(path.join(afterWorkspace, "vdiff")),
        "vdiff runtime scratch must be excluded from the undo snapshot",
      );
    } finally {
      repo.destroy();
    }
  });

  it("tolerates a transient that vanishes between enumeration and copy with no warning", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    const backend = getHostFs();
    const originalCopy = backend.copyFileSync.bind(backend);
    try {
      await repo.open("edit", ["a.txt"], { content: "pending\n" });
      const ws = repoWorkspaceDir(repo.cwd);
      fs.writeFileSync(path.join(ws, "racy-scratch.tmp"), "partial");

      backend.copyFileSync = /* SAFETY: asserted as typeof backend.copyFileSync. */ ((src: Parameters<typeof originalCopy>[0], dest: Parameters<typeof originalCopy>[1], mode?: number): void => {
        if (isRuntimeString(src) && src.endsWith("racy-scratch.tmp")) {
          const err = /* SAFETY: asserted as NodeJS.ErrnoException. */ new Error("ENOENT: no such file or directory, copyfile") as NodeJS.ErrnoException;
          err.code = "ENOENT";
          throw err;
        }
        originalCopy(src, dest, mode);
      }) as typeof backend.copyFileSync;

      const submitted = await repo.runSd(["submit", "-d", "edit a"]);
      assert.equal(submitted.status, 0, submitted.stderr || submitted.stdout);
      assert.ok(
        !/undo forensic evidence/.test(submitted.stderr),
        `expected no undo forensic warning, got: ${submitted.stderr}`,
      );
      const eventId = readUndoHistory(ws).undo.at(-1)?.eventId;
      assert.ok(eventId, "submit remains undoable despite a vanished transient");
    } finally {
      backend.copyFileSync = originalCopy;
      repo.destroy();
    }
  });

  it("requests copy-on-write cloning for undo snapshot files", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    const backend = getHostFs();
    const originalCopy = backend.copyFileSync.bind(backend);
    const copyModes: number[] = [];
    try {
      await repo.open("edit", ["a.txt"], { content: "pending\n" });
      backend.copyFileSync = /* SAFETY: asserted as typeof backend.copyFileSync. */ ((src: Parameters<typeof originalCopy>[0], dest: Parameters<typeof originalCopy>[1], mode?: number): void => {
        copyModes.push(mode ?? 0);
        originalCopy(src, dest, mode);
      }) as typeof backend.copyFileSync;

      const submitted = await repo.runSd(["submit", "-d", "edit a"]);
      assert.equal(submitted.status, 0, submitted.stderr || submitted.stdout);
      const cloneFlags = copyModes.reduce((flags, mode) => flags | (mode & fs.constants.COPYFILE_FICLONE), 0);
      assert.equal(cloneFlags, fs.constants.COPYFILE_FICLONE);
    } finally {
      backend.copyFileSync = originalCopy;
      repo.destroy();
    }
  });
});
