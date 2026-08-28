// Stream -> remote branch -> push/pull (git-only, no PR layer).
//
// A named stream is a detached HEAD at refs/sd/streams/<name>. Publishing binds
// the stream to a remote branch and pushes the stream tip there. The binding
// {remote, remoteBranch, lastPushedTip} is remembered in streams.json so a
// later bare `sd push` updates the same branch.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import os from "node:os";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isObjectOrNull, isRuntimeString } from "../../src/domain/runtime-type.js";

/** Create a bare remote, wire it as origin, and publish the seeded main. */
function withOrigin(r: TestRepo): string {
  const remote = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-remote-"))) + path.sep + "remote.git";
  fs.mkdirSync(remote, { recursive: true });
  fs.writeFileSync(path.join(remote, "HEAD"), "ref: refs/heads/main\n");
  assert.equal(r.runGit(["remote", "add", "origin", remote]).status, 0, "remote add failed");
  const push = r.runGit(["push", "-q", "origin", "main"]);
  assert.equal(push.status, 0, `seed push failed: ${push.stderr}`);
  return remote;
}

function readStreams(r: TestRepo): {
  schemaVersion?: number;
  streams: Record<string, {
    name: string;
    remote?: string;
    remoteBranch?: string;
    lastPushedTip?: string;
    pr?: {
      lastSeenRemoteTip?: string;
      sourceRef?: string;
      targetRef?: string;
    };
  }>;
} {
  return JSON.parse(fs.readFileSync(path.join(r.workspaceRepoDir(), "streams.json"), "utf8"));
}

function writeStreamBinding(r: TestRepo, stream: string, remote: string, remoteBranch: string): void {
  const p = path.join(r.workspaceRepoDir(), "streams.json");
  const data = JSON.parse(fs.readFileSync(p, "utf8"));
  data.streams[stream] ??= { name: stream, createdAt: new Date().toISOString() };
  data.streams[stream].remote = remote;
  data.streams[stream].remoteBranch = remoteBranch;
  fs.writeFileSync(p, JSON.stringify(data));
}

function findNestedValue<TUnparsed>(root: TUnparsed, key: string): object | string | number | boolean | bigint | symbol | null | undefined {
  if (Array.isArray(root)) {
    for (const child of root) {
      const found = findNestedValue(child, key);
      if (found !== undefined) {
        return found;
      }
    }
    return undefined;
  }

  if (root && isObjectOrNull(root)) {
    const record = /* SAFETY: asserted as JsonObject. */ root as JsonObject;
    if (key in record) {
      return record[key];
    }
    for (const child of Object.values(record)) {
      const found = findNestedValue(child, key);
      if (found !== undefined) {
        return found;
      }
    }
  }

  return undefined;
}

/** Clone the bare remote into a throwaway dir and push an empty commit onto <branch>. */
function advanceRemoteBranch(remote: string, branch: string): void {
  const other = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
  try {
    assert.equal(other.runGit(["remote", "add", "origin", remote]).status, 0);
    assert.equal(other.runGit(["fetch", "-q", "origin", branch]).status, 0);
    assert.equal(other.runGit(["checkout", "-q", "FETCH_HEAD"]).status, 0);
    const tip = other.runGit(["rev-parse", "HEAD"]).stdout.trim();
    assert.equal(other.runGit(["update-ref", `refs/heads/${branch}`, tip]).status, 0);
    assert.equal(other.runGit(["checkout", "-q", branch]).status, 0);
    assert.equal(other.runGit(["commit", "-q", "--allow-empty", "-m", "remote tag"]).status, 0);
    assert.equal(other.runGit(["push", "-q", "origin", branch]).status, 0);
  } finally {
    other.destroy();
  }
}

/** The SHA origin currently has for <branch>, via ls-remote. */
function remoteTip(r: TestRepo, branch: string): string {
  const ls = r.runGit(["ls-remote", "origin", branch]).stdout.trim();
  return ls.split(/\s+/)[0] ?? "";
}

