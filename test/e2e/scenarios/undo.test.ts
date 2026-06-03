// E2E tests for `sd undo <cl> [-f]`.
//
// Semantics: undo a previously submitted changelist by opening the affected
// files for the inverse action in a NEW pending CL. The new CL contains:
//   - inverse-edit:   restored content from <sha>^:<path>, opened for edit.
//   - inverse-delete: file removed from disk, opened for delete.
//   - inverse-add:    restored content from <sha>^:<path>, opened for add.
//
// `-f` skips the "modified since CL" guard, allowing undo to overwrite
// later submitted edits to the same file with parent content.
//
// Critical invariants:
//   - The user's .git/index is never touched (I2). Disk only.
//   - Auto-discovered uncommitted edits to affected paths block undo;
//     `sd revert` first.
//   - Files currently opened in any pending CL block undo.
//   - haveRev for inverse edit/delete is the HEAD blob (post-CL),
//     because the user's "have" position is on the submitted state.
//     Inverse-add has no haveRev (no HEAD blob exists for that path).

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "../harness.js";

const skipAll = false;

// Helpers: many tests need to submit a CL and capture the SD CL id, since
// only submitted CLs (those in revmap) can be undone.
function seedAndSubmit(
  r: TestRepo,
  edits: Array<{ rel: string; content: string | null }>,
  desc: string,
): string {
  for (const e of edits) {
    if (e.content === null) {
      const rmd = r.runSd(["delete", e.rel]);
      if (rmd.status !== 0) {
        throw new Error(`pre-submit delete failed: ${rmd.stderr}`);
      }
    } else if (r.exists(e.rel)) {
      const ed = r.runSd(["edit", e.rel]);
      if (ed.status !== 0) {
        throw new Error(`pre-submit edit failed: ${ed.stderr}`);
      }
      r.writeFile(e.rel, e.content);
    } else {
      r.writeFile(e.rel, e.content);
      const ad = r.runSd(["add", e.rel]);
      if (ad.status !== 0) {
        throw new Error(`pre-submit add failed: ${ad.stderr}`);
      }
    }
  }
  const sub = r.runSd(["submit", "-d", desc]);
  if (sub.status !== 0) {
    throw new Error(`submit failed: ${sub.stderr}`);
  }
  const m = sub.stdout.match(/submitted as\s+(\S+)\s+\(commit/);
  if (!m) {
    throw new Error(`could not parse submitted CL from: ${sub.stdout}`);
  }
  return m[1];
}

describe("sd undo / contract", () => {
  it("undoing an edit restores parent content and opens for edit in a new CL", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "second");
      const undo = r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      assert.match(undo.stdout, /Change\s+\S+\s+created with 1 open file\(s\)/);
      assert.match(undo.stdout, /\/\/depot\/a\.txt#\S+ - opened for edit/);
      assert.equal(r.readFile("a.txt"), "v1\n", "working tree must hold parent content");
      const opened = r.runSd(["opened", "-a"]);
      assert.match(opened.stdout, /\/\/depot\/a\.txt#\S+ - edit/);
    } finally {
      r.destroy();
    }
  });

  it("undoing an add removes the file and opens it for delete in a new CL", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const cl = seedAndSubmit(r, [{ rel: "new.txt", content: "hello\n" }], "add new");
      assert.ok(r.exists("new.txt"), "precondition: file present after add submit");
      const undo = r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      assert.match(undo.stdout, /\/\/depot\/new\.txt#\S+ - opened for delete/);
      assert.ok(!r.exists("new.txt"), "file must be removed from working tree");
      const opened = r.runSd(["opened", "-a"]);
      assert.match(opened.stdout, /\/\/depot\/new\.txt#\S+ - delete/);
    } finally {
      r.destroy();
    }
  });

  it("undoing a delete restores the file from parent and opens for add", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "orig\n", "init"]] });
    try {
      const cl = seedAndSubmit(r, [{ rel: "a.txt", content: null }], "rm a");
      assert.ok(!r.exists("a.txt"), "precondition: deleted after submit");
      const undo = r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      assert.match(undo.stdout, /\/\/depot\/a\.txt#\S+ - opened for add/);
      assert.ok(r.exists("a.txt"));
      assert.equal(r.readFile("a.txt"), "orig\n");
      const opened = r.runSd(["opened", "-a"]);
      assert.match(opened.stdout, /\/\/depot\/a\.txt#\S+ - add/);
    } finally {
      r.destroy();
    }
  });

  it("multi-file mixed-action undo inverts every entry correctly", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [
        ["keep.txt", "k\n", "c1"],
        ["modme.txt", "m1\n", "c2"],
        ["killme.txt", "to-die\n", "c3"],
      ],
    });
    try {
      const cl = seedAndSubmit(
        r,
        [
          { rel: "modme.txt", content: "m2\n" },
          { rel: "killme.txt", content: null },
          { rel: "newfile.txt", content: "fresh\n" },
        ],
        "mixed",
      );
      const undo = r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      assert.match(undo.stdout, /Change\s+\S+\s+created with 3 open file\(s\)/);
      assert.match(undo.stdout, /\/\/depot\/modme\.txt\S* - opened for edit/);
      assert.match(undo.stdout, /\/\/depot\/killme\.txt\S* - opened for add/);
      assert.match(undo.stdout, /\/\/depot\/newfile\.txt\S* - opened for delete/);
      assert.equal(r.readFile("modme.txt"), "m1\n");
      assert.equal(r.readFile("killme.txt"), "to-die\n");
      assert.ok(!r.exists("newfile.txt"));
    } finally {
      r.destroy();
    }
  });
});

