import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

interface CompactEnvelope {
  ok: boolean;
  command?: string;
  data?: {
    op?: string;
    dryRun?: boolean;
    base?: string;
    oldTip?: string;
    newTip?: string | null;
    droppedCommits?: number;
    tree?: string;
    recoveryRef?: string | null;
    oversizedObjects?: Array<{ path: string; bytes: number; severity: string }>;
  };
  error?: { sdMessage?: string; message?: string; hint?: string };
}

function parseEnvelope(stdout: string): CompactEnvelope {
  return JSON.parse(stdout) as CompactEnvelope;
}

function errorText(env: CompactEnvelope, fallback = ""): string {
  return env.error?.sdMessage ?? env.error?.message ?? env.error?.hint ?? fallback;
}

function headTree(repo: TestRepo): string {
  return repo.runGit(["rev-parse", "HEAD^{tree}"]).stdout.trim();
}

function headSha(repo: TestRepo): string {
  return repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
}

describe("sd stream -c", () => {
  it("collapses unpushed commits onto base while keeping the tip tree", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const base = headSha(r);
      r.runGit(["update-ref", "refs/remotes/origin/main", base]);

      await r.open("edit", ["a.txt"], { content: "one\n" });
      assert.equal((await r.runSd(["submit", "-d", "c1"])).status, 0);
      await r.open("edit", ["a.txt"], { content: "two\n" });
      assert.equal((await r.runSd(["submit", "-d", "c2"])).status, 0);
      await r.open("edit", ["b.txt"], { content: "added\n" });
      assert.equal((await r.runSd(["submit", "-d", "c3"])).status, 0);

      const beforeTip = headSha(r);
      const beforeTree = headTree(r);
      const ahead = Number.parseInt(r.runGit(["rev-list", `${base}..HEAD`, "--count"]).stdout.trim(), 10);
      assert.equal(ahead, 3);

      const out = await r.runSd([
        "stream",
        "-c",
        "--base",
        base,
        "--reason",
        "collapse local ahead range",
      ]);
      assert.equal(out.status, 0, out.stderr || out.stdout);
      const env = parseEnvelope(out.stdout);
      assert.equal(env.ok, true);
      assert.equal(env.command, "stream");
      assert.equal(env.data?.op, "stream-compact");
      assert.equal(env.data?.dryRun, false);
      assert.equal(env.data?.base, base);
      assert.equal(env.data?.oldTip, beforeTip);
      assert.equal(env.data?.droppedCommits, 3);
      assert.equal(env.data?.tree, beforeTree);
      assert.ok(env.data?.newTip);
      assert.notEqual(env.data?.newTip, beforeTip);
      assert.ok(env.data?.recoveryRef);

      assert.equal(headSha(r), env.data?.newTip);
      assert.equal(headTree(r), beforeTree);
      assert.equal(
        Number.parseInt(r.runGit(["rev-list", `${base}..HEAD`, "--count"]).stdout.trim(), 10),
        1,
      );
      const parents = r.runGit(["rev-list", "--parents", "-n", "1", "HEAD"]).stdout.trim().split(/\s+/);
      assert.equal(parents[1], base);

      const recovered = r.runGit(["rev-parse", env.data!.recoveryRef!]).stdout.trim();
      assert.equal(recovered, beforeTip);
    } finally {
      r.destroy();
    }
  });

  it("previews with -n without rewriting HEAD", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const base = headSha(r);
      await r.open("edit", ["a.txt"], { content: "x\n" });
      assert.equal((await r.runSd(["submit", "-d", "c1"])).status, 0);
      const before = headSha(r);

      const out = await r.runSd(["stream", "-c", "-n", "--base", base]);
      assert.equal(out.status, 0, out.stderr || out.stdout);
      const env = parseEnvelope(out.stdout);
      assert.equal(env.data?.dryRun, true);
      assert.equal(env.data?.newTip, null);
      assert.equal(env.data?.droppedCommits, 1);
      assert.equal(headSha(r), before);
    } finally {
      r.destroy();
    }
  });

  it("requires --reason unless previewing", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const base = headSha(r);
      await r.open("edit", ["a.txt"], { content: "x\n" });
      assert.equal((await r.runSd(["submit", "-d", "c1"])).status, 0);

      const out = await r.runSd(["stream", "-c", "--base", base]);
      assert.notEqual(out.status, 0, out.stdout || out.stderr);
      const env = parseEnvelope(out.stdout || "{}");
      assert.equal(env.ok, false, out.stdout || out.stderr);
      assert.match(`${errorText(env)}\n${out.stdout}\n${out.stderr}`, /--reason/);
    } finally {
      r.destroy();
    }
  });

  it("refuses when base is not an ancestor of HEAD", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const tree = headTree(r);
      const foreign = r.runGit(["commit-tree", tree, "-m", "foreign-root"]).stdout.trim();
      await r.open("edit", ["a.txt"], { content: "mainline\n" });
      assert.equal((await r.runSd(["submit", "-d", "mainline"])).status, 0);

      const out = await r.runSd([
        "stream",
        "-c",
        "--base",
        foreign,
        "--reason",
        "should fail",
      ]);
      assert.notEqual(out.status, 0, out.stdout || out.stderr);
      const env = parseEnvelope(out.stdout || "{}");
      assert.match(`${errorText(env)}\n${out.stdout}\n${out.stderr}`, /not an ancestor/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses dirty pending opens", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const base = headSha(r);
      await r.open("edit", ["a.txt"], { content: "x\n" });
      assert.equal((await r.runSd(["submit", "-d", "c1"])).status, 0);
      await r.open("edit", ["a.txt"], { content: "dirty\n" });

      const out = await r.runSd([
        "stream",
        "-c",
        "--base",
        base,
        "--reason",
        "should fail",
      ]);
      assert.notEqual(out.status, 0, out.stdout || out.stderr);
      const env = parseEnvelope(out.stdout || "{}");
      assert.match(`${errorText(env)}\n${out.stdout}\n${out.stderr}`, /opened file|dirty worktree/i);
    } finally {
      r.destroy();
    }
  });

  it("reports oversized blobs introduced in the ahead range", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const base = headSha(r);
      const big = "x".repeat(2048);
      await r.open("add", ["big.bin"], { content: big });
      assert.equal((await r.runSd(["submit", "-d", "big"])).status, 0);
      await r.open("edit", ["a.txt"], { content: "tip\n" });
      assert.equal((await r.runSd(["submit", "-d", "tip"])).status, 0);

      const out = await r.runSd([
        "stream",
        "-c",
        "-n",
        "--base",
        base,
        "--threshold",
        "1000",
      ]);
      assert.equal(out.status, 0, out.stderr || out.stdout);
      const env = parseEnvelope(out.stdout);
      assert.ok(Array.isArray(env.data?.oversizedObjects));
      assert.ok(
        (env.data?.oversizedObjects ?? []).some((o) => o.path === "big.bin" && o.bytes >= 1000),
        JSON.stringify(env.data?.oversizedObjects),
      );
    } finally {
      r.destroy();
    }
  });

  it("keeps compact as a normal stream name", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const out = await r.runSd(["stream", "compact"]);
      assert.equal(out.status, 0, out.stderr || out.stdout);
      const env = parseEnvelope(out.stdout);
      assert.equal(env.ok, true);
      assert.notEqual(env.data?.op, "stream-compact");
      const list = await r.runSd(["stream"]);
      assert.equal(list.status, 0, list.stderr || list.stdout);
      assert.match(list.stdout, /compact/);
    } finally {
      r.destroy();
    }
  });

  it("refuses stream -c with a stream name", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const out = await r.runSd(["stream", "-c", "feature", "-n"]);
      assert.notEqual(out.status, 0, out.stdout || out.stderr);
      const env = parseEnvelope(out.stdout || "{}");
      assert.match(`${errorText(env)}\n${out.stdout}\n${out.stderr}`, /does not take a stream name/i);
    } finally {
      r.destroy();
    }
  });
});
