// E2E scenarios for sd sync @rev (CL, date, and per-path forms) and sd label.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("sync / @cl", () => {
  it("syncs workspace to a submitted CL by revmap lookup", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      // Build two CLs via sd submit so the revmap has both.
      r.runSd(["edit", "a.txt"]);
      r.writeFile("a.txt", "v2\n");
      const sub1 = r.runSd(["submit", "-d", "v2"]);
      assert.equal(sub1.status, 0, sub1.stderr);
      const cl1 = (sub1.stdout.match(/submitted as (\S+)/) ?? [])[1];
      assert.ok(cl1, `could not capture cl1 from: ${sub1.stdout}`);

      r.runSd(["edit", "a.txt"]);
      r.writeFile("a.txt", "v3\n");
      const sub2 = r.runSd(["submit", "-d", "v3"]);
      assert.equal(sub2.status, 0, sub2.stderr);

      // Workspace is now at v3. Sync back to cl1 (which holds v2).
      const out = r.runSd(["sync", `@${cl1}`]);
      assert.equal(out.status, 0, out.stderr);
      assert.equal(r.readFile("a.txt"), "v2\n", "sync to CL must produce v2 content");
    } finally {
      r.destroy();
    }
  });

  it("syncs a single path by path@cl form (no HEAD movement)", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]);
      r.writeFile("a.txt", "v2\n");
      const sub1 = r.runSd(["submit", "-d", "v2"]);
      const cl1 = (sub1.stdout.match(/submitted as (\S+)/) ?? [])[1];
      assert.ok(cl1);

      r.runSd(["edit", "a.txt"]);
      r.writeFile("a.txt", "v3\n");
      r.runSd(["submit", "-d", "v3"]);

      // Per-path sync rewinds a.txt without moving HEAD.
      const out = r.runSd(["sync", `a.txt@${cl1}`]);
      assert.equal(out.status, 0, out.stderr);
      assert.equal(r.readFile("a.txt"), "v2\n");
      // HEAD still points at v3 commit (not detached).
      const branchRef = r.runGit(["symbolic-ref", "--short", "HEAD"]).stdout.trim();
      assert.notEqual(branchRef, "", "HEAD should still be on a branch after per-path sync");
    } finally {
      r.destroy();
    }
  });

  it("refuses to sync @rev when opened files exist (without -f)", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]);
      r.writeFile("a.txt", "v2\n");
      const sub1 = r.runSd(["submit", "-d", "v2"]);
      const cl1 = (sub1.stdout.match(/submitted as (\S+)/) ?? [])[1];
      assert.ok(cl1);

      r.runSd(["edit", "a.txt"]);
      const out = r.runSd(["sync", `@${cl1}`]);
      assert.notEqual(out.status, 0, "sync with opened files must refuse without -f");
      assert.match(out.stderr + out.stdout, /opened|revert|-f/i);
    } finally {
      r.destroy();
    }
  });

  it("errors clearly on unresolvable @rev", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
    try {
      const out = r.runSd(["sync", "@nope.99"]);
      assert.notEqual(out.status, 0);
      assert.match(out.stderr + out.stdout, /resolve|@nope|unknown|invalid/i);
    } finally {
      r.destroy();
    }
  });
});

describe("label / create + delete", () => {
  it("creates a lightweight label at HEAD", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["label", "v1.0"]);
      assert.equal(out.status, 0, out.stderr);
      const tags = r.runGit(["tag"]).stdout;
      assert.match(tags, /^v1\.0$/m, `tag not created: ${tags}`);
    } finally {
      r.destroy();
    }
  });

  it("creates an annotated label with -t", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["label", "-t", "GA release", "v2.0"]);
      assert.equal(out.status, 0, out.stderr);
      const show = r.runGit(["tag", "-l", "v2.0", "-n"]).stdout;
      assert.match(show, /v2\.0.*GA release/);
    } finally {
      r.destroy();
    }
  });

  it("deletes a label with -o", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["label", "tmp"]);
      assert.match(r.runGit(["tag"]).stdout, /^tmp$/m);
      const out = r.runSd(["label", "-o", "tmp"]);
      assert.equal(out.status, 0, out.stderr);
      assert.doesNotMatch(r.runGit(["tag"]).stdout, /^tmp$/m, "tag not deleted");
    } finally {
      r.destroy();
    }
  });

  it("lists labels via sd labels", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["label", "alpha"]);
      r.runSd(["label", "beta"]);
      const out = r.runSd(["labels"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /alpha/);
      assert.match(out.stdout, /beta/);
    } finally {
      r.destroy();
    }
  });

  it("filters labels by pattern", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["label", "alpha"]);
      r.runSd(["label", "beta"]);
      const out = r.runSd(["labels", "alpha*"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /alpha/);
      assert.doesNotMatch(out.stdout, /beta/);
    } finally {
      r.destroy();
    }
  });
});