describe("sd undo / errors", () => {
  it("unknown CL → 'Change <cl> unknown.'", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const undo = r.runSd(["undo", "9999.9"]);
      assert.notEqual(undo.status, 0);
      assert.match(undo.stderr, /[Cc]hange\s+9999\.9\s+unknown/);
    } finally {
      r.destroy();
    }
  });

  it("pending (not-yet-submitted) CL → distinct 'pending' error pointing at sd revert", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const ed = r.runSd(["edit", "a.txt"]);
      assert.equal(ed.status, 0, ed.stderr);
      // Find the pending CL id by calling opened -a (default CL has files now).
      // Use sd change -i to mint a numbered pending CL and put a file in it.
      const mk = r.runSd(["change", "-i"], { input: "Change: new\nDescription:\n\tpending work\n" });
      assert.equal(mk.status, 0, mk.stderr);
      const m = mk.stdout.match(/Change\s+(\S+)\s+created/);
      assert.ok(m, `could not parse new CL: ${mk.stdout}`);
      const pendingCl = m![1];
      const reopen = r.runSd(["reopen", "-c", pendingCl, "a.txt"]);
      assert.equal(reopen.status, 0, reopen.stderr);
      const undo = r.runSd(["undo", pendingCl]);
      assert.notEqual(undo.status, 0);
      assert.match(undo.stderr, /pending|sd revert/i, `expected pending hint, got: ${undo.stderr}`);
    } finally {
      r.destroy();
    }
  });

  it("undoing the initial commit (no parent) → 'cannot undo initial commit' error", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      // The initial commit has no SD CL. We must lazily mint one via describe.
      const sha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const desc = r.runSd(["describe", sha]);
      assert.equal(desc.status, 0, desc.stderr);
      // After describe, mintLazy assigned a CL. Read revmap.
      const opened = r.runSd(["changes", "-m", "5"]);
      const cl = (opened.stdout.match(/Change\s+(\S+)\s+on/) ?? [])[1];
      assert.ok(cl, `could not parse minted CL: ${opened.stdout}`);
      const undo = r.runSd(["undo", cl!]);
      assert.notEqual(undo.status, 0);
      assert.match(undo.stderr, /initial commit|no parent|root/i);
    } finally {
      r.destroy();
    }
  });

  it("merge commit (multiple parents) is rejected", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.runGit(["checkout", "-q", "-b", "feature"]);
      r.writeFile("b.txt", "b\n");
      r.runGit(["add", "b.txt"]);
      r.runGit(["commit", "-qm", "feat"]);
      r.runGit(["checkout", "-q", "main"]);
      r.runGit(["merge", "--no-ff", "-m", "merge", "feature"]);
      const mergeSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const desc = r.runSd(["describe", mergeSha]);
      assert.equal(desc.status, 0, desc.stderr);
      const ch = r.runSd(["changes", "-m", "5"]);
      const m = ch.stdout.match(/Change\s+(\S+)\s+on/);
      assert.ok(m, `could not parse minted CL: ${ch.stdout}`);
      const undo = r.runSd(["undo", m![1]]);
      assert.notEqual(undo.status, 0);
      assert.match(undo.stderr, /merge|multiple parents/i);
    } finally {
      r.destroy();
    }
  });

  it("stale revmap (CL points at SHA no longer in git) → clean error, not crash", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      // Force a CL into revmap pointing at a non-existent sha by submitting,
      // then expiring the commit via git gc + ref rewind.
      const cl = seedAndSubmit(r, [{ rel: "a.txt", content: "b\n" }], "real");
      r.runGit(["reset", "--hard", "HEAD~1"]);
      r.runGit(["reflog", "expire", "--expire=now", "--all"]);
      r.runGit(["gc", "--prune=now", "--quiet"]);
      const undo = r.runSd(["undo", cl]);
      assert.notEqual(undo.status, 0);
      assert.match(undo.stderr, /not found|missing|unknown|object/i, `expected stale-sha error, got: ${undo.stderr}`);
    } finally {
      r.destroy();
    }
  });

  it("no positional → usage error", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const undo = r.runSd(["undo"]);
      assert.notEqual(undo.status, 0);
    } finally {
      r.destroy();
    }
  });
});

