import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

// A submit whose opened files have no chunk ownership commits the worktree bytes
// verbatim. The HEAD-versus-worktree materialize that chunk ownership needs is a
// no-op in that case, yet submit still prefetched every changed HEAD blob with
// one ls-tree plus a cat-file --batch and ran a full line diff per file. On a
// large no-split changelist that read gigabytes into memory and exhausted the
// heap for zero effect on the committed tree. This asserts submit issues no
// cat-file prefetch when nothing has chunk ownership, and still records the
// exact worktree content.

interface PerfPhase {
  name?: string;
  payload?: { argv?: string[] };
}

interface PerfReport {
  schemaVersion: number;
  phases: PerfPhase[];
}

describe("submit skips the HEAD-blob prefetch when there is no chunk ownership", () => {
  it("issues zero cat-file spans and commits the worktree bytes", async () => {
    const seed: Array<[string, string, string]> = [];
    for (let i = 0; i < 6; i += 1) {
      seed.push([`f${i}.txt`, `f${i} base line 1\nf${i} base line 2\n`, `base ${i}`]);
    }
    const repo = new TestRepo({ seed });
    try {
      const edited = ["f0.txt", "f1.txt", "f2.txt", "f3.txt", "f4.txt", "f5.txt"];
      const editedContent = "edited line A\nedited line B\n";
      const open = await repo.open("edit", edited, { content: editedContent });
      assert.equal(open.status, 0, open.stderr || open.stdout);

      const r = await repo.runSdRaw(["submit", "-d", "no ownership prefetch", "-z"]);
      assert.equal(r.status, 0, r.stderr || r.stdout);

      const perfDir = path.join(repoWorkspaceDir(repo.cwd), "perf");
      const files = fs.readdirSync(perfDir);
      assert.equal(files.length, 1, `expected one perf report, got ${files.join(",")}`);
      const report = /* SAFETY: asserted as PerfReport. */ JSON.parse(fs.readFileSync(path.join(perfDir, files[0]), "utf8")) as PerfReport;

      // The prefetch streamed every changed HEAD blob through `cat-file --batch`.
      // The lightweight `cat-file --batch-check` reconcile uses for HEAD-presence
      // emits only metadata and is fine; only content reads scale with blob size.
      const contentReads = report.phases.filter(
        (p) => p.name === "git:cat-file" && Array.isArray(p.payload?.argv) && p.payload.argv.includes("--batch"),
      );
      assert.equal(
        contentReads.length,
        0,
        `a no-ownership submit must not stream HEAD blob content, saw ${contentReads.length} cat-file --batch spans`,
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
