// Component behaviors for auto-discovery.
//
// The contract under test: sd opened / sd submit / sd diff / sd revert all
// see the git working-tree state automatically. The user does NOT have to
// mark a file before modifying it. Explicit `sd assign -c <cl> foo.txt`
// still works for placing files into numbered changelists; once promoted,
// an entry is no longer subject to auto-cleanup (it survives git restore).
//
// These tests describe the desired post-change behavior. They are RED
// before auto-discovery is wired into buildContext.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { fs } from "../../src/platform/hostFs.js";
import { TestRepo, canSymlink } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

type JsonRecord = JsonObject;

type ParseJsonResultContract = { ok: boolean; command: string; data?: JsonRecord[] };
function parseJson(stdout: string): ParseJsonResultContract {
  type AssertionContract = { ok: boolean; command: string; data?: JsonRecord[] };
return /* SAFETY: asserted as AssertionContract. */ JSON.parse(stdout) as AssertionContract;
}

function openedRecords(stdout: string): JsonRecord[] {
  const json = parseJson(stdout);
  assert.equal(json.ok, true);
  assert.equal(json.command, "opened");
  type AssertionContract2 = {
    changelists?: Array<{ cl: string; description?: string; files?: JsonRecord[] }>;
    conflicts?: JsonRecord[];
  };
const data = /* SAFETY: asserted as AssertionContract2. */ json.data as AssertionContract2;
  const records: JsonRecord[] = [];
  for (const cl of data.changelists ?? []) {
    records.push({ kind: "changelist", cl: cl.cl, description: cl.description, fileCount: (cl.files ?? []).length });
    for (const f of cl.files ?? []) {
      records.push({ kind: "file", cl: cl.cl, ...f });
    }
  }
  for (const c of data.conflicts ?? []) {
    records.push({ kind: "conflict", ...c });
  }
  return records;
}

function openedFile(stdout: string, pathName: string): JsonRecord | undefined {
  return openedRecords(stdout).find((record) => record.kind === "file" && record.path === pathName);
}

function assertOpenedFile(stdout: string, pathName: string, action?: string, cl?: string): void {
  const record = openedFile(stdout, pathName);
  assert.ok(record, `${pathName} should be opened`);
  if (action) {
    assert.equal(record.action, action);
  }
  if (cl) {
    assert.equal(record.cl, cl);
  }
}

function assertNotOpenedFile(stdout: string, pathName: string, message?: string): void {
  assert.equal(openedFile(stdout, pathName), undefined, message ?? `${pathName} should not be opened`);
}

function pendingSnapshot(repoRoot: string): string {
  const worktrees = path.join(repoRoot, ".sd", "worktrees");
  if (!fs.existsSync(worktrees)) {
    return "";
  }
  const entries = fs.readdirSync(worktrees);
  if (entries.length === 0) {
    return "";
  }
  const pending = path.join(worktrees, entries[0], "pending.json");
  return fs.existsSync(pending) ? fs.readFileSync(pending, "utf8") : "";
}

describe("auto-discovery / basic detection", () => {
  it("an untracked file shows in sd opened as 'add' in default change", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.writeFile("new.txt", "new content\n");
      const out = await r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      assertOpenedFile(out.stdout, "new.txt", "add", "default");
    } finally {
      r.destroy();
    }
  });

  it("a modified tracked file shows in sd opened as 'edit'", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      r.writeFile("a.txt", "v2\n");
      const out = await r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      assertOpenedFile(out.stdout, "a.txt", "edit", "default");
    } finally {
      r.destroy();
    }
  });

  it("a tracked file deleted from worktree shows in sd opened as 'delete'", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      fs.unlinkSync(path.join(r.cwd, "a.txt"));
      const out = await r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      assertOpenedFile(out.stdout, "a.txt", "delete");
    } finally {
      r.destroy();
    }
  });

  it("multiple workspace changes all appear in sd opened with correct actions", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "f1"], ["b.txt", "b\n", "f2"], ["c.txt", "c\n", "f3"]] });
    try {
      r.writeFile("a.txt", "modified\n");
      r.writeFile("new.txt", "fresh\n");
      fs.unlinkSync(path.join(r.cwd, "c.txt"));
      const out = await r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      assertOpenedFile(out.stdout, "a.txt", "edit");
      assertOpenedFile(out.stdout, "new.txt", "add");
      assertOpenedFile(out.stdout, "c.txt", "delete");
    } finally {
      r.destroy();
    }
  });

  it("repeated sd opened invocations are idempotent (same output)", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      r.writeFile("a.txt", "v2\n");
      const o1 = await r.runSd(["opened"]);
      const o2 = await r.runSd(["opened"]);
      assert.equal(o1.status, 0);
      assert.equal(o2.status, 0);
      assert.deepEqual(
        openedRecords(o1.stdout),
        openedRecords(o2.stdout),
        "second run should produce identical opened data",
      );
    } finally {
      r.destroy();
    }
  });
});