describe("sd undo / safety guards", () => {
  it("affected file currently opened in a pending CL → 'already opened' error", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      const ed = r.runSd(["edit", "a.txt"]);
      assert.equal(ed.status, 0, ed.stderr);
      const undo = r.runSd(["undo", cl]);
      assert.notEqual(undo.status, 0);
      assert.match(undo.stderr, /already opened|opened for/i);
    } finally {
      r.destroy();
    }
  });

  it("auto-discovered uncommitted edit to affected file blocks undo (must revert first)", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      r.writeFile("a.txt", "dirty\n");
      const undo = r.runSd(["undo", cl]);
      assert.notEqual(undo.status, 0);
      assert.match(undo.stderr, /already opened|modified|revert/i);
    } finally {
      r.destroy();
    }
  });

  it("staged change to affected path blocks undo even with -f", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      // Stage a different content directly in git index. Auto-discovery
      // promotes any git status entry (including index-only) into the
      // default CL, so the "already opened" guard is what blocks undo here.
      // The safety guarantee holds: undo cannot silently clobber the
      // staged content.
      r.writeFile("a.txt", "staged\n");
      r.runGit(["add", "a.txt"]);
      r.writeFile("a.txt", "v2\n");
      const undo = r.runSd(["undo", cl, "-f"]);
      assert.notEqual(undo.status, 0, `expected staged conflict, got stdout: ${undo.stdout}`);
      assert.match(undo.stderr, /already opened|staged|index|revert/i);
    } finally {
      r.destroy();
    }
  });

  it("later submitted change to affected file blocks undo WITHOUT -f", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      seedAndSubmit(r, [{ rel: "a.txt", content: "v3\n" }], "edit again");
      const undo = r.runSd(["undo", cl]);
      assert.notEqual(undo.status, 0);
      assert.match(undo.stderr, /modified since|later changes|use.*-f/i);
    } finally {
      r.destroy();
    }
  });

  it("later submitted change to affected file ALLOWED with -f and overwrites with parent content", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      seedAndSubmit(r, [{ rel: "a.txt", content: "v3\n" }], "edit again");
      const undo = r.runSd(["undo", cl, "-f"]);
      assert.equal(undo.status, 0, undo.stderr);
      assert.equal(r.readFile("a.txt"), "v1\n", "force-undo overwrites with parent content");
    } finally {
      r.destroy();
    }
  });

  it("undo of inverse-add (D-original) where an untracked file already occupies the path → error", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "orig\n", "init"]] });
    try {
      const cl = seedAndSubmit(r, [{ rel: "a.txt", content: null }], "rm a");
      r.writeFile("a.txt", "squatter\n");
      const undo = r.runSd(["undo", cl]);
      assert.notEqual(undo.status, 0);
      assert.match(undo.stderr, /already exists|untracked|would overwrite|already opened/i);
    } finally {
      r.destroy();
    }
  });
});