it("recorded-target pull preserves a named stream review binding outside a sidequest", async () => {
  const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
  const remote = withOrigin(r);
  try {
    assert.equal((await r.runSd(["stream", "create", "review"])).status, 0, "create review stream");
    const published = await r.runSdRaw(["push", "review", "-t", "main"]);
    assert.equal(published.status, 0, `publish review failed: ${published.stderr || published.stdout}`);
    const publishedTip = remoteTip(r, "review");

    fs.writeFileSync(path.join(r.cwd, "local.txt"), "local\n");
    assert.equal((await r.runSd(["submit", "-d", "local work"])).status, 0, "submit local work");
    advanceRemoteBranch(remote, "main");

    const pulled = await r.runSdRaw(["pull", "main"]);
    const binding = readStreams(r).streams.review;
    assert.deepEqual(
      {
        pullExit: pulled.status,
        remoteBranch: binding?.remoteBranch,
        sourceRef: binding?.pr?.sourceRef,
        targetRef: binding?.pr?.targetRef,
        reviewRemoteTip: remoteTip(r, "review"),
      },
      {
        pullExit: 0,
        remoteBranch: "review",
        sourceRef: "refs/heads/review",
        targetRef: "refs/heads/main",
        reviewRemoteTip: publishedTip,
      },
      `recorded-target pull must preserve the named stream binding: ${pulled.stderr || pulled.stdout}`,
    );
  } finally {
    r.destroy();
    fs.rmSync(path.dirname(remote), { recursive: true, force: true });
  }
});

it("reads a schemaVersion streams registry without failing", async () => {
  const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
  try {
    const workspaceDir = path.join(r.cwd, ".sd");
    fs.mkdirSync(workspaceDir, { recursive: true });

    const streamsPath = path.join(workspaceDir, "streams.json");
    fs.writeFileSync(
      streamsPath,
      JSON.stringify(
        {
          schemaVersion: 4,
          streams: {
            default: { name: "default", createdAt: new Date(0).toISOString() },
            feature: { name: "feature", createdAt: new Date(0).toISOString(), tip: "deadbeef" },
          },
          current: { main: "feature" },
        },
        null,
        2,
      ) + "\n",
      "utf8",
    );

    const res = await r.runSdRaw(["status"]);
    assert.equal(res.status, 0, `schemaVersion streams file should be read without failing: ${res.stderr || res.stdout}`);
    assert.match(res.stdout, /"status"/i, "status output should still be produced");
  } finally {
    r.destroy();
  }
});

describe("stream binding display", () => {
  it("sd stream, status, and log show the bound remote branch", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "work\n" });
      await r.runSd(["submit", "-d", "step"]);
      assert.equal((await r.runSdRaw(["push", "feature-x"])).status, 0);

      const data = (/* SAFETY: asserted as { data: Array<{ name?: string; remoteBranch?: string }> }. */ JSON.parse((await r.runSdRaw(["stream"])).stdout) as { data: Array<{ name?: string; remoteBranch?: string }> }).data;
      const rec = data.find((d) => d.name === "feature-x");
      assert.equal(rec?.remoteBranch, "feature-x", "stream listing shows the bound remote branch");

      const branch = (/* SAFETY: asserted as { data: { summary: { remoteBranch?: string; upstream?: string } } }. */ JSON.parse((await r.runSdRaw(["status"])).stdout) as { data: { summary: { remoteBranch?: string; upstream?: string } } }).data.summary;
      assert.equal(branch?.remoteBranch, "feature-x", "status shows the bound branch");
      assert.equal(branch?.upstream, "origin/feature-x", "status shows the binding as upstream");
    } finally {
      r.destroy();
    }
  });
  it("sd history smartlog shows the bound remote branch and unpushed depth vs it", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "work\n" });
      await r.runSd(["submit", "-d", "step"]);
      assert.equal((await r.runSdRaw(["push", "feature-x"])).status, 0);

      // Fully published: the stream is 0 ahead of its remote branch.
      const recPublished = (/* SAFETY: asserted as { data: { streams: Array<{ name?: string; remoteBranch?: string; ahead?: number }> } }. */ JSON.parse((await r.runSdRaw(["history"])).stdout) as { data: { streams: Array<{ name?: string; remoteBranch?: string; ahead?: number }> } }).data
        .streams.find((d) => d.name === "feature-x");
      assert.equal(recPublished?.remoteBranch, "feature-x", "smartlog shows the bound remote branch");
      assert.equal(recPublished?.ahead, 0, "0 unpushed commits after a full publish");

      // A new local commit is 1 unpushed relative to the bound branch.
      await r.open("edit", ["a.txt"], { content: "more\n" });
      await r.runSd(["submit", "-d", "next"]);
      const recAhead = (/* SAFETY: asserted as { data: { streams: Array<{ name?: string; ahead?: number }> } }. */ JSON.parse((await r.runSdRaw(["history"])).stdout) as { data: { streams: Array<{ name?: string; ahead?: number }> } }).data
        .streams.find((d) => d.name === "feature-x");
      assert.equal(recAhead?.ahead, 1, "1 unpushed commit relative to the bound branch");
    } finally {
      r.destroy();
    }
  });
});

