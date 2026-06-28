// E2E scenarios for wildcard path args (reopen / revert) and revspec reads
// (print <path>@<rev>, files <pattern>@<rev>). These are the in-scope backlog
// items #1-#3: agent-useful path expansion and historical reads.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("reopen / wildcards", () => {
  it("moves every opened file matching a *.ext glob into a CL", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["a.md", "a\n", "c1"],
        ["b.md", "b\n", "c2"],
        ["c.txt", "c\n", "c3"],
      ],
    });
    try {
      await r.open("edit", ["a.md", "b.md", "c.txt"]); // all in default
      const cl = await r.newCl("docs");
      const move = await r.runSd(["reopen", "-c", cl, "*.md"]);
      assert.equal(move.status, 0, move.stderr);

      const side = (await r.runSd(["opened", "-c", cl])).stdout;
      assert.match(side, /a\.md/, "a.md should be in the CL");
      assert.match(side, /b\.md/, "b.md should be in the CL");
      assert.doesNotMatch(side, /c\.txt/, "c.txt must not be swept in by *.md");

      const def = (await r.runSd(["opened", "-c", "default"])).stdout;
      assert.match(def, /c\.txt/, "c.txt should remain in default");
    } finally {
      r.destroy();
    }
  });

  it("expands a dir/... glob across nested opened files", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["src/x.ts", "x\n", "c1"],
        ["src/sub/y.ts", "y\n", "c2"],
        ["top.ts", "t\n", "c3"],
      ],
    });
    try {
      await r.open("edit", ["src/x.ts", "src/sub/y.ts", "top.ts"]);
      const cl = await r.newCl("srccl");
      const move = await r.runSd(["reopen", "-c", cl, "src/..."]);
      assert.equal(move.status, 0, move.stderr);

      const side = (await r.runSd(["opened", "-c", cl])).stdout;
      assert.match(side, /src\/x\.ts/);
      assert.match(side, /src\/sub\/y\.ts/);
      assert.doesNotMatch(side, /top\.ts/, "top.ts is outside src/...");
    } finally {
      r.destroy();
    }
  });

  it("fails loudly when a wildcard matches no opened file", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.open("edit", ["a.txt"]);
      const cl = await r.newCl("side");
      const move = await r.runSd(["reopen", "-c", cl, "*.zzz"]);
      assert.notEqual(move.status, 0, "no-match wildcard must fail");
      assert.match(move.stderr + move.stdout, /no opened files|no such|match/i);
    } finally {
      r.destroy();
    }
  });
});

describe("revert / wildcards", () => {
  it("reverts every opened file matching a glob, restoring content", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
        ["keep.md", "k\n", "c3"],
      ],
    });
    try {
      await r.open("edit", ["a.txt"], { content: "a changed\n" });
      await r.open("edit", ["b.txt"], { content: "b changed\n" });
      await r.open("edit", ["keep.md"], { content: "k changed\n" });

      const rev = await r.runSd(["revert", "*.txt"]);
      assert.equal(rev.status, 0, rev.stderr);

      assert.equal(r.readFile("a.txt"), "a\n", "a.txt restored to HEAD");
      assert.equal(r.readFile("b.txt"), "b\n", "b.txt restored to HEAD");
      assert.equal(r.readFile("keep.md"), "k changed\n", "keep.md untouched by *.txt");

      const opened = (await r.runSd(["opened", "-a"])).stdout;
      assert.doesNotMatch(opened, /a\.txt/);
      assert.doesNotMatch(opened, /b\.txt/);
      assert.match(opened, /keep\.md/, "keep.md still opened");
    } finally {
      r.destroy();
    }
  });

  it("scopes a wildcard revert to one CL with -c", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      const cl = await r.newCl("side");
      await r.open("edit", ["a.txt"], { content: "a changed\n" });
      await r.open("edit", ["b.txt"], { cl, content: "b changed\n" });

      const rev = await r.runSd(["revert", "-c", cl, "*.txt"]);
      assert.equal(rev.status, 0, rev.stderr);

      assert.equal(r.readFile("b.txt"), "b\n", "b.txt (in CL) reverted");
      assert.equal(r.readFile("a.txt"), "a changed\n", "a.txt (default) untouched by -c scope");
    } finally {
      r.destroy();
    }
  });
});

describe("print / revspec", () => {
  it("prints a path at an older revision with @<rev>", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "one\n", "c1"]] });
    try {
      r.externalCommit("a.txt", "two\n", "c2"); // HEAD now 'two', HEAD~1 is 'one'

      const head = await r.runSd(["print", "-q", "a.txt"]);
      assert.equal(head.status, 0, head.stderr);
      assert.match(head.stdout, /two/, "bare print reads HEAD");

      const old = await r.runSd(["print", "-q", "a.txt@HEAD~1"]);
      assert.equal(old.status, 0, old.stderr);
      assert.match(old.stdout, /one/, "@HEAD~1 reads the older blob");
      assert.doesNotMatch(old.stdout, /two/, "@HEAD~1 must not read HEAD content");
    } finally {
      r.destroy();
    }
  });

  it("fails loudly on an unresolvable revision", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "one\n", "c1"]] });
    try {
      const out = await r.runSd(["print", "a.txt@nosuchrev123"]);
      assert.notEqual(out.status, 0, "bad rev must fail");
      assert.match(out.stderr + out.stdout, /resolve|revision|nosuchrev/i);
    } finally {
      r.destroy();
    }
  });
});

describe("files / revspec", () => {
  it("lists the tree at @<rev>, not HEAD", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.externalCommit("b.txt", "b\n", "c2"); // b.txt added only in HEAD

      const now = (await r.runSd(["files", "..."])).stdout;
      assert.match(now, /a\.txt/);
      assert.match(now, /b\.txt/, "bare files lists HEAD tree");

      const past = (await r.runSd(["files", "...@HEAD~1"])).stdout;
      assert.match(past, /a\.txt/, "a.txt existed at HEAD~1");
      assert.doesNotMatch(past, /b\.txt/, "b.txt did not exist at HEAD~1");
    } finally {
      r.destroy();
    }
  });

  it("fails loudly on an unresolvable revision", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const out = await r.runSd(["files", "...@nosuchrev123"]);
      assert.notEqual(out.status, 0, "bad rev must fail");
      assert.match(out.stderr + out.stdout, /resolve|revision|nosuchrev/i);
    } finally {
      r.destroy();
    }
  });
});
