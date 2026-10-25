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

  it("restores file-directory metadata drift across undo and redo", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const initialized = await repo.open("edit", ["a.txt"], { content: "initial open\n" });
      assert.equal(initialized.status, 0, initialized.stderr || initialized.stdout);
      const ws = repoWorkspaceDir(repo.cwd);
      const metadataPath = path.join(ws, "shape-meta");
      fs.writeFileSync(metadataPath, "before file\n", "utf8");

      const opened = await repo.open("edit", ["a.txt"], { content: "changed content\n", cl: "named" });
      assert.equal(opened.status, 0, opened.stderr || opened.stdout);
      const eventId = readUndoHistory(ws).undo.at(-1)?.eventId;
      assert.ok(eventId, "named assignment is recorded as undoable");

      fs.unlinkSync(metadataPath);
      fs.mkdirSync(metadataPath);
      fs.writeFileSync(path.join(metadataPath, "child.json"), "after directory\n", "utf8");

      const undone = await repo.runSd(["undo", eventId]);
      assert.equal(undone.status, 0, undone.stderr || undone.stdout);
      assert.equal(fs.readFileSync(metadataPath, "utf8"), "before file\n");

      const redone = await repo.runSd(["redo", eventId]);
      assert.equal(redone.status, 0, redone.stderr || redone.stdout);
      assert.equal(fs.readFileSync(path.join(metadataPath, "child.json"), "utf8"), "after directory\n");
    } finally {
      repo.destroy();
    }
  });

  it("legacy replay honors current nested Git-marker boundaries", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const initialized = await repo.open("edit", ["a.txt"], { content: "initial open\n" });
      assert.equal(initialized.status, 0, initialized.stderr || initialized.stdout);
      const ws = repoWorkspaceDir(repo.cwd);
      const childDir = path.join(ws, "custom", "independent");
      const childPath = path.join(childDir, "a.txt");
      fs.mkdirSync(childDir, { recursive: true });
      fs.writeFileSync(childPath, "legacy metadata bytes\n", "utf8");

      const opened = await repo.open("edit", ["a.txt"], { content: "named assignment\n", cl: "named" });
      assert.equal(opened.status, 0, opened.stderr || opened.stdout);
      const eventId = readUndoHistory(ws).undo.at(-1)?.eventId;
      assert.ok(eventId, "named assignment is recorded as undoable");

      const markerPath = path.join(childDir, ".git");
      const markerBytes = "gitdir: independent-gitdir\n";
      fs.writeFileSync(markerPath, markerBytes, "utf8");
      fs.writeFileSync(childPath, "current independent bytes\n", "utf8");

      const undone = await repo.runSd(["undo", eventId]);
      assert.equal(undone.status, 0, undone.stderr || undone.stdout);
      const childAfterUndo = fs.readFileSync(childPath, "utf8");
      const markerAfterUndo = fs.readFileSync(markerPath, "utf8");
      assert.equal(childAfterUndo, "current independent bytes\n", "undo must preserve current nested repository bytes");
      assert.equal(markerAfterUndo, markerBytes, "undo must preserve the current nested Git marker");

      fs.writeFileSync(childPath, "latest independent bytes before redo\n", "utf8");
      const redone = await repo.runSd(["redo", eventId]);
      assert.equal(redone.status, 0, redone.stderr || redone.stdout);
      const childAfterRedo = fs.readFileSync(childPath, "utf8");
      const markerAfterRedo = fs.readFileSync(markerPath, "utf8");
      assert.equal(childAfterRedo, "latest independent bytes before redo\n", "redo must preserve current nested repository bytes");
      assert.equal(markerAfterRedo, markerBytes, "redo must preserve the current nested Git marker");
    } finally {
      repo.destroy();
    }
  });

  for (const storageName of ["sidequests", "custom-sidequest-storage"]) {
    it(`preserves ${storageName} sidequest payloads across undo and redo`, async () => {
      const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
      try {
        const ws = repoWorkspaceDir(repo.cwd);
        const sidequestRoot = path.join(ws, storageName);
        const started = await repo.runSd(["sidequest", "start", "nested-owner", "-r", sidequestRoot]);
        assert.equal(started.status, 0, started.stderr || started.stdout);
        const ownerPath = storageName === "custom-sidequest-storage" ? path.join(sidequestRoot, "owner.json") : undefined;
        const savedOwnerBytes = "saved sibling metadata\n";
        const driftedOwnerBytes = "drifted sibling metadata\n";
        if (ownerPath) {
          fs.writeFileSync(ownerPath, savedOwnerBytes, "utf8");
        }

        type SidequestStartEnvelope = {
          ok: boolean;
          command: "sidequest";
          data: Array<{ name: string; path: string }>;
        };
        const startEnvelope = /* SAFETY: asserted as SidequestStartEnvelope. */ JSON.parse(started.stdout) as SidequestStartEnvelope;
        assert.equal(startEnvelope.ok, true, started.stdout);
        assert.equal(startEnvelope.command, "sidequest", started.stdout);
        const childPath = startEnvelope.data[0]?.path;
        assert.ok(childPath, "sidequest start returns data[0].path");

        const childRel = path.relative(ws, childPath).split(path.sep).join("/");
        assert.ok(childRel && childRel !== ".." && !childRel.startsWith("../"), "sidequest path is inside the repo workspace");

        const opened = await repo.open("edit", ["a.txt"], { content: "main pending\n", cl: "named" });
        assert.equal(opened.status, 0, opened.stderr || opened.stdout);
        const eventId = readUndoHistory(ws).undo.at(-1)?.eventId;
        assert.ok(eventId, "assignment is recorded as undoable");

        const snapshotsRoot = path.join(ws, "journal", "undo", "snapshots");
        for (const label of ["before", "after"]) {
          const legacyChildDir = path.join(snapshotsRoot, `${eventId}-${label}`, "workspace", ...childRel.split("/"));
          fs.mkdirSync(legacyChildDir, { recursive: true });
          fs.writeFileSync(path.join(legacyChildDir, "a.txt"), `legacy ${label} child\n`, "utf8");
          const legacyDependencyDir = path.join(legacyChildDir, "node_modules", "example");
          fs.mkdirSync(legacyDependencyDir, { recursive: true });
          fs.writeFileSync(path.join(legacyDependencyDir, "index.js"), `legacy ${label} dependency\n`, "utf8");
        }

        const childFile = path.join(childPath, "a.txt");
        const dependencyFile = path.join(childPath, "node_modules", "example", "index.js");
        fs.mkdirSync(path.dirname(dependencyFile), { recursive: true });
        const latestBeforeUndo = {
          child: "latest child bytes before undo\n",
          dependency: "latest dependency bytes before undo\n",
        };
        fs.writeFileSync(childFile, latestBeforeUndo.child, "utf8");
        fs.writeFileSync(dependencyFile, latestBeforeUndo.dependency, "utf8");
        if (ownerPath) {
          fs.writeFileSync(ownerPath, driftedOwnerBytes, "utf8");
        }

        const undone = await repo.runSd(["undo", eventId]);
        assert.equal(undone.status, 0, undone.stderr || undone.stdout);
        const childAfterUndo = fs.readFileSync(childFile, "utf8");
        const dependencyAfterUndo = fs.readFileSync(dependencyFile, "utf8");
        if (ownerPath) {
          assert.equal(fs.readFileSync(ownerPath, "utf8"), savedOwnerBytes, "undo restores ordinary sibling metadata bytes");
        }
        const statusAfterUndo = await repo.runSd(["status"]);
        assert.equal(statusAfterUndo.status, 0, statusAfterUndo.stderr || statusAfterUndo.stdout);

        const latestBeforeRedo = {
          child: "latest child bytes before redo\n",
          dependency: "latest dependency bytes before redo\n",
        };
        fs.writeFileSync(childFile, latestBeforeRedo.child, "utf8");
        fs.writeFileSync(dependencyFile, latestBeforeRedo.dependency, "utf8");

        const redone = await repo.runSd(["redo", eventId]);
        assert.equal(redone.status, 0, redone.stderr || redone.stdout);
        const childAfterRedo = fs.readFileSync(childFile, "utf8");
        const dependencyAfterRedo = fs.readFileSync(dependencyFile, "utf8");
        if (ownerPath) {
          assert.equal(fs.readFileSync(ownerPath, "utf8"), driftedOwnerBytes, "redo restores pre-undo sibling metadata drift");
        }
        const statusAfterRedo = await repo.runSd(["status"]);
        assert.equal(statusAfterRedo.status, 0, statusAfterRedo.stderr || statusAfterRedo.stdout);

        type StatusEnvelope = {
          ok: boolean;
          command: "status";
          data: { files: Array<{ path: string; cl: string }> };
        };
        const undoStatusEnvelope = /* SAFETY: asserted as StatusEnvelope. */ JSON.parse(statusAfterUndo.stdout) as StatusEnvelope;
        const redoStatusEnvelope = /* SAFETY: asserted as StatusEnvelope. */ JSON.parse(statusAfterRedo.stdout) as StatusEnvelope;
        assert.equal(undoStatusEnvelope.ok, true, statusAfterUndo.stdout);
        assert.equal(undoStatusEnvelope.command, "status", statusAfterUndo.stdout);
        assert.equal(redoStatusEnvelope.ok, true, statusAfterRedo.stdout);
        assert.equal(redoStatusEnvelope.command, "status", statusAfterRedo.stdout);

        assert.equal(childAfterUndo, latestBeforeUndo.child, "undo must preserve the latest child a.txt bytes");
        assert.equal(dependencyAfterUndo, latestBeforeUndo.dependency, "undo must preserve the latest child dependency bytes");
        assert.equal(undoStatusEnvelope.data.files.find((file) => file.path === "a.txt")?.cl, "default");
        assert.equal(childAfterRedo, latestBeforeRedo.child, "redo must preserve the latest child a.txt bytes");
        assert.equal(dependencyAfterRedo, latestBeforeRedo.dependency, "redo must preserve the latest child dependency bytes");
        assert.equal(redoStatusEnvelope.data.files.find((file) => file.path === "a.txt")?.cl, "named");
      } finally {
        repo.destroy();
      }
    });
  }
});
