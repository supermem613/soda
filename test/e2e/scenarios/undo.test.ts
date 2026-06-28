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

type JsonScalar = string | number | boolean;
type JsonRecord = Record<string, JsonScalar | JsonScalar[]>;

function json(res: { stdout: string }): { ok: boolean; command: string; data: JsonRecord[]; error?: string; hint?: string } {
  return JSON.parse(res.stdout);
}

function values(v: JsonScalar | JsonScalar[] | undefined): string[] {
  if (Array.isArray(v)) {
    return v.map(String);
  }
  return v === undefined ? [] : [String(v)];
}

function openedFiles(res: { stdout: string }): JsonRecord[] {
  const data = (JSON.parse(res.stdout) as {
    data: { changelists: Array<{ cl: string; files: JsonRecord[] }> };
  }).data;
  return data.changelists.flatMap((c) => c.files.map((f) => ({ ...f, cl: c.cl })));
}

// Helpers: many tests need to submit a CL and capture the resulting commit
// sha, since a submitted change is identified by its sha.
async function seedAndSubmit(
  r: TestRepo,
  edits: Array<{ rel: string; content: string | null }>,
  desc: string,
): Promise<string> {
  for (const e of edits) {
    if (e.content === null) {
      const rmd = await r.open("delete", [e.rel]);
      if (rmd.status !== 0) {
        throw new Error(`pre-submit delete failed: ${rmd.stderr}`);
      }
    } else if (r.exists(e.rel)) {
      const ed = await r.open("edit", [e.rel], { content: e.content });
      if (ed.status !== 0) {
        throw new Error(`pre-submit edit failed: ${ed.stderr}`);
      }
    } else {
      const ad = await r.open("add", [e.rel], { content: e.content });
      if (ad.status !== 0) {
        throw new Error(`pre-submit add failed: ${ad.stderr}`);
      }
    }
  }
  const sub = await r.runSd(["submit", "-d", desc]);
  if (sub.status !== 0) {
    throw new Error(`submit failed: ${sub.stderr}`);
  }
  const sha = String(json(sub).data[0].submittedChange);
  if (!/^[0-9a-f]{7,40}$/.test(sha)) {
    throw new Error(`could not parse submitted sha from: ${sub.stdout}`);
  }
  return sha;
}

describe("sd undo / contract", () => {
  it("undoing an edit restores parent content and opens for edit in a new CL", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = await seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "second");
      const undo = await r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      assert.equal(values(json(undo).data[0].paths).length, 1);
      assert.deepEqual(values(json(undo).data[0].paths), ["a.txt"]);
      assert.equal(r.readFile("a.txt"), "v1\n", "working tree must hold parent content");
      const opened = await r.runSd(["opened", "-a"]);
      assert.equal(openedFiles(opened).find((f) => f.path === "a.txt")?.action, "edit");
    } finally {
      r.destroy();
    }
  });

  it("undoing an add removes the file and opens it for delete in a new CL", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const cl = await seedAndSubmit(r, [{ rel: "new.txt", content: "hello\n" }], "add new");
      assert.ok(r.exists("new.txt"), "precondition: file present after add submit");
      const undo = await r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      assert.deepEqual(values(json(undo).data[0].paths), ["new.txt"]);
      assert.ok(!r.exists("new.txt"), "file must be removed from working tree");
      const opened = await r.runSd(["opened", "-a"]);
      assert.equal(openedFiles(opened).find((f) => f.path === "new.txt")?.action, "delete");
    } finally {
      r.destroy();
    }
  });

  it("undoing a delete restores the file from parent and opens for add", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "orig\n", "init"]] });
    try {
      const cl = await seedAndSubmit(r, [{ rel: "a.txt", content: null }], "rm a");
      assert.ok(!r.exists("a.txt"), "precondition: deleted after submit");
      const undo = await r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      assert.deepEqual(values(json(undo).data[0].paths), ["a.txt"]);
      assert.ok(r.exists("a.txt"));
      assert.equal(r.readFile("a.txt"), "orig\n");
      const opened = await r.runSd(["opened", "-a"]);
      assert.equal(openedFiles(opened).find((f) => f.path === "a.txt")?.action, "add");
    } finally {
      r.destroy();
    }
  });

  it("multi-file mixed-action undo inverts every entry correctly", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["keep.txt", "k\n", "c1"],
        ["modme.txt", "m1\n", "c2"],
        ["killme.txt", "to-die\n", "c3"],
      ],
    });
    try {
      const cl = await seedAndSubmit(
        r,
        [
          { rel: "modme.txt", content: "m2\n" },
          { rel: "killme.txt", content: null },
          { rel: "newfile.txt", content: "fresh\n" },
        ],
        "mixed",
      );
      const undo = await r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      const paths = values(json(undo).data[0].paths);
      assert.ok(paths.includes("modme.txt"));
      assert.ok(paths.includes("killme.txt"));
      assert.ok(paths.includes("newfile.txt"));
      const files = openedFiles(await r.runSd(["opened", "-a"]));
      assert.equal(files.find((f) => f.path === "modme.txt")?.action, "edit");
      assert.equal(files.find((f) => f.path === "killme.txt")?.action, "add");
      assert.equal(files.find((f) => f.path === "newfile.txt")?.action, "delete");
      assert.equal(r.readFile("modme.txt"), "m1\n");
      assert.equal(r.readFile("killme.txt"), "to-die\n");
      assert.ok(!r.exists("newfile.txt"));
    } finally {
      r.destroy();
    }
  });
});

