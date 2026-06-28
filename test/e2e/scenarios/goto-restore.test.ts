// sd goto <rev> and sd restore <path>@<rev> — the history-navigation verbs the
// `@<rev>` / `<path>@<rev>` time-travel forms moved off of `sd sync`. goto moves
// the whole workspace to a commit (detaches HEAD); restore rewinds one file
// without moving HEAD.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

type SdResult = Awaited<ReturnType<TestRepo["runSd"]>>;

function submittedSha(res: SdResult): string {
  const j = JSON.parse(res.stdout) as { ok: boolean; data: Array<{ submittedChange?: string }> };
  assert.equal(j.ok, true, res.stdout);
  const sha = j.data[0]?.submittedChange;
  assert.equal(typeof sha, "string", res.stdout);
  return sha as string;
}

function errorOf(res: SdResult): string {
  assert.notEqual(res.status, 0, "command must fail");
  const j = JSON.parse(res.stdout) as { ok: boolean; error?: string };
  assert.equal(j.ok, false, res.stdout);
  return j.error ?? "";
}

describe("sd goto <rev>", () => {
  it("moves the whole workspace to a commit and detaches HEAD", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "target\n" });
      const sha1 = submittedSha(await r.runSd(["submit", "-d", "target"]));
      await r.open("edit", ["a.txt"], { content: "tip\n" });
      assert.equal((await r.runSd(["submit", "-d", "tip"])).status, 0);

      const out = await r.runSd(["goto", sha1]);
      assert.equal(out.status, 0, out.stderr);
      assert.equal(r.readFile("a.txt"), "target\n", "workspace moved to the target commit");
      // HEAD is detached at the target commit.
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), sha1);
      assert.notEqual(r.runGit(["symbolic-ref", "-q", "HEAD"]).status, 0, "HEAD should be detached");
    } finally {
      r.destroy();
    }
  });

  it("refuses to move with opened files (without -f)", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "target\n" });
      const sha1 = submittedSha(await r.runSd(["submit", "-d", "target"]));
      await r.open("edit", ["a.txt"]);
      assert.match(errorOf(await r.runSd(["goto", sha1])), /opened|revert|-f/i);
    } finally {
      r.destroy();
    }
  });

  it("previews with -n without moving HEAD or the workspace", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "target\n" });
      const sha1 = submittedSha(await r.runSd(["submit", "-d", "target"]));
      await r.open("edit", ["a.txt"], { content: "tip\n" });
      assert.equal((await r.runSd(["submit", "-d", "tip"])).status, 0);
      const headBefore = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const out = await r.runSdRaw(["goto", "-n", sha1]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(JSON.stringify(JSON.parse(out.stdout)), /preview/i);
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), headBefore, "preview must not move HEAD");
    } finally {
      r.destroy();
    }
  });

  it("errors clearly on an unresolvable rev", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      assert.match(errorOf(await r.runSd(["goto", "nope.99"])), /resolve|nope|unknown|invalid/i);
    } finally {
      r.destroy();
    }
  });

  it("records the move so the next command emits no drift warning", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "target\n" });
      const sha1 = submittedSha(await r.runSd(["submit", "-d", "target"]));
      await r.open("edit", ["a.txt"], { content: "tip\n" });
      assert.equal((await r.runSd(["submit", "-d", "tip"])).status, 0);

      assert.equal((await r.runSd(["goto", sha1])).status, 0);
      // The next command must not warn about an external HEAD rewrite.
      const next = await r.runSdRaw(["opened"]);
      assert.equal(next.status, 0, next.stderr);
      assert.doesNotMatch(next.stderr, /diverged|rewrite|rewound|drift/i, "goto must record HEAD so D8 stays quiet");
    } finally {
      r.destroy();
    }
  });

  it("refuses to goto while on a named stream", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "target\n" });
      const sha1 = submittedSha(await r.runSd(["submit", "-d", "target"]));
      await r.runSd(["stream", "feature-x"]);
      assert.match(errorOf(await r.runSd(["goto", sha1])), /stream|switch/i);
    } finally {
      r.destroy();
    }
  });
});

describe("sd restore <path>@<rev>", () => {
  it("rewinds one file to a past revision without moving HEAD", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "target\n" });
      const sha1 = submittedSha(await r.runSd(["submit", "-d", "target"]));
      await r.open("edit", ["a.txt"], { content: "tip\n" });
      assert.equal((await r.runSd(["submit", "-d", "tip"])).status, 0);

      const out = await r.runSd(["restore", `a.txt@${sha1}`]);
      assert.equal(out.status, 0, out.stderr);
      assert.equal(r.readFile("a.txt"), "target\n", "the file was restored to the target revision");
      // HEAD still on a branch.
      assert.notEqual(r.runGit(["symbolic-ref", "--short", "HEAD"]).stdout.trim(), "", "HEAD stays on a branch");
    } finally {
      r.destroy();
    }
  });

  it("errors when no @rev is given", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      assert.match(errorOf(await r.runSd(["restore", "a.txt"])), /@<rev>|revision|@rev/i);
    } finally {
      r.destroy();
    }
  });
});