describe("auto-discovery / sd opened shows ALL CLs by default", () => {
  it("sd opened (no flags) lists files in numbered CLs alongside default", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "f1"], ["b.txt", "v1\n", "f2"]] });
    try {
      // Promote b.txt to a numbered CL via explicit assign -c.
      r.writeFile("b.txt", "v2\n");
      const assigned = await r.runSd(["assign", "-c", "1234.0", "b.txt"]);
      assert.equal(assigned.status, 0, assigned.stderr);

      // Modify a.txt so it ends up as auto-edit in default.
      r.writeFile("a.txt", "v2\n");

      const out = await r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      assertOpenedFile(out.stdout, "a.txt", "edit", "default");
      assertOpenedFile(out.stdout, "b.txt", "edit", "1234.0");
    } finally {
      r.destroy();
    }
  });

  it("sd opened -c <cl> still scopes to that CL", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "f1"], ["b.txt", "v1\n", "f2"]] });
    try {
      r.writeFile("b.txt", "v2\n");
      await r.runSd(["assign", "-c", "1234.0", "b.txt"]);
      r.writeFile("a.txt", "v2\n");

      const out = await r.runSd(["opened", "-c", "1234.0"]);
      assert.equal(out.status, 0, out.stderr);
      assertOpenedFile(out.stdout, "b.txt");
      assertNotOpenedFile(out.stdout, "a.txt", "scoped -c output must not include other CLs");
    } finally {
      r.destroy();
    }
  });
});

describe("auto-discovery / cleanup", () => {
  it("modify then git restore removes the auto entry from sd opened", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      r.writeFile("a.txt", "v2\n");
      assertOpenedFile((await r.runSd(["opened"])).stdout, "a.txt");

      r.runGit(["restore", "a.txt"]);
      const out = await r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      assertNotOpenedFile(out.stdout, "a.txt", "restored file should be cleaned up");
    } finally {
      r.destroy();
    }
  });

  it("untracked then rm removes the auto entry from sd opened", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      r.writeFile("new.txt", "x\n");
      assertOpenedFile((await r.runSd(["opened"])).stdout, "new.txt");

      fs.unlinkSync(path.join(r.cwd, "new.txt"));
      const out = await r.runSd(["opened"]);
      assertNotOpenedFile(out.stdout, "new.txt");
    } finally {
      r.destroy();
    }
  });

  it("modify then git restore then re-modify shows entry again", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      r.writeFile("a.txt", "v2\n");
      r.runGit(["restore", "a.txt"]);
      r.writeFile("a.txt", "v3\n");
      const out = await r.runSd(["opened"]);
      assertOpenedFile(out.stdout, "a.txt", "edit");
    } finally {
      r.destroy();
    }
  });

  it("changing action (modify then rm) updates the entry", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      r.writeFile("a.txt", "v2\n");
      assertOpenedFile((await r.runSd(["opened"])).stdout, "a.txt", "edit");

      fs.unlinkSync(path.join(r.cwd, "a.txt"));
      const out = await r.runSd(["opened"]);
      assertOpenedFile(out.stdout, "a.txt", "delete");
    } finally {
      r.destroy();
    }
  });
});

