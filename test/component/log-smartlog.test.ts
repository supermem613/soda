// Component scenarios for `sd history` — Smartlog plus submitted tail.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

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

async function smartlog(r: TestRepo): Promise<LogStream[]> {
  const out = await r.runSdRaw(["history"]);
  assert.equal(out.status, 0, out.stderr);
  const payload = /* SAFETY: asserted as { command: string; data: { streams: LogStream[] } }. */ JSON.parse(out.stdout) as { command: string; data: { streams: LogStream[] } };
  assert.equal(payload.command, "history");
  return payload.data.streams;
}

describe("history / smartlog", () => {
  it("reports each stream's commits ahead of its base, marking the current one", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "1\n" });
      assert.equal((await r.runSd(["submit", "-d", "s1"])).status, 0);
      await r.open("edit", ["a.txt"], { content: "2\n" });
      assert.equal((await r.runSd(["submit", "-d", "s2"])).status, 0);

      const list = await smartlog(r);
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

  it("lists each stream's unpushed commits, newest first", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "1\n" });
      await r.runSd(["submit", "-d", "first step"]);
      await r.open("edit", ["a.txt"], { content: "2\n" });
      await r.runSd(["submit", "-d", "second step"]);

      const fx = (await smartlog(r)).find((s) => s.name === "feature-x");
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

  it("includes the linear submitted tail", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "b\n" });
      await r.runSd(["submit", "-d", "one"]);
      const history = await r.runSdRaw(["history"]);
      assert.equal(history.status, 0, history.stderr);
      const payload = /* SAFETY: asserted as { command: string; data: { submitted: Array<{ description: string }> } }. */ JSON.parse(history.stdout) as { command: string; data: { submitted: Array<{ description: string }> } };
      assert.equal(payload.command, "history");
      assert.ok(payload.data.submitted.some((entry) => entry.description === "one"));
    } finally {
      r.destroy();
    }
  });
});
