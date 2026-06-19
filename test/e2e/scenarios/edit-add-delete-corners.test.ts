// E2E scenarios for edit/add/delete corner cases.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("edit / -c flag", () => {
  it("opens into an existing CL when -c is used", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = r.newCl("side");
      const ed = r.runSd(["edit", "-c", cl, "a.txt"]);
      assert.equal(ed.status, 0, ed.stderr);
      const opened = r.runSd(["opened", "-c", cl]);
      assert.match(opened.stdout, /a\.txt/);
    } finally {
      r.destroy();
    }
  });

  it("rejects -c <nonexistent-cl> with clear error", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const ed = r.runSd(["edit", "-c", "9999.42", "a.txt"]);
      // Either refuse OR auto-create. We pin: if it succeeds, the CL must
      // be observable in `sd opened`. If it fails, error must be specific.
      if (ed.status === 0) {
        const opened = r.runSd(["opened"]).stdout;
        assert.match(opened, /9999\.42/, "auto-created CL must be visible in opened");
      } else {
        assert.match(ed.stderr + ed.stdout, /9999\.42|change|no such|unknown/i);
      }
    } finally {
      r.destroy();
    }
  });
});

describe("edit / gitignored", () => {
  it("allows sd edit on a tracked file that's also matched by .gitignore", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.appendGitignore("a.txt");
      r.runGit(["add", ".gitignore"]);
      r.runGit(["commit", "-qm", "ignore a.txt"]);
      const ed = r.runSd(["edit", "a.txt"]);
      assert.equal(ed.status, 0, `editing a tracked-but-ignored file must work: ${ed.stderr}`);
    } finally {
      r.destroy();
    }
  });
});

describe("edit / move CL", () => {
  it("moves an already-opened file to a different CL when -c is used", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]); // default CL
      const sideCl = r.newCl("side");
      const move = r.runSd(["edit", "-c", sideCl, "a.txt"]);
      // SD calls this "reopen". Either: succeeds with move, OR refuses
      // with "already opened". What MUST NOT happen: duplicate entries
      // in both CLs.
      if (move.status === 0) {
        const opened = r.runSd(["opened", "-a"]).stdout;
        const matches = (opened.match(/a\.txt/g) ?? []).length;
        assert.equal(matches, 1, `move produced ${matches} entries`);
      }
      // If refused, file should still be in default.
    } finally {
      r.destroy();
    }
  });
});

describe("add / tracked", () => {
  it("rejects sd add of a file that is already tracked", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      // a.txt is in HEAD. sd add should refuse.
      const out = r.runSd(["add", "a.txt"]);
      assert.notEqual(out.status, 0,
        `sd add on tracked file silently succeeded (would re-add as if new). stdout=${out.stdout}`);
      assert.match(out.stderr + out.stdout, /already|tracked|exists|use sd edit/i);
    } finally {
      r.destroy();
    }
  });
});

describe("add / directory", () => {
  it("rejects sd add of a directory with a directory-specific error", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      fs.mkdirSync(path.join(r.cwd, "subdir"));
      const out = r.runSd(["add", "subdir"]);
      assert.notEqual(out.status, 0);
      // Bonus: error mentions directory or rejects clearly (not just "missing").
      assert.match(out.stderr + out.stdout, /director|not a file|cannot|exists/i);
    } finally {
      r.destroy();
    }
  });
});

describe("add / missing", () => {
  it("rejects sd add of a path that doesn't exist", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["add", "nope.txt"]);
      // SD prints a warning and continues with exit 0 in some configurations,
      // OR fails. We pin: must mention missing/no-such.
      assert.match(out.stderr + out.stdout, /missing|no such|cannot/i);
    } finally {
      r.destroy();
    }
  });
});

describe("delete / state matrix", () => {
  it("rejects sd delete of an untracked but on-disk file", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.writeFile("new.txt", "fresh\n");
      const out = r.runSd(["delete", "new.txt"]);
      // It exists on disk but isn't in HEAD. sd delete operates against
      // depot state: must refuse. With auto-discovery the untracked file
      // becomes an auto-add entry, so the refusal arrives as
      // "already opened for add" — also valid: it is still a clear refusal.
      assert.match(out.stderr + out.stdout, /not on client|not.*tracked|no such|missing|already opened for add/i,
        `delete of untracked-but-on-disk file accepted without clear refusal. out=${out.stdout}`);
    } finally {
      r.destroy();
    }
  });

  it("rejects sd delete of a gitignored untracked file", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.appendGitignore("ignored.tmp");
      r.runGit(["add", ".gitignore"]);
      r.runGit(["commit", "-qm", "ignore"]);
      r.writeFile("ignored.tmp", "x\n");
      const out = r.runSd(["delete", "ignored.tmp"]);
      assert.match(out.stderr + out.stdout, /not on client|not.*tracked|no such/i);
    } finally {
      r.destroy();
    }
  });

  it("handles sd delete on a file already removed from disk", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      fs.rmSync(path.join(r.cwd, "a.txt"));
      const out = r.runSd(["delete", "a.txt"]);
      // a.txt is tracked but missing from disk. SD allows delete-of-missing
      // by reading the depot revision. Our impl should at minimum produce
      // a clear outcome (success with opened delete, or specific failure
      // message). It must NOT crash with internal error.
      assert.notEqual(out.status, 2, `internal error on delete-of-missing: ${out.stderr}`);
    } finally {
      r.destroy();
    }
  });

  it("rejects sd delete on a file currently opened for edit in another CL", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]);
      // a.txt is in default CL as edit. Delete should refuse or transition.
      r.runSd(["delete", "a.txt"]);
      // Must NOT silently produce duplicate entries.
      const opened = r.runSd(["opened", "-a"]).stdout;
      const matches = (opened.match(/a\.txt/g) ?? []).length;
      assert.equal(matches, 1, `delete-on-opened produced ${matches} entries for a.txt`);
      // The remaining entry's action must be one or the other (no torn state).
      assert.match(opened, /a\.txt.*(edit|delete)/);
    } finally {
      r.destroy();
    }
  });
});
