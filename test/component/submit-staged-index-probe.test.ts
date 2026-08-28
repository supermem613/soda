import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

// Submit refuses to commit a file that also carries a separate staged change in
// the git index. The guard only needs to know which opened paths differ between
// the index and HEAD. It used to answer that with a full-worktree
// `git status --untracked-files=all`, which stats the whole worktree and
// enumerates every untracked path just to find staged entries. A pure
// index-vs-HEAD `git diff --cached --name-only` answers the same question
// without touching the worktree or scanning untracked files, so it stays cheap
// as the tree grows. This pins that the guard emits exactly one such diff probe
// regardless of how many files the changelist carries: one probe (not per file)
// and the cheap index-vs-HEAD form (not the worktree-scanning status).

interface PerfPhase {
  name?: string;
  payload?: { argv?: string[] };
}

interface PerfReport {
  schemaVersion: number;
  phases: PerfPhase[];
}

function isStagedProbeSpan(p: PerfPhase): boolean {
  const argv = p.payload?.argv;
  return (
    p.name === "git:diff" &&
    Array.isArray(argv) &&
    argv.includes("--cached") &&
    argv.includes("--name-only")
  );
}

describe("submit's staged-index guard probes the index once with a cheap diff", () => {
  it("emits exactly one index-vs-HEAD diff probe as the changelist grows", async () => {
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

      const r = await repo.runSdRaw(["submit", "-d", "staged index probe", "-z"]);
      assert.equal(r.status, 0, r.stderr || r.stdout);

      const perfDir = path.join(repoWorkspaceDir(repo.cwd), "perf");
      const files = fs.readdirSync(perfDir);
      assert.equal(files.length, 1, `expected one perf report, got ${files.join(",")}`);
      const report = /* SAFETY: asserted as PerfReport. */ JSON.parse(fs.readFileSync(path.join(perfDir, files[0]), "utf8")) as PerfReport;

      // Exactly one probe: a per-file implementation would emit fileCount probes,
      // and a status-based guard would emit zero diff probes. Both regressions
      // fail this equality.
      const probes = report.phases.filter(isStagedProbeSpan);
      assert.equal(
        probes.length,
        1,
        `submit's staged-index guard must run one index-vs-HEAD diff probe; saw ${probes.length} for ${fileCount} files`,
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