describe("auto-discovery / explicit promotion preserves entries", () => {
  it("sd assign -c <cl> on an auto entry clears auto; git restore no longer drops it", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      r.writeFile("a.txt", "v2\n");
      // Auto-discover and then promote.
      const re = await r.runSd(["assign", "-c", "1234.0", "a.txt"]);
      assert.equal(re.status, 0, re.stderr);

      // Now restore the file in git. Numbered-CL entry should persist.
      r.runGit(["restore", "a.txt"]);
      const out = await r.runSd(["opened"]);
      assertOpenedFile(out.stdout, "a.txt", "edit", "1234.0");
    } finally {
      r.destroy();
    }
  });

  it("sd assign -c <cl> on an auto-discovered untracked file promotes it to that CL", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.writeFile("new.txt", "x\n");
      const a = await r.runSd(["assign", "-c", "1234.0", "new.txt"]);
      assert.equal(a.status, 0, `sd assign -c on auto entry should succeed, got: ${a.stderr}`);

      const out = await r.runSd(["opened"]);
      assertOpenedFile(out.stdout, "new.txt", "add", "1234.0");
    } finally {
      r.destroy();
    }
  });
});

describe("auto-discovery / explicit-in-numbered wins over auto", () => {
  it("a file explicitly in a numbered CL is NOT also auto-discovered into default", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      r.writeFile("a.txt", "v2\n");
      await r.runSd(["assign", "-c", "1234.0", "a.txt"]);

      // Make a further modification — it must NOT cause a second default entry.
      r.writeFile("a.txt", "v3\n");
      const out = await r.runSd(["opened"]);

      const matches = openedRecords(out.stdout).filter((record) => record.kind === "file" && record.path === "a.txt");
      assert.equal(matches.length, 1, `a.txt should appear exactly once, got ${matches.length}: ${out.stdout}`);
      assert.equal(matches[0]?.cl, "1234.0");
    } finally {
      r.destroy();
    }
  });

  it("re-bases an explicit CL workspacePath when the repo directory moved", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      r.writeFile("a.txt", "v2\n");
      const assigned = await r.runSd(["assign", "-c", "rename-cl", "a.txt"]);
      assert.equal(assigned.status, 0, assigned.stderr);

      const oldRoot = path.join(path.dirname(r.cwd), "old-repo");
      const pending = r.readPending();
      const entry = pending.changelists["rename-cl"]?.files.find((file) => file.depotPath === "//depot/a.txt");
      assert.ok(entry, "expected a pending entry for a.txt");
      entry.workspacePath = path.join(oldRoot, "a.txt");
      r.writePendingRaw(JSON.stringify(pending, null, 2));

      const out = await r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);

      const matches = openedRecords(out.stdout).filter((record) => record.kind === "file" && record.path === "a.txt");
      assert.equal(matches.length, 1, `a.txt should appear exactly once, got ${matches.length}: ${out.stdout}`);
      assert.equal(matches[0]?.cl, "rename-cl");
      assert.equal(matches[0]?.action, "edit");
      assert.equal(
        matches.filter((record) => record.kind === "file" && record.path === "a.txt" && record.cl === "default").length,
        0,
        `a.txt should not also appear in default, got ${out.stdout}`,
      );

      const rebased = r.readPending();
      const rebasedEntry = rebased.changelists["rename-cl"]?.files.find((file) => file.depotPath === "//depot/a.txt");
      assert.ok(rebasedEntry, "expected a pending entry after rebase");
      assert.equal(rebasedEntry.workspacePath, path.join(r.cwd, "a.txt"), "explicit entry workspacePath should be rebased to the current repo file path");
    } finally {
      r.destroy();
    }
  });
});

