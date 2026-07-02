// The pack engine streams worktree-content facets from disk (file-backed
// entries) instead of buffering them, so a large add/edit never materializes as
// a full Buffer. Synthesized facets (chunk-split text edits) stay buffer-backed.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import crypto from "node:crypto";
import { fs } from "../../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";
import { buildPendingArchive } from "../../../src/pack/pending.js";

const skipAll = !distAvailable();

function wtNameOf(r: TestRepo): string {
  return path.basename(r.workspaceWorktreeDir());
}

describe("pack engine streams worktree facets", () => {
  it("emits a file-backed changed facet for a whole-file add", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["seed.txt", "x\n", "c1"]] });
    try {
      await r.open("add", ["big.txt"], { content: "A".repeat(4096) + "\n" });
      const built = await buildPendingArchive(r.workspaceRepoDir(), wtNameOf(r), r.cwd, "default");
      const changed = built.entries.find((e) => e.name.endsWith("_changed") && e.name.includes("big.txt"));
      assert.ok(changed, `expected a changed facet for big.txt: ${JSON.stringify(built.entries.map((e) => e.name))}`);
      assert.ok("sourcePath" in changed!, "the add's changed facet must be file-backed (streamed from disk)");
    } finally {
      r.destroy();
    }
  });

  it("keeps a chunk-split text edit buffer-backed (synthesized, not on disk)", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["m.txt", "a\nb\nc\nd\ne\n", "c1"]] });
    try {
      await r.open("edit", ["m.txt"], { content: "A\nb\nc\nd\nE\n" });
      // Assign only one of the two changed regions to a named CL; the default CL
      // now owns a strict subset, so its changed facet is synthesized.
      assert.equal((await r.runSd(["change", "feat"])).status, 0);
      assert.equal((await r.runSd(["chunk", "-c", "feat", "m.txt:5-5"])).status, 0);

      const built = await buildPendingArchive(r.workspaceRepoDir(), wtNameOf(r), r.cwd, "default");
      const changed = built.entries.find((e) => e.name.endsWith("_changed") && e.name.includes("m.txt"));
      assert.ok(changed, "expected a changed facet for m.txt");
      assert.ok("data" in changed!, "a chunk-split text edit must keep its changed facet buffer-backed");
    } finally {
      r.destroy();
    }
  });

  it("round-trips a multi-megabyte streamed add byte-for-byte through pack + apply", { skip: skipAll }, async () => {
    const a = new TestRepo({ seed: [["seed.txt", "s\n", "init"]] });
    const b = new TestRepo({ seed: [["seed.txt", "s\n", "init"]] });
    try {
      // ~3MB of incompressible random bytes: large enough to exercise the
      // streamed file-backed facet path, binary so deflate can't mask a defect.
      const big = crypto.randomBytes(3 * 1024 * 1024);
      fs.writeFileSync(path.join(a.cwd, "big.bin"), big);
      assert.equal((await a.runSd(["opened", "-a"])).status, 0); // force auto-discovery

      const dpk = path.join(a.cwd, "out.dpk");
      assert.equal((await a.runSd(["pack", "default", "-o", dpk])).status, 0);
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      const ap = await b.runSd(["apply", "in.dpk"]);
      assert.equal(ap.status, 0, ap.stderr);
      assert.ok(fs.readFileSync(path.join(b.cwd, "big.bin")).equals(big), "streamed 3MB add must round-trip byte-for-byte");
    } finally {
      a.destroy();
      b.destroy();
    }
  });
});
