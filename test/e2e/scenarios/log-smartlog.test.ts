// E2E scenarios for `sd log` — the smartlog (Phase A). `sd log` is repurposed
// from its old `sd changes` alias into a Sapling-style view of your streams and
// their unpushed stacks. `sd changes` keeps the linear submitted-CL list.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface LogCommit {
  sha?: string;
  subject?: string;
}

interface LogStream {
  name?: string;
  current?: boolean;
  ahead?: number;
  remote?: string;
  remoteBranch?: string;
  commits?: LogCommit[];
}

function smartlog(r: TestRepo): LogStream[] {
  const out = r.runSdRaw(["log"]);
  assert.equal(out.status, 0, out.stderr);
  const payload = JSON.parse(out.stdout) as { command: string; data: { streams: LogStream[] } };
  assert.equal(payload.command, "log");
  return payload.data.streams;
}

describe("log / smartlog", () => {
  it("reports each stream's commits ahead of its base, marking the current one", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.runSd(["stream", "feature-x"]);
      r.open("edit", ["a.txt"], { content: "1\n" });
      assert.equal(r.runSd(["submit", "-d", "s1"]).status, 0);
      r.open("edit", ["a.txt"], { content: "2\n" });
      assert.equal(r.runSd(["submit", "-d", "s2"]).status, 0);

      const list = smartlog(r);
      const fx = list.find((s) => s.name === "feature-x");
      assert.ok(fx, "feature-x appears in the smartlog");
      assert.equal(fx!.current, true, "feature-x is current");
      assert.equal(fx!.ahead, 2, "two commits ahead of its fork point");

      const def = list.find((s) => s.name === "default");
      assert.ok(def, "default appears in the smartlog");
      assert.equal(def!.ahead, 0, "default has no unpushed stack here");
    } finally {
      r.destroy();
    }
  });

  it("lists each stream's unpushed commits, newest first", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.runSd(["stream", "feature-x"]);
      r.open("edit", ["a.txt"], { content: "1\n" });
      r.runSd(["submit", "-d", "first step"]);
      r.open("edit", ["a.txt"], { content: "2\n" });
      r.runSd(["submit", "-d", "second step"]);

      const fx = smartlog(r).find((s) => s.name === "feature-x");
      assert.ok(fx, "feature-x appears in the smartlog");
      const commits = fx!.commits ?? [];
      assert.equal(commits.length, 2, "both stack commits are listed");
      assert.equal(commits[0].subject, "second step", "newest commit first");
      assert.equal(commits[1].subject, "first step");
      assert.match(String(commits[0].sha), /^[0-9a-f]{7,40}$/, "each commit carries its sha");
    } finally {
      r.destroy();
    }
  });

  it("does not change sd changes (the linear submitted-CL list is intact)", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.open("edit", ["a.txt"], { content: "b\n" });
      r.runSd(["submit", "-d", "one"]);
      const changes = r.runSdRaw(["changes"]);
      assert.equal(changes.status, 0, changes.stderr);
      const payload = JSON.parse(changes.stdout) as { command: string };
      assert.equal(payload.command, "changes", "sd changes still lists submitted changelists");
    } finally {
      r.destroy();
    }
  });
});