describe("stream pull", () => {
  it("bare sd pull fast-forwards the stream to integrate a commit made on the bound branch", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      const remote = withOrigin(r);
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "work\n" });
      await r.runSd(["submit", "-d", "step"]);
      assert.equal((await r.runSdRaw(["push", "feature-x"])).status, 0);

      // Someone commits on origin/feature-x (e.g. a tag commit).
      advanceRemoteBranch(remote, "feature-x");
      const tip = remoteTip(r, "feature-x");

      const res = await r.runSdRaw(["pull"]);
      assert.equal(res.status, 0, `pull failed: ${res.stdout}`);
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), tip, "HEAD integrated the remote commit");
      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim(),
        tip,
        "the stream ref advanced to the integrated tip",
      );
    } finally {
      r.destroy();
    }
  });

  it("sd pull <branch> adopts an existing remote branch into the current stream and binds it", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      // Publish feature-x from one stream.
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "work\n" });
      await r.runSd(["submit", "-d", "step"]);
      assert.equal((await r.runSdRaw(["push", "feature-x"])).status, 0);
      const fxTip = remoteTip(r, "feature-x");

      // Start a fresh, unbound line and adopt the existing branch into it.
      await r.runSd(["stream", "switch", "default"]);
      await r.runSd(["stream", "create", "review"]);
      const res = await r.runSdRaw(["pull", "feature-x"]);
      assert.equal(res.status, 0, `adopt failed: ${res.stdout}`);
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), fxTip, "review adopted origin/feature-x");
      assert.equal(readStreams(r).streams["review"]?.remoteBranch, "feature-x", "review bound to feature-x");
    } finally {
      r.destroy();
    }
  });

  it("sd pull branch can create and bind a review stream with PR anchors", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "work\n" });
      await r.runSd(["submit", "-d", "step"]);
      assert.equal((await r.runSdRaw(["push", "feature-x"])).status, 0);
      const fxTip = remoteTip(r, "feature-x");

      await r.runSd(["stream", "switch", "default"]);
      await r.runSd(["stream", "create", "review"]);
      const res = await r.runSdRaw(["pull", "feature-x"]);
      assert.equal(res.status, 0, `review bind failed: ${res.stdout}`);

      const streams = readStreams(r);
      const review = streams.streams["review"];
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), fxTip, "review adopted the remote source tip");
      assert.equal(review?.remoteBranch, "feature-x", "review bound to the source branch");
      assert.equal(review?.lastPushedTip, undefined, "adoption preserves push-only lastPushedTip semantics");
      assert.equal(review?.pr?.lastSeenRemoteTip, fxTip, "review stores the observed remote tip");
      assert.equal(review?.pr?.sourceRef, "refs/heads/feature-x", "review stores the source ref");
      assert.equal(review?.pr?.targetRef, "refs/heads/main", "review stores the target ref");

      const streamList = (/* SAFETY: asserted as { data: Array<{ name?: string; prSourceRef?: string; prTargetRef?: string; prLastSeenRemoteTip?: string }>; }. */ JSON.parse((await r.runSdRaw(["stream"])).stdout) as {
        data: Array<{ name?: string; prSourceRef?: string; prTargetRef?: string; prLastSeenRemoteTip?: string }>;
      }).data;
      const streamRecord = streamList.find((entry) => entry.name === "review");
      assert.equal(streamRecord?.prSourceRef, "refs/heads/feature-x", "stream list surfaces PR source ref");
      assert.equal(streamRecord?.prTargetRef, "refs/heads/main", "stream list surfaces PR target ref");
      assert.equal(streamRecord?.prLastSeenRemoteTip, fxTip, "stream list surfaces last seen remote tip");

      const summary = (/* SAFETY: asserted as { data: { summary: { pr?: { sourceRef?: string; targetRef?: string; lastSeenRemoteTip?: string } } }; }. */ JSON.parse((await r.runSdRaw(["status"])).stdout) as {
        data: { summary: { pr?: { sourceRef?: string; targetRef?: string; lastSeenRemoteTip?: string } } };
      }).data.summary;
      assert.equal(summary.pr?.sourceRef, "refs/heads/feature-x", "status surfaces PR source ref");
      assert.equal(summary.pr?.targetRef, "refs/heads/main", "status surfaces PR target ref");
      assert.equal(summary.pr?.lastSeenRemoteTip, fxTip, "status surfaces the last seen remote tip");

      const history = (/* SAFETY: asserted as { data: { streams: Array<{ name?: string; pr?: { sourceRef?: string; targetRef?: string; lastSeenRemoteTip?: string } }> }; }. */ JSON.parse((await r.runSdRaw(["history"])).stdout) as {
        data: { streams: Array<{ name?: string; pr?: { sourceRef?: string; targetRef?: string; lastSeenRemoteTip?: string } }> };
      }).data.streams;
      const historyRecord = history.find((entry) => entry.name === "review");
      assert.equal(historyRecord?.pr?.sourceRef, "refs/heads/feature-x", "history surfaces PR source ref");
      assert.equal(historyRecord?.pr?.targetRef, "refs/heads/main", "history surfaces PR target ref");
      assert.equal(historyRecord?.pr?.lastSeenRemoteTip, fxTip, "history surfaces the last seen remote tip");
    } finally {
      r.destroy();
    }
  });

  it("sd pull <branch> on the default stream is rejected (no silent ignore)", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      const res = await r.runSdRaw(["pull", "feature-x"]);
      assert.notEqual(res.status, 0, "branch arg on the default stream must be rejected");
      assert.match(JSON.parse(res.stdout).error, /stream/i);
    } finally {
      r.destroy();
    }
  });

  it("does not lease-force an adopted branch after a local rewrite (lastPushedTip stays push-only)", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      // Publish feature-x, then adopt it into a fresh stream (pull, never push).
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "work\n" });
      await r.runSd(["submit", "-d", "step"]);
      assert.equal((await r.runSdRaw(["push", "feature-x"])).status, 0);
      await r.runSd(["stream", "switch", "default"]);
      await r.runSd(["stream", "create", "review"]);
      assert.equal((await r.runSdRaw(["pull", "feature-x"])).status, 0);

      // Rewrite the adopted tip locally; pushing must NOT force someone else's
      // branch — adopt never published, so there is no lease to spend.
      assert.equal(r.runGit(["commit", "--amend", "-m", "review rewrite"]).status, 0);
      const rewritten = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["update-ref", "refs/sd/streams/review", rewritten]);

      const res = await r.runSdRaw(["push"]);
      assert.notEqual(res.status, 0, "must refuse to lease-force an adopted-but-never-pushed branch");
      const env = /* SAFETY: asserted as { error: string; hint?: string }. */ JSON.parse(res.stdout) as { error: string; hint?: string };
      assert.match(`${env.error} ${env.hint ?? ""}`, /pull|does not have/i);
    } finally {
      r.destroy();
    }
  });

  it("sd pull -r <remote> <missing> on a stream gives remote-aware push guidance", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      // A second named remote with no such branch.
      const up = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-up-"))) + path.sep + "up.git";
      fs.mkdirSync(up, { recursive: true });
      fs.writeFileSync(path.join(up, "HEAD"), "ref: refs/heads/main\n");
      r.runGit(["remote", "add", "upstream", up]);
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "work\n" });
      await r.runSd(["submit", "-d", "step"]);

      const res = await r.runSdRaw(["pull", "-r", "upstream", "nope"]);
      assert.notEqual(res.status, 0, "adopting a non-existent branch must error");
      assert.match(JSON.parse(res.stdout).hint, /sd push -r upstream nope/);
    } finally {
      r.destroy();
    }
  });

  it("seamless loop: push, remote advances, pull integrates, submit, push fast-forwards", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      const remote = withOrigin(r);
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "work\n" });
      await r.runSd(["submit", "-d", "step"]);
      assert.equal((await r.runSdRaw(["push", "feature-x"])).status, 0);

      advanceRemoteBranch(remote, "feature-x");
      assert.equal((await r.runSdRaw(["pull"])).status, 0, "pull integrates the remote advance");

      await r.open("edit", ["a.txt"], { content: "more\n" });
      await r.runSd(["submit", "-d", "next step"]);
      const newTip = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.equal((await r.runSdRaw(["push"])).status, 0, "push fast-forwards after integrating");
      assert.match(remoteTip(r, "feature-x"), new RegExp(`^${newTip}$`), "remote advanced to the new local tip");
    } finally {
      r.destroy();
    }
  });
});

