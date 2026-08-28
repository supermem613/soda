import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";

import { TestRepo } from "./harness.js";

function writeDefaultBinding(repo: TestRepo, remote: string, remoteBranch: string): void {
  const streamsPath = path.join(repo.workspaceRepoDir(), "streams.json");
  const wtName = path.basename(repo.workspaceWorktreeDir());
  const reg = fs.existsSync(streamsPath)
    ? (/* SAFETY: asserted as { schemaVersion?: number; streams?: Record<string, { name?: string; createdAt?: string; remote?: string; remoteBranch?: string }>; current?: Record<string, string>; defaultBranch?: string; }. */ JSON.parse(fs.readFileSync(streamsPath, "utf8")) as {
        schemaVersion?: number;
        streams?: Record<string, { name?: string; createdAt?: string; remote?: string; remoteBranch?: string }>;
        current?: Record<string, string>;
        defaultBranch?: string;
      })
    : { schemaVersion: 4, streams: {}, current: {}, defaultBranch: "main" };
  reg.schemaVersion = 4;
  reg.streams ??= {};
  reg.current ??= {};
  reg.defaultBranch ??= "main";
  reg.current[wtName] = "default";
  reg.streams.default ??= { name: "default", createdAt: new Date(0).toISOString() };
  reg.streams.default.remote = remote;
  reg.streams.default.remoteBranch = remoteBranch;
  fs.writeFileSync(streamsPath, JSON.stringify(reg));
}

describe("bound default-stream sync progress", () => {
  it("emits stderr status while fetching on a bound default stream", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-bound-sync-progress-")));
    try {
      const remote = path.join(tmp, "remote.git");
      assert.equal(repo.runGit(["init", "--bare", "-b", "main", remote]).status, 0, "bare remote");
      repo.runGit(["remote", "remove", "origin"]);
      assert.equal(repo.runGit(["remote", "add", "origin", remote]).status, 0, "add origin");
      assert.equal(repo.runGit(["push", "-q", "origin", "main"]).status, 0, "seed push");

      // Establish workspace and bind default stream the same way production does after push/sync.
      assert.equal((await repo.runSdRaw(["opened"])).status, 0, "initialize workspace");
      writeDefaultBinding(repo, "origin", "main");

      const sync = await repo.runSdRaw(["sync"]);
      assert.equal(sync.status, 0, `sd sync must succeed: ${sync.stderr || sync.stdout}`);

      // Contract: long remote work must announce itself on stderr before/while it runs.
      // Without this, a bound default stream stays silent for the whole fetch/push.
      assert.match(
        sync.stderr,
        /sd sync .*fetching origin\/main/,
        `bound default-stream sync must emit fetch progress on stderr; got ${JSON.stringify(sync.stderr)}`,
      );
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("emits stderr status while fetching on bound default pull", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-bound-pull-progress-")));
    try {
      const remote = path.join(tmp, "remote.git");
      assert.equal(repo.runGit(["init", "--bare", "-b", "main", remote]).status, 0, "bare remote");
      repo.runGit(["remote", "remove", "origin"]);
      assert.equal(repo.runGit(["remote", "add", "origin", remote]).status, 0, "add origin");
      assert.equal(repo.runGit(["push", "-q", "origin", "main"]).status, 0, "seed push");

      assert.equal((await repo.runSdRaw(["opened"])).status, 0, "initialize workspace");
      writeDefaultBinding(repo, "origin", "main");

      const pull = await repo.runSdRaw(["pull"]);
      assert.equal(pull.status, 0, `sd pull must succeed: ${pull.stderr || pull.stdout}`);
      assert.match(
        pull.stderr,
        /sd pull .*fetching origin\/main/,
        `bound default-stream pull must emit fetch progress on stderr; got ${JSON.stringify(pull.stderr)}`,
      );
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
