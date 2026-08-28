import path from "node:path";
import os from "node:os";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

// Positive behavioral guard for merge-finalize spawn economy. Finalizing a
// merge prunes every pending entry the merge commit consumed. That prune asked
// git per path — one `ls-tree <commit> -- <path>` plus one
// `hash-object --path=<path> --stdin` — so a K-path merge paid 2*K spawns on
// top of the commit itself. On Windows each spawn costs ~100-250ms, so a merge
// carrying a few thousand paths took over ten minutes with the process almost
// entirely idle. Measured on the 13-path merge below: 17 ls-tree + 14
// hash-object spawns before the batch, 5 + 2 after. The counts are flat, not
// merely small: a 61-path merge measured the same 5 + 2. This asserts the
// batched call pattern IS present and that the merge still finalizes with the
// correct consumed-vs-kept outcome.

interface PerfReport {
  schemaVersion: number;
  phases: Array<{ name?: string }>;
}

function runMemGit(repo: TestRepo, args: string[], context: string): void {
  const result = repo.runGit(args);
  assert.equal(result.status, 0, `${context}\n${result.stderr || result.stdout}`);
}

const MERGED_FILE_COUNT = 12;

describe("merge finalize batches its pending-prune reads", () => {
  it("issues a bounded number of ls-tree and hash-object spawns for a many-path merge", async () => {
    const seed: Array<[string, string, string]> = [["conf.txt", "base\n", "seed conf"]];
    for (let i = 0; i < MERGED_FILE_COUNT; i += 1) {
      seed.push([`m${i}.txt`, `m${i} base\n`, `seed m${i}`]);
    }
    const r = new TestRepo({ seed });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-merge-prune-")));
    let up: TestRepo | undefined;
    try {
      const remote = path.join(tmp, "remote.git");
      runMemGit(r, ["init", "--bare", remote], "init bare remote");
      runMemGit(r, ["remote", "add", "origin", remote], "add origin");
      runMemGit(r, ["push", "-q", "origin", "main"], "publish main");

      // Advance origin independently: every merged path changes on the origin
      // side, so the merge union is large. conf.txt also changes on the stream
      // side below, which makes it the one conflicting path.
      up = new TestRepo();
      runMemGit(up, ["remote", "add", "origin", remote], "clone add origin");
      runMemGit(up, ["fetch", "-q", "origin", "main"], "clone fetch main");
      runMemGit(up, ["config", "user.email", "u@t"], "clone user.email");
      runMemGit(up, ["config", "user.name", "u"], "clone user.name");
      runMemGit(up, ["checkout", "-q", "origin/main"], "clone checkout origin/main");
      const tip = up.runGit(["rev-parse", "HEAD"]).stdout.trim();
      runMemGit(up, ["update-ref", "refs/heads/main", tip], "clone create main");
      runMemGit(up, ["checkout", "-q", "main"], "clone checkout main");
      up.writeFile("conf.txt", "origin side\n");
      runMemGit(up, ["add", "conf.txt"], "clone stage conf");
      for (let i = 0; i < MERGED_FILE_COUNT; i += 1) {
        up.writeFile(`m${i}.txt`, `m${i} origin\n`);
        runMemGit(up, ["add", `m${i}.txt`], `clone stage m${i}`);
      }
      runMemGit(up, ["commit", "-qm", "origin advances every merged path"], "clone commit");
      runMemGit(up, ["push", "-q", "origin", "HEAD:refs/heads/main"], "clone push");

      // Diverge locally so the pull must merge rather than fast-forward.
      await r.open("edit", ["conf.txt"], { content: "stream side\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edits conf"])).status, 0);

      const pull = await r.runSdRaw(["pull"]);
      assert.equal(pull.status, 0, `pull records the merge\n${pull.stderr || pull.stdout}`);

      const conflicts = /* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as { data: Array<{ path?: string }> };
      assert.equal(conflicts.data.length, 1, "conf.txt is the single conflicting path");
      assert.equal(conflicts.data[0].path, "conf.txt");
      const resolved = await r.runSdRaw(["resolve", "conf.txt", "-i"]);
      assert.equal(resolved.status, 0, resolved.stderr || resolved.stdout);

      const finalize = await r.runSdRaw(["submit", "-d", "finalize merge", "-z"]);
      assert.equal(finalize.status, 0, finalize.stderr || finalize.stdout);
      const payload = /* SAFETY: asserted as { ok: boolean; command: string }. */ JSON.parse(finalize.stdout) as { ok: boolean; command: string };
      assert.equal(payload.ok, true);
      assert.equal(payload.command, "submit");

      const perfDir = path.join(repoWorkspaceDir(r.cwd), "perf");
      const files = fs.readdirSync(perfDir);
      assert.equal(files.length, 1, `expected one perf report, got ${files.join(",")}`);
      const report = /* SAFETY: asserted as PerfReport. */ JSON.parse(fs.readFileSync(path.join(perfDir, files[0]), "utf8")) as PerfReport;
      const names = report.phases
        .map((p) => p.name)
        .filter((n): n is string => isRuntimeString(n));
      const gitSpans = names.filter((n) => n.startsWith("git:"));
      assert.ok(gitSpans.length > 0, `expected git:<verb> spans, got: ${names.join(", ")}`);

      // The prune loop resolved the commit tree entry with one ls-tree per path.
      // Batched, the whole probe set resolves in one argv-bounded ls-tree, so the
      // count stays flat as the merge grows. Measured on this 13-path merge:
      // 17 spawns before the batch, 5 after.
      const lsTreeSpans = names.filter((n) => n === "git:ls-tree");
      assert.ok(
        lsTreeSpans.length <= 6,
        `expected batched ls-tree (<=6 spawns) for a ${MERGED_FILE_COUNT + 1}-path merge, got ${lsTreeSpans.length}`,
      );

      // The prune loop also hashed each worktree file with its own hash-object
      // spawn. Batched, the probe set hashes through one --stdin-paths spawn.
      // Measured on this 13-path merge: 14 spawns before the batch, 2 after.
      const hashObjectSpans = names.filter((n) => n === "git:hash-object");
      assert.ok(
        hashObjectSpans.length <= 3,
        `expected batched hash-object (<=6 spawns) for a ${MERGED_FILE_COUNT + 1}-path merge, got ${hashObjectSpans.length}`,
      );

      // Economy must not come at the cost of the prune outcome: the merge
      // consumed every path, so nothing stays opened.
      const status = /* SAFETY: asserted as { data: { summary: { opened: number } }; }. */ JSON.parse((await r.runSdRaw(["status"])).stdout) as {
        data: { summary: { opened: number } };
      };
      assert.equal(status.data.summary.opened, 0, "a fully consumed merge leaves nothing opened");
    } finally {
      up?.destroy();
      r.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