describe("sd undo / errors", () => {
  it("unknown CL → 'Change <cl> unknown.'", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const undo = await r.runSd(["undo", "9999.9"]);
      assert.notEqual(undo.status, 0);
      assert.match(json(undo).error ?? "", /[Cc]hange\s+9999\.9\s+unknown/);
    } finally {
      r.destroy();
    }
  });

  it("pending (not-yet-submitted) CL → distinct 'pending' error pointing at sd revert", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const ed = await r.open("edit", ["a.txt"]);
      assert.equal(ed.status, 0, ed.stderr);
      // Mint a named pending CL and route the opened file into it.
      const pendingCl = "pending-work";
      const mk = await r.runSd(["change", pendingCl]);
      assert.equal(mk.status, 0, mk.stderr);
      const reopen = await r.runSd(["reopen", "-c", pendingCl, "a.txt"]);
      assert.equal(reopen.status, 0, reopen.stderr);
      const undo = await r.runSd(["undo", pendingCl]);
      assert.notEqual(undo.status, 0);
      const out = json(undo);
      assert.match(`${out.error ?? ""} ${out.hint ?? ""}`, /pending|sd revert/i, `expected pending hint, got: ${undo.stdout}`);
    } finally {
      r.destroy();
    }
  });

  it("undoing the initial commit (no parent) → 'cannot undo initial commit' error", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      // A submitted change is identified by its commit sha; the initial
      // commit has no parent and so cannot be undone.
      const sha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const undo = await r.runSd(["undo", sha]);
      assert.notEqual(undo.status, 0);
      assert.match(json(undo).error ?? "", /initial commit|no parent|root/i);
    } finally {
      r.destroy();
    }
  });

  it("merge commit (multiple parents) is rejected", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.runGit(["checkout", "-q", "-b", "feature"]);
      r.writeFile("b.txt", "b\n");
      r.runGit(["add", "b.txt"]);
      r.runGit(["commit", "-qm", "feat"]);
      r.runGit(["checkout", "-q", "main"]);
      r.runGit(["merge", "--no-ff", "-m", "merge", "feature"]);
      const mergeSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const undo = await r.runSd(["undo", mergeSha]);
      assert.notEqual(undo.status, 0);
      assert.match(json(undo).error ?? "", /merge|multiple parents/i);
    } finally {
      r.destroy();
    }
  });

  it("stale sha (commit no longer in git) → clean error, not crash", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      // Submit to capture a sha, then expire the commit via reset + gc so
      // the object is gone. undo must surface a clean error, not crash.
      const cl = await seedAndSubmit(r, [{ rel: "a.txt", content: "b\n" }], "real");
      r.runGit(["reset", "--hard", "HEAD~1"]);
      r.runGit(["reflog", "expire", "--expire=now", "--all"]);
      r.runGit(["gc", "--prune=now", "--quiet"]);
      const undo = await r.runSd(["undo", cl]);
      assert.notEqual(undo.status, 0);
      assert.match(json(undo).error ?? "", /not found|missing|unknown|object/i, `expected stale-sha error, got: ${undo.stdout}`);
    } finally {
      r.destroy();
    }
  });

  it("no positional → usage error", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const undo = await r.runSd(["undo"]);
      assert.notEqual(undo.status, 0);
    } finally {
      r.destroy();
    }
  });
});

