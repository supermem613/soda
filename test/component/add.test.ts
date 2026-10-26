import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { fs } from "../../src/platform/hostFs.js";
import { readUndoHistory } from "../../src/journal/undo.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo, canSymlink } from "./harness.js";

interface OpenedData {
  changelists: Array<{ cl: string; files: Array<{ path: string; action: string }> }>;
}

function openedData(stdout: string): OpenedData {
  return (/* SAFETY: the opened command returns this public envelope. */ JSON.parse(stdout) as { data: OpenedData }).data;
}

describe("sd add", () => {
  it("force-adds ignored directory contents recursively and submits them", async () => {
    const r = new TestRepo({ seed: [[".gitignore", "src/classifiers/mce/upstream/\n", "ignore upstream"]] });
    try {
      r.writeFile("src/classifiers/mce/upstream/root.txt", "root\n");
      r.writeFile("src/classifiers/mce/upstream/nested/child.txt", "child\n");
      const added = await r.runSd(["add", "-f", "--", "src/classifiers/mce/upstream"]);
      assert.equal(added.status, 0, added.stderr || added.stdout);
      const opened = await r.runSd(["opened"]);
      assert.equal(opened.status, 0, opened.stderr);
      assert.deepEqual(openedData(opened.stdout).changelists[0].files.map((file) => ({
        path: file.path, action: file.action,
      })), [
        { path: "src/classifiers/mce/upstream/nested/child.txt", action: "add" },
        { path: "src/classifiers/mce/upstream/root.txt", action: "add" },
      ]);
      const submitted = await r.runSd(["submit", "-d", "Track upstream"]);
      assert.equal(submitted.status, 0, submitted.stderr || submitted.stdout);
      assert.equal(r.runGit(["show", "HEAD:src/classifiers/mce/upstream/nested/child.txt"]).stdout, "child\n");
      assert.equal(r.runGit(["show", "HEAD:src/classifiers/mce/upstream/root.txt"]).stdout, "root\n");
    } finally {
      r.destroy();
    }
  });

  it("respects ignore rules for a normal directory add and explains how to force an ignored file", async () => {
    const r = new TestRepo({ seed: [[".gitignore", "ignored.txt\n", "ignore"]] });
    try {
      r.writeFile("visible.txt", "visible\n");
      r.writeFile("ignored.txt", "ignored\n");
      const added = await r.runSd(["add", "."]);
      assert.equal(added.status, 0, added.stderr || added.stdout);
      assert.deepEqual(openedData((await r.runSd(["opened"])).stdout).changelists[0].files.map((file) => file.path), ["visible.txt"]);
      const ignored = await r.runSd(["add", "ignored.txt"]);
      const error = /* SAFETY: this is the add error envelope. */ JSON.parse(ignored.stderr || ignored.stdout) as { error: string; hint: string };
      assert.deepEqual({ status: ignored.status, error: error.error, hint: error.hint }, {
        status: 1, error: "ignored.txt - file is ignored.", hint: "Use sd add -f to include ignored files.",
      });
    } finally {
      r.destroy();
    }
  });

  it("deduplicates overlapping paths and preserves an existing named changelist", async () => {
    const r = new TestRepo({ seed: [[".gitignore", "upstream/\nelsewhere/\n", "ignore"]] });
    try {
      r.writeFile("upstream/a.txt", "a\n");
      r.writeFile("elsewhere/b.txt", "b\n");
      const first = await r.runSd(["add", "-f", "upstream", "upstream/a.txt"]);
      assert.equal(first.status, 0, first.stderr || first.stdout);
      const assigned = await r.runSd(["assign", "-c", "vendor", "upstream/a.txt"]);
      assert.equal(assigned.status, 0, assigned.stderr || assigned.stdout);
      const again = await r.runSd(["add", "-f", "upstream"]);
      assert.equal(again.status, 0, again.stderr || again.stdout);
      assert.deepEqual(openedData((await r.runSd(["opened"])).stdout).changelists.map((cl) => ({
        cl: cl.cl, paths: cl.files.map((file) => file.path),
      })).filter((cl) => cl.paths.length > 0), [{ cl: "vendor", paths: ["upstream/a.txt"] }]);
    } finally {
      r.destroy();
    }
  });

  it("resolves directory operands from a nested invocation directory", async () => {
    const r = new TestRepo({ seed: [[".gitignore", "src/upstream/\n", "ignore"]] });
    try {
      r.writeFile("src/upstream/a.txt", "a\n");
      const directory = process.platform === "win32" ? "UPSTREAM" : "upstream";
      const added = await r.runSdIn(path.join(r.cwd, "src"), ["add", "-f", `.${path.sep}${directory}`]);
      assert.equal(added.status, 0, added.stderr || added.stdout);
      assert.deepEqual(openedData((await r.runSd(["opened"])).stdout).changelists[0].files.map((file) => file.path), ["src/upstream/a.txt"]);
    } finally {
      r.destroy();
    }
  });

  it("undoes and redoes a forced addition while preserving the file bytes", async () => {
    const r = new TestRepo({ seed: [[".gitignore", "ignored.txt\n", "ignore"]] });
    try {
      r.writeFile("ignored.txt", "keep these bytes\n");
      const baseline = openedData((await r.runSd(["opened"])).stdout);
      const added = await r.runSd(["add", "-f", "ignored.txt"]);
      assert.equal(added.status, 0, added.stderr || added.stdout);
      const expected = openedData((await r.runSd(["opened"])).stdout);
      const event = readUndoHistory(repoWorkspaceDir(r.cwd)).undo.at(-1);
      assert.ok(event);
      const undone = await r.runSd(["undo", event.eventId]);
      assert.equal(undone.status, 0, undone.stderr || undone.stdout);
      assert.deepEqual(openedData((await r.runSd(["opened"])).stdout), baseline);
      assert.equal(fs.readFileSync(path.join(r.cwd, "ignored.txt"), "utf8"), "keep these bytes\n");
      const redone = await r.runSd(["redo", event.eventId]);
      assert.equal(redone.status, 0, redone.stderr || redone.stdout);
      assert.deepEqual(openedData((await r.runSd(["opened"])).stdout), expected);
    } finally {
      r.destroy();
    }
  });

  it("validates all operands before recording forced additions", async () => {
    const r = new TestRepo({ seed: [[".gitignore", "ignored.txt\n", "ignore"]] });
    try {
      r.writeFile("ignored.txt", "keep\n");
      const baseline = openedData((await r.runSd(["opened"])).stdout);
      const added = await r.runSd(["add", "-f", "ignored.txt", "missing.txt"]);
      const error = /* SAFETY: this is the add error envelope. */ JSON.parse(added.stderr || added.stdout) as { error: string };
      assert.equal(error.error, "missing.txt - not a file or directory.");
      assert.deepEqual(openedData((await r.runSd(["opened"])).stdout), baseline);
    } finally {
      r.destroy();
    }
  });

  it("refuses symlinks in a forced directory addition", async (t) => {
    const r = new TestRepo({ seed: [[".gitignore", "upstream/\n", "ignore"]] });
    try {
      if (!canSymlink(r)) {
        t.skip("Symlinks are unavailable.");
        return;
      }
      r.writeFile("upstream/regular.txt", "keep\n");
      fs.symlinkSync("regular.txt", path.join(r.cwd, "upstream", "link.txt"));
      const baseline = openedData((await r.runSd(["opened"])).stdout);
      const added = await r.runSd(["add", "-f", "upstream"]);
      const error = /* SAFETY: this is the add error envelope. */ JSON.parse(added.stderr || added.stdout) as { error: string };
      assert.equal(error.error, "upstream/link.txt - symbolic links are not supported.");
      assert.deepEqual(openedData((await r.runSd(["opened"])).stdout), baseline);
    } finally {
      r.destroy();
    }
  });
});
