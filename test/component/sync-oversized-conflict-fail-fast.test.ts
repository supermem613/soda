import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";

import { TestRepo } from "./harness.js";

// 9 MiB per side: large enough that materializing base/ours/theirs + markers as
// base64 in conflicts.json is the hang class seen on eidos POR rewrite divergence
// (multi-10MB sides, ~54MB conflicts JSON, spinner stuck on "comparing local…").
// Keep above any future materialize ceiling under 8 MiB.
const OVERSIZED_SIDE_BYTES = 9 * 1024 * 1024;
const SYNC_DEADLINE_MS = 20_000;

function gitIn(repo: TestRepo, cwd: string, args: string[]): { status: number; stdout: string; stderr: string } {
  return repo.runGitIn(cwd, args);
}

function initRemoteWorktree(repo: TestRepo, cwd: string, remote: string, branch: string): void {
  fs.mkdirSync(cwd, { recursive: true });
  const init = gitIn(repo, cwd, ["init"]);
  assert.equal(init.status, 0, `git init in ${cwd}: ${init.stderr || init.stdout}`);
  gitIn(repo, cwd, ["remote", "remove", "origin"]);
  const addRemote = gitIn(repo, cwd, ["remote", "add", "origin", remote]);
  assert.equal(addRemote.status, 0, `git remote add origin in ${cwd}: ${addRemote.stderr || addRemote.stdout}`);
  const fetch = gitIn(repo, cwd, ["fetch", "-q", "origin", branch]);
  assert.equal(fetch.status, 0, `git fetch origin ${branch} in ${cwd}: ${fetch.stderr || fetch.stdout}`);
  const fetched = gitIn(repo, cwd, ["rev-parse", "FETCH_HEAD"]).stdout.trim();
  assert.ok(fetched, "fetch must provide FETCH_HEAD");
  const reset = gitIn(repo, cwd, ["reset", "--hard", fetched]);
  assert.equal(reset.status, 0, `git reset --hard ${fetched} in ${cwd}: ${reset.stderr || reset.stdout}`);
}

function writeDefaultBinding(repo: TestRepo, remote: string, remoteBranch: string): void {
  const streamsPath = path.join(repo.workspaceRepoDir(), "streams.json");
  const wtName = path.basename(repo.workspaceWorktreeDir());
  const reg = fs.existsSync(streamsPath)
    ? (JSON.parse(fs.readFileSync(streamsPath, "utf8")) as {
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

function nonAppendRewrite(seed: string, tag: string): string {
  // Same length as seed, different first half — not append-only, not identical.
  const half = Math.floor(seed.length / 2);
  return tag.repeat(half).slice(0, half) + seed.slice(half);
}

describe("sync oversized conflict fail-fast", () => {
  it("exits promptly when dual-changed content is too large to auto-resolve", async () => {
    const seedBody = "S".repeat(OVERSIZED_SIDE_BYTES);
    const repo = new TestRepo({ seed: [["big.por.jsonl", seedBody, "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sync-oversized-conflict-")));
    try {
      const remote = path.join(tmp, "remote.git");
      assert.equal(gitIn(repo, tmp, ["init", "--bare", "-b", "main", remote]).status, 0);
      repo.runGit(["remote", "remove", "origin"]);
      assert.equal(repo.runGit(["remote", "add", "origin", remote]).status, 0);
      assert.equal(repo.runGit(["push", "-q", "origin", "main"]).status, 0);

      assert.equal((await repo.runSdRaw(["opened"])).status, 0);
      writeDefaultBinding(repo, "origin", "main");

      await repo.open("edit", ["big.por.jsonl"], { content: nonAppendRewrite(seedBody, "L") });
      assert.equal((await repo.runSdRaw(["submit", "-d", "local oversized rewrite"])).status, 0);

      const up = path.join(tmp, "up");
      initRemoteWorktree(repo, up, remote, "main");
      gitIn(repo, up, ["config", "user.email", "u@t"]);
      gitIn(repo, up, ["config", "user.name", "u"]);
      fs.writeFileSync(path.join(up, "big.por.jsonl"), nonAppendRewrite(seedBody, "R"));
      assert.equal(gitIn(repo, up, ["add", "big.por.jsonl"]).status, 0);
      assert.equal(gitIn(repo, up, ["commit", "-qm", "remote oversized rewrite"]).status, 0);
      assert.equal(gitIn(repo, up, ["push", "-q", "origin", "HEAD:main"]).status, 0);

      const started = Date.now();
      const sync = await repo.runSdRaw(["sync"]);
      const elapsedMs = Date.now() - started;

      assert.ok(
        elapsedMs < SYNC_DEADLINE_MS,
        `sd sync must fail out before ${SYNC_DEADLINE_MS}ms on oversized unresolvable conflict; took ${elapsedMs}ms`,
      );

      assert.notEqual(sync.status, 0, `sd sync must exit non-zero; stdout=${sync.stdout} stderr=${sync.stderr}`);
      const envelope = JSON.parse(sync.stdout || sync.stderr || "{}") as {
        ok?: boolean;
        error?: string;
        hint?: string;
      };
      assert.equal(envelope.ok, false, `expected error envelope: ${sync.stdout}`);
      assert.match(
        String(envelope.error ?? ""),
        /oversized|too large|cannot auto-resolve|cannot materialize/i,
        `error must name the oversized fail-fast class: ${sync.stdout}`,
      );
      assert.match(
        String(envelope.error ?? ""),
        /big\.por\.jsonl/,
        `error must name the conflicting path: ${sync.stdout}`,
      );
      assert.match(
        String(envelope.hint ?? ""),
        /resolve|conflicts|continue|accept/i,
        `hint must point at recovery: ${sync.stdout}`,
      );
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