describe("sd undo / safety guards", () => {
  it("affected file currently opened in a pending CL → 'already opened' error", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = await seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      const ed = await r.open("edit", ["a.txt"]);
      assert.equal(ed.status, 0, ed.stderr);
      const undo = await r.runSd(["undo", cl]);
      assert.notEqual(undo.status, 0);
      assert.match(json(undo).error ?? "", /already opened|opened for/i);
    } finally {
      r.destroy();
    }
  });

  it("auto-discovered uncommitted edit to affected file blocks undo (must revert first)", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = await seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      r.writeFile("a.txt", "dirty\n");
      const undo = await r.runSd(["undo", cl]);
      assert.notEqual(undo.status, 0);
      const out = json(undo);
      assert.match(`${out.error ?? ""} ${out.hint ?? ""}`, /already opened|modified|revert/i);
    } finally {
      r.destroy();
    }
  });

  it("staged change to affected path blocks undo even with -f", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = await seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      // Stage a different content directly in git index. Auto-discovery
      // promotes any git status entry (including index-only) into the
      // default CL, so the "already opened" guard is what blocks undo here.
      // The safety guarantee holds: undo cannot silently clobber the
      // staged content.
      r.writeFile("a.txt", "staged\n");
      r.runGit(["add", "a.txt"]);
      r.writeFile("a.txt", "v2\n");
      const undo = await r.runSd(["undo", cl, "-f"]);
      assert.notEqual(undo.status, 0, `expected staged conflict, got stdout: ${undo.stdout}`);
      const out = json(undo);
      assert.match(`${out.error ?? ""} ${out.hint ?? ""}`, /already opened|staged|index|revert/i);
    } finally {
      r.destroy();
    }
  });

  it("later submitted change to affected file blocks undo WITHOUT -f", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = await seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      await seedAndSubmit(r, [{ rel: "a.txt", content: "v3\n" }], "edit again");
      const undo = await r.runSd(["undo", cl]);
      assert.notEqual(undo.status, 0);
      const out = json(undo);
      assert.match(`${out.error ?? ""} ${out.hint ?? ""}`, /modified since|later changes|use.*-f/i);
    } finally {
      r.destroy();
    }
  });

  it("later submitted change to affected file ALLOWED with -f and overwrites with parent content", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = await seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      await seedAndSubmit(r, [{ rel: "a.txt", content: "v3\n" }], "edit again");
      const undo = await r.runSd(["undo", cl, "-f"]);
      assert.equal(undo.status, 0, undo.stderr);
      assert.equal(r.readFile("a.txt"), "v1\n", "force-undo overwrites with parent content");
    } finally {
      r.destroy();
    }
  });

  it("undo of inverse-add (D-original) where an untracked file already occupies the path → error", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "orig\n", "init"]] });
    try {
      const cl = await seedAndSubmit(r, [{ rel: "a.txt", content: null }], "rm a");
      r.writeFile("a.txt", "squatter\n");
      const undo = await r.runSd(["undo", cl]);
      assert.notEqual(undo.status, 0);
      assert.match(json(undo).error ?? "", /already exists|untracked|would overwrite|already opened/i);
    } finally {
      r.destroy();
    }
  });
});

