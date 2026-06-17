import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("sd diff changelist scope", () => {
  it("sd diff -c <cl> diffs only files opened in that changelist", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a1\n", "a"], ["b.txt", "b1\n", "b"]] });
    try {
      const cl = r.newCl("review a only");

      r.writeFile("a.txt", "a2\n");
      const edit = r.runSd(["edit", "-c", cl, "a.txt"]);
      assert.equal(edit.status, 0, edit.stderr);

      r.writeFile("b.txt", "b2\n");

      const out = r.runSd(["diff", "-c", cl]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, new RegExp(`Change ${escapeRegExp(cl)}`));
      assert.match(out.stdout, /a\.txt/);
      assert.doesNotMatch(out.stdout, /b\.txt/);
    } finally {
      r.destroy();
    }
  });

  it("sd diff -c <submitted-sha> shows the submitted changelist patch", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a1\n", "a"]] });
    try {
      const cl = r.newCl("submitted a");
      r.writeFile("a.txt", "a2\n");
      const edit = r.runSd(["edit", "-c", cl, "a.txt"]);
      assert.equal(edit.status, 0, edit.stderr);
      const submit = r.runSd(["submit", "-c", cl, "-d", "submitted a"]);
      assert.equal(submit.status, 0, submit.stderr);
      // A submitted change is referenced by its commit sha, not the old
      // pending CL name.
      const sha = submit.stdout.match(/submitted as\s+([0-9a-f]{7,40})/)![1];

      const out = r.runSd(["diff", "-c", sha]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, new RegExp(`Change ${escapeRegExp(sha)}`));
      assert.match(out.stdout, /diff --git/);
      assert.match(out.stdout, /a\.txt/);
      assert.match(out.stdout, /a2/);
    } finally {
      r.destroy();
    }
  });

  it("sd diff with no file args groups opened files by changelist", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a1\n", "a"], ["b.txt", "b1\n", "b"]] });
    try {
      const cl = r.newCl("review a only");

      r.writeFile("a.txt", "a2\n");
      const edit = r.runSd(["edit", "-c", cl, "a.txt"]);
      assert.equal(edit.status, 0, edit.stderr);

      r.writeFile("b.txt", "b2\n");

      const out = r.runSd(["diff"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, new RegExp(`Change ${escapeRegExp(cl)}: review a only`));
      assert.match(out.stdout, /Change default/);
      assert.match(out.stdout, /a\.txt/);
      assert.match(out.stdout, /b\.txt/);
      assert.ok(out.stdout.indexOf(`Change ${cl}`) < out.stdout.indexOf("Change default"));
    } finally {
      r.destroy();
    }
  });

  it("sd diff -c <cl> emits unified diffs for add and delete actions", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["gone.txt", "old\n", "gone seed"]] });
    try {
      const cl = r.newCl("add delete");
      r.writeFile("new.txt", "fresh\n");
      const add = r.runSd(["add", "-c", cl, "new.txt"]);
      assert.equal(add.status, 0, add.stderr);
      const del = r.runSd(["delete", "-c", cl, "gone.txt"]);
      assert.equal(del.status, 0, del.stderr);

      const out = r.runSd(["diff", "-c", cl]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /diff --git/);
      assert.match(out.stdout, /\+fresh/);
      assert.match(out.stdout, /-old/);
      assert.doesNotMatch(out.stdout, /^> fresh/m);
      assert.doesNotMatch(out.stdout, /^< old/m);
    } finally {
      r.destroy();
    }
  });

  it("sd diff <file> keeps positional output flat", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a1\n", "a"], ["b.txt", "b1\n", "b"]] });
    try {
      const cl = r.newCl("review a only");
      r.writeFile("a.txt", "a2\n");
      const edit = r.runSd(["edit", "-c", cl, "a.txt"]);
      assert.equal(edit.status, 0, edit.stderr);
      r.writeFile("b.txt", "b2\n");

      const out = r.runSd(["diff", "a.txt"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /a\.txt/);
      assert.doesNotMatch(out.stdout, /Change /);
      assert.doesNotMatch(out.stdout, /b\.txt/);
    } finally {
      r.destroy();
    }
  });

  it("sd diff -c <unknown> fails loudly", { skip: skipAll }, () => {
    const r = new TestRepo();
    try {
      const out = r.runSd(["diff", "-c", "12345"]);
      assert.notEqual(out.status, 0);
      assert.match(out.stderr, /Change 12345 unknown\./);
    } finally {
      r.destroy();
    }
  });
});

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}
