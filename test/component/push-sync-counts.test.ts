import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import type { JsonObject } from "../../src/domain/json.js";
import { TestRepo } from "./harness.js";

async function sd(repo: TestRepo, args: string[]): Promise<JsonObject> {
  const result = await repo.runSdRaw(args);
  assert.equal(result.status, 0, result.stderr || result.stdout);
  // SAFETY: successful fixture commands emit the JSON envelope with a result-record list.
  const { data } = JSON.parse(result.stdout) as { data: JsonObject[] };
  assert.ok(data[0], result.stdout);
  return data[0];
}

async function withRemote(
  run: (repo: TestRepo, git: (cwd: string, args: string[]) => string, upstream: string) => Promise<void>,
): Promise<void> {
  const repo = new TestRepo({ seed: [["local.txt", "base\n", "seed"]] });
  const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-push-sync-counts-")));
  try {
    const git = (cwd: string, args: string[]) => {
      const result = repo.runGitIn(cwd, args);
      assert.equal(result.status, 0, result.stderr || result.stdout);
      return result.stdout.trim();
    };
    const remote = path.join(tmp, "remote.git");
    const upstream = path.join(tmp, "upstream");
    git(tmp, ["init", "--bare", "-b", "main", remote]);
    git(repo.cwd, ["remote", "add", "origin", remote]);
    git(repo.cwd, ["push", "-q", "origin", "main"]);
    fs.mkdirSync(upstream);
    git(upstream, ["init"]);
    git(upstream, ["config", "user.email", "u@t"]);
    git(upstream, ["config", "user.name", "u"]);
    git(upstream, ["remote", "add", "origin", remote]);
    git(upstream, ["fetch", "-q", "origin", "main"]);
    git(upstream, ["reset", "--hard", git(upstream, ["rev-parse", "FETCH_HEAD"])]);
    await run(repo, git, upstream);
  } finally {
    repo.destroy();
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}

async function commitLocal(repo: TestRepo): Promise<void> {
  for (const content of ["first local\n", "second local\n"]) {
    await repo.open("edit", ["local.txt"], { content });
    await sd(repo, ["submit", "-d", content.trim()]);
  }
}

describe("sd push commit count", () => {
  for (const named of [false, true]) {
    for (const mode of ["ahead", "noop", "new", "stale", "rewrite"]) {
      if (!named && mode === "rewrite") {
        continue;
      }
      it(`counts ${mode} on the ${named ? "named" : "default"} stream`, async () => {
        await withRemote(async (repo, git) => {
          const initial = git(repo.cwd, ["rev-parse", "HEAD"]);
          if (named) {
            await sd(repo, ["stream", "create", "feature"]);
            await sd(repo, ["stream", "bind", "origin/main"]);
          }
          if (mode === "new") {
            await sd(repo, ["stream", "bind", "origin/new-branch"]);
          }
          if (mode !== "noop") {
            await commitLocal(repo);
          }
          if (mode === "stale") {
            git(repo.cwd, ["push", "-q", "origin", "HEAD:refs/heads/main"]);
            git(repo.cwd, ["update-ref", "refs/remotes/origin/main", initial]);
          }
          if (mode === "rewrite") {
            await sd(repo, ["push"]);
            await sd(repo, ["reword", "HEAD", "-d", "rewritten local commit"]);
          }

          const result = await sd(repo, ["push"]);
          const expected = mode === "new" ? 3 : mode === "rewrite" ? 1 : mode === "noop" || mode === "stale" ? 0 : 2;
          assert.equal(result.pushed, expected, "count the new branch history or local commits missing from the remote");
          assert.equal((await sd(repo, ["push"])).pushed, 0);
        });
      });
    }
  }
});

describe("sd sync commit counts", () => {
  for (const stream of ["default", "bound-default", "named"]) {
    for (const mode of ["inbound", "outbound", "both", "noop"]) {
      it(`counts ${mode} on the ${stream} stream`, async () => {
        await withRemote(async (repo, git, upstream) => {
          if (stream === "named") {
            await sd(repo, ["stream", "create", "feature"]);
          }
          if (stream !== "default") {
            await sd(repo, ["stream", "bind", "origin/main"]);
          }
          if (mode === "outbound" || mode === "both") {
            await commitLocal(repo);
          }
          if (mode === "inbound" || mode === "both") {
            for (const content of ["first remote\n", "second remote\n"]) {
              fs.writeFileSync(path.join(upstream, "remote.txt"), content);
              git(upstream, ["add", "remote.txt"]);
              git(upstream, ["commit", "-qm", content.trim()]);
            }
            git(upstream, ["push", "-q", "origin", "HEAD:refs/heads/main"]);
          }

          const result = await sd(repo, ["sync"]);
          // A divergent sync publishes the two local commits and its new merge commit.
          const expected = mode === "both" ? [2, 3] : mode === "inbound" ? [2, 0] : mode === "outbound" ? [0, 2] : [0, 0];
          assert.deepEqual([result.pulled, result.pushed], expected);
          const repeat = await sd(repo, ["sync"]);
          assert.deepEqual([repeat.pulled, repeat.pushed], [0, 0]);
        });
      });
    }
  }
});
