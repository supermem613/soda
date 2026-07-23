import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

// Submit refuses to commit a file that also carries a separate staged change in
// the git index. The guard read the FULL worktree `git status` once per opened
// file and scanned it for that one path, so an N-file submit ran N full-worktree
// status scans. On a large changelist that O(N) status dominated submit wall
// time. The guard needs the same worktree status only once: compute the staged
// path set a single time, then test each opened file against it. This pins that
// the full-status probe count stays a small constant as the file count grows.

interface PerfPhase {
  name?: string;
  payload?: { argv?: string[] };
}

interface PerfReport {
  schemaVersion: number;
  phases: PerfPhase[];
}

function isFullStatusSpan(p: PerfPhase): boolean {
  const argv = p.payload?.argv;
  return (
    p.name === "git:status" &&
    Array.isArray(argv) &&
    argv.includes("--porcelain=v1") &&
    argv.includes("--untracked-files=all")
  );
}

describe("submit's staged-index guard reads the worktree status once, not per file", () => {
  it("keeps full-status probes constant as the changelist grows", async () => {
    const seed: Array<[string, string, string]> = [];
    const fileCount = 8;
    for (let i = 0; i < fileCount; i += 1) {
      seed.push([`f${i}.txt`, `f${i} base line 1\nf${i} base line 2\n`, `base ${i}`]);
    }
    const repo = new TestRepo({ seed });
    try {
      const edited = Array.from({ length: fileCount }, (_, i) => `f${i}.txt`);
      const editedContent = "edited line A\nedited line B\n";
      const open = await repo.open("edit", edited, { content: editedContent });
      assert.equal(open.status, 0, open.stderr || open.stdout);

      const r = await repo.runSdRaw(["submit", "-d", "staged index one pass", "--perf"]);
      assert.equal(r.status, 0, r.stderr || r.stdout);

      const perfDir = path.join(repoWorkspaceDir(repo.cwd), "perf");
      const files = fs.readdirSync(perfDir);
      assert.equal(files.length, 1, `expected one perf report, got ${files.join(",")}`);
      const report = JSON.parse(fs.readFileSync(path.join(perfDir, files[0]), "utf8")) as PerfReport;

      // The staged-index guard is the only per-file full-status caller in submit.
      // Reconcile and the in-submit reconcile each run one full status, so a fixed
      // submit needs a small constant regardless of file count. The pre-fix loop
      // ran one full status per opened file, so an 8-file submit produced 9 or
      // more. This ceiling deterministically fails the per-file implementation
      // and passes the one-pass guard.
      const fullStatus = report.phases.filter(isFullStatusSpan);
      assert.ok(
        fullStatus.length <= 3,
        `submit must not run a full status per file; saw ${fullStatus.length} full-status spans for ${fileCount} files`,
      );

      for (const f of edited) {
        const body = repo.runGit(["cat-file", "-p", `HEAD:${f}`]).stdout.toString();
        assert.equal(body, editedContent, `committed content wrong for ${f}`);
      }
    } finally {
      repo.destroy();
    }
  });
});