describe("auto-discovery / submit picks up auto entries", () => {
  it("sd submit -d <msg> with only auto-discovered files commits successfully", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      r.writeFile("a.txt", "v2\n");
      const sub = await r.runSd(["submit", "-d", "v2"]);
      assert.equal(sub.status, 0, `submit should succeed on auto entries, got: ${sub.stderr}`);

      // After submit, file matches HEAD; auto-discovery should not re-add it.
      const opened = await r.runSd(["opened"]);
      assertNotOpenedFile(opened.stdout, "a.txt", "submitted file should be cleaned up");
    } finally {
      r.destroy();
    }
  });

  it("sd submit -c <cl> only submits explicit files in that CL, not auto defaults", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "f1"], ["b.txt", "v1\n", "f2"]] });
    try {
      r.writeFile("a.txt", "v2\n");
      r.writeFile("b.txt", "v2\n");
      await r.runSd(["assign", "-c", "1234.0", "b.txt"]);

      const sub = await r.runSd(["submit", "-c", "1234.0", "-d", "b-only"]);
      assert.equal(sub.status, 0, sub.stderr);

      // a.txt was auto in default and should remain modified + opened.
      const opened = await r.runSd(["opened"]);
      assertOpenedFile(opened.stdout, "a.txt");
      assertNotOpenedFile(opened.stdout, "b.txt");
    } finally {
      r.destroy();
    }
  });
});

describe("auto-discovery / revert plays nicely", () => {
  it("sd revert <file> on auto-edit restores workspace and removes entry", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      r.writeFile("a.txt", "v2\n");
      const rv = await r.runSd(["revert", "a.txt"]);
      assert.equal(rv.status, 0, rv.stderr);
      assert.equal(r.readFile("a.txt"), "v1\n", "workspace should be restored");

      const opened = await r.runSd(["opened"]);
      assertNotOpenedFile(opened.stdout, "a.txt");
    } finally {
      r.destroy();
    }
  });

  it("sd revert <file> on auto-add (untracked) deletes the file", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.writeFile("new.txt", "x\n");
      const rv = await r.runSd(["revert", "new.txt"]);
      assert.equal(rv.status, 0, rv.stderr);

      assert.equal(fs.existsSync(path.join(r.cwd, "new.txt")), false, "untracked file should be deleted");
      const opened = await r.runSd(["opened"]);
      assertNotOpenedFile(opened.stdout, "new.txt");
    } finally {
      r.destroy();
    }
  });

  it("sd revert <file> on auto-delete (rm'd file) restores it from HEAD", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      fs.unlinkSync(path.join(r.cwd, "a.txt"));
      const rv = await r.runSd(["revert", "a.txt"]);
      assert.equal(rv.status, 0, rv.stderr);

      assert.equal(r.readFile("a.txt"), "v1\n", "deleted file should be restored");
      const opened = await r.runSd(["opened"]);
      assertNotOpenedFile(opened.stdout, "a.txt");
    } finally {
      r.destroy();
    }
  });

  it("sd revert -a reverts all auto + explicit entries", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "f1"], ["b.txt", "v1\n", "f2"]] });
    try {
      r.writeFile("a.txt", "v2\n");
      r.writeFile("b.txt", "v2\n");
      await r.runSd(["assign", "-c", "1234.0", "b.txt"]);

      const rv = await r.runSd(["revert", "-a"]);
      assert.equal(rv.status, 0, rv.stderr);

      assert.equal(r.readFile("a.txt"), "v1\n");
      assert.equal(r.readFile("b.txt"), "v1\n");
      const opened = await r.runSd(["opened"]);
      assertNotOpenedFile(opened.stdout, "a.txt");
      assertNotOpenedFile(opened.stdout, "b.txt");
    } finally {
      r.destroy();
    }
  });
});