describe("sd undo / round trip and integration", () => {
  it("the new CL persists and shows in `sd opened` after undo", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = await seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      const undo = await r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      const newCl = String(json(undo).data[0].cl);
      assert.ok(newCl, `could not parse new CL: ${undo.stdout}`);
      const opened = await r.runSd(["opened", "-c", newCl!]);
      assert.ok(openedFiles(opened).some((f) => f.path === "a.txt"));
    } finally {
      r.destroy();
    }
  });

  it("submitting the undo CL produces a valid revert commit at HEAD", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = await seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      const undo = await r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      const newCl = String(json(undo).data[0].cl);
      const sub = await r.runSd(["submit", "-c", newCl]);
      assert.equal(sub.status, 0, sub.stderr);
      assert.equal(r.readFile("a.txt"), "v1\n");
      const headTree = r.runGit(["show", "HEAD:a.txt"]).stdout;
      assert.equal(headTree, "v1\n");
    } finally {
      r.destroy();
    }
  });

  it("repeating undo on the SAME CL after submitting the undo blocks WITHOUT -f", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = await seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      const undo1 = await r.runSd(["undo", cl]);
      assert.equal(undo1.status, 0, undo1.stderr);
      const newCl = String(json(undo1).data[0].cl);
      const sub = await r.runSd(["submit", "-c", newCl]);
      assert.equal(sub.status, 0, sub.stderr);
      const undo2 = await r.runSd(["undo", cl]);
      assert.notEqual(undo2.status, 0, "second undo of same CL must block without -f");
    } finally {
      r.destroy();
    }
  });

  it("binary file undo: edit of a binary file round-trips byte-for-byte", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["data.bin", "x", "init"]] });
    try {
      // Seed phase wrote text. Replace with real binary content for the
      // PRE-CL state by force-writing through git directly.
      const before = Buffer.from([0x00, 0xff, 0x10, 0x20, 0x00, 0x42]);
      r.writeBytes("data.bin", before);
      r.runGit(["add", "data.bin"]);
      r.runGit(["commit", "-qm", "seed binary"]);
      const after = Buffer.from([0xde, 0xad, 0xbe, 0xef, 0x00, 0x00, 0x01]);
      r.writeBytes("data.bin", after);
      const sub = await r.runSd(["submit", "-d", "replace binary"]);
      assert.equal(sub.status, 0, sub.stderr);
      const cl = String(json(sub).data[0].submittedChange);
      const undo = await r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      assert.deepEqual(r.readBytes("data.bin"), before, "binary content must restore byte-for-byte");
    } finally {
      r.destroy();
    }
  });

  it("nested-directory undo: deleted file restoration recreates the directory", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["src/deep/nested/a.txt", "orig\n", "init"]] });
    try {
      const cl = await seedAndSubmit(r, [{ rel: "src/deep/nested/a.txt", content: null }], "rm nested");
      assert.ok(!r.exists("src/deep/nested/a.txt"));
      const undo = await r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      assert.ok(r.exists("src/deep/nested/a.txt"), "nested directory must be recreated");
      assert.equal(r.readFile("src/deep/nested/a.txt"), "orig\n");
    } finally {
      r.destroy();
    }
  });

  it("path with spaces is parsed and restored correctly (NUL-delimited diff)", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a b c.txt", "orig\n", "init"]] });
    try {
      const cl = await seedAndSubmit(r, [{ rel: "a b c.txt", content: "edited\n" }], "edit spaced");
      const undo = await r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      assert.equal(r.readFile("a b c.txt"), "orig\n");
    } finally {
      r.destroy();
    }
  });
});

describe("sd undo / pretty integration", () => {
  it("the undo CL renders correctly in `sd opened` JSON", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const cl = await seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      const undo = await r.runSd(["undo", cl]);
      assert.equal(undo.status, 0, undo.stderr);
      const newCl = String(json(undo).data[0].cl);
      const opened = await r.runSd(["opened", "-a"]);
      assert.equal(opened.status, 0, opened.stderr);
      const openedData = (JSON.parse(opened.stdout) as {
        data: { changelists: Array<{ cl: string; files: JsonRecord[] }> };
      }).data;
      assert.ok(openedData.changelists.some((c) => c.cl === newCl && c.files.length === 1));
      assert.ok(openedFiles(opened).some((f) => f.path === "a.txt" && f.cl === newCl));
    } finally {
      r.destroy();
    }
  });
});
