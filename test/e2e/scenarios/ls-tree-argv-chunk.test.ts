import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { createPerfSink, runWithPerf } from "../../../src/platform/perf.js";
import { lsTreeInfoZBatched } from "../../../src/git/plumbing.js";
import { TestRepo } from "../harness.js";

// End-to-end proof that the chunked batched reader runs one bounded `ls-tree`
// per chunk and merges the results. With a byte budget below one path length
// every seeded path lands in its own chunk, so the reader must issue multiple
// ls-tree spawns and still return an entry for every path.
describe("lsTreeInfoZBatched chunks large path lists", () => {
  it("issues one ls-tree per chunk and merges every entry", () => {
    const seed: Array<[string, string, string]> = [];
    for (let i = 0; i < 6; i += 1) {
      seed.push([`dir/file-${i}.txt`, `content ${i}\n`, `seed ${i}`]);
    }
    const repo = new TestRepo({ seed });
    try {
      const head = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const paths = seed.map(([rel]) => rel);

      const recorder = createPerfSink({ enabled: true });
      assert.ok(recorder);
      if (!recorder) {
        throw new Error("expected perf recorder");
      }
      let result: { status: number; stdout: string; stderr: string } | undefined;
      runWithPerf(recorder, () => {
        // A byte budget below one path length forces one chunk per path.
        result = lsTreeInfoZBatched(head, paths, repo.cwd, 4);
      });
      assert.ok(result, "expected a result");
      assert.equal(result!.status, 0, result!.stderr);

      for (const p of paths) {
        assert.ok(result!.stdout.includes(`\t${p}\0`), `merged output missing ${p}`);
      }

      const lsTreeSpans = recorder
        .toJSON()
        .phases.filter((phase) => phase.name === "git:ls-tree").length;
      assert.ok(
        lsTreeSpans >= paths.length,
        `expected one ls-tree spawn per chunk (>= ${paths.length}), got ${lsTreeSpans}`,
      );
    } finally {
      repo.destroy();
    }
  });
});