describe("auto-discovery / path safety", () => {
  it("modifications inside .git/ are not auto-discovered", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      fs.writeFileSync(path.join(r.cwd, ".git", "junk.txt"), "should-not-appear\n");
      const out = await r.runSd(["opened"]);
      assertNotOpenedFile(out.stdout, ".git/junk.txt");
      assert.equal(openedRecords(out.stdout).some((record) => record.kind === "file" && record.path === "junk.txt"), false);
    } finally {
      r.destroy();
    }
  });

  it("gitignored files are not auto-discovered", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.writeFile(".gitignore", "ignored.txt\n");
      r.runGit(["add", ".gitignore"]);
      r.runGit(["commit", "-qm", "ignore"]);

      r.writeFile("ignored.txt", "secret\n");
      const out = await r.runSd(["opened"]);
      assertNotOpenedFile(out.stdout, "ignored.txt");
    } finally {
      r.destroy();
    }
  });

  it("untracked directories themselves do not appear as entries", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      fs.mkdirSync(path.join(r.cwd, "newdir"));
      r.writeFile("newdir/inner.txt", "x\n");
      const out = await r.runSd(["opened"]);
      // We want the file, not the directory itself.
      assertOpenedFile(out.stdout, "newdir/inner.txt", "add");
      assertNotOpenedFile(out.stdout, "newdir", "directory entry should not appear");
    } finally {
      r.destroy();
    }
  });
});

describe("auto-discovery / edge cases", () => {
  it("unmerged conflict files are skipped with a stderr warning", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      // Create a merge conflict on a.txt.
      const baseSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["update-ref", "refs/heads/branchA", baseSha]);
      r.runGit(["checkout", "branchA"]);
      r.writeFile("a.txt", "from-A\n");
      r.runGit(["commit", "-am", "A"]);
      r.runGit(["checkout", "main"]);
      r.writeFile("a.txt", "from-B\n");
      r.runGit(["commit", "-am", "B"]);
      const merge = r.runGit(["merge", "branchA"]);
      // Expect merge to fail with conflict; otherwise the scenario isn't reproducing.
      assert.notEqual(merge.status, 0, "merge should produce a conflict");

      const out = await r.runSd(["opened"]);
      // a.txt is unmerged; should NOT appear in opened.
      assertNotOpenedFile(out.stdout, "a.txt", "unmerged file must not be auto-discovered");
      assert.match(out.stderr, /unmerged|conflict/i, "should warn about the unmerged path");
    } finally {
      r.destroy();
    }
  });

  it("explicit numbered CL entry plus modification of a DIFFERENT file: both shown, no dup", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "f1"], ["b.txt", "v1\n", "f2"]] });
    try {
      r.writeFile("a.txt", "v2\n");
      await r.runSd(["assign", "-c", "1234.0", "a.txt"]);
      r.writeFile("b.txt", "v2\n");

      const out = await r.runSd(["opened"]);
      assertOpenedFile(out.stdout, "a.txt", "edit", "1234.0");
      assertOpenedFile(out.stdout, "b.txt", "edit", "default");
    } finally {
      r.destroy();
    }
  });

  it("symlink to a regular file is auto-discovered as add", async () => {
    const r = new TestRepo({ seed: [["a.txt", "target\n", "first"]] });
    try {
      if (!canSymlink(r)) {
        return;
      }
      r.mkSymlink("link.txt", "a.txt");
      const out = await r.runSd(["opened"]);
      assertOpenedFile(out.stdout, "link.txt", "add");
    } finally {
      r.destroy();
    }
  });
});

