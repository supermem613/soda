// E2E scenarios for sd sync @rev (CL, date, and per-path forms) and sd label.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("sync / @cl", () => {
  it("syncs workspace to a submitted change by commit sha", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      // Build two commits via sd submit; the first holds the target content.
      r.open("edit", ["a.txt"], { content: "target\n" });
      const sub1 = r.runSd(["submit", "-d", "target"]);
      assert.equal(sub1.status, 0, sub1.stderr);
      const cl1 = (sub1.stdout.match(/submitted as ([0-9a-f]{7,40})/) ?? [])[1];
      assert.ok(cl1, `could not capture cl1 from: ${sub1.stdout}`);

      r.open("edit", ["a.txt"], { content: "tip\n" });
      const sub2 = r.runSd(["submit", "-d", "tip"]);
      assert.equal(sub2.status, 0, sub2.stderr);

      // Workspace is now at the tip. Sync back to cl1 (which holds target).
      const out = r.runSd(["sync", `@${cl1}`]);
      assert.equal(out.status, 0, out.stderr);
      assert.equal(r.readFile("a.txt"), "target\n", "sync to CL must produce target content");
    } finally {
      r.destroy();
    }
  });

  it("syncs a single path by path@cl form (no HEAD movement)", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      r.open("edit", ["a.txt"], { content: "target\n" });
      const sub1 = r.runSd(["submit", "-d", "target"]);
      const cl1 = (sub1.stdout.match(/submitted as ([0-9a-f]{7,40})/) ?? [])[1];
      assert.ok(cl1);

      r.open("edit", ["a.txt"], { content: "tip\n" });
      r.runSd(["submit", "-d", "tip"]);

      // Per-path sync rewinds a.txt without moving HEAD.
      const out = r.runSd(["sync", `a.txt@${cl1}`]);
      assert.equal(out.status, 0, out.stderr);
      assert.equal(r.readFile("a.txt"), "target\n");
      // HEAD still points at the tip commit (not detached).
      const branchRef = r.runGit(["symbolic-ref", "--short", "HEAD"]).stdout.trim();
      assert.notEqual(branchRef, "", "HEAD should still be on a branch after per-path sync");
    } finally {
      r.destroy();
    }
  });

  it("refuses to sync @rev when opened files exist (without -f)", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      r.open("edit", ["a.txt"], { content: "target\n" });
      const sub1 = r.runSd(["submit", "-d", "target"]);
      const cl1 = (sub1.stdout.match(/submitted as ([0-9a-f]{7,40})/) ?? [])[1];
      assert.ok(cl1);

      r.open("edit", ["a.txt"]);
      const out = r.runSd(["sync", `@${cl1}`]);
      assert.notEqual(out.status, 0, "sync with opened files must refuse without -f");
      assert.match(out.stderr + out.stdout, /opened|revert|-f/i);
    } finally {
      r.destroy();
    }
  });

  it("previews @rev with opened files without changing HEAD or workspace files", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      r.open("edit", ["a.txt"], { content: "target\n" });
      const sub1 = r.runSd(["submit", "-d", "target"]);
      const cl1 = (sub1.stdout.match(/submitted as ([0-9a-f]{7,40})/) ?? [])[1];
      assert.ok(cl1);

      r.open("edit", ["a.txt"], { content: "tip\n" });
      assert.equal(r.runSd(["submit", "-d", "tip"]).status, 0);
      const headBefore = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      r.open("edit", ["a.txt"], { content: "pending edit\n" });
      const out = r.runSd(["sync", "-n", `@${cl1}`]);

      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /would checkout/i);
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), headBefore, "preview must not move HEAD");
      assert.equal(r.readFile("a.txt"), "pending edit\n", "preview must not overwrite opened file content");
      assert.match(r.runSd(["opened"]).stdout, /a\.txt/, "preview must leave opened file tracking intact");
    } finally {
      r.destroy();
    }
  });

  it("errors clearly on unresolvable @rev", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      const out = r.runSd(["sync", "@nope.99"]);
      assert.notEqual(out.status, 0);
      assert.match(out.stderr + out.stdout, /resolve|@nope|unknown|invalid/i);
    } finally {
      r.destroy();
    }
  });
});

describe("sync / preview", () => {
  it("previews unqualified sync with opened files without requiring -f", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      r.open("edit", ["a.txt"], { content: "pending edit\n" });

      const out = r.runSd(["sync", "-n"]);

      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /up.to.date/i);
      assert.equal(r.readFile("a.txt"), "pending edit\n", "preview must not overwrite opened file content");
      assert.match(r.runSd(["opened"]).stdout, /a\.txt/, "preview must leave opened file tracking intact");
    } finally {
      r.destroy();
    }
  });
});

describe("label / create + delete", () => {
  it("creates a lightweight label at HEAD", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["label", "release-alpha"]);
      assert.equal(out.status, 0, out.stderr);
      const tags = r.runGit(["tag"]).stdout;
      assert.match(tags, /^release-alpha$/m, `tag not created: ${tags}`);
    } finally {
      r.destroy();
    }
  });

  it("creates an annotated label with -t", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["label", "-t", "GA release", "release-ga"]);
      assert.equal(out.status, 0, out.stderr);
      const show = r.runGit(["tag", "-l", "release-ga", "-n"]).stdout;
      assert.match(show, /release-ga.*GA release/);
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
