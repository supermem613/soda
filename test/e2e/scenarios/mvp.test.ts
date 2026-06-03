// E2E scenarios for MVP commands: info, where, edit, add, delete, opened,
// revert, diff, submit. Each test owns a fresh TestRepo and asserts both
// stdout/stderr shape and observable side effects (git state, sidecar).

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("mvp / info", () => {
  it("reports workspace, HEAD, and origin in a git repo", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const info = r.runSd(["info"]);
      assert.equal(info.status, 0, info.stderr);
      assert.match(info.stdout, /User name:/);
      assert.match(info.stdout, /Client root:/);
      assert.match(info.stdout, /HEAD:\s+[0-9a-f]{40}/);
      assert.match(info.stdout, /HEAD ref:\s+refs\/heads\/main/);
    } finally {
      r.destroy();
    }
  });

  it("fails outside any git repo with a clear error", { skip: skipAll }, () => {
    const r = new TestRepo();
    try {
      // brand-new repo created in constructor; rip out .git to leave a bare dir
      r.runGit(["init", "--bare", ".git-removed"]); // no-op safeguard
      // Forcefully remove .git so info has nothing to find
      fs.rmSync(path.join(r.cwd, ".git"), { recursive: true, force: true });
      const info = r.runSd(["info"]);
      assert.notEqual(info.status, 0, "sd info should fail without a git repo");
      assert.match(info.stderr + info.stdout, /not a git repo|no git|repo|error/i);
    } finally {
      r.destroy();
    }
  });

  it("supports --json output", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const info = r.runSd(["info", "--json"]);
      assert.equal(info.status, 0, info.stderr);
      const parsed = JSON.parse(info.stdout);
      assert.equal(parsed.ok, true);
      assert.equal(parsed.command, "info");
      assert.ok(Array.isArray(parsed.data));
    } finally {
      r.destroy();
    }
  });
});

describe("mvp / where", () => {
  it("maps a local path to depot path and client path", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["src/foo.ts", "x\n", "first"]] });
    try {
      const out = r.runSd(["where", "src/foo.ts"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /\/\/depot\/src\/foo\.ts/);
    } finally {
      r.destroy();
    }
  });
});

describe("mvp / edit", () => {
  it("opens a file for edit and shows it in opened", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      const edit = r.runSd(["edit", "a.txt"]);
      assert.equal(edit.status, 0, edit.stderr);
      assert.match(edit.stdout, /\/\/depot\/a\.txt.*opened for edit/);

      const opened = r.runSd(["opened"]);
      assert.equal(opened.status, 0, opened.stderr);
      assert.match(opened.stdout, /\/\/depot\/a\.txt.*edit default change/);
    } finally {
      r.destroy();
    }
  });

  it("re-opening the same file is idempotent", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      assert.equal(r.runSd(["edit", "a.txt"]).status, 0);
      const second = r.runSd(["edit", "a.txt"]);
      // SD prints "already opened" but does not fail.
      assert.equal(second.status, 0, second.stderr);
    } finally {
      r.destroy();
    }
  });

  it("refuses to open a nonexistent file", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["edit", "nope.txt"]);
      assert.notEqual(out.status, 0);
    } finally {
      r.destroy();
    }
  });
});

describe("mvp / add", () => {
  it("marks a new untracked file as opened for add", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.writeFile("new.txt", "fresh\n");
      const add = r.runSd(["add", "new.txt"]);
      assert.equal(add.status, 0, add.stderr);
      assert.match(add.stdout, /\/\/depot\/new\.txt.*opened for add/);
      assert.match(r.runSd(["opened"]).stdout, /\/\/depot\/new\.txt.*add/);
    } finally {
      r.destroy();
    }
  });
});

describe("mvp / delete", () => {
  it("marks an existing file as opened for delete", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const del = r.runSd(["delete", "a.txt"]);
      assert.equal(del.status, 0, del.stderr);
      assert.match(del.stdout, /\/\/depot\/a\.txt.*opened for delete/);
      assert.match(r.runSd(["opened"]).stdout, /\/\/depot\/a\.txt.*delete/);
    } finally {
      r.destroy();
    }
  });
});

describe("mvp / opened", () => {
  it("returns the canonical empty message when nothing is open", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["opened"]);
      assert.equal(out.status, 0);
      assert.match(out.stdout + out.stderr, /not opened/i);
    } finally {
      r.destroy();
    }
  });
});

describe("mvp / revert", () => {
  it("removes a file from the pending CL and restores the workspace", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]);
      r.writeFile("a.txt", "DIRTY\n");
      const rev = r.runSd(["revert", "a.txt"]);
      assert.equal(rev.status, 0, rev.stderr);
      const opened = r.runSd(["opened"]);
      assert.doesNotMatch(opened.stdout, /\/\/depot\/a\.txt/, "file should not be opened after revert");
    } finally {
      r.destroy();
    }
  });
});

describe("mvp / diff", () => {
  it("shows unified diff between have and workspace for edited file", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]);
      r.writeFile("a.txt", "hello\nworld\n");
      const diff = r.runSd(["diff"]);
      assert.equal(diff.status, 0, diff.stderr);
      assert.match(diff.stdout, /\+world/);
    } finally {
      r.destroy();
    }
  });

  it("produces no body when file is unchanged", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]);
      const diff = r.runSd(["diff"]);
      assert.equal(diff.status, 0);
      assert.doesNotMatch(diff.stdout, /^\+[^+]/m);
    } finally {
      r.destroy();
    }
  });
});

describe("mvp / submit", () => {
  it("submits the default CL, advances HEAD, and produces a git commit", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      const headBefore = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runSd(["edit", "a.txt"]);
      r.writeFile("a.txt", "hello\nworld\n");
      const submit = r.runSd(["submit", "-d", "add world"]);
      assert.equal(submit.status, 0, submit.stderr);
      const headAfter = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.notEqual(headBefore, headAfter, "HEAD should advance");
      assert.match(r.runGit(["log", "--oneline"]).stdout, /add world/);
      // Opened should be empty after submit
      assert.match(r.runSd(["opened"]).stdout + r.runSd(["opened"]).stderr, /not opened/i);
    } finally {
      r.destroy();
    }
  });

  it("submitting an add creates the new file in the next commit", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.writeFile("new.txt", "fresh\n");
      r.runSd(["add", "new.txt"]);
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
      r.runSd(["delete", "a.txt"]);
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
      assert.match(submit.stderr + submit.stdout, /nothing to submit|no files|empty/i);
    } finally {
      r.destroy();
    }
  });

  it("submit renumbers the default CL to a real CL", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]);
      r.writeFile("a.txt", "modified\n");
      const out = r.runSd(["submit", "-d", "x"]);
      assert.equal(out.status, 0, out.stderr);
      // Output: "Change <cl> submitted as <new-cl>" matches P4's renumber form.
      assert.match(out.stdout, /Change\s+\S+\s+submitted(?:\s+as\s+\S+)?/);
      assert.doesNotMatch(out.stdout, /Change default submitted\b(?! as)/);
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
      r.runSd(["edit", "a.txt"]);
      r.writeFile("a.txt", "a-default-wip\n");
      // Create CL 42-style numbered CL, open b.txt into it with WIP.
      const sideCl = r.newCl("side work");
      r.runSd(["edit", "-c", sideCl, "b.txt"]);
      r.writeFile("b.txt", "b-side-wip\n");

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
      assert.match(opened.stdout, /b\.txt/);
      assert.match(opened.stdout, new RegExp(`change\\s+${sideCl}`));
    } finally {
      r.destroy();
    }
  });
});
