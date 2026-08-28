import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

// Positive behavioral guard for submit index-write batching. A submit of a
// K-file changelist must issue a SMALL, bounded number of `git update-index`
// spawns: one batched `--index-info` per index pass (scratch index, then the
// user index), regardless of K. The per-file form issued 2*K update-index
// spawns, which is what made large-changelist submit pathologically slow on
// Windows where each git spawn costs ~100-250ms. This asserts the batched call
// pattern IS present and that submit still succeeds.
interface PerfReport {
  schemaVersion: number;
  phases: Array<{ name?: string }>;
}

describe("submit batches index writes", () => {
  it("issues a bounded number of update-index spawns for a multi-file submit", async () => {
    const seed: Array<[string, string, string]> = [];
    for (let i = 0; i < 8; i += 1) {
      seed.push([`f${i}.txt`, `f${i} base\n`, `base ${i}`]);
    }
    const repo = new TestRepo({ seed });
    try {
      const edited = ["f0.txt", "f1.txt", "f2.txt", "f3.txt", "f4.txt", "f5.txt"];
      const open = await repo.open("edit", edited, { content: "batched\n" });
      assert.equal(open.status, 0, open.stderr || open.stdout);

      const r = await repo.runSdRaw(["submit", "-d", "batch index writes", "-z"]);
      assert.equal(r.status, 0, r.stderr || r.stdout);
      const payload = /* SAFETY: asserted as { ok: boolean; command: string }. */ JSON.parse(r.stdout) as { ok: boolean; command: string };
      assert.equal(payload.ok, true);
      assert.equal(payload.command, "submit");

      const perfDir = path.join(repoWorkspaceDir(repo.cwd), "perf");
      const files = fs.readdirSync(perfDir);
      assert.equal(files.length, 1, `expected one perf report, got ${files.join(",")}`);
      const report = /* SAFETY: asserted as PerfReport. */ JSON.parse(fs.readFileSync(path.join(perfDir, files[0]), "utf8")) as PerfReport;
      const names = report.phases
        .map((p) => p.name)
        .filter((n): n is string => isRuntimeString(n));
      const updateIndexSpans = names.filter((n) => n === "git:update-index");
      const gitSpans = names.filter((n) => n.startsWith("git:"));

      assert.ok(gitSpans.length > 0, `expected git:<verb> spans, got: ${names.join(", ")}`);
      // One batched --index-info per index pass is 2; allow a small margin. The
      // per-file form for 6 edits was 2 * 6 = 12.
      assert.ok(
        updateIndexSpans.length <= 3,
        `expected batched update-index (<=3 spawns) for 6 edited files, got ${updateIndexSpans.length}`,
      );
      const showSpans = names.filter((n) => n === "git:show");
      // readHeadBlob was one `git show HEAD:<path>` spawn per text edit (6);
      // the batched HEAD-blob prefetch replaces them with one ls-tree + cat-file.
      assert.ok(
        showSpans.length <= 1,
        `expected batched HEAD-blob reads (<=1 git:show) for 6 text edits, got ${showSpans.length}`,
      );
      const hashObjectSpans = names.filter((n) => n === "git:hash-object");
      // Per-file hash-object was one spawn per changed file (6); whole-file
      // blobs now hash+write in one batched --stdin-paths spawn.
      assert.ok(
        hashObjectSpans.length <= 2,
        `expected batched hash-object (<=2 spawns) for 6 whole-file edits, got ${hashObjectSpans.length}`,
      );
      const lsTreeSpans = names.filter((n) => n === "git:ls-tree");
      // The per-path user-index refresh issued one ls-tree spawn per committed
      // path. With the single HEAD-blob prefetch that scaled as 1 plus K spawns
      // for K edits. The batched refresh resolves every path in one ls-tree, so
      // the total stays bounded regardless of changelist size.
      assert.ok(
        lsTreeSpans.length <= 2,
        `expected batched ls-tree (<=2 spawns: one HEAD prefetch plus one refresh) for 6 edited files, got ${lsTreeSpans.length}`,
      );
    } finally {
      repo.destroy();
    }
  });
});
