// Component scenarios for opened, revert, diff, submit. Each test owns a fresh
// TestRepo and asserts both stdout/stderr shape and observable side effects
// (git state, workspace). Files are opened via auto-discovery (the `r.open`
// harness helper makes a real working-tree change); there are no
// mark-for-edit verbs.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isObjectOrNull, isRuntimeString, runtimeTypeName } from "../../src/domain/runtime-type.js";

type JsonRecord = JsonObject;

function parseJson(stdout: string): { ok: boolean; command: string; data?: JsonObject | JsonObject[]; error?: string } {
  return /* SAFETY: asserted as { ok: boolean; command: string; data?: JsonObject | JsonObject[]; error?: string }. */ JSON.parse(stdout) as { ok: boolean; command: string; data?: JsonObject | JsonObject[]; error?: string };
}

function successData(stdout: string, command: string): JsonRecord[] {
  const json = parseJson(stdout);
  assert.equal(json.ok, true);
  assert.equal(json.command, command);
  assert.ok(Array.isArray(json.data));
  return json.data;
}

interface OpenedData {
  changelists: Array<{ cl: string; description?: string; files: JsonRecord[] }>;
  conflicts: Array<{ path: string; cls: string[] }>;
}

function openedData(stdout: string): OpenedData {
  const json = parseJson(stdout);
  assert.equal(json.ok, true);
  assert.equal(json.command, "opened");
  assert.ok(json.data !== undefined && !Array.isArray(json.data));
  const changelistsValue = json.data.changelists;
  const conflictsValue = json.data.conflicts;
  assert.ok(Array.isArray(changelistsValue));
  assert.ok(conflictsValue === undefined || Array.isArray(conflictsValue));
  const changelists: OpenedData["changelists"] = [];
  for (const entry of changelistsValue) {
    assert.ok(isObjectOrNull(entry) && entry !== null && !Array.isArray(entry));
    assert.ok(isRuntimeString(entry.cl));
    const filesValue = entry.files;
    assert.ok(Array.isArray(filesValue));
    const files: JsonRecord[] = [];
    for (const file of filesValue) {
      assert.ok(isObjectOrNull(file) && file !== null && !Array.isArray(file));
      files.push(file);
    }
    changelists.push({
      cl: entry.cl,
      description: isRuntimeString(entry.description) ? entry.description : undefined,
      files,
    });
  }
  const conflicts: OpenedData["conflicts"] = [];
  for (const entry of conflictsValue ?? []) {
    assert.ok(isObjectOrNull(entry) && entry !== null && !Array.isArray(entry));
    assert.ok(isRuntimeString(entry.path));
    assert.ok(Array.isArray(entry.cls));
    const cls: string[] = [];
    for (const cl of entry.cls) {
      assert.ok(isRuntimeString(cl));
      cls.push(cl);
    }
    conflicts.push({ path: entry.path, cls });
  }
  return { changelists, conflicts };
}

function openedFiles(stdout: string): Array<JsonRecord & { cl: string }> {
  return openedData(stdout).changelists.flatMap((c) => c.files.map((f) => ({ ...f, cl: c.cl })));
}

function hasChangelist(stdout: string, cl: string): boolean {
  return openedData(stdout).changelists.some((record) => record.cl === cl);
}

function errorMessage(stdout: string, command: string): string {
  const json = parseJson(stdout);
  assert.equal(json.ok, false);
  assert.equal(json.command, command);
  assert.equal(runtimeTypeName(json.error), "string");
  return /* SAFETY: asserted as string. */ json.error as string;
}

function hasOpenedFile(stdout: string, pathName: string): boolean {
  return openedFiles(stdout).some((record) => record.path === pathName);
}

describe("fails outside a git repo", () => {
  it("fails outside any git repo with a clear error", async () => {
    const r = new TestRepo();
    try {
      // brand-new repo created in constructor; rip out .git to leave a bare dir
      fs.rmSync(path.join(r.cwd, ".git"), { recursive: true, force: true });
      const out = await r.runSd(["status"]);
      assert.notEqual(out.status, 0, "sd status should fail without a git repo");
      assert.match(errorMessage(out.stdout, "status"), /not a git repo|no git|repo|error/i);
    } finally {
      r.destroy();
    }
  });
});

describe("opened", () => {
  it("returns the canonical empty message when nothing is open", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd(["opened"]);
      assert.equal(out.status, 0);
      assert.equal(openedData(out.stdout).changelists.length, 0, "nothing should be opened");
    } finally {
      r.destroy();
    }
  });
});

describe("revert", () => {
  it("removes a file from the pending CL and restores the workspace", async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "DIRTY\n" });
      const rev = await r.runSd(["revert", "a.txt"]);
      assert.equal(rev.status, 0, rev.stderr);
      const opened = await r.runSd(["opened"]);
      assert.equal(hasOpenedFile(opened.stdout, "a.txt"), false, "file should not be opened after revert");
    } finally {
      r.destroy();
    }
  });
});