describe("auto-discovery / stale explicit opened diagnostics", () => {
  it("stale explicit opened records are reported on read surfaces without mutating pending state", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      r.writeFile("a.txt", "v2\n");
      const assigned = await r.runSd(["assign", "-c", "1234.0", "a.txt"]);
      assert.equal(assigned.status, 0, assigned.stderr);

      r.runGit(["restore", "a.txt"]);

      const pendingPath = r.workspacePendingPath();
      const pending = /* SAFETY: asserted as JsonRecord. */ JSON.parse(fs.readFileSync(pendingPath, "utf8")) as JsonRecord;
      const changelists = /* SAFETY: asserted as Record<string, { files?: JsonRecord[] }>. */ pending.changelists as Record<string, { files?: JsonRecord[] }>;
      const file = changelists["1234.0"]?.files?.[0];
      assert.ok(file, "expected explicit pending entry");
      file.haveRev = "bogus";
      fs.writeFileSync(pendingPath, JSON.stringify(pending, null, 2) + "\n", "utf8");

      const before = fs.readFileSync(pendingPath, "utf8");

      const opened = await r.runSd(["opened"]);
      assert.equal(opened.status, 0, opened.stderr);
      type AssertionContract3 = { data?: { diagnostics?: JsonRecord[] } };
const openedJson = /* SAFETY: asserted as AssertionContract3. */ JSON.parse(opened.stdout) as AssertionContract3;
      const openedDiagnostics = openedJson.data?.diagnostics ?? [];
      assert.equal(openedDiagnostics.length, 1, opened.stdout);
      assert.equal(openedDiagnostics[0]?.kind, "stale-opened");
      assert.match(String(openedDiagnostics[0]?.repairHint ?? ""), /assign|repair/i, opened.stdout);
      assert.equal(fs.readFileSync(pendingPath, "utf8"), before, "opened should not rewrite pending.json");

      const status = await r.runSd(["status"]);
      assert.equal(status.status, 0, status.stderr);
      type AssertionContract4 = { data?: { diagnostics?: JsonRecord[]; summary?: { staleOpened?: number } } };
const statusJson = /* SAFETY: asserted as AssertionContract4. */ JSON.parse(status.stdout) as AssertionContract4;
      const statusDiagnostics = statusJson.data?.diagnostics ?? [];
      assert.equal(statusDiagnostics.length, 1, status.stdout);
      assert.match(String(statusDiagnostics[0]?.repairHint ?? ""), /assign|repair/i, status.stdout);
      assert.equal(statusJson.data?.summary?.staleOpened, 1, status.stdout);
      assert.equal(fs.readFileSync(pendingPath, "utf8"), before, "status should not rewrite pending.json");

      const diff = await r.runSd(["diff"]);
      assert.equal(diff.status, 0, diff.stderr);
      assert.match(diff.stdout, /assign|repair/i, diff.stdout);
      assert.equal(fs.readFileSync(pendingPath, "utf8"), before, "diff should not rewrite pending.json");
    } finally {
      r.destroy();
    }
  });
});

describe("auto-discovery / no spurious writes", () => {
  it("dirty workspace: sd opened reports auto-discovered files without modifying pending.json", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      r.writeFile("a.txt", "v2\n");
      const before = pendingSnapshot(r.cwd);

      const opened = await r.runSd(["opened"]);
      assert.equal(opened.status, 0, opened.stderr);
      assertOpenedFile(opened.stdout, "a.txt", "edit", "default");
      const after = pendingSnapshot(r.cwd);
      assert.equal(after, before, "opened should report dirty files without writing pending.json");
    } finally {
      r.destroy();
    }
  });

  it("dirty workspace: sd diff renders auto-discovered files without modifying pending.json", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      r.writeFile("a.txt", "v2\n");
      const before = pendingSnapshot(r.cwd);

      const diff = await r.runSd(["diff"]);
      assert.equal(diff.status, 0, diff.stderr);
      assert.match(diff.stdout, /a\.txt/, diff.stdout);
      const after = pendingSnapshot(r.cwd);
      assert.equal(after, before, "diff should render dirty files without writing pending.json");
    } finally {
      r.destroy();
    }
  });
});

type ChangelistResultContract = { files: JsonRecord[]; collapsedDirs: Array<{ dir: string; count: number }> };
function changelist(stdout: string, cl: string): ChangelistResultContract {
  const json = parseJson(stdout);
  type AssertionContract5 = {
    changelists?: Array<{ cl: string; files?: JsonRecord[]; collapsedDirs?: Array<{ dir: string; count: number }> }>;
  };
const data = /* SAFETY: asserted as AssertionContract5. */ json.data as AssertionContract5;
  const block = (data.changelists ?? []).find((c) => c.cl === cl);
  return { files: block?.files ?? [], collapsedDirs: block?.collapsedDirs ?? [] };
}