describe("stream publishing", () => {
  it("sd push <branch> publishes the stream tip to a new remote branch and binds it", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);

      assert.equal((await r.runSd(["stream", "create", "feature-x"])).status, 0);
      await r.open("edit", ["a.txt"], { content: "work\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream step"])).status, 0);
      const tip = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const res = await r.runSdRaw(["push", "feature-x"]);
      assert.equal(res.status, 0, `push failed: ${res.stdout}${res.stderr}`);

      // The remote branch now exists at the stream tip.
      const ls = r.runGit(["ls-remote", "origin", "feature-x"]);
      assert.match(ls.stdout, new RegExp(`^${tip}\\b`), `origin/feature-x not at stream tip:\n${ls.stdout}`);

      // The binding is remembered for later bare pushes.
      const streams = readStreams(r);
      assert.equal(streams.streams["feature-x"]?.remoteBranch, "feature-x", "binding remoteBranch recorded");
      assert.equal(streams.streams["feature-x"]?.lastPushedTip, tip, "binding lastPushedTip recorded");
    } finally {
      r.destroy();
    }
  });

  it("bare sd push fast-forwards the already-bound branch", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "work\n" });
      await r.runSd(["submit", "-d", "step one"]);
      assert.equal((await r.runSdRaw(["push", "feature-x"])).status, 0);

      // Another submit, then a BARE push updates the same bound branch.
      await r.open("edit", ["a.txt"], { content: "work2\n" });
      await r.runSd(["submit", "-d", "step two"]);
      const tip2 = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const res = await r.runSdRaw(["push"]);
      assert.equal(res.status, 0, `bare push failed: ${res.stdout}`);
      const ls = r.runGit(["ls-remote", "origin", "feature-x"]);
      assert.match(ls.stdout, new RegExp(`^${tip2}\\b`), "origin/feature-x fast-forwarded to new tip");
      assert.equal(readStreams(r).streams["feature-x"]?.lastPushedTip, tip2, "lastPushedTip advanced");
    } finally {
      r.destroy();
    }
  });

  it("bare sd push on an unbound stream refuses with guidance", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "work\n" });
      await r.runSd(["submit", "-d", "step"]);

      const res = await r.runSdRaw(["push"]);
      assert.notEqual(res.status, 0, "unbound bare push must refuse");
      assert.match(JSON.parse(res.stdout).error, /not bound|name a branch/i);
    } finally {
      r.destroy();
    }
  });

  it("bare sd push force-with-leases a locally-rewritten tip when the remote is untouched", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "work\n" });
      await r.runSd(["submit", "-d", "step"]);
      assert.equal((await r.runSdRaw(["push", "feature-x"])).status, 0);

      // Simulate a local rebase rewriting the already-pushed commit: amend gives
      // a divergent SHA on the same parent. Keep the stream ref in sync.
      assert.equal(r.runGit(["commit", "--amend", "-m", "step (rewritten)"]).status, 0);
      const rewritten = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["update-ref", "refs/sd/streams/feature-x", rewritten]);

      const res = await r.runSdRaw(["push"]);
      assert.equal(res.status, 0, `lease push failed: ${res.stdout}`);
      const ls = r.runGit(["ls-remote", "origin", "feature-x"]);
      assert.match(ls.stdout, new RegExp(`^${rewritten}\\b`), "origin/feature-x force-updated to the rewritten tip");
      assert.equal(readStreams(r).streams["feature-x"]?.lastPushedTip, rewritten, "lastPushedTip updated");
    } finally {
      r.destroy();
    }
  });

  it("bare sd push refuses when the remote advanced past the lease (the tagging case)", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      const remote = withOrigin(r);
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "work\n" });
      await r.runSd(["submit", "-d", "step"]);
      assert.equal((await r.runSdRaw(["push", "feature-x"])).status, 0);

      // Someone else commits on origin/feature-x (past our lastPushedTip).
      advanceRemoteBranch(remote, "feature-x");

      // Locally rewrite our tip (diverges from what we pushed).
      assert.equal(r.runGit(["commit", "--amend", "-m", "step (rewritten)"]).status, 0);
      const rewritten = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["update-ref", "refs/sd/streams/feature-x", rewritten]);

      const res = await r.runSdRaw(["push"]);
      assert.notEqual(res.status, 0, "push must refuse when the remote moved past the lease");
      const env = /* SAFETY: asserted as { error: string; hint?: string }. */ JSON.parse(res.stdout) as { error: string; hint?: string };
      assert.match(`${env.error} ${env.hint ?? ""}`, /pull|advanced|moved/i);
    } finally {
      r.destroy();
    }
  });

  it("sd push -n on a stream previews without creating the branch or binding", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "work\n" });
      await r.runSd(["submit", "-d", "step"]);

      const res = await r.runSdRaw(["push", "-n", "feature-x"]);
      assert.equal(res.status, 0, `preview failed: ${res.stdout}`);
      assert.equal(r.runGit(["ls-remote", "origin", "feature-x"]).stdout.trim(), "", "preview must not create the branch");
      assert.equal(readStreams(r).streams["feature-x"]?.remoteBranch, undefined, "preview must not record a binding");
    } finally {
      r.destroy();
    }
  });

  it("sd push -n on a diverged stream previews a refusal without erroring", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      const remote = withOrigin(r);
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "work\n" });
      await r.runSd(["submit", "-d", "step"]);
      assert.equal((await r.runSdRaw(["push", "feature-x"])).status, 0);

      advanceRemoteBranch(remote, "feature-x");
      assert.equal(r.runGit(["commit", "--amend", "-m", "step (rewritten)"]).status, 0);
      const rewritten = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["update-ref", "refs/sd/streams/feature-x", rewritten]);
      const remoteBefore = r.runGit(["ls-remote", "origin", "feature-x"]).stdout.trim();

      const res = await r.runSdRaw(["push", "-n"]);
      assert.equal(res.status, 0, `preview of a refusal must not error: ${res.stdout}`);
      const rec = (/* SAFETY: asserted as { data: Array<{ action?: string }> }. */ JSON.parse(res.stdout) as { data: Array<{ action?: string }> }).data[0];
      assert.equal(rec.action, "refuse", "preview classifies the diverged branch as a refusal");
      assert.equal(
        r.runGit(["ls-remote", "origin", "feature-x"]).stdout.trim(),
        remoteBefore,
        "preview must not move the remote",
      );
    } finally {
      r.destroy();
    }
  });

  it("sd push on the default stream uses the bound remote branch", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      assert.equal((await r.runSd(["stream", "switch", "default"])).status, 0);
      writeStreamBinding(r, "default", "origin", "shared");

      await r.open("edit", ["a.txt"], { content: "work\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream step"])).status, 0);
      const tip = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const res = await r.runSdRaw(["push"]);
      assert.equal(res.status, 0, `push failed: ${res.stdout}${res.stderr}`);
      assert.match(r.runGit(["ls-remote", "origin", "shared"]).stdout, new RegExp(`^${tip}\\b`), "bind branch published at the stream tip");
      assert.equal(readStreams(r).streams["default"]?.remoteBranch, "shared", "default stream binding is preserved");
      assert.equal(readStreams(r).streams["default"]?.lastPushedTip, tip, "default stream binding records the pushed tip");
    } finally {
      r.destroy();
    }
  });

  it("sd sync on the default stream publishes local-ahead work and records published detail", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      assert.equal((await r.runSd(["stream", "switch", "default"])).status, 0);
      writeStreamBinding(r, "default", "origin", "main");

      await r.open("edit", ["a.txt"], { content: "work\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream step"])).status, 0);
      const tip = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const res = await r.runSdRaw(["sync"]);
      assert.equal(res.status, 0, `sync failed: ${res.stdout}${res.stderr}`);
      const syncRecord = (/* SAFETY: asserted as { data: Array<{ status?: string; published?: boolean; eventId?: string }> }. */ JSON.parse(res.stdout) as { data: Array<{ status?: string; published?: boolean; eventId?: string }> }).data[0];
      assert.equal(syncRecord.status, "already-ahead");
      assert.equal(syncRecord.published, true);
      assert.match(r.runGit(["ls-remote", "origin", "main"]).stdout, new RegExp(`^${tip}\\b`), "sync published the bound branch");

      const eventId = syncRecord.eventId;
      assert.ok(isRuntimeString(eventId), "sync emitted an event id");
      const journal = await r.runSdRaw(["journal", eventId]);
      assert.equal(journal.status, 0, `journal failed: ${journal.stdout}${journal.stderr}`);
      assert.equal(findNestedValue(JSON.parse(journal.stdout), "published"), true);
    } finally {
      r.destroy();
    }
  });

  it("sd sync on the default stream records bound divergence cause in journal", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      const remote = withOrigin(r);
      assert.equal((await r.runSd(["stream", "switch", "default"])).status, 0);
      writeStreamBinding(r, "default", "origin", "main");
      const base = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      await r.open("edit", ["a.txt"], { content: "local\n" });
      assert.equal((await r.runSd(["submit", "-d", "local step"])).status, 0);
      const current = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      advanceRemoteBranch(remote, "main");
      const incoming = remoteTip(r, "main");

      const res = await r.runSdRaw(["sync"]);
      assert.equal(res.status, 0, `sync command should emit a divergence record without throwing: ${res.stdout}${res.stderr}`);
      const syncRecord = (/* SAFETY: asserted as { data: Array<{ status?: string; published?: boolean; eventId?: string }> }. */ JSON.parse(res.stdout) as { data: Array<{ status?: string; published?: boolean; eventId?: string }> }).data[0];
      assert.equal(syncRecord.status, "reconciled");
      assert.equal(syncRecord.published, true);

      const eventId = syncRecord.eventId;
      assert.ok(isRuntimeString(eventId), "sync emitted an event id");
      const journal = await r.runSdRaw(["journal", eventId]);
      assert.equal(journal.status, 0, `journal failed: ${journal.stdout}${journal.stderr}`);
      const payload = /* SAFETY: asserted as { data: { operation?: { detail?: JsonObject } } }. */ JSON.parse(journal.stdout) as { data: { operation?: { detail?: JsonObject } } };
      const detail = payload.data.operation?.detail;
      assert.ok(detail, "journal operation exposes command detail");
      assert.equal(detail.reason, "default-stream-binding-diverged");
      assert.equal(detail.current, current);
      assert.equal(detail.incoming, incoming);
      assert.equal(detail.mergeBase, base);
      assert.equal(detail.ahead, 1);
      assert.equal(detail.behind, 1);
      assert.equal(detail.bindingRemote, "origin");
      assert.equal(detail.bindingRemoteBranch, "main");
      assert.equal(detail.defaultBranchPresent, true);
    } finally {
      r.destroy();
    }
  });

  it("sd push <branch> on the default stream is rejected (no silent ignore)", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      const res = await r.runSdRaw(["push", "some-branch"]);
      assert.notEqual(res.status, 0, "branch arg on the default stream must be rejected");
      assert.match(JSON.parse(res.stdout).error, /stream/i);
    } finally {
      r.destroy();
    }
  });

  it("sd push -t records an explicit integration target", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);

      await r.runSd(["stream", "create", "review"]);
      await r.open("edit", ["a.txt"], { content: "review work\n" });
      await r.runSd(["submit", "-d", "review step"]);

      const explicit = await r.runSdRaw(["push", "review", "-t", "topic"]);
      assert.equal(explicit.status, 0, "push accepts -t and status exposes topic target");

      const streamList = (/* SAFETY: asserted as { data: Array<{ name?: string; prSourceRef?: string; prTargetRef?: string; prTargetSource?: string }>; }. */ JSON.parse((await r.runSdRaw(["stream"])).stdout) as {
        data: Array<{ name?: string; prSourceRef?: string; prTargetRef?: string; prTargetSource?: string }>;
      }).data;
      const review = streamList.find((entry) => entry.name === "review");
      assert.equal(review?.prSourceRef, "refs/heads/review", "push accepts -t and status exposes topic target");
      assert.equal(review?.prTargetRef, "refs/heads/topic", "push accepts -t and status exposes topic target");
      assert.equal(review?.prTargetSource, "explicit", "push accepts -t and status exposes topic target");

      const reviewStatus = (/* SAFETY: asserted as { data: { summary: { pr?: { sourceRef?: string; targetRef?: string; targetSource?: string } } }; }. */ JSON.parse((await r.runSdRaw(["status"])).stdout) as {
        data: { summary: { pr?: { sourceRef?: string; targetRef?: string; targetSource?: string } } };
      }).data.summary;
      assert.equal(reviewStatus.pr?.sourceRef, "refs/heads/review", "push accepts -t and status exposes topic target");
      assert.equal(reviewStatus.pr?.targetRef, "refs/heads/topic", "push accepts -t and status exposes topic target");
      assert.equal(reviewStatus.pr?.targetSource, "explicit", "push accepts -t and status exposes topic target");

      await r.runSd(["stream", "create", "fallback"]);
      await r.open("edit", ["a.txt"], { content: "fallback work\n" });
      await r.runSd(["submit", "-d", "fallback step"]);
      const fallback = await r.runSdRaw(["push", "fallback"]);
      assert.equal(fallback.status, 0);

      const fallbackStatus = (/* SAFETY: asserted as { data: { summary: { pr?: { sourceRef?: string; targetRef?: string; targetSource?: string } } }; }. */ JSON.parse((await r.runSdRaw(["status"])).stdout) as {
        data: { summary: { pr?: { sourceRef?: string; targetRef?: string; targetSource?: string } } };
      }).data.summary;
      assert.equal(fallbackStatus.pr?.sourceRef, "refs/heads/fallback");
      assert.equal(fallbackStatus.pr?.targetRef, "refs/heads/main");
      assert.equal(fallbackStatus.pr?.targetSource, "repo-default");

      await r.runSd(["stream", "switch", "default"]);
      const rejected = await r.runSdRaw(["push", "-t", "topic"]);
      assert.notEqual(rejected.status, 0, "default stream must reject -t");
      const error = /* SAFETY: asserted as { error?: string; hint?: string }. */ JSON.parse(rejected.stdout) as { error?: string; hint?: string };
      assert.match(`${error.error ?? ""} ${error.hint ?? ""}`, /named stream/i);
    } finally {
      r.destroy();
    }
  });

  it("streams.json is schema 4, legacy files require doctor repair, and unknown versions fail loud", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      await r.runSd(["stream", "create", "feature-x"]);
      assert.equal(readStreams(r).schemaVersion, 4, "streams.json written at schema version 4");
      assert.equal((await r.runSd(["stream", "switch", "default"])).status, 0);

      // Hand-write a legacy v1 file. Normal commands must fail until the explicit
      // doctor repair path migrates it to schema version 4.
      const p = path.join(r.workspaceRepoDir(), "streams.json");
      fs.writeFileSync(p, JSON.stringify({ version: 1, streams: { default: { name: "default", createdAt: "1970-01-01T00:00:00.000Z" } }, current: {} }));
      const blocked = await r.runSdRaw(["stream", "create", "mig-x"]);
      assert.notEqual(blocked.status, 0, "legacy stream state must block normal commands");
      assert.match(JSON.parse(blocked.stdout).hint ?? "", /sd doctor fix/);

      const fixed = await r.runSd(["doctor", "fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);
      assert.equal(readStreams(r).schemaVersion, 4, "doctor migrated v1 to schema version 4");
      assert.equal((await r.runSd(["stream", "create", "mig-x"])).status, 0);

      // An unknown future version must fail loud on read, not silently reset.
      fs.writeFileSync(p, JSON.stringify({ version: 99, streams: {}, current: {} }));
      assert.notEqual((await r.runSdRaw(["stream"])).status, 0, "unknown version must fail loud");
    } finally {
      r.destroy();
    }
  });
});