describe("diff", () => {
  it("shows unified diff between have and workspace for edited file", async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "hello\nworld\n" });
      const diff = await r.runSd(["diff"]);
      assert.equal(diff.status, 0, diff.stderr);
      const fileDiff = successData(diff.stdout, "diff").find((record) => record.kind === "file" && record.path === "a.txt");
      assert.ok(isRuntimeString(fileDiff?.diff));
      assert.match(fileDiff.diff, /\+world/);
    } finally {
      r.destroy();
    }
  });
});

describe("submit", () => {
  it("submits the default CL, advances HEAD, and produces a git commit", async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      const headBefore = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      await r.open("edit", ["a.txt"], { content: "hello\nworld\n" });
      const submit = await r.runSd(["submit", "-d", "add world"]);
      assert.equal(submit.status, 0, submit.stderr);
      const headAfter = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.notEqual(headBefore, headAfter, "HEAD should advance");
      assert.match(r.runGit(["log", "--oneline"]).stdout, /add world/);
      // Opened should be empty after submit
      assert.equal(openedData((await r.runSd(["opened"])).stdout).changelists.length, 0, "opened should be empty after submit");
    } finally {
      r.destroy();
    }
  });

  it("submitting an add creates the new file in the next commit", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.open("add", ["new.txt"], { content: "fresh\n" });
      const submit = await r.runSd(["submit", "-d", "add new"]);
      assert.equal(submit.status, 0, submit.stderr);
      const lsTree = r.runGit(["ls-tree", "-r", "HEAD", "--name-only"]).stdout;
      assert.match(lsTree, /new\.txt/);
    } finally {
      r.destroy();
    }
  });

  it("submitting a delete removes the file in the next commit", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"], ["b.txt", "b\n", "second"]] });
    try {
      await r.open("delete", ["a.txt"]);
      const submit = await r.runSd(["submit", "-d", "remove a"]);
      assert.equal(submit.status, 0, submit.stderr);
      const lsTree = r.runGit(["ls-tree", "-r", "HEAD", "--name-only"]).stdout;
      assert.doesNotMatch(lsTree, /^a\.txt$/m);
    } finally {
      r.destroy();
    }
  });

  it("submit with no pending files fails clearly", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const submit = await r.runSd(["submit", "-d", "nothing"]);
      assert.notEqual(submit.status, 0, "empty submit should fail");
      assert.match(errorMessage(submit.stdout, "submit"), /nothing to submit|no files|empty/i);
    } finally {
      r.destroy();
    }
  });

  it("submitting a named CL deletes the submitted CL", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = await r.newCl("submit target");
      await r.open("edit", ["a.txt"], { cl, content: "submitted\n" });
      const before = await r.runSd(["opened", "-a"]);
      assert.equal(hasChangelist(before.stdout, cl), true, "CL should exist before submit");

      const submit = await r.runSd(["submit", "-c", cl, "-d", "submit named"]);
      assert.equal(submit.status, 0, submit.stderr);

      const after = await r.runSd(["opened", "-a"]);
      assert.equal(hasChangelist(after.stdout, cl), false, "submitted CL should be deleted");
    } finally {
      r.destroy();
    }
  });

  it("submit renumbers the default CL to a real CL", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "modified\n" });
      const out = await r.runSd(["submit", "-d", "x"]);
      assert.equal(out.status, 0, out.stderr);
      const submitted = successData(out.stdout, "submit")[0];
      assert.ok(isRuntimeString(submitted.submittedChange));
      assert.ok(isRuntimeString(submitted.commit));
      assert.match(submitted.submittedChange, /^[0-9a-f]{7,}$/i);
      assert.equal(submitted.submittedChange, submitted.commit);
      assert.notEqual(submitted.submittedChange, "default");
    } finally {
      r.destroy();
    }
  });

  it("submitting default CL preserves WIP in other CLs", async () => {
    // Regression: previously `sd submit` ran `git read-tree --reset -u`
    // against the real .git/index, which clobbered worktree files that
    // belonged to OTHER pending CLs because the new commit's tree had
    // their original blobs (CL 42's edits weren't part of the submit).
    const r = new TestRepo({
      seed: [
        ["a.txt", "a-original\n", "c1"],
        ["b.txt", "b-original\n", "c2"],
      ],
    });
    try {
      // Open a.txt in default CL with WIP.
      await r.open("edit", ["a.txt"], { content: "a-default-wip\n" });
      // Create a numbered CL, open b.txt into it with WIP.
      const sideCl = await r.newCl("side work");
      await r.open("edit", ["b.txt"], { cl: sideCl, content: "b-side-wip\n" });

      // Submit default CL only.
      const submit = await r.runSd(["submit", "-d", "default only"]);
      assert.equal(submit.status, 0, submit.stderr);

      // a.txt should be at submitted content (worktree matches committed tree).
      assert.equal(r.readFile("a.txt"), "a-default-wip\n");
      // b.txt MUST still have its side-CL WIP — not reverted to b-original.
      assert.equal(
        r.readFile("b.txt"),
        "b-side-wip\n",
        "submit of default CL clobbered b.txt WIP in side CL",
      );
      // b.txt should still appear opened in the side CL (-a = all CLs).
      const opened = await r.runSd(["opened", "-a"]);
      const sideFile = openedFiles(opened.stdout).find((record) => record.path === "b.txt");
      assert.equal(sideFile?.cl, sideCl);
    } finally {
      r.destroy();
    }
  });
});