describe("auto-discovery / sd opened <path> scopes to a subtree", () => {
  it("lists only opened files under the given subtree, excluding siblings", async () => {
    const r = new TestRepo({ seed: [["root.txt", "r\n", "first"]] });
    try {
      r.writeFile("sub/a.txt", "a\n");
      r.writeFile("sub/b.txt", "b\n");
      r.writeFile("other/c.txt", "c\n");
      r.writeFile("top.txt", "t\n");

      const scoped = await r.runSd(["opened", "sub"]);
      assert.equal(scoped.status, 0, scoped.stderr);
      assertOpenedFile(scoped.stdout, "sub/a.txt", "add");
      assertOpenedFile(scoped.stdout, "sub/b.txt", "add");
      assertNotOpenedFile(scoped.stdout, "other/c.txt", "sibling subtree must be excluded");
      assertNotOpenedFile(scoped.stdout, "top.txt", "root-level file must be excluded");
    } finally {
      r.destroy();
    }
  });

  it("unscoped sd opened still lists every subtree", async () => {
    const r = new TestRepo({ seed: [["root.txt", "r\n", "first"]] });
    try {
      r.writeFile("sub/a.txt", "a\n");
      r.writeFile("other/c.txt", "c\n");

      const out = await r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      assertOpenedFile(out.stdout, "sub/a.txt", "add");
      assertOpenedFile(out.stdout, "other/c.txt", "add");
    } finally {
      r.destroy();
    }
  });

  it("a scoped sd opened does not write pending.json", async () => {
    const r = new TestRepo({ seed: [["root.txt", "r\n", "first"]] });
    try {
      r.writeFile("sub/a.txt", "a\n");
      const before = pendingSnapshot(r.cwd);

      const scoped = await r.runSd(["opened", "sub"]);
      assert.equal(scoped.status, 0, scoped.stderr);
      const after = pendingSnapshot(r.cwd);
      assert.equal(after, before, "a scoped opened is read-only and must not persist");
    } finally {
      r.destroy();
    }
  });

  it("treats a scope with glob metacharacters as a literal directory name", async () => {
    const r = new TestRepo({ seed: [["root.txt", "r\n", "first"]] });
    try {
      r.writeFile("a[b]/c.txt", "c\n");
      r.writeFile("plain/d.txt", "d\n");

      const scoped = await r.runSd(["opened", "a[b]"]);
      assert.equal(scoped.status, 0, scoped.stderr);
      assertOpenedFile(scoped.stdout, "a[b]/c.txt", "add");
      assertNotOpenedFile(scoped.stdout, "plain/d.txt", "a literal '[b]' scope must not match other dirs as a char class");
    } finally {
      r.destroy();
    }
  });
});

describe("auto-discovery / sd opened collapses oversized directories", () => {
  it("rolls a directory with more than 1024 opened files into one summary line", async () => {
    const r = new TestRepo({ seed: [["root.txt", "r\n", "first"]] });
    try {
      const count = 1025;
      for (let i = 0; i < count; i++) {
        r.writeFile(`big/f${i}.txt`, `${i}\n`);
      }
      r.writeFile("kept.txt", "k\n");

      const out = await r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);

      const block = changelist(out.stdout, "default");
      const summary = block.collapsedDirs.find((d) => d.dir === "big");
      assert.ok(summary, "big/ should be collapsed into a summary");
      assert.equal(summary.count, count);
      assert.equal(
        block.files.filter((f) => isRuntimeString(f.path) && (/* SAFETY: asserted as string. */ f.path as string).startsWith("big/")).length,
        0,
        "collapsed directory files must be omitted from the file list",
      );
      assertOpenedFile(out.stdout, "kept.txt", "add");
    } finally {
      r.destroy();
    }
  });

  it("scoping into a collapsed directory lists its files individually", async () => {
    const r = new TestRepo({ seed: [["root.txt", "r\n", "first"]] });
    try {
      const count = 1025;
      for (let i = 0; i < count; i++) {
        r.writeFile(`big/f${i}.txt`, `${i}\n`);
      }

      const scoped = await r.runSd(["opened", "big"]);
      assert.equal(scoped.status, 0, scoped.stderr);

      const block = changelist(scoped.stdout, "default");
      assert.equal(block.collapsedDirs.length, 0, "direct files under the scope must not collapse");
      assert.equal(block.files.length, count, "every file in the scoped directory should be listed");
    } finally {
      r.destroy();
    }
  });
});
