// E2E scenarios for opened, revert, diff, submit. Each test owns a fresh
// TestRepo and asserts both stdout/stderr shape and observable side effects
// (git state, workspace). Files are opened via auto-discovery (the `r.open`
// harness helper makes a real working-tree change); there are no
// mark-for-edit verbs.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

type JsonRecord = Record<string, unknown>;

function parseJson(stdout: string): { ok: boolean; command: string; data?: JsonRecord[]; error?: string } {
  return JSON.parse(stdout) as { ok: boolean; command: string; data?: JsonRecord[]; error?: string };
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
  const data = json.data as unknown as OpenedData;
  assert.ok(Array.isArray(data.changelists));
  return data;
}

function openedFiles(stdout: string): Array<JsonRecord & { cl: string }> {
  return openedData(stdout).changelists.flatMap((c) => c.files.map((f) => ({ ...f, cl: c.cl })));
}

function errorMessage(stdout: string, command: string): string {
  const json = parseJson(stdout);
  assert.equal(json.ok, false);
  assert.equal(json.command, command);
  assert.equal(typeof json.error, "string");
  return json.error as string;
}

function hasOpenedFile(stdout: string, pathName: string): boolean {
  return openedFiles(stdout).some((record) => record.path === pathName);
}

describe("fails outside a git repo", () => {
  it("fails outside any git repo with a clear error", { skip: skipAll }, () => {
    const r = new TestRepo();
    try {
      // brand-new repo created in constructor; rip out .git to leave a bare dir
      fs.rmSync(path.join(r.cwd, ".git"), { recursive: true, force: true });
      const out = r.runSd(["status"]);
      assert.notEqual(out.status, 0, "sd status should fail without a git repo");
      assert.match(errorMessage(out.stdout, "status"), /not a git repo|no git|repo|error/i);
    } finally {
      r.destroy();
    }
  });
});

describe("opened", () => {
  it("returns the canonical empty message when nothing is open", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["opened"]);
      assert.equal(out.status, 0);
      assert.equal(openedData(out.stdout).changelists.length, 0, "nothing should be opened");
    } finally {
      r.destroy();
    }
  });
});

describe("revert", () => {
  it("removes a file from the pending CL and restores the workspace", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      r.open("edit", ["a.txt"], { content: "DIRTY\n" });
      const rev = r.runSd(["revert", "a.txt"]);
      assert.equal(rev.status, 0, rev.stderr);
      const opened = r.runSd(["opened"]);
      assert.equal(hasOpenedFile(opened.stdout, "a.txt"), false, "file should not be opened after revert");
    } finally {
      r.destroy();
    }
  });
});

describe("diff", () => {
  it("shows unified diff between have and workspace for edited file", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      r.open("edit", ["a.txt"], { content: "hello\nworld\n" });
      const diff = r.runSd(["diff"]);
      assert.equal(diff.status, 0, diff.stderr);
      const fileDiff = successData(diff.stdout, "diff").find((record) => record.kind === "file" && record.path === "a.txt");
      assert.ok(typeof fileDiff?.diff === "string");
      assert.match(fileDiff.diff, /\+world/);
    } finally {
      r.destroy();
    }
  });
});

describe("submit", () => {
  it("submits the default CL, advances HEAD, and produces a git commit", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      const headBefore = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.open("edit", ["a.txt"], { content: "hello\nworld\n" });
      const submit = r.runSd(["submit", "-d", "add world"]);
      assert.equal(submit.status, 0, submit.stderr);
      const headAfter = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.notEqual(headBefore, headAfter, "HEAD should advance");
      assert.match(r.runGit(["log", "--oneline"]).stdout, /add world/);
      // Opened should be empty after submit
      assert.equal(openedData(r.runSd(["opened"]).stdout).changelists.length, 0, "opened should be empty after submit");
    } finally {
      r.destroy();
    }
  });

  it("submitting an add creates the new file in the next commit", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.open("add", ["new.txt"], { content: "fresh\n" });
      const submit = r.runSd(["submit", "-d", "add new"]);
      assert.equal(submit.status, 0, submit.stderr);
      const lsTree = r.runGit(["ls-tree", "-r", "HEAD", "--name-only"]).stdout;
      assert.match(lsTree, /new\.txt/);
    } finally {
      r.destroy();
    }
  });

  it("submitting a delete removes the file in the next commit", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"], ["b.txt", "b\n", "second"]] });
    try {
      r.open("delete", ["a.txt"]);
      const submit = r.runSd(["submit", "-d", "remove a"]);
      assert.equal(submit.status, 0, submit.stderr);
      const lsTree = r.runGit(["ls-tree", "-r", "HEAD", "--name-only"]).stdout;
      assert.doesNotMatch(lsTree, /^a\.txt$/m);
    } finally {
      r.destroy();
    }
  });

  it("submit with no pending files fails clearly", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const submit = r.runSd(["submit", "-d", "nothing"]);
      assert.notEqual(submit.status, 0, "empty submit should fail");
      assert.match(errorMessage(submit.stdout, "submit"), /nothing to submit|no files|empty/i);
    } finally {
      r.destroy();
    }
  });

  it("submit renumbers the default CL to a real CL", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.open("edit", ["a.txt"], { content: "modified\n" });
      const out = r.runSd(["submit", "-d", "x"]);
      assert.equal(out.status, 0, out.stderr);
      const submitted = successData(out.stdout, "submit")[0];
      assert.ok(typeof submitted.submittedChange === "string");
      assert.ok(typeof submitted.commit === "string");
      assert.match(submitted.submittedChange, /^[0-9a-f]{7,}$/i);
      assert.equal(submitted.submittedChange, submitted.commit);
      assert.notEqual(submitted.submittedChange, "default");
    } finally {
      r.destroy();
    }
  });

  it("submitting default CL preserves WIP in other CLs", { skip: skipAll }, () => {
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
      r.open("edit", ["a.txt"], { content: "a-default-wip\n" });
      // Create a numbered CL, open b.txt into it with WIP.
      const sideCl = r.newCl("side work");
      r.open("edit", ["b.txt"], { cl: sideCl, content: "b-side-wip\n" });

      // Submit default CL only.
      const submit = r.runSd(["submit", "-d", "default only"]);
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
      const opened = r.runSd(["opened", "-a"]);
      const sideFile = openedFiles(opened.stdout).find((record) => record.path === "b.txt");
      assert.equal(sideFile?.cl, sideCl);
    } finally {
      r.destroy();
    }
  });
});
