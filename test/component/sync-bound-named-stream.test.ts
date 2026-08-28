import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import os from "node:os";
import { TestRepo } from "./harness.js";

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

/** The SHA origin currently has for <branch>, via ls-remote. */
function remoteTip(r: TestRepo, branch: string): string {
  const ls = r.runGit(["ls-remote", "origin", branch]).stdout.trim();
  return ls.split(/\s+/)[0] ?? "";
}

describe("bound named-stream sync from the main worktree", () => {
  it("sd sync publishes a local-ahead bound named stream from the main worktree", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    const remote = withOrigin(r);
    try {
      assert.equal((await r.runSd(["stream", "create", "review"])).status, 0, "create review stream");
      assert.equal(
        (await r.runSdRaw(["push", "review", "-t", "main"])).status,
        0,
        "publish and bind review stream",
      );

      fs.writeFileSync(path.join(r.cwd, "local.txt"), "local\n");
      assert.equal((await r.runSd(["submit", "-d", "local review fix"])).status, 0, "submit local review fix");
      const localTip = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const sync = await r.runSdRaw(["sync"]);
      const binding = readStreams(r).streams.review;
      assert.deepEqual(
        {
          syncExit: sync.status,
          remoteTip: remoteTip(r, "review"),
          remoteBranch: binding?.remoteBranch,
          sourceRef: binding?.pr?.sourceRef,
          targetRef: binding?.pr?.targetRef,
        },
        {
          syncExit: 0,
          remoteTip: localTip,
          remoteBranch: "review",
          sourceRef: "refs/heads/review",
          targetRef: "refs/heads/main",
        },
        `bound named-stream sync must publish without requiring an attached branch: ${sync.stderr || sync.stdout}`,
      );
    } finally {
      r.destroy();
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("sd sync -n previews a bound named stream from the main worktree without mutating anything", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    const remote = withOrigin(r);
    try {
      assert.equal((await r.runSd(["stream", "create", "review"])).status, 0, "create review stream");
      assert.equal(
        (await r.runSdRaw(["push", "review", "-t", "main"])).status,
        0,
        "publish and bind review stream",
      );

      fs.writeFileSync(path.join(r.cwd, "local.txt"), "local\n");
      assert.equal((await r.runSd(["submit", "-d", "local review fix"])).status, 0, "submit local review fix");
      const before = {
        head: r.runGit(["rev-parse", "HEAD"]).stdout.trim(),
        remoteTip: remoteTip(r, "review"),
        binding: readStreams(r).streams.review,
      };

      const sync = await r.runSdRaw(["sync", "-n"]);
      assert.deepEqual(
        {
          syncExit: sync.status,
          head: r.runGit(["rev-parse", "HEAD"]).stdout.trim(),
          remoteTip: remoteTip(r, "review"),
          binding: readStreams(r).streams.review,
        },
        {
          syncExit: 0,
          head: before.head,
          remoteTip: before.remoteTip,
          binding: before.binding,
        },
        `bound named-stream sync preview must not mutate anything: ${sync.stderr || sync.stdout}`,
      );
    } finally {
      r.destroy();
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("sd sync refuses an unbound named stream in the main worktree with the bind-first hint", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    const remote = withOrigin(r);
    try {
      assert.equal((await r.runSd(["stream", "create", "scratch"])).status, 0, "create scratch stream");
      await r.open("edit", ["a.txt"], { content: "scratch work\n" });
      assert.equal((await r.runSd(["submit", "-d", "scratch step"])).status, 0, "submit scratch work");

      const res = await r.runSdRaw(["sync"]);
      const error = /* SAFETY: asserted as { error?: string; hint?: string }. */ JSON.parse(res.stdout) as { error?: string; hint?: string };
      assert.deepEqual(
        {
          syncExit: res.status,
          error: error.error,
          hint: error.hint,
        },
        {
          syncExit: 1,
          error: "soda: stream scratch is not bound to a remote branch.",
          hint: "Run 'sd push <branch>' to bind and publish the stream before running 'sd sync'.",
        },
        `unbound named-stream sync must provide bind-first guidance: ${res.stderr || res.stdout}`,
      );
    } finally {
      r.destroy();
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("sd sync -r on a mismatched remote names the stream, not a sidequest, outside a sidequest", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    const remote = withOrigin(r);
    try {
      assert.equal(r.runGit(["remote", "add", "upstream", remote]).status, 0, "add upstream remote");
      assert.equal((await r.runSd(["stream", "create", "review"])).status, 0, "create review stream");
      assert.equal(
        (await r.runSdRaw(["push", "review", "-t", "main"])).status,
        0,
        "publish and bind review stream",
      );
      const binding = readStreams(r).streams.review;

      const res = await r.runSdRaw(["sync", "-r", "upstream"]);
      const error = /* SAFETY: asserted as { error?: string }. */ JSON.parse(res.stdout) as { error?: string };
      assert.deepEqual(
        {
          syncExit: res.status,
          error: error.error,
          binding: readStreams(r).streams.review,
        },
        {
          syncExit: 1,
          error: "soda: sd sync via remote upstream is not authorized for stream review; the stream is bound to remote origin.",
          binding,
        },
        `mismatched-remote sync must reject the stream binding without mutation: ${res.stderr || res.stdout}`,
      );
    } finally {
      r.destroy();
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });
});