describe("sd undo / round trip and integration", () => {
  it("the new CL persists and shows in `sd opened` after undo", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      const undo = r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      const newCl = (undo.stdout.match(/Change\s+(\S+)\s+created/) ?? [])[1];
      assert.ok(newCl, `could not parse new CL: ${undo.stdout}`);
      const opened = r.runSd(["opened", "-c", newCl!]);
      assert.match(opened.stdout, /\/\/depot\/a\.txt/);
    } finally {
      r.destroy();
    }
  });

  it("submitting the undo CL produces a valid revert commit at HEAD", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      const undo = r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      const newCl = (undo.stdout.match(/Change\s+(\S+)\s+created/) ?? [])[1]!;
      const sub = r.runSd(["submit", "-c", newCl]);
      assert.equal(sub.status, 0, sub.stderr);
      assert.equal(r.readFile("a.txt"), "v1\n");
      const headTree = r.runGit(["show", "HEAD:a.txt"]).stdout;
      assert.equal(headTree, "v1\n");
    } finally {
      r.destroy();
    }
  });

  it("repeating undo on the SAME CL after submitting the undo blocks WITHOUT -f", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      const undo1 = r.runSd(["undo", cl]);
      assert.equal(undo1.status, 0, undo1.stderr);
      const newCl = (undo1.stdout.match(/Change\s+(\S+)\s+created/) ?? [])[1]!;
      const sub = r.runSd(["submit", "-c", newCl]);
      assert.equal(sub.status, 0, sub.stderr);
      const undo2 = r.runSd(["undo", cl]);
      assert.notEqual(undo2.status, 0, "second undo of same CL must block without -f");
    } finally {
      r.destroy();
    }
  });

  it("binary file undo: edit of a binary file round-trips byte-for-byte", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["data.bin", "x", "init"]] });
    try {
      // Seed phase wrote text. Replace with real binary content for the
      // PRE-CL state by force-writing through git directly.
      const before = Buffer.from([0x00, 0xff, 0x10, 0x20, 0x00, 0x42]);
      r.writeBytes("data.bin", before);
      r.runGit(["add", "data.bin"]);
      r.runGit(["commit", "-qm", "seed binary"]);
      const after = Buffer.from([0xde, 0xad, 0xbe, 0xef, 0x00, 0x00, 0x01]);
      const ed = r.runSd(["edit", "data.bin"]);
      assert.equal(ed.status, 0, ed.stderr);
      r.writeBytes("data.bin", after);
      const sub = r.runSd(["submit", "-d", "replace binary"]);
      assert.equal(sub.status, 0, sub.stderr);
      const cl = sub.stdout.match(/submitted as\s+(\S+)/)![1];
      const undo = r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      assert.deepEqual(r.readBytes("data.bin"), before, "binary content must restore byte-for-byte");
    } finally {
      r.destroy();
    }
  });

  it("nested-directory undo: deleted file restoration recreates the directory", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["src/deep/nested/a.txt", "orig\n", "init"]] });
    try {
      const cl = seedAndSubmit(r, [{ rel: "src/deep/nested/a.txt", content: null }], "rm nested");
      assert.ok(!r.exists("src/deep/nested/a.txt"));
      const undo = r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      assert.ok(r.exists("src/deep/nested/a.txt"), "nested directory must be recreated");
      assert.equal(r.readFile("src/deep/nested/a.txt"), "orig\n");
    } finally {
      r.destroy();
    }
  });

  it("path with spaces is parsed and restored correctly (NUL-delimited diff)", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a b c.txt", "orig\n", "init"]] });
    try {
      const cl = seedAndSubmit(r, [{ rel: "a b c.txt", content: "edited\n" }], "edit spaced");
      const undo = r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      assert.equal(r.readFile("a b c.txt"), "orig\n");
    } finally {
      r.destroy();
    }
  });
});

describe("sd undo / pretty integration", () => {
  it("the undo CL renders correctly in `sd opened -p`", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      const undo = r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      const newCl = (undo.stdout.match(/Change\s+(\S+)\s+created/) ?? [])[1]!;
      const opened = r.runSd(["opened", "-p"]);
      assert.equal(opened.status, 0, opened.stderr);
      assert.match(opened.stdout, new RegExp(newCl.replace(/\./g, "\\.") + "\\s+\\(1 file\\)"));
      assert.match(opened.stdout, /a\.txt/);
    } finally {
      r.destroy();
    }
  });
});
